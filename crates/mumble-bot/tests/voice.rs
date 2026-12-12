#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! Voice through the TCP tunnel against the fake server: the scenarios of `scenarios::voice` on the fake, plus what
//! only the fake can show (what the server received, its bandwidth record, connection loss). The pacing and the
//! framing of a playback are tested on the voice task itself (`voice::task`); here the bot is whole.

mod scenarios;
mod support;

use std::io::Cursor;
use std::time::Duration;

use mumble_bot::bot::{Bot, ConnectionStatus};
use mumble_bot::command::CommandError;
use mumble_bot::config::UdpMode;
use mumble_bot::voice::{Gain, PlayError, PlaybackEnd, VoiceUnavailable};
use mumble_bot_fake::FakeServer;
use mumble_client::codec::{Channels, Decoder};
use mumble_client::message::{Message, SecretCryptSetup};
use mumble_client::mumble_proto::tcp::{CryptSetup, ServerConfig};
use mumble_client::mumble_proto::udp::{Audio, audio::Header};
use mumble_client::udp::{self, UdpMessage};
use mumble_client::voice::MAX_UDP_PACKET_SIZE;
use scenarios::voice::{FRAME_SAMPLES, Listener, tone_pcm};
use scenarios::{Backend, FakeBackend, Role, receiving, unique, voice};
use support::{FakeConnector, config, connected, event_where, settle};
use tokio::io::AsyncWriteExt;
use tokio::time::{sleep, timeout};

macro_rules! on_the_fake {
    ($module:ident: $($name:ident),* $(,)?) => {
        $(
            #[tokio::test(start_paused = true)]
            async fn $name() {
                $module::$name(&FakeBackend::new()).await;
            }
        )*
    };
}

on_the_fake!(voice: tunnel_voice_is_relayed, stopped_playback_ends_with_a_terminator, raw_receive_over_the_tunnel);

// ---- helpers ------------------------------------------------------------------------------------------------

/// The voice packets the server received from `conn`, decoded.
fn sent_by(server: &FakeServer, conn: mumble_bot_fake::ConnId) -> Vec<(usize, Audio)> {
    server
        .received_messages(conn)
        .into_iter()
        .filter_map(|message| match message {
            Message::UdpTunnel(payload) => match udp::decode(&payload) {
                Ok(UdpMessage::Audio(audio)) => Some((payload.len(), audio)),
                other => panic!("not plaintext audio: {other:?}"),
            },
            _ => None,
        })
        .collect()
}

async fn stop(bot: &Bot) {
    timeout(Duration::from_mins(5), bot.shutdown())
        .await
        .expect("the bot did not stop");
}

fn pcm(frames: usize) -> Cursor<Vec<u8>> {
    Cursor::new(tone_pcm(frames, 2, 8000.0))
}

// ---- what the server receives -------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn tunnel_payload_is_plaintext() {
    // The server decodes the payload with no key: plaintext in the tunnel, as the official client sends it.
    let backend = FakeBackend::new();
    let speaker = backend.bot(Role::Target).await;
    let mut playback = speaker.bot.play(pcm(5), Gain::UNITY).await.unwrap();
    playback.finished().await;
    settle().await;
    let sent = sent_by(&backend.server, speaker.conn.unwrap());
    assert_eq!(sent.len(), 6);
    let mut decoder = Decoder::new(Channels::Stereo, 48_000).unwrap();
    for (length, audio) in &sent {
        assert!(*length <= MAX_UDP_PACKET_SIZE);
        assert_eq!(audio.header, Some(Header::Target(0)), "normal talking");
        assert_eq!(audio.sender_session, 0, "the server fills it in");
        let mut out = vec![0_i16; FRAME_SAMPLES * 2];
        if !audio.is_terminator {
            // The Opus payload is a real Opus packet of one 20 ms frame.
            assert_eq!(
                decoder.decode_i16(&audio.opus_data, &mut out, false).unwrap(),
                FRAME_SAMPLES
            );
        }
    }
    assert!(sent[5].1.is_terminator);
}

#[tokio::test(start_paused = true)]
async fn a_low_server_maximum_loses_no_frame() {
    // At 30 kb/s the bot encodes 10.4 kb/s, small enough for the server's bandwidth record. A bot that ignored the
    // server's maximum would send 52 kb/s and the record would cut most of the frames.
    let backend = FakeBackend::with(|builder| builder.max_bandwidth(30_000));
    let speaker = backend.bot(Role::Target).await;
    let listener = Listener::join(&backend, &unique("listener")).await;
    let mut playback = speaker.bot.play(pcm(100), Gain::UNITY).await.unwrap();
    playback.finished().await;
    let heard = listener.until_terminator().await;
    assert_eq!(heard.len(), 101, "every frame and the terminator got through");
}

#[tokio::test(start_paused = true)]
async fn the_requested_bandwidth_beats_a_roomier_server() {
    // Asking for 30 kb/s on a 72 kb/s server is as good as the server saying so.
    let backend = FakeBackend::new();
    let speaker = backend
        .bot_with("quiet", |config| {
            let mut voice = mumble_bot::config::VoiceConfig::default();
            voice.bandwidth = 30_000;
            config.with_voice(voice)
        })
        .await;
    let mut playback = speaker.bot.play(pcm(10), Gain::UNITY).await.unwrap();
    playback.finished().await;
    settle().await;
    let sizes: Vec<usize> = sent_by(&backend.server, speaker.conn.unwrap())
        .iter()
        .filter(|(_, audio)| !audio.is_terminator)
        .map(|(_, audio)| audio.opus_data.len())
        .collect();
    // 10.4 kb/s is 26 bytes a frame.
    assert!(sizes.iter().all(|size| size.abs_diff(26) <= 2), "{sizes:?}");
}

#[tokio::test(start_paused = true)]
async fn set_bandwidth_ends_playback_below_the_minimum_and_applies_to_later_connections() {
    let backend = FakeBackend::new();
    let speaker = backend.bot(Role::Target).await;
    let (mut writer, reader) = tokio::io::duplex(1 << 20);
    let mut playback = speaker.bot.play(reader, Gain::UNITY).await.unwrap();
    writer.write_all(&tone_pcm(50, 2, 8000.0)).await.unwrap();
    sleep(Duration::from_millis(100)).await;
    speaker.bot.set_bandwidth(20_000).await.unwrap();
    assert!(matches!(playback.finished().await, PlaybackEnd::BandwidthTooLow));
    let error = speaker.bot.play(pcm(1), Gain::UNITY).await.unwrap_err();
    assert_eq!(
        error,
        PlayError::VoiceUnavailable(VoiceUnavailable::BandwidthTooLow {
            available: 20_000,
            needed: 27_600
        })
    );
    // The setting outlives the connection.
    let mut events = speaker.bot.subscribe();
    backend.server.drop_connection(speaker.conn.unwrap()).unwrap();
    connected(&mut events).await;
    let error = speaker.bot.play(pcm(1), Gain::UNITY).await.unwrap_err();
    assert!(matches!(
        error,
        PlayError::VoiceUnavailable(VoiceUnavailable::BandwidthTooLow { available: 20_000, .. })
    ));
    speaker.bot.set_bandwidth(72_000).await.unwrap();
    let mut playback = speaker.bot.play(pcm(2), Gain::UNITY).await.unwrap();
    assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
    stop(&speaker.bot).await;
}

#[tokio::test(start_paused = true)]
async fn the_servers_bandwidth_announcements_steer_the_playback() {
    // A `ServerConfig` that lowers the maximum ends the playback; one that raises it allows the next.
    let backend = FakeBackend::new();
    let speaker = backend.bot(Role::Target).await;
    let conn = speaker.conn.unwrap();
    let (mut writer, reader) = tokio::io::duplex(1 << 20);
    let mut playback = speaker.bot.play(reader, Gain::UNITY).await.unwrap();
    writer.write_all(&tone_pcm(50, 2, 8000.0)).await.unwrap();
    sleep(Duration::from_millis(100)).await;
    let announce = |bandwidth: u32| {
        backend
            .server
            .push(
                conn,
                Message::ServerConfig(ServerConfig {
                    max_bandwidth: Some(bandwidth),
                    ..ServerConfig::default()
                }),
            )
            .unwrap();
    };
    announce(20_000);
    assert!(matches!(playback.finished().await, PlaybackEnd::BandwidthTooLow));
    assert!(matches!(
        speaker.bot.play(pcm(1), Gain::UNITY).await.unwrap_err(),
        PlayError::VoiceUnavailable(VoiceUnavailable::BandwidthTooLow { available: 20_000, .. })
    ));
    announce(72_000);
    settle().await;
    let mut playback = speaker.bot.play(pcm(2), Gain::UNITY).await.unwrap();
    assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
    stop(&speaker.bot).await;
}

// ---- availability --------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn play_while_not_connected_fails_and_after_shutdown_is_terminated() {
    let server = FakeServer::new();
    server.hang_next();
    let (bot, _events) = Bot::spawn_with(config(), FakeConnector::new(server)).unwrap();
    sleep(Duration::from_millis(10)).await;
    assert_eq!(
        bot.play(pcm(1), Gain::UNITY).await.unwrap_err(),
        PlayError::NotConnected
    );
    // The bandwidth is a setting: it is accepted while disconnected.
    bot.set_bandwidth(40_000).await.unwrap();
    stop(&bot).await;
    assert_eq!(bot.play(pcm(1), Gain::UNITY).await.unwrap_err(), PlayError::Terminated);
    assert_eq!(bot.set_bandwidth(40_000).await.unwrap_err(), CommandError::Terminated);
}

#[tokio::test(start_paused = true)]
async fn a_legacy_server_is_voice_unavailable() {
    let backend = FakeBackend::with(|builder| builder.version(1, 4, 287));
    let bot = backend.bot(Role::Target).await;
    assert_eq!(
        bot.bot.play(pcm(1), Gain::UNITY).await.unwrap_err(),
        PlayError::VoiceUnavailable(VoiceUnavailable::LegacyServer)
    );
    // Everything else works on such a server.
    assert!(matches!(bot.bot.status(), ConnectionStatus::Connected { .. }));
}

// ---- the end of a connection ---------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn disconnect_ends_playback_and_the_next_connection_plays_again() {
    let backend = FakeBackend::new();
    let speaker = backend.bot(Role::Target).await;
    let mut events = speaker.bot.subscribe();
    let (mut writer, reader) = tokio::io::duplex(1 << 20);
    let mut playback = speaker.bot.play(reader, Gain::UNITY).await.unwrap();
    writer.write_all(&tone_pcm(100, 2, 8000.0)).await.unwrap();
    sleep(Duration::from_millis(100)).await;
    backend.server.drop_connection(speaker.conn.unwrap()).unwrap();
    assert!(matches!(playback.finished().await, PlaybackEnd::Disconnected));
    event_where(&mut events, |event| {
        matches!(event, mumble_bot::event::Event::Connected { .. })
    })
    .await;

    // The new connection has its own voice session, and its frame numbers start again.
    let conn = backend.connector.last().unwrap();
    let mut playback = speaker.bot.play(pcm(3), Gain::UNITY).await.unwrap();
    assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
    settle().await;
    let numbers: Vec<u64> = sent_by(&backend.server, conn)
        .iter()
        .map(|(_, audio)| audio.frame_number)
        .collect();
    assert_eq!(numbers, [0, 2, 4, 6]);
    stop(&speaker.bot).await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_ends_playback_after_a_terminator_the_server_receives() {
    let backend = FakeBackend::new();
    let speaker = backend.bot(Role::Target).await;
    let listener = Listener::join(&backend, &unique("listener")).await;
    let (mut writer, reader) = tokio::io::duplex(1 << 20);
    let mut playback = speaker.bot.play(reader, Gain::UNITY).await.unwrap();
    writer.write_all(&tone_pcm(100, 2, 8000.0)).await.unwrap();
    listener.until("audio", |heard| heard.len() >= 5).await;
    stop(&speaker.bot).await;
    assert!(matches!(playback.finished().await, PlaybackEnd::Shutdown));
    let heard = listener.until_terminator().await;
    assert!(
        heard.last().unwrap().audio.is_terminator,
        "the last thing said is a terminator"
    );
}

// ---- crypt maintenance ---------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn an_empty_crypt_setup_from_the_server_is_answered_with_the_decrypt_iv() {
    let backend = FakeBackend::new();
    let bot = backend.bot(Role::Target).await;
    let conn = bot.conn.unwrap();
    backend
        .server
        .push(conn, Message::CryptSetup(CryptSetup::default().into()))
        .unwrap();
    settle().await;
    let replies: Vec<SecretCryptSetup> = backend
        .server
        .received_messages(conn)
        .into_iter()
        .filter_map(|message| match message {
            Message::CryptSetup(setup) => Some(setup),
            _ => None,
        })
        .collect();
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert_eq!(replies[0].client_nonce().map(<[u8]>::len), Some(16));
    assert!(replies[0].key().is_none() && replies[0].server_nonce().is_none());
    stop(&bot.bot).await;
}

// ---- raw receive ---------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn raw_receive_is_off_by_default_and_the_queue_is_handed_out_once() {
    let backend = FakeBackend::new();
    let plain = backend.bot(Role::Target).await;
    assert!(plain.bot.voice_packets().is_none(), "receive is off by default");
    let receiver = backend.receiver(UdpMode::TunnelOnly).await;
    assert!(receiver.bot.voice_packets().is_some());
    assert!(receiver.bot.voice_packets().is_none(), "one consumer reads the queue");
    // A bot that does not receive drops what the server tunnels to it: no queue, nothing counted.
    let speaker = backend.bot(Role::Target).await;
    let mut playback = speaker.bot.play(pcm(5), Gain::UNITY).await.unwrap();
    playback.finished().await;
    settle().await;
    let stats = plain.bot.stats();
    assert_eq!((stats.voice_packets_received, stats.voice_packets_dropped), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn a_receiver_that_never_reads_costs_drops_not_memory() {
    let backend = FakeBackend::new();
    let speaker = backend.bot(Role::Target).await;
    let receiver = backend
        .bot_with(&unique("receiver"), |config| {
            let mut limits = mumble_bot::config::ResourceLimits::default();
            limits.voice_packet_queue = 4;
            config.with_voice(receiving(UdpMode::TunnelOnly)).with_limits(limits)
        })
        .await;
    let mut packets = receiver.bot.voice_packets().unwrap();
    let mut playback = speaker.bot.play(pcm(25), Gain::UNITY).await.unwrap();
    playback.finished().await;
    settle().await;
    let stats = receiver.bot.stats();
    assert_eq!(stats.voice_packets_received, 4, "the queue holds four");
    assert_eq!(
        stats.voice_packets_dropped, 22,
        "the other 22 of 26 are dropped and counted"
    );
    let numbers: Vec<u64> = std::iter::from_fn(|| packets.try_recv())
        .map(|packet| packet.frame_number)
        .collect();
    assert_eq!(numbers, [0, 2, 4, 6], "the oldest are kept, in order");
    // Reading makes room again.
    let mut playback = speaker.bot.play(pcm(2), Gain::UNITY).await.unwrap();
    playback.finished().await;
    settle().await;
    assert_eq!(packets.try_recv().map(|packet| packet.sender), Some(speaker.session));
}

#[tokio::test(start_paused = true)]
async fn a_speaker_who_joins_later_is_heard_once_the_state_knows_them() {
    let backend = FakeBackend::new();
    let receiver = backend.receiver(UdpMode::TunnelOnly).await;
    let mut packets = receiver.bot.voice_packets().unwrap();
    let speaker = backend.bot(Role::Target).await;
    // The receiver's state learned of the speaker from the server's broadcast.
    assert!(receiver.user(speaker.session).is_some());
    let mut playback = speaker.bot.play(pcm(3), Gain::UNITY).await.unwrap();
    playback.finished().await;
    settle().await;
    let senders: Vec<_> = std::iter::from_fn(|| packets.try_recv()).map(|p| p.sender).collect();
    assert_eq!(senders, [speaker.session; 4], "three frames and the terminator");
}

#[tokio::test(start_paused = true)]
async fn the_raw_queue_lasts_across_a_reconnect() {
    let backend = FakeBackend::new();
    let speaker = backend.bot(Role::Target).await;
    let mut receiver = backend.receiver(UdpMode::TunnelOnly).await;
    let mut packets = receiver.bot.voice_packets().unwrap();
    backend.server.drop_connection(receiver.conn.unwrap()).unwrap();
    // The first `Connected` of the stream is the original connection.
    connected(&mut receiver.events).await;
    connected(&mut receiver.events).await;
    settle().await;
    let mut playback = speaker.bot.play(pcm(3), Gain::UNITY).await.unwrap();
    playback.finished().await;
    settle().await;
    let heard: Vec<_> = std::iter::from_fn(|| packets.try_recv()).collect();
    assert_eq!(heard.len(), 4, "the queue the consumer holds serves the new connection");
    assert!(heard.iter().all(|packet| packet.sender == speaker.session));
}
