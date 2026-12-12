//! Self-tests of the fake, driven by raw librumble connections.

use std::time::Duration;

use mumble_client::connection::{ClientType, Connection, ConnectionOptions, Event};
use mumble_client::handshake::{ClientInfo, Credentials, HandshakeError, HandshakeOutcome};
use mumble_client::message::{self, Message};
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::tcp::reject::RejectType;
use mumble_client::ping::PingStats;
use mumble_client::tcp::{self, MessageType};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::time::timeout;

use crate::{ConnId, FakeServer, FakeServerBuilder, Names, Out, Script};

pub(crate) type Client = Connection<DuplexStream>;

pub(crate) fn info() -> ClientInfo {
    ClientInfo {
        release: "selftest".into(),
        os: "Linux".into(),
        os_version: "0".into(),
        ..Default::default()
    }
}

pub(crate) fn credentials(name: &str) -> Credentials {
    Credentials {
        username: name.into(),
        password: None,
        tokens: vec![],
    }
}

pub(crate) async fn login_from(
    server: &FakeServer,
    address: &str,
    name: &str,
) -> (ConnId, Result<(Client, HandshakeOutcome), HandshakeError>) {
    let (id, stream) = server.connect_from(address);
    (id, Connection::from_stream(stream, &info(), &credentials(name)).await)
}

pub(crate) async fn login(server: &FakeServer, name: &str) -> (ConnId, Client, HandshakeOutcome) {
    let (id, result) = login_from(server, crate::DEFAULT_ADDRESS, name).await;
    let (mut client, outcome) = result.unwrap();
    // `ServerConfig` follows `ServerSync`, so it is the first event after the handshake.
    assert!(matches!(next(&mut client).await, Message::ServerConfig(_)));
    (id, client, outcome)
}

/// The next message, failing the test on end of stream.
pub(crate) async fn next(client: &mut Client) -> Message {
    // A message that never comes fails the test instead of hanging it (virtual time moves on while idle).
    match timeout(Duration::from_mins(10), client.next_event())
        .await
        .expect("no message arrived")
        .unwrap()
    {
        Event::Message(message) => *message,
        Event::Closed => panic!("the connection ended"),
    }
}

pub(crate) async fn next_within(client: &mut Client, limit: Duration) -> Option<Event> {
    timeout(limit, client.next_event()).await.ok().map(Result::unwrap)
}

fn text(message: &str) -> proto::TextMessage {
    proto::TextMessage {
        message: message.into(),
        channel_id: vec![0],
        ..Default::default()
    }
}

pub(crate) fn lines(server: &FakeServer, conn: ConnId) -> Vec<String> {
    server
        .transcript(conn)
        .render(&Names::new())
        .lines()
        .map(str::to_owned)
        .collect()
}

// ---- handshake -------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn handshake_sends_the_burst_in_murmur_order() {
    let server = FakeServerBuilder::default()
        .channel(1, 0, "Lobby")
        .channel(2, 1, "Deep")
        .channel(3, 0, "Other")
        .user(1, "carol", 1)
        .welcome_text("hello")
        .max_bandwidth(40_000)
        .build();
    let (id, _client, outcome) = login(&server, "alice").await;

    assert_eq!(
        lines(&server, id),
        [
            "Version",
            "CryptSetup",
            "CodecVersion opus=true",
            "ChannelState channel=#0 name=\"Root\" position=0 max_users=0",
            "ChannelState channel=#1 parent=#0 name=\"Lobby\" position=0 max_users=0",
            "ChannelState channel=#3 parent=#0 name=\"Other\" position=0 max_users=0",
            "ChannelState channel=#2 parent=#1 name=\"Deep\" position=0 max_users=0",
            "PermissionQuery channel=#0 permissions=0x8080b0e",
            "UserState session=#2 name=\"alice\" channel=#0",
            "UserState session=#1 name=\"carol\" channel=#1",
            "ServerSync session=#2 max_bandwidth=40000 permissions=0x8080b0e welcome_text=\"hello\"",
            "ServerConfig message_length=5000 image_message_length=131072 allow_html=true max_users=100",
        ]
    );
    assert_eq!(outcome.session, 2);
    assert_eq!(outcome.max_bandwidth, Some(40_000));
    assert_eq!(outcome.welcome_text.as_deref(), Some("hello"));
    assert_eq!(outcome.permissions, Some(0x808_0b0e));
    let crypt = outcome.crypt_setup.unwrap();
    assert_eq!(
        [
            crypt.key.unwrap().len(),
            crypt.client_nonce.unwrap().len(),
            crypt.server_nonce.unwrap().len()
        ],
        [16; 3]
    );
    let version = outcome.server_version.unwrap();
    assert_eq!(
        version.version_v2,
        Some(mumble_client::handshake::pack_version_v2(1, 5, 735))
    );
    assert_eq!(server.session_of(id), Some(2));
}

#[tokio::test(start_paused = true)]
async fn handshake_applies_the_text_limits_to_the_client() {
    let server = FakeServerBuilder::default().text_limits(false, 40, 0).build();
    let (_, client, _) = login(&server, "alice").await;
    let limits = client.server_limits();
    assert!(!limits.allow_html());
    assert_eq!(limits.message_length().map(std::num::NonZero::get), Some(40));
    assert_eq!(limits.image_message_length(), None);
}

#[tokio::test(start_paused = true)]
async fn hello_records_what_the_client_announced() {
    let server = FakeServer::new();
    let (id, stream) = server.connect();
    let options = ConnectionOptions::default().with_client_type(ClientType::Bot);
    let creds = Credentials {
        username: "  bot  ".into(),
        password: Some("secret".into()),
        tokens: vec!["t".into()],
    };
    let (mut client, _) = Connection::from_stream_with_options(stream, &info(), &creds, options)
        .await
        .unwrap();
    assert!(matches!(next(&mut client).await, Message::ServerConfig(_)));
    let hello = server.hello(id);
    assert_eq!(hello.client_type, Some(1));
    assert_eq!(hello.release.as_deref(), Some("selftest"));
    assert_eq!(hello.username.as_deref(), Some("  bot  "));
    assert!(hello.opus);
    assert_eq!(hello.token_count, 1);
    // The stored name is trimmed, as Murmur does.
    assert_eq!(server.users()[0].name, "bot");
    assert!(!format!("{:?}", server.received(id)).contains("secret"));
}

#[tokio::test(start_paused = true)]
async fn regular_client_sends_no_client_type() {
    let server = FakeServer::new();
    let (id, _client, _) = login(&server, "alice").await;
    assert_eq!(server.hello(id).client_type, None);
}

#[tokio::test(start_paused = true)]
async fn rejections_name_their_reason_and_close() {
    let server = FakeServerBuilder::default()
        .server_password("pw")
        .max_users(2)
        .user(7, "Taken", 0)
        .build();

    let (_, result) = login_from(&server, crate::DEFAULT_ADDRESS, "alice").await;
    assert!(matches!(result, Err(HandshakeError::Rejected(r)) if r.r#type == Some(RejectType::WrongServerPw as i32)));

    let with_password = |name: &str| Credentials {
        username: name.into(),
        password: Some("pw".into()),
        tokens: vec![],
    };
    let attempt = |name: &'static str, address: &'static str| {
        let server = server.clone();
        async move {
            let (id, stream) = server.connect_from(address);
            (id, Connection::from_stream(stream, &info(), &with_password(name)).await)
        }
    };
    let (_, empty) = attempt("   ", "a").await;
    assert!(matches!(empty, Err(HandshakeError::Rejected(r)) if r.r#type == Some(RejectType::InvalidUsername as i32)));
    let (_, in_use) = attempt("taken", "a").await;
    assert!(matches!(in_use, Err(HandshakeError::Rejected(r)) if r.r#type == Some(RejectType::UsernameInUse as i32)));

    let (_, first) = attempt("bob", "a").await;
    let _first = first.unwrap();
    let (id, full) = attempt("dave", "a").await;
    match full {
        Err(HandshakeError::Rejected(r)) => {
            assert_eq!(r.r#type, Some(RejectType::ServerFull as i32));
            assert_eq!(r.reason.as_deref(), Some("Server is full (max 2 users)"));
        }
        other => panic!("expected a rejection, got {other:?}"),
    }
    assert!(server.is_closed(id));
    assert_eq!(server.users().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn reject_next_spoils_exactly_one_handshake() {
    let server = FakeServer::new();
    server.reject_next(RejectType::NoNewConnections, "read-only");
    let (id, result) = login_from(&server, crate::DEFAULT_ADDRESS, "alice").await;
    match result {
        Err(HandshakeError::Rejected(r)) => {
            assert_eq!(r.r#type, Some(RejectType::NoNewConnections as i32));
            assert_eq!(r.reason.as_deref(), Some("read-only"));
        }
        other => panic!("expected a rejection, got {other:?}"),
    }
    assert!(server.is_closed(id));
    assert!(server.users().is_empty());
    let (_, result) = login_from(&server, crate::DEFAULT_ADDRESS, "alice").await;
    assert!(result.is_ok());
}

#[tokio::test(start_paused = true)]
async fn hang_next_stays_silent_until_a_server_sync_is_pushed() {
    let server = FakeServer::new();
    server.hang_next();
    let (id, stream) = server.connect();
    let (hello, creds) = (info(), credentials("alice"));
    let mut handshake = Box::pin(Connection::from_stream(stream, &hello, &creds));
    assert!(timeout(Duration::from_mins(1), &mut handshake).await.is_err());
    assert!(!server.is_closed(id));
    assert!(server.users().is_empty());

    let sync = proto::ServerSync {
        session: Some(77),
        ..Default::default()
    };
    server.push(id, Message::ServerSync(sync)).unwrap();
    let (_client, outcome) = handshake.await.unwrap();
    assert_eq!(outcome.session, 77);
}

#[tokio::test(start_paused = true)]
async fn messages_before_authenticate_are_dropped() {
    let server = FakeServer::new();
    let (id, mut stream) = server.connect();
    let ping = proto::Ping {
        timestamp: Some(1),
        ..Default::default()
    };
    message::write_message(&mut stream, MessageType::Ping, &ping)
        .await
        .unwrap();
    let hello = proto::Authenticate {
        username: Some("alice".into()),
        opus: Some(true),
        ..Default::default()
    };
    message::write_message(&mut stream, MessageType::Authenticate, &hello)
        .await
        .unwrap();
    let mut seen = Vec::new();
    loop {
        let message = message::read_message(&mut stream).await.unwrap();
        let done = matches!(message, Message::ServerConfig(_));
        seen.push(message);
        if done {
            break;
        }
    }
    assert!(!seen.iter().any(|m| matches!(m, Message::Ping(_))));
    assert_eq!(server.received_messages(id).len(), 2);
}

// ---- ping echo and in-order processing --------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn ping_is_echoed_with_its_timestamp_and_server_statistics() {
    let server = FakeServer::new();
    let (_, mut client, _) = login(&server, "alice").await;
    client
        .send_ping(
            0xdead_beef_u64,
            &PingStats {
                good: 5,
                late: 1,
                lost: 2,
                resync: 3,
            },
        )
        .await
        .unwrap();
    match next(&mut client).await {
        Message::Ping(echo) => {
            assert_eq!(echo.timestamp, Some(0xdead_beef));
            assert_eq!(
                (echo.good, echo.late, echo.lost, echo.resync),
                (Some(0), Some(0), Some(0), Some(0))
            );
            assert_eq!(echo.tcp_packets, None);
        }
        other => panic!("expected the echo, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn pong_follows_everything_a_script_wrote_for_earlier_frames() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    let denial = proto::PermissionDenied {
        r#type: Some(0),
        reason: Some("no".into()),
        ..Default::default()
    };
    let echo = proto::TextMessage {
        actor: Some(1),
        ..text("hi")
    };
    server
        .script(
            id,
            Script::new().reply_to(MessageType::TextMessage, move |_| {
                vec![
                    Out::message(Message::PermissionDenied(denial.clone())),
                    Out::message(Message::TextMessage(echo.clone())),
                ]
            }),
        )
        .unwrap();
    // Let the connection take the script before the frames arrive.
    tokio::task::yield_now().await;

    client.send_text_message(&text("hi")).await.unwrap();
    client.send_ping(9, &PingStats::default()).await.unwrap();
    assert!(matches!(next(&mut client).await, Message::PermissionDenied(_)));
    assert!(matches!(next(&mut client).await, Message::TextMessage(_)));
    assert!(matches!(next(&mut client).await, Message::Ping(p) if p.timestamp == Some(9)));
}

#[tokio::test(start_paused = true)]
async fn a_sleeping_connection_does_not_read_ahead() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    server.script(id, Script::new().sleep(Duration::from_secs(10))).unwrap();
    tokio::task::yield_now().await;

    client.send_ping(1, &PingStats::default()).await.unwrap();
    assert!(next_within(&mut client, Duration::from_secs(5)).await.is_none());
    assert!(
        matches!(next_within(&mut client, Duration::from_secs(6)).await, Some(Event::Message(m)) if matches!(*m, Message::Ping(_)))
    );
}

/// Pings the client writes while the server's script sleeps, until one write does not complete within a second.
/// Returns how many were written in full.
async fn pings_until_blocked(client: &mut Client, limit: u64) -> u64 {
    for timestamp in 0..limit {
        let stats = PingStats::default();
        let write = client.send_ping(timestamp, &stats);
        if timeout(Duration::from_secs(1), write).await.is_err() {
            return timestamp;
        }
    }
    limit
}

#[tokio::test(start_paused = true)]
async fn a_bounded_inbound_queue_stalls_the_client_while_a_script_sleeps() {
    let server = FakeServerBuilder::default()
        .inbound_frames(1)
        .stream_capacity(256)
        .build();
    let (id, mut client, _) = login(&server, "alice").await;
    server.script(id, Script::new().sleep(Duration::from_mins(10))).unwrap();
    tokio::task::yield_now().await;
    let written = pings_until_blocked(&mut client, 1000).await;
    assert!(written < 100, "the writes went on although nobody reads: {written}");
    // Nothing was lost: once the sleep ends, the server answers what it received (the write that timed out may have
    // put a part of a frame on the stream, so the count is read from the transcript of the answers).
    tokio::time::sleep(Duration::from_mins(10) + Duration::from_secs(1)).await;
    let mut pongs = 0;
    while let Some(Event::Message(message)) = next_within(&mut client, Duration::from_secs(1)).await {
        if matches!(*message, Message::Ping(_)) {
            pongs += 1;
        }
    }
    assert!(
        pongs >= written.saturating_sub(1),
        "{pongs} answers for {written} pings"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unbounded_inbound_queue_never_stalls_the_client() {
    let server = FakeServerBuilder::default().stream_capacity(256).build();
    let (id, mut client, _) = login(&server, "alice").await;
    server.script(id, Script::new().sleep(Duration::from_mins(10))).unwrap();
    tokio::task::yield_now().await;
    assert_eq!(
        pings_until_blocked(&mut client, 300).await,
        300,
        "the reader keeps taking frames"
    );
}

#[tokio::test(start_paused = true)]
async fn frames_are_recorded_in_wire_order_including_undecodable_ones() {
    let server = FakeServer::new();
    let (id, mut stream) = server.connect();
    let mut client = {
        // Log in on a raw stream so frames can be injected afterwards.
        let hello = proto::Authenticate {
            username: Some("alice".into()),
            ..Default::default()
        };
        message::write_message(&mut stream, MessageType::Authenticate, &hello)
            .await
            .unwrap();
        loop {
            if matches!(
                message::read_message(&mut stream).await.unwrap(),
                Message::ServerConfig(_)
            ) {
                break;
            }
        }
        stream
    };
    tcp::write_frame(&mut client, MessageType::TextMessage.into(), &[0xff, 0xff, 0xff])
        .await
        .unwrap();
    tcp::write_frame(&mut client, MessageType::UdpTunnel.into(), &[1, 2, 3])
        .await
        .unwrap();
    let ping = proto::Ping {
        timestamp: Some(5),
        ..Default::default()
    };
    message::write_message(&mut client, MessageType::Ping, &ping)
        .await
        .unwrap();
    // The echo proves the earlier frames were processed (and did not end the connection).
    assert!(matches!(
        message::read_message(&mut client).await.unwrap(),
        Message::Ping(_)
    ));

    let received = server.received(id);
    let types: Vec<u16> = received.iter().map(|r| r.frame.type_id).collect();
    assert_eq!(types, [2, 11, 1, 3]);
    assert!(received[1].message.is_none());
    assert_eq!(received[2].message, Some(Message::UdpTunnel(vec![1u8, 2, 3].into())));
    assert_eq!(server.received_messages(id).len(), 3);
}

#[tokio::test(start_paused = true)]
async fn stalled_pings_get_no_answer_until_resumed() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    server.stall_pings(id);
    client.send_ping(1, &PingStats::default()).await.unwrap();
    assert!(next_within(&mut client, Duration::from_secs(30)).await.is_none());
    assert_eq!(
        server
            .received_messages(id)
            .iter()
            .filter(|m| matches!(m, Message::Ping(_)))
            .count(),
        1
    );
    // Other pushes still arrive.
    server.push(id, Message::TextMessage(text("still here"))).unwrap();
    assert!(matches!(next(&mut client).await, Message::TextMessage(_)));

    server.resume_pings(id);
    client.send_ping(2, &PingStats::default()).await.unwrap();
    assert!(matches!(next(&mut client).await, Message::Ping(p) if p.timestamp == Some(2)));
}

// ---- push controls ----------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn push_writes_a_typed_message_and_records_it() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    let state = proto::UserState {
        session: Some(9),
        name: Some("ghost".into()),
        ..Default::default()
    };
    server.push(id, Message::UserState(state.clone())).unwrap();
    assert_eq!(next(&mut client).await, Message::UserState(state));
    assert!(
        lines(&server, id)
            .last()
            .is_some_and(|line| line.starts_with("UserState session=#9"))
    );
}

#[tokio::test(start_paused = true)]
async fn push_raw_delivers_invalid_utf8_that_librumble_repairs() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    // TextMessage { message (field 5) = b"ab\xff" }
    server
        .push_raw(id, MessageType::TextMessage.into(), vec![0x2a, 3, b'a', b'b', 0xff])
        .unwrap();
    match next(&mut client).await {
        Message::TextMessage(m) => assert!(m.message.starts_with("ab")),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(client.repaired_decodes(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_channel_name_that_is_not_utf8_reaches_the_client_in_the_burst() {
    let server = FakeServer::builder()
        .channel(1, 0, "x")
        .channel_name_bytes(1, b"ab\xff")
        .build();
    let (_, result) = login_from(&server, crate::DEFAULT_ADDRESS, "alice").await;
    let (client, _) = result.unwrap();
    assert_eq!(client.repaired_decodes(), 1, "the handshake repaired the name");
    assert_eq!(
        server.channels().iter().find(|c| c.id == 1).map(|c| c.name.clone()),
        Some("ab\u{fffd}".to_owned())
    );
}

#[tokio::test(start_paused = true)]
async fn push_bytes_can_cut_a_frame_in_half() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    server.push_bytes(id, vec![0, 11, 0, 0, 0, 20, 1, 2]).unwrap();
    server.drop_connection(id).unwrap();
    // End of stream inside a frame is reported as a closed connection.
    assert!(matches!(client.next_event().await.unwrap(), Event::Closed));
    assert!(lines(&server, id).last().is_some_and(|line| line == "bytes len=8"));
}

#[tokio::test(start_paused = true)]
async fn controls_on_a_closed_connection_report_it() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    server.drop_connection(id).unwrap();
    assert!(matches!(client.next_event().await.unwrap(), Event::Closed));
    tokio::task::yield_now().await;
    assert!(server.is_closed(id));
    assert_eq!(
        server.push(id, Message::TextMessage(text("x"))),
        Err(crate::NotConnected(id))
    );
    assert_eq!(server.drop_connection(id), Err(crate::NotConnected(id)));
}

// ---- several connections, one world -------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn connections_share_users_and_announce_joins_and_leaves() {
    let server = FakeServer::new();
    let (a, mut alice, _) = login(&server, "alice").await;
    let (b, mut bob, outcome) = login(&server, "bob").await;
    assert_eq!(outcome.user_states.len(), 2, "bob sees himself and alice");
    assert_eq!(
        outcome.user_states[0].name.as_deref(),
        Some("bob"),
        "the own state comes first"
    );
    assert_eq!(outcome.user_states[1].name.as_deref(), Some("alice"));

    match next(&mut alice).await {
        Message::UserState(state) => {
            assert_eq!(state.name.as_deref(), Some("bob"));
            assert_eq!(state.session, server.session_of(b));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        server.users().iter().map(|u| u.name.as_str()).collect::<Vec<_>>(),
        ["alice", "bob"]
    );

    server.drop_connection(b).unwrap();
    assert!(matches!(bob.next_event().await.unwrap(), Event::Closed));
    match next(&mut alice).await {
        Message::UserRemove(remove) => {
            assert_eq!(Some(remove.session), outcome.session.into());
            assert_eq!((remove.actor, remove.reason, remove.ban), (None, None, None));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(server.users().len(), 1);
    assert_eq!(server.session_of(a), Some(1));
}

#[tokio::test(start_paused = true)]
async fn same_name_from_the_same_address_kicks_the_ghost() {
    let server = FakeServer::new();
    let (old, mut ghost, _) = login(&server, "alice").await;
    let (new, result) = login_from(&server, crate::DEFAULT_ADDRESS, "Alice").await;
    let (_client, outcome) = result.unwrap();

    match next(&mut ghost).await {
        Message::UserRemove(remove) => {
            assert_eq!(remove.session, 1);
            assert_eq!(
                remove.reason.as_deref(),
                Some("You connected to the server from another device")
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(ghost.next_event().await.unwrap(), Event::Closed));
    assert_eq!(outcome.session, 2);
    assert_eq!(server.users().len(), 1);
    assert_eq!(server.session_of(new), Some(2));
    assert_eq!(server.session_of(old), None);
}

// ---- autoban ----------------------------------------------------------------------------------------------

pub(crate) async fn is_cut_off(stream: &mut DuplexStream) -> bool {
    let mut byte = [0u8; 1];
    matches!(stream.read(&mut byte).await, Ok(0) | Err(_))
}

#[tokio::test(start_paused = true)]
async fn the_eleventh_connection_within_the_window_is_banned_for_five_minutes() {
    let server = FakeServer::new();
    let mut kept = Vec::new();
    for _ in 0..10 {
        let (_, mut stream) = server.connect_from("198.51.100.7");
        // The tenth connection is still the last one that is let in.
        assert_eq!(
            tcp::read_frame(&mut stream).await.unwrap().type_id,
            u16::from(MessageType::Version)
        );
        kept.push(stream);
    }
    let (banned, mut stream) = server.connect_from("198.51.100.7");
    assert!(is_cut_off(&mut stream).await);
    assert!(server.is_closed(banned));
    // A host of its own is not affected.
    let (_, mut other) = server.connect_from("198.51.100.8");
    let frame = tcp::read_frame(&mut other).await.unwrap();
    assert_eq!(frame.type_id, u16::from(MessageType::Version));

    tokio::time::sleep(Duration::from_secs(299)).await;
    let (_, mut still) = server.connect_from("198.51.100.7");
    assert!(is_cut_off(&mut still).await);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (_, mut again) = server.connect_from("198.51.100.7");
    assert_eq!(
        tcp::read_frame(&mut again).await.unwrap().type_id,
        u16::from(MessageType::Version)
    );
}

#[tokio::test(start_paused = true)]
async fn attempts_older_than_the_timeframe_do_not_count() {
    let server = FakeServer::new();
    let mut kept = Vec::new();
    for _ in 0..10 {
        kept.push(server.connect_from("h").1);
        tokio::time::sleep(Duration::from_secs(13)).await;
    }
    // 10 attempts in 130 s: the first has left the 120 s window, so the 11th is the 10th inside it.
    let (_, mut stream) = server.connect_from("h");
    assert_eq!(
        tcp::read_frame(&mut stream).await.unwrap().type_id,
        u16::from(MessageType::Version)
    );
}

#[tokio::test(start_paused = true)]
async fn autoban_can_be_tuned_and_switched_off() {
    let server = FakeServerBuilder::default()
        .autoban(2, Duration::from_secs(10), Duration::from_mins(1))
        .build();
    let kept: Vec<_> = (0..2).map(|_| server.connect_from("h").1).collect();
    let (_, mut third) = server.connect_from("h");
    assert!(is_cut_off(&mut third).await);
    drop(kept);

    let off = FakeServerBuilder::default()
        .autoban(0, Duration::from_secs(10), Duration::from_mins(1))
        .build();
    let kept: Vec<_> = (0..30).map(|_| off.connect_from("h").1).collect();
    let (_, mut last) = off.connect_from("h");
    assert_eq!(
        tcp::read_frame(&mut last).await.unwrap().type_id,
        u16::from(MessageType::Version)
    );
    drop(kept);

    let forgiving = FakeServerBuilder::default()
        .autoban(2, Duration::from_secs(10), Duration::from_mins(1))
        .autoban_successful_connections(false)
        .build();
    let kept: Vec<_> = (0..10).map(|_| forgiving.connect_from("h").1).collect();
    let (_, mut last) = forgiving.connect_from("h");
    assert_eq!(
        tcp::read_frame(&mut last).await.unwrap().type_id,
        u16::from(MessageType::Version)
    );
    drop(kept);
}

// ---- scripts ----------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn script_can_answer_a_ping_with_an_unknown_timestamp() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    server
        .script(
            id,
            Script::new().reply_to(MessageType::Ping, |_| {
                vec![Out::message(Message::Ping(proto::Ping {
                    timestamp: Some(424_242),
                    ..Default::default()
                }))]
            }),
        )
        .unwrap();
    tokio::task::yield_now().await;
    client.send_ping(1, &PingStats::default()).await.unwrap();
    assert!(matches!(next(&mut client).await, Message::Ping(p) if p.timestamp == Some(424_242)));
    // The script is spent: the model takes over again.
    client.send_ping(2, &PingStats::default()).await.unwrap();
    assert!(matches!(next(&mut client).await, Message::Ping(p) if p.timestamp == Some(2)));
}

#[tokio::test(start_paused = true)]
async fn script_can_answer_two_pings_out_of_order() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    let pong = |t: u64| {
        Out::message(Message::Ping(proto::Ping {
            timestamp: Some(t),
            ..Default::default()
        }))
    };
    server
        .script(
            id,
            Script::new()
                .await_frame(MessageType::Ping)
                .await_frame(MessageType::Ping)
                .send(pong(2))
                .send(pong(1)),
        )
        .unwrap();
    tokio::task::yield_now().await;
    client.send_ping(1, &PingStats::default()).await.unwrap();
    client.send_ping(2, &PingStats::default()).await.unwrap();
    assert!(matches!(next(&mut client).await, Message::Ping(p) if p.timestamp == Some(2)));
    assert!(matches!(next(&mut client).await, Message::Ping(p) if p.timestamp == Some(1)));
}

#[tokio::test(start_paused = true)]
async fn script_drops_frames_that_do_not_match_and_stops_the_model() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    server
        .script(id, Script::new().await_frame(MessageType::TextMessage))
        .unwrap();
    tokio::task::yield_now().await;
    // While the script waits for a text, the ping is not answered by the model.
    client.send_ping(1, &PingStats::default()).await.unwrap();
    assert!(next_within(&mut client, Duration::from_secs(5)).await.is_none());
    client.send_text_message(&text("go")).await.unwrap();
    client.send_ping(2, &PingStats::default()).await.unwrap();
    assert!(matches!(next(&mut client).await, Message::Ping(p) if p.timestamp == Some(2)));
}

#[tokio::test(start_paused = true)]
async fn script_can_send_malformed_protobuf_and_close() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    server
        .script(
            id,
            Script::new()
                .send(Out::raw(MessageType::TextMessage, vec![0xff, 0xff, 0xff]))
                .close(),
        )
        .unwrap();
    assert!(client.next_event().await.is_err());
    assert!(matches!(client.next_event().await.unwrap(), Event::Closed));
    assert!(
        server
            .transcript(id)
            .render(&Names::new())
            .contains("undecodable type=11 len=3")
    );
}

#[tokio::test(start_paused = true)]
async fn script_next_applies_after_the_next_handshake() {
    let server = FakeServer::new();
    server.script_next(Script::new().send(Out::message(Message::TextMessage(text("welcome")))));
    let (_, mut client, _) = login(&server, "alice").await;
    assert!(matches!(next(&mut client).await, Message::TextMessage(m) if m.message == "welcome"));
    let (_, _second, _) = login(&server, "bob").await;
}

#[tokio::test(start_paused = true)]
async fn script_can_flood_entities_after_the_handshake() {
    let server = FakeServer::new();
    let mut script = Script::new();
    for id in 1..=500u32 {
        let channel = proto::ChannelState {
            channel_id: Some(id),
            parent: Some(0),
            ..Default::default()
        };
        script = script.send(Out::message(Message::ChannelState(channel)));
    }
    server.script_next(script);
    let (_, mut client, _) = login(&server, "alice").await;
    for _ in 0..500 {
        assert!(matches!(next(&mut client).await, Message::ChannelState(_)));
    }
}

// ---- client misbehaviour ----------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn an_oversized_frame_header_ends_the_connection() {
    let server = FakeServer::new();
    let (id, mut stream) = server.connect();
    let mut header = Vec::new();
    header.extend_from_slice(&u16::from(MessageType::Ping).to_be_bytes());
    header.extend_from_slice(&(tcp::PROTOCOL_MAX_PAYLOAD_LEN + 1).to_be_bytes());
    stream.write_all(&header).await.unwrap();
    let mut sink = Vec::new();
    stream.read_to_end(&mut sink).await.unwrap();
    assert!(server.is_closed(id));
}

#[tokio::test(start_paused = true)]
async fn the_client_closing_removes_its_user() {
    let server = FakeServer::new();
    let (id, client, _) = login(&server, "alice").await;
    drop(client);
    tokio::time::sleep(Duration::from_millis(1)).await;
    assert!(server.is_closed(id));
    assert!(server.users().is_empty());
}

// ---- transcript -------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn windows_split_the_transcript_and_names_replace_ids() {
    let server = FakeServer::new();
    let (id, mut client, _) = login(&server, "alice").await;
    server.mark(id, "ping");
    client.send_ping(3, &PingStats::default()).await.unwrap();
    assert!(matches!(next(&mut client).await, Message::Ping(_)));
    server.mark(id, "push");
    let state = proto::UserState {
        session: Some(1),
        actor: Some(1),
        self_mute: Some(true),
        ..Default::default()
    };
    server.push(id, Message::UserState(state)).unwrap();
    next(&mut client).await;

    let names = Names::new().session(1, "alice");
    let transcript = server.transcript(id);
    assert_eq!(
        transcript.since_window("ping").render(&names),
        "Ping\n# window push\nUserState session=alice actor=alice self_mute=true\n"
    );
    assert_eq!(
        transcript.since_window("push").render(&names),
        "UserState session=alice actor=alice self_mute=true\n"
    );
    let full = transcript.render(&names);
    assert!(full.contains("# window ping\nPing\n# window push\n"));
    assert_eq!(transcript.since_window("ping").messages().len(), 2);
}
