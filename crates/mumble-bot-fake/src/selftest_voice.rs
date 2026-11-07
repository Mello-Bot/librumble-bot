//! Self-tests of the tunnelled voice relay, driven by raw librumble connections. Each test names the upstream path
//! whose behaviour it pins (`mumble@08ac9b7:src/murmur/`).
//!
//! Users are `admin` (session 1), `bob` (2) and `carol` (3) on the tree of `selftest_channels`; `bob` and `carol`
//! share the lobby (1) in [`lobby_pair`].

use std::time::Duration;

use bytes::Bytes;
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::udp::{Audio, audio::Header};
use mumble_client::udp::{self, UdpMessage};
use mumble_client::voice::MAX_UDP_PACKET_SIZE;
use tokio::time::sleep;

use crate::selftest_channels::{channel_state, edit, enter, tree, trio};
use crate::selftest_traffic::{lobby_pair, say, texts, to_channels};
use crate::selftest_users::{Peer, command, window};
use crate::{FakeServer, PermissionPolicy, perm};

fn packet(target: u32, frame: u64, opus: &[u8], terminator: bool) -> Bytes {
    udp::encode(&UdpMessage::Audio(Audio {
        header: Some(Header::Target(target)),
        sender_session: 0,
        frame_number: frame,
        opus_data: opus.to_vec(),
        positional_data: Vec::new(),
        volume_adjustment: 0.0,
        is_terminator: terminator,
    }))
}

async fn speak(peer: &mut Peer, payload: &[u8]) {
    peer.client.send_udp_tunnel(payload).await.unwrap();
}

/// The audio packets among `messages`, decoded without any decryption.
fn heard(messages: &[Message]) -> Vec<Audio> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::UdpTunnel(payload) => match udp::decode(payload) {
                Ok(UdpMessage::Audio(audio)) => Some(audio),
                other => panic!("not audio: {other:?}"),
            },
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn tunnelled_voice_is_relayed_in_plaintext_to_the_channel() {
    // `Server.cpp:1780-1812`, `:1198-1405`: the receiver gets the sender's session, the context in place of the
    // target and the frame fields untouched, inside a tunnel frame the decoder reads without a key.
    let server = tree().build();
    let (mut admin, mut bob, mut carol) = lobby_pair(&server).await;
    speak(&mut bob, &packet(0, 7, &[1, 2, 3], true)).await;
    let own = window(&mut bob).await;
    assert!(heard(&own).is_empty(), "the sender does not hear itself");
    let audio = heard(&window(&mut carol).await);
    assert_eq!(
        audio,
        [Audio {
            header: Some(Header::Context(0)),
            sender_session: bob.session,
            frame_number: 7,
            opus_data: vec![1, 2, 3],
            positional_data: Vec::new(),
            volume_adjustment: 0.0,
            is_terminator: true,
        }]
    );
    assert!(
        heard(&window(&mut admin).await).is_empty(),
        "the root is another channel"
    );
}

#[tokio::test(start_paused = true)]
async fn voice_frames_arrive_in_order() {
    let server = tree().build();
    let (_admin, mut bob, mut carol) = lobby_pair(&server).await;
    for frame in 0..30u64 {
        speak(&mut bob, &packet(0, frame, &[9; 20], frame == 29)).await;
        sleep(Duration::from_millis(20)).await;
    }
    let audio = heard(&window(&mut carol).await);
    assert_eq!(
        audio.iter().map(|a| a.frame_number).collect::<Vec<_>>(),
        (0..30).collect::<Vec<_>>()
    );
    assert!(audio[29].is_terminator && !audio[0].is_terminator);
}

#[tokio::test(start_paused = true)]
async fn voice_reaches_linked_channels_the_sender_may_speak_in() {
    // `Server.cpp:1263-1296`: channels linked to the sender's, transitively, where the sender holds `Speak`.
    let policy = PermissionPolicy::new(|subject, channel, bit| {
        subject.name == "admin"
            || (perm::DEFAULT_GRANT & bit != 0 && !(subject.name == "bob" && channel == 3 && bit == perm::SPEAK))
    });
    let server = tree().channel(4, 0, "far").permission_policy(policy).build();
    let (mut admin, mut bob, mut carol) = trio(&server).await;
    enter(&mut bob, 1).await;
    enter(&mut carol, 4).await;
    enter(&mut admin, 3).await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    // 1 - 4 and 4 - 3: channel 3 is reached through 4; `bob` may not speak in 3.
    channel_state(
        &mut admin,
        proto::ChannelState {
            links_add: vec![4],
            ..edit(1)
        },
    )
    .await;
    channel_state(
        &mut admin,
        proto::ChannelState {
            links_add: vec![3],
            ..edit(4)
        },
    )
    .await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    speak(&mut bob, &packet(0, 1, &[1], false)).await;
    assert_eq!(
        heard(&window(&mut carol).await).len(),
        1,
        "linked, and speaking is allowed there"
    );
    assert!(heard(&window(&mut admin).await).is_empty(), "no `Speak` in channel 3");
}

#[tokio::test(start_paused = true)]
async fn superuser_does_not_hold_speak() {
    // `ACL.cpp` `effectivePermissions`: `All & ~(Speak | Whisper)` for id 0, so its voice is not relayed.
    let server = FakeServer::builder().superuser_password("secret").build();
    let (id, client, outcome) = crate::selftest_users::login_as(&server, None, "SuperUser", Some("secret"))
        .await
        .unwrap();
    let mut root = Peer {
        id,
        client,
        session: outcome.session,
    };
    let mut carol = crate::selftest_users::join(&server, "carol").await;
    window(&mut root).await;
    window(&mut carol).await;
    speak(&mut root, &packet(0, 1, &[1], false)).await;
    assert!(heard(&window(&mut carol).await).is_empty(), "SuperUser may not speak");
    speak(&mut carol, &packet(0, 1, &[1], false)).await;
    assert_eq!(heard(&window(&mut root).await).len(), 1, "the root channel is shared");
}

#[tokio::test(start_paused = true)]
async fn deaf_users_hear_nothing_and_muted_senders_are_not_heard() {
    // `AudioReceiverBuffer::addReceiver` skips deaf receivers (`AudioReceiverBuffer.cpp:60`);
    // `processMsg` returns for a muted, suppressed or self-muted sender (`Server.cpp:1207`).
    let server = tree().build();
    let (mut admin, mut bob, mut carol) = lobby_pair(&server).await;
    let state = |session: Option<u32>| proto::UserState {
        session,
        ..Default::default()
    };
    command(
        &mut carol,
        proto::UserState {
            self_deaf: Some(true),
            ..state(None)
        },
    )
    .await;
    for peer in [&mut admin, &mut bob] {
        window(peer).await;
    }
    speak(&mut bob, &packet(0, 1, &[1], false)).await;
    assert!(heard(&window(&mut carol).await).is_empty(), "self-deaf");
    command(
        &mut carol,
        proto::UserState {
            self_deaf: Some(false),
            self_mute: Some(false),
            ..state(None)
        },
    )
    .await;
    command(
        &mut admin,
        proto::UserState {
            deaf: Some(true),
            ..state(Some(carol.session))
        },
    )
    .await;
    window(&mut carol).await;
    speak(&mut bob, &packet(0, 2, &[1], false)).await;
    assert!(
        heard(&window(&mut carol).await).is_empty(),
        "deafened by an administrator"
    );
    command(
        &mut admin,
        proto::UserState {
            deaf: Some(false),
            mute: Some(false),
            ..state(Some(carol.session))
        },
    )
    .await;
    window(&mut carol).await;

    // A self-muted, a muted and a suppressed sender are silent.
    command(
        &mut bob,
        proto::UserState {
            self_mute: Some(true),
            ..state(None)
        },
    )
    .await;
    speak(&mut bob, &packet(0, 3, &[1], false)).await;
    assert!(heard(&window(&mut carol).await).is_empty(), "self-muted");
    command(
        &mut bob,
        proto::UserState {
            self_mute: Some(false),
            ..state(None)
        },
    )
    .await;
    command(
        &mut admin,
        proto::UserState {
            mute: Some(true),
            ..state(Some(bob.session))
        },
    )
    .await;
    window(&mut bob).await;
    speak(&mut bob, &packet(0, 4, &[1], false)).await;
    assert!(heard(&window(&mut carol).await).is_empty(), "muted by an administrator");
    command(
        &mut admin,
        proto::UserState {
            mute: Some(false),
            ..state(Some(bob.session))
        },
    )
    .await;
    window(&mut bob).await;
    speak(&mut bob, &packet(0, 5, &[1], false)).await;
    assert_eq!(heard(&window(&mut carol).await).len(), 1, "unmuted again");
}

#[tokio::test(start_paused = true)]
async fn a_suppressed_sender_is_not_relayed() {
    // A user without `Speak` is suppressed on entering a channel (`Server.cpp:2162-2168`).
    let policy = PermissionPolicy::new(|subject, channel, bit| {
        subject.name == "admin"
            || (perm::DEFAULT_GRANT & bit != 0 && !(subject.name == "bob" && channel == 1 && bit == perm::SPEAK))
    });
    let server = tree().permission_policy(policy).build();
    let (_admin, mut bob, mut carol) = trio(&server).await;
    enter(&mut carol, 1).await;
    enter(&mut bob, 1).await;
    window(&mut carol).await;
    assert!(crate::selftest_users::user(&server, bob.session).suppress);
    speak(&mut bob, &packet(0, 1, &[1], false)).await;
    assert!(heard(&window(&mut carol).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn server_loopback_returns_the_voice_to_the_sender_alone() {
    // `ReservedTargetIDs::SERVER_LOOPBACK` (`Server.cpp:1220-1221`).
    let server = tree().build();
    let (_admin, mut bob, mut carol) = lobby_pair(&server).await;
    speak(&mut bob, &packet(31, 5, &[4, 4], false)).await;
    let own = heard(&window(&mut bob).await);
    assert_eq!(own.len(), 1);
    assert_eq!((own[0].sender_session, own[0].frame_number), (bob.session, 5));
    assert!(heard(&window(&mut carol).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_unregistered_target_reaches_nobody() {
    // Whisper and shout targets exist only after `VoiceTarget` (`Server.cpp:1224`); the fake does not model it.
    let server = tree().build();
    let (_admin, mut bob, mut carol) = lobby_pair(&server).await;
    speak(&mut bob, &packet(5, 1, &[1], false)).await;
    assert!(heard(&window(&mut carol).await).is_empty());
    assert!(heard(&window(&mut bob).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn payloads_the_server_drops_are_not_relayed() {
    // `Server.cpp:1780-1800`: shorter than 2 bytes or longer than 1024 is dropped before decoding; only audio
    // with Opus data is processed (`MumbleProtocol.cpp:608-611`, `:909-911`).
    let server = tree().build();
    let (_admin, mut bob, mut carol) = lobby_pair(&server).await;
    let ping = udp::encode(&UdpMessage::Ping(mumble_client::mumble_proto::udp::Ping {
        timestamp: 1,
        ..Default::default()
    }));
    let no_opus = packet(0, 1, &[], false);
    let too_long = packet(0, 1, &vec![0u8; MAX_UDP_PACKET_SIZE], false);
    assert!(too_long.len() > MAX_UDP_PACKET_SIZE);
    for payload in [&[0u8][..], &[0, 0], &ping, &no_opus, &too_long, &[0xff, 0xff, 0xff]] {
        speak(&mut bob, payload).await;
    }
    assert!(heard_or_nothing(&window(&mut carol).await));

    // The largest packet that fits goes through.
    let mut opus = 900;
    while packet(0, 1, &vec![0u8; opus], false).len() < MAX_UDP_PACKET_SIZE {
        opus += 1;
    }
    let fits = packet(0, 1, &vec![0u8; opus], false);
    assert_eq!(fits.len(), MAX_UDP_PACKET_SIZE);
    speak(&mut bob, &fits).await;
    assert_eq!(heard(&window(&mut carol).await).len(), 1);
}

/// Nothing arrived but ignorable messages (never audio).
fn heard_or_nothing(messages: &[Message]) -> bool {
    !messages.iter().any(|m| matches!(m, Message::UdpTunnel(_)))
}

#[tokio::test(start_paused = true)]
async fn voice_above_the_bandwidth_limit_is_cut() {
    // `BandwidthRecord::addFrame` (`ServerUser.cpp:84-108`) against `max_bandwidth / 8` bytes per second
    // (`Server.cpp:1209-1218`): 132 bytes every 20 ms is 6 600 bytes per second, a limit of 1 000 admits about
    // one frame in seven once the record has filled.
    let server = tree().max_bandwidth(8_000).build();
    let (_admin, mut bob, mut carol) = lobby_pair(&server).await;
    for frame in 0..100u64 {
        speak(&mut bob, &packet(0, frame, &[0; 100], false)).await;
        sleep(Duration::from_millis(20)).await;
    }
    let audio = heard(&window(&mut carol).await);
    assert!(audio.len() >= 8, "the first frames fit: {}", audio.len());
    assert!(audio.len() < 40, "the excess is dropped: {}", audio.len());
    assert!(audio.windows(2).all(|pair| pair[0].frame_number < pair[1].frame_number));

    // Within the limit nothing is lost.
    let roomy = tree().max_bandwidth(72_000).build();
    let (_admin, mut bob, mut carol) = lobby_pair(&roomy).await;
    for frame in 0..100u64 {
        speak(&mut bob, &packet(0, frame, &[0; 100], false)).await;
        sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(heard(&window(&mut carol).await).len(), 100);
}

#[tokio::test(start_paused = true)]
async fn a_read_only_server_still_relays_voice() {
    // The `UDPTunnel` branch comes before the database filter (`Server.cpp:1780-1817`).
    let server = tree().build();
    let (_admin, mut bob, mut carol) = lobby_pair(&server).await;
    server.set_read_only(true);
    speak(&mut bob, &packet(0, 1, &[1], false)).await;
    assert_eq!(heard(&window(&mut carol).await).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn voice_does_not_cost_message_tokens() {
    // Only the messages that call `RATELIMIT` take tokens; a stream of voice frames takes none.
    let server = tree().message_limit(1, 3).build();
    let (_admin, mut bob, mut carol) = lobby_pair(&server).await;
    for frame in 0..30u64 {
        speak(&mut bob, &packet(0, frame, &[1], false)).await;
        sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(heard(&window(&mut carol).await).len(), 30);
    // The bucket still lets a text through.
    say(&mut bob, to_channels("hi", &[1])).await;
    assert_eq!(texts(&window(&mut carol).await).len(), 1);
}
