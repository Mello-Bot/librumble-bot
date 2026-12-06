#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! Voice over a real UDP socket on the loopback interface: the test plays the server's UDP side, with the key
//! material the fake server hands out. The policy itself (when the transport switches) is tested on the voice task
//! under paused time; here only what needs a real socket and the whole bot: the first datagrams, a round trip, the
//! statistics in the TCP pings, and the absence of any UDP traffic in tunnel-only mode. These tests run in real
//! time and finish within a few hundred milliseconds.

mod scenarios;
mod support;

use std::io::Cursor;
use std::net::SocketAddr;
use std::time::Duration;

use mumble_bot::config::{BotConfig, Timeouts, UdpMode, VoiceConfig};
use mumble_bot::voice::Gain;
use mumble_bot_fake::{FakeServer, Script};
use mumble_client::message::Message;
use mumble_client::mumble_proto::udp::{Audio, Ping};
use mumble_client::udp::{self, UdpMessage};
use mumble_client::voice_crypto::VoiceCryptState;
use scenarios::{Backend, FakeBackend, Role};
use tokio::net::UdpSocket;
use tokio::time::{Instant, sleep, sleep_until, timeout};

/// Real time a test waits for something that must happen.
const LIMIT: Duration = Duration::from_secs(10);

/// The key material of `CryptSetup` as the fake generates it for the user with `session`.
fn fake_key_material(session: u32) -> ([u8; 16], [u8; 16], [u8; 16]) {
    let seed = u8::try_from(session & 0xff).unwrap();
    let bytes = |seed: u8| -> [u8; 16] {
        let mut out = [0_u8; 16];
        for (i, byte) in (0..16u8).zip(out.iter_mut()) {
            *byte = seed.wrapping_add(i.wrapping_mul(7));
        }
        out
    };
    (bytes(seed), bytes(seed.wrapping_add(1)), bytes(seed.wrapping_add(2)))
}

/// The UDP side of the server for one bot.
struct UdpServer {
    socket: UdpSocket,
    crypt: Option<VoiceCryptState>,
    client: Option<SocketAddr>,
}

impl UdpServer {
    async fn bind() -> Self {
        Self {
            socket: UdpSocket::bind("127.0.0.1:0").await.unwrap(),
            crypt: None,
            client: None,
        }
    }

    fn addr(&self) -> SocketAddr {
        self.socket.local_addr().unwrap()
    }

    /// Receives and decrypts the next datagram, answering a ping with its pong.
    async fn next(&mut self, session: u32) -> UdpMessage {
        let mut buffer = [0_u8; 2048];
        let (len, from) = timeout(LIMIT, self.socket.recv_from(&mut buffer))
            .await
            .expect("no datagram")
            .unwrap();
        self.client = Some(from);
        let crypt = self.crypt.get_or_insert_with(|| {
            let (key, client_nonce, server_nonce) = fake_key_material(session);
            VoiceCryptState::new(&key, server_nonce, client_nonce)
        });
        let plain = crypt.decrypt(&buffer[..len]).expect("the datagram decrypts");
        let message = udp::decode(&plain).unwrap();
        if let UdpMessage::Ping(ping) = &message {
            let pong = crypt
                .encrypt(&udp::encode(&UdpMessage::Ping(Ping {
                    timestamp: ping.timestamp,
                    ..Ping::default()
                })))
                .unwrap();
            self.socket.send_to(&pong, from).await.unwrap();
        }
        message
    }

    /// Sends `audio` to the bot, encrypted, as the server relays another user's voice over UDP. The first datagram of
    /// the bot must have been read with [`UdpServer::next`] so that the address and the crypt state are known.
    async fn relay(&mut self, audio: Audio) {
        let crypt = self.crypt.as_mut().expect("a datagram was read first");
        let datagram = crypt.encrypt(&udp::encode(&UdpMessage::Audio(audio))).unwrap();
        self.socket.send_to(&datagram, self.client.unwrap()).await.unwrap();
    }

    /// Whether any datagram arrives within `wait`.
    async fn silent_for(&self, wait: Duration) -> bool {
        let mut buffer = [0_u8; 2048];
        timeout(wait, self.socket.recv_from(&mut buffer)).await.is_err()
    }
}

fn quick_pings(config: BotConfig, interval: Duration) -> BotConfig {
    let mut timeouts = Timeouts::default();
    timeouts.ping_interval = interval;
    config.with_timeouts(timeouts)
}

fn pcm(frames: usize) -> Cursor<Vec<u8>> {
    Cursor::new(scenarios::voice::tone_pcm(frames, 2, 8000.0))
}

async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        sleep(Duration::from_millis(10)).await;
    }
}

/// The TCP pings the server received from `conn` that carry statistics.
fn tcp_pings(server: &FakeServer, conn: mumble_bot_fake::ConnId) -> Vec<mumble_client::mumble_proto::tcp::Ping> {
    server
        .received_messages(conn)
        .into_iter()
        .filter_map(|message| match message {
            Message::Ping(ping) if ping.timestamp.is_some_and(|t| t > 0) => Some(ping),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn udp_loopback_round_trip() {
    let backend = FakeBackend::new();
    let mut server = UdpServer::bind().await;
    backend.connector.set_udp_peer(Some(server.addr()));
    let speaker = backend
        .bot_with("udp-speaker", |config| quick_pings(config, Duration::from_millis(100)))
        .await;
    let session = speaker.session.0;
    let conn = speaker.conn.unwrap();

    // A fresh bot starts on UDP: the first thing the server hears is a ping, and the audio follows on UDP.
    assert!(matches!(server.next(session).await, UdpMessage::Ping(_)));
    let mut playback = speaker.bot.play(pcm(3), Gain::UNITY).await.unwrap();
    let mut audio: Vec<Audio> = Vec::new();
    while audio.len() < 4 {
        if let UdpMessage::Audio(frame) = server.next(session).await {
            audio.push(frame);
        }
    }
    playback.finished().await;
    assert_eq!(audio.len(), 4, "three frames and the terminator");
    assert!(audio[3].is_terminator);

    // The pong the server sent was measured, and the TCP pings report the crypt counters and the UDP round trips.
    until("a UDP round trip", || speaker.bot.stats().udp_rtt.samples > 0).await;
    until("a TCP ping with UDP statistics", || {
        tcp_pings(&backend.server, conn)
            .iter()
            .any(|ping| ping.good.is_some_and(|good| good > 0) && ping.udp_packets.is_some_and(|n| n > 0))
    })
    .await;
    // No audio went through the tunnel.
    assert!(
        !backend
            .server
            .received_messages(conn)
            .iter()
            .any(|message| matches!(message, Message::UdpTunnel(_))),
        "voice stayed on UDP"
    );
    timeout(LIMIT, speaker.bot.shutdown()).await.unwrap();
}

#[tokio::test]
async fn tunnel_only_has_no_udp_socket_and_no_udp_ping() {
    let backend = FakeBackend::new();
    let server = UdpServer::bind().await;
    backend.connector.set_udp_peer(Some(server.addr()));
    let speaker = backend
        .bot_with("tunnel-speaker", |config| {
            let config = quick_pings(config, Duration::from_millis(50));
            let mut voice = VoiceConfig::default();
            voice.udp = UdpMode::TunnelOnly;
            config.with_voice(voice)
        })
        .await;
    let conn = speaker.conn.unwrap();
    let mut playback = speaker.bot.play(pcm(3), Gain::UNITY).await.unwrap();
    playback.finished().await;
    // Several ping ticks pass without a datagram, and the audio arrived through the tunnel.
    assert!(
        server.silent_for(Duration::from_millis(400)).await,
        "no UDP traffic at all"
    );
    let tunnelled = backend
        .server
        .received_messages(conn)
        .iter()
        .filter(|message| matches!(message, Message::UdpTunnel(_)))
        .count();
    assert_eq!(tunnelled, 4);
    timeout(LIMIT, speaker.bot.shutdown()).await.unwrap();
}

#[tokio::test]
async fn a_bot_without_a_udp_address_uses_the_tunnel() {
    // A transport without an address (the in-memory one) has no UDP path.
    let backend = FakeBackend::new();
    let speaker = backend.bot(Role::Target).await;
    let conn = speaker.conn.unwrap();
    let mut playback = speaker.bot.play(pcm(2), Gain::UNITY).await.unwrap();
    playback.finished().await;
    until("the tunnelled frames", || {
        backend
            .server
            .received_messages(conn)
            .iter()
            .filter(|message| matches!(message, Message::UdpTunnel(_)))
            .count()
            == 3
    })
    .await;
    timeout(LIMIT, speaker.bot.shutdown()).await.unwrap();
}

fn relayed(sender: u32, frame_number: u64) -> Audio {
    Audio {
        header: Some(mumble_client::mumble_proto::udp::audio::Header::Context(0)),
        sender_session: sender,
        frame_number,
        opus_data: vec![1, 2, 3],
        ..Audio::default()
    }
}

#[tokio::test]
async fn raw_receive_over_a_real_udp_socket() {
    let backend = FakeBackend::new();
    let mut server = UdpServer::bind().await;
    // The speaker connects first and has no UDP path; only the receiver talks to the test's socket.
    let speaker = backend.bot(Role::Target).await;
    backend.connector.set_udp_peer(Some(server.addr()));
    let receiver = backend
        .bot_with("udp-receiver", |config| {
            quick_pings(config, Duration::from_millis(100)).with_voice(scenarios::receiving(UdpMode::Auto))
        })
        .await;
    let session = receiver.session.0;
    let mut packets = receiver.bot.voice_packets().unwrap();
    assert!(matches!(server.next(session).await, UdpMessage::Ping(_)));

    // A user in the state is heard; a session the state does not know is not, although its datagram decrypts.
    server.relay(relayed(speaker.session.0, 0)).await;
    server.relay(relayed(9_999, 2)).await;
    server.relay(relayed(speaker.session.0, 4)).await;
    until("two forwarded packets", || {
        receiver.bot.stats().voice_packets_received == 2
    })
    .await;
    let heard: Vec<_> = std::iter::from_fn(|| packets.try_recv()).collect();
    let numbers: Vec<(u32, u64)> = heard.iter().map(|p| (p.sender.0, p.frame_number)).collect();
    assert_eq!(numbers, [(speaker.session.0, 0), (speaker.session.0, 4)]);
    assert_eq!(&heard[0].opus[..], &[1, 2, 3]);
    // The stranger's datagram was decrypted all the same: the TCP pings report every good datagram (the ping's
    // pong and the three relayed ones).
    until("the crypt counter", || {
        tcp_pings(&backend.server, receiver.conn.unwrap())
            .iter()
            .any(|ping| ping.good.is_some_and(|good| good >= 4))
    })
    .await;
    assert_eq!(receiver.bot.stats().voice_packets_dropped, 0);
    timeout(LIMIT, receiver.bot.shutdown()).await.unwrap();
}

/// UDP is blocked from the start: the bot's datagrams go to a socket nobody reads and nothing comes back, while the
/// TCP connection works. The actor hands the keep-alive pongs, with the server's count of datagrams (none), to the
/// voice task, which falls back to the tunnel at the 20 s pong, and the bot sends no tunnelled ping.
///
/// A pong that arrives exactly 20 s after the start is not "more than 20 s", so the test delays the pong of the 20 s
/// keep-alive ping by a scripted pause of the server: the answer comes at about 20.1 s, the first pong that counts.
#[tokio::test(start_paused = true)]
async fn udp_blocked_from_the_start_falls_back_through_the_actor() {
    let backend = FakeBackend::new();
    let blocked = UdpServer::bind().await;
    backend.connector.set_udp_peer(Some(blocked.addr()));
    let speaker = backend.bot_with("udp-blocked", |config| config).await;
    let conn = speaker.conn.unwrap();
    let start = Instant::now();
    let tunnelled = || {
        backend
            .server
            .received_messages(conn)
            .iter()
            .filter(|message| matches!(message, Message::UdpTunnel(_)))
            .count()
    };

    // Before the 20 s pong voice goes over UDP, where nothing arrives: the fake sees no tunnelled frame.
    sleep_until(start + Duration::from_secs(19)).await;
    speaker.bot.play(pcm(1), Gain::UNITY).await.unwrap().finished().await;
    sleep(Duration::from_millis(100)).await;
    assert_eq!(tunnelled(), 0, "still on UDP at 19 s");

    // The server holds the 20 s keep-alive ping for 200 ms, and the model answers it afterwards.
    sleep_until(start + Duration::from_millis(19_900)).await;
    backend
        .server
        .script(conn, Script::new().sleep(Duration::from_millis(200)))
        .unwrap();
    sleep_until(start + Duration::from_millis(20_500)).await;
    speaker.bot.play(pcm(1), Gain::UNITY).await.unwrap().finished().await;
    until("tunnelled audio after the 20 s pong", || tunnelled() == 2).await;

    // Voice stays on the tunnel, and nothing but audio ever goes through it.
    sleep_until(start + Duration::from_secs(45)).await;
    let packets: Vec<_> = backend
        .server
        .received_messages(conn)
        .into_iter()
        .filter_map(|message| match message {
            Message::UdpTunnel(payload) => Some(udp::decode(&payload).unwrap()),
            _ => None,
        })
        .collect();
    assert_eq!(packets.len(), 2, "the frame and its terminator");
    assert!(
        packets.iter().all(|packet| matches!(packet, UdpMessage::Audio(_))),
        "no tunnelled ping: {packets:?}"
    );
    timeout(LIMIT, speaker.bot.shutdown()).await.unwrap();
}
