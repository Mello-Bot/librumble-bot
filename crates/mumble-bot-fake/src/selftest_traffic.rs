//! Self-tests of the text and blob model, driven by raw librumble connections. Each test names the upstream
//! path whose behaviour it pins (`mumble@08ac9b7:src/murmur/`).
//!
//! Users are `admin` (session 1), `bob` (2) and `carol` (3) on the tree of `selftest_channels`: `lobby` (1) >
//! `deep` (2) and `other` (3), `admin` holding every permission. Everybody starts in the root.

use bytes::Bytes;
use mumble_client::message::{self, Message};
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::tcp::permission_denied::DenyType;
use mumble_client::tcp::{self, Frame, MessageType};
use tokio::io::DuplexStream;

use crate::selftest_channels::{
    assert_denied, assert_permission_denied, channel_state, create, edit, enter, tree, trio,
};
use crate::selftest_users::{Peer, window};
use crate::text::{RawText, encode};
use crate::{ConnId, Entry, FakeServer, PermissionPolicy, perm};

// ---- helpers ----------------------------------------------------------------------------------------------

pub(crate) async fn say(peer: &mut Peer, message: proto::TextMessage) -> Vec<Message> {
    peer.client.send_text_message(&message).await.unwrap();
    window(peer).await
}

pub(crate) fn to_channels(text: &str, channels: &[u32]) -> proto::TextMessage {
    proto::TextMessage {
        channel_id: channels.to_vec(),
        message: text.into(),
        ..Default::default()
    }
}

pub(crate) fn texts(messages: &[Message]) -> Vec<&proto::TextMessage> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::TextMessage(text) => Some(text),
            _ => None,
        })
        .collect()
}

/// A connection that writes frames itself, for payloads librumble's typed senders cannot produce.
struct Raw {
    stream: DuplexStream,
    session: u32,
}

impl Raw {
    fn from(peer: Peer) -> Self {
        Self {
            stream: peer.client.into_inner(),
            session: peer.session,
        }
    }

    /// Writes a frame, then a ping, and waits for its pong, so the frame is processed when this returns.
    async fn send(&mut self, type_id: u16, payload: &[u8]) {
        tcp::write_frame(&mut self.stream, type_id, payload).await.unwrap();
        let ping = proto::Ping {
            timestamp: Some(77),
            ..Default::default()
        };
        message::write_message(&mut self.stream, MessageType::Ping, &ping)
            .await
            .unwrap();
        loop {
            if let Message::Ping(pong) = message::read_message(&mut self.stream).await.unwrap()
                && pong.timestamp == Some(77)
            {
                return;
            }
        }
    }

    async fn text(&mut self, payload: &[u8]) {
        self.send(MessageType::TextMessage.into(), payload).await;
    }
}

/// The text frames the server wrote to `conn`, as raw payloads.
fn text_frames(server: &FakeServer, conn: ConnId) -> Vec<Bytes> {
    server
        .transcript(conn)
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Frame(Frame { type_id, payload }) if *type_id == u16::from(MessageType::TextMessage) => {
                Some(payload.clone())
            }
            _ => None,
        })
        .collect()
}

fn raw_text(channels: &[u32], message: &[u8]) -> Vec<u8> {
    encode(
        0,
        &RawText {
            channels: channels.to_vec(),
            message: message.to_vec(),
            ..Default::default()
        },
    )
}

pub(crate) async fn lobby_pair(server: &FakeServer) -> (Peer, Peer, Peer) {
    let (mut admin, mut bob, mut carol) = trio(server).await;
    enter(&mut bob, 1).await;
    enter(&mut carol, 1).await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    (admin, bob, carol)
}

fn no_text_in_lobby_for_bob() -> PermissionPolicy {
    PermissionPolicy::new(|subject, channel, bit| {
        subject.name == "admin"
            || (perm::DEFAULT_GRANT & bit != 0 && !(subject.name == "bob" && channel == 1 && bit == perm::TEXT_MESSAGE))
    })
}

// ---- text -------------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_text_to_a_channel_reaches_its_users_except_the_sender() {
    // `Messages.cpp:1708-1790`: the sender is removed from the recipients, the actor is set.
    let server = tree().build();
    let (mut admin, mut bob, mut carol) = lobby_pair(&server).await;
    let own = say(&mut bob, to_channels("hello", &[1])).await;
    assert!(texts(&own).is_empty(), "no echo to the sender");
    let heard = window(&mut carol).await;
    let [text] = texts(&heard)[..] else {
        panic!("{heard:?}");
    };
    assert_eq!(
        (text.actor, &text.channel_id[..], text.message.as_str()),
        (Some(bob.session), &[1][..], "hello")
    );
    assert!(texts(&window(&mut admin).await).is_empty(), "the root is not addressed");
}

#[tokio::test(start_paused = true)]
async fn the_actor_of_a_text_is_the_sender_whatever_it_claims() {
    // `msg.set_actor(uSource->uiSession)` (`Messages.cpp:1678`); unknown fields are discarded
    // (`Server.cpp:1864`).
    let server = tree().build();
    let (_admin, bob, mut carol) = lobby_pair(&server).await;
    let mut raw = Raw::from(bob);
    // actor 3 claimed, channel 1, an unknown field 9, the text.
    let payload = [0x08, 0x03, 0x18, 0x01, 0x48, 0x2a, 0x2a, 0x02, b'h', b'i'];
    raw.text(&payload).await;
    window(&mut carol).await;
    let frames = text_frames(&server, carol.id);
    assert_eq!(
        frames,
        [Bytes::from(encode(
            raw.session,
            &RawText {
                channels: vec![1],
                message: b"hi".to_vec(),
                ..Default::default()
            }
        ))],
        "the actor is bob, the unknown field is gone"
    );
}

#[tokio::test(start_paused = true)]
async fn a_text_that_is_not_utf8_is_relayed_byte_for_byte() {
    // The server checks the text through a `QString` and forwards the parsed message
    // (`Messages.cpp:1655-1676`, `:1788`); confirmed on a real server by WP-L02.
    let server = tree().build();
    let (_admin, bob, mut carol) = lobby_pair(&server).await;
    let mut raw = Raw::from(bob);
    raw.text(&raw_text(&[1], &[b'h', 0xff, 0xfe])).await;
    let heard = window(&mut carol).await;
    let frames = text_frames(&server, carol.id);
    assert_eq!(frames.len(), 1);
    assert!(
        frames[0].ends_with(&[b'h', 0xff, 0xfe]),
        "the bytes are as sent: {:?}",
        frames[0]
    );
    // librumble repairs what it reads, and counts it; the connection carries on.
    let [text] = texts(&heard)[..] else {
        panic!("{heard:?}");
    };
    assert_eq!(text.message, "h\u{fffd}\u{fffd}");
    assert_eq!(carol.client.repaired_decodes(), 1);
    assert!(texts(&say(&mut carol, to_channels("still here", &[1])).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_text_over_the_limit_is_refused_and_an_empty_one_vanishes() {
    // `Messages.cpp:1655-1666`: `TextTooLong` for a text `isTextAllowed` refuses, silence for an empty one.
    let server = tree().build();
    let (_admin, mut bob, mut carol) = lobby_pair(&server).await;
    server.set_text_limits(false, 10, 0);
    assert_denied(
        &say(&mut bob, to_channels("12345678901", &[1])).await,
        DenyType::TextTooLong,
    );
    assert!(say(&mut bob, to_channels("", &[1])).await.is_empty());
    assert!(
        say(&mut bob, to_channels("1234567890", &[1])).await.is_empty(),
        "at the limit it passes"
    );
    assert_eq!(texts(&window(&mut carol).await).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_h9k_text_is_refused_in_the_root() {
    // `Messages.cpp:1668-1676`.
    let server = tree().build();
    let (_admin, mut bob, _carol) = lobby_pair(&server).await;
    let text = "Open the pod bay doors, HAL.";
    assert_denied(&say(&mut bob, to_channels(text, &[0])).await, DenyType::H9k);
    assert!(
        say(&mut bob, to_channels(text, &[1])).await.is_empty(),
        "only to the root alone"
    );
}

#[tokio::test(start_paused = true)]
async fn a_channel_without_text_permission_denies_and_nothing_is_sent() {
    // `Messages.cpp:1681-1700`: the channel is named in the denial, the requester is the subject; a denial on a
    // later channel stops the whole message.
    let server = tree().permission_policy(no_text_in_lobby_for_bob()).build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    enter(&mut admin, 3).await;
    window(&mut bob).await;
    let denied = say(&mut bob, to_channels("hi", &[1])).await;
    assert_permission_denied(&denied, bob.session, 1, perm::TEXT_MESSAGE);
    let denied = say(&mut bob, to_channels("hi", &[3, 1])).await;
    assert_permission_denied(&denied, bob.session, 1, perm::TEXT_MESSAGE);
    assert!(texts(&window(&mut admin).await).is_empty(), "channel 3 got nothing");
}

#[tokio::test(start_paused = true)]
async fn an_unknown_channel_ends_the_handling_silently() {
    // `Messages.cpp:1683-1686`.
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    enter(&mut admin, 3).await;
    window(&mut bob).await;
    assert!(say(&mut bob, to_channels("hi", &[3, 99])).await.is_empty());
    assert!(texts(&window(&mut admin).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn direct_texts_check_the_channel_of_each_user_and_skip_unknown_sessions() {
    // `Messages.cpp:1766-1777`.
    let server = tree().permission_policy(no_text_in_lobby_for_bob()).build();
    let (mut admin, mut bob, mut carol) = trio(&server).await;
    enter(&mut carol, 1).await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    let to = |sessions: Vec<u32>| proto::TextMessage {
        session: sessions,
        message: "psst".into(),
        ..Default::default()
    };
    let denied = say(&mut bob, to(vec![admin.session, carol.session])).await;
    assert_permission_denied(&denied, bob.session, 1, perm::TEXT_MESSAGE);
    assert!(
        texts(&window(&mut admin).await).is_empty(),
        "the denial came before any delivery"
    );

    // An unknown session is skipped, the known one gets the text once although it is listed twice.
    assert!(
        say(&mut bob, to(vec![99, admin.session, admin.session]))
            .await
            .is_empty()
    );
    let received = window(&mut admin).await;
    let [text] = texts(&received)[..] else {
        panic!("expected one text");
    };
    assert_eq!(
        text.session,
        [99, admin.session, admin.session],
        "the lists are forwarded as sent"
    );
}

#[tokio::test(start_paused = true)]
async fn a_user_addressed_twice_gets_one_text() {
    let server = tree().build();
    let (mut admin, mut bob, mut carol) = lobby_pair(&server).await;
    let both = proto::TextMessage {
        channel_id: vec![1],
        session: vec![carol.session],
        message: "once".into(),
        ..Default::default()
    };
    say(&mut bob, both).await;
    assert_eq!(texts(&window(&mut carol).await).len(), 1);
    assert!(texts(&window(&mut admin).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_tree_reaches_the_subchannels_and_skips_those_the_sender_may_not_text() {
    // `Messages.cpp:1707-1763`: the root of a tree must be allowed (denial otherwise); below it a channel without
    // the permission is skipped together with its subtree, without a word.
    let policy = PermissionPolicy::new(|subject, channel, bit| {
        subject.name == "admin"
            || (perm::DEFAULT_GRANT & bit != 0 && !(subject.name == "bob" && channel == 2 && bit == perm::TEXT_MESSAGE))
    });
    let server = tree().permission_policy(policy).build();
    let (mut admin, mut bob, mut carol) = trio(&server).await;
    enter(&mut bob, 1).await;
    enter(&mut admin, 2).await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    let tree_text = proto::TextMessage {
        tree_id: vec![1],
        message: "tree".into(),
        ..Default::default()
    };
    // `bob` may not text `deep`: `admin` there is skipped; `carol` in the root is not part of the tree.
    assert!(say(&mut bob, tree_text.clone()).await.is_empty());
    assert!(texts(&window(&mut admin).await).is_empty());
    assert!(texts(&window(&mut carol).await).is_empty());

    // The administrator reaches the whole tree.
    enter(&mut carol, 2).await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    say(&mut admin, tree_text.clone()).await;
    assert_eq!(texts(&window(&mut bob).await).len(), 1);
    assert_eq!(texts(&window(&mut carol).await).len(), 1);

    // A tree whose root is denied fails as a whole.
    let denied = say(
        &mut bob,
        proto::TextMessage {
            tree_id: vec![2],
            ..tree_text
        },
    )
    .await;
    assert_permission_denied(&denied, bob.session, 2, perm::TEXT_MESSAGE);
}

#[tokio::test(start_paused = true)]
async fn texts_are_rate_limited_and_the_drop_is_silent() {
    // `RATELIMIT` after the parse (`Messages.cpp:1646`); the handshake's `Version` and `bob`'s move into the lobby
    // took the first two tokens of the burst of four.
    let server = tree().message_limit(1, 4).build();
    let (_admin, bob, mut carol) = lobby_pair(&server).await;
    let mut raw = Raw::from(bob);
    // Payloads that do not parse cost nothing: no `message`, and a cut length.
    for _ in 0..4 {
        raw.text(&[0x18, 0x01]).await;
        raw.text(&[0x2a, 0x05, b'x']).await;
    }
    for text in ["one", "two", "three"] {
        raw.text(&raw_text(&[1], text.as_bytes())).await;
    }
    let heard = window(&mut carol).await;
    let messages: Vec<&str> = texts(&heard).iter().map(|t| t.message.as_str()).collect();
    assert_eq!(messages, ["one", "two"], "the third is dropped without an answer");
}

// ---- blobs ------------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn blob_requests_are_answered_once_per_id_in_ascending_order() {
    // `Messages.cpp:2495-2538`: descriptions first, then textures, then comments; unknown ids and empty blobs
    // get nothing.
    let long_comment = "c".repeat(200);
    let texture = vec![7u8; 300];
    let server = tree()
        .channel_description(1, &"d".repeat(200))
        .channel_description(3, "short")
        .user(10, "seeded", 0)
        .user_comment(10, &long_comment)
        .user_texture(10, &texture)
        .user(11, "plain", 0)
        .user_comment(11, "hi")
        .build();
    let (_admin, mut bob, mut carol) = trio(&server).await;
    let request = proto::RequestBlob {
        session_texture: vec![11, 10, 10, 99],
        session_comment: vec![11, 10, 99, 10],
        channel_description: vec![3, 2, 1, 1, 99],
    };
    bob.client.send_raw(MessageType::RequestBlob, &request).await.unwrap();
    let replies = window(&mut bob).await;
    assert_eq!(
        replies,
        [
            Message::ChannelState(proto::ChannelState {
                channel_id: Some(1),
                description: Some("d".repeat(200)),
                ..Default::default()
            }),
            Message::ChannelState(proto::ChannelState {
                channel_id: Some(3),
                description: Some("short".into()),
                ..Default::default()
            }),
            Message::UserState(proto::UserState {
                session: Some(10),
                texture: Some(texture),
                ..Default::default()
            }),
            Message::UserState(proto::UserState {
                session: Some(10),
                comment: Some(long_comment),
                ..Default::default()
            }),
            Message::UserState(proto::UserState {
                session: Some(11),
                comment: Some("hi".into()),
                ..Default::default()
            }),
        ]
    );
    assert!(
        window(&mut carol).await.is_empty(),
        "the answer is for the requester only"
    );
}

#[tokio::test(start_paused = true)]
async fn blob_requests_are_not_rate_limited() {
    // `MSG_SETUP_NO_UNIDLE` without `RATELIMIT` (`Messages.cpp:2495-2498`).
    let server = tree()
        .message_limit(1, 2)
        .user(10, "seeded", 0)
        .user_comment(10, "hi")
        .build();
    let (_admin, mut bob, _carol) = trio(&server).await;
    for _ in 0..12 {
        let request = proto::RequestBlob {
            session_comment: vec![10],
            ..Default::default()
        };
        bob.client.send_raw(MessageType::RequestBlob, &request).await.unwrap();
        assert_eq!(window(&mut bob).await.len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_blob_request_for_nothing_gets_nothing() {
    let server = tree().user(10, "seeded", 0).build();
    let (_admin, mut bob, _carol) = trio(&server).await;
    let request = proto::RequestBlob {
        session_texture: vec![10],
        session_comment: vec![10],
        channel_description: vec![1],
    };
    bob.client.send_raw(MessageType::RequestBlob, &request).await.unwrap();
    assert!(window(&mut bob).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_long_description_is_fetched_with_a_request_after_the_hash_announced_it() {
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    let mut long = create(0, "long");
    long.description = Some("x".repeat(200));
    channel_state(&mut admin, long).await;
    let announced = window(&mut bob).await;
    assert!(
        matches!(&announced[..], [Message::ChannelState(s)] if s.description.is_none() && s.description_hash.is_some())
    );
    let request = proto::RequestBlob {
        channel_description: vec![4],
        ..Default::default()
    };
    bob.client.send_raw(MessageType::RequestBlob, &request).await.unwrap();
    let [Message::ChannelState(reply)] = &window(&mut bob).await[..] else {
        panic!("one reply expected");
    };
    assert_eq!(reply.description.as_deref(), Some("x".repeat(200).as_str()));
    // Editing the description changes what a request returns.
    let mut shorter = edit(4);
    shorter.description = Some("y".into());
    channel_state(&mut admin, shorter).await;
    bob.client.send_raw(MessageType::RequestBlob, &request).await.unwrap();
    let replies = window(&mut bob).await;
    assert!(
        replies
            .iter()
            .any(|m| matches!(m, Message::ChannelState(s) if s.description.as_deref() == Some("y")))
    );
}
