//! Voice scenarios: each runs on any [`Backend`].
//!
//! Two oracles listen. A raw librumble connection never opens a UDP path, so the server relays voice to it through the
//! TCP tunnel, and it reads the tunnelled packets it receives. A bot in `VoiceReceive::Raw` reads the packets its own
//! receive path forwards, over the tunnel or over UDP; its scenarios check that path against what the server relays,
//! the session numbers included.

use std::io::Cursor;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mumble_bot::config::UdpMode;
use mumble_bot::voice::{Gain, PlaybackEnd, VoicePacket, VoicePackets};
use mumble_client::codec::{Channels, packet_channels};
use mumble_client::connection::Event;
use mumble_client::message::Message;
use mumble_client::mumble_proto::udp::Audio;
use mumble_client::ping::PingStats;
use mumble_client::udp::{self, UdpMessage};
use tokio::io::AsyncWriteExt;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use super::{Backend, Role, unique};

/// Samples per channel in a frame of 20 ms.
pub(crate) const FRAME_SAMPLES: usize = 960;

/// `frames` frames of 20 ms of a tone, `channels` interleaved (the second channel has another pitch), as the
/// s16le bytes `Bot::play` reads.
pub(crate) fn tone_pcm(frames: usize, channels: usize, amplitude: f64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(frames * FRAME_SAMPLES * channels * 2);
    for n in 0..frames * FRAME_SAMPLES {
        for channel in 0..channels {
            let hz = if channel == 0 { 440.0 } else { 660.0 };
            #[expect(clippy::cast_precision_loss, reason = "sample indexes of a test are small")]
            let phase = (n as f64) * hz * std::f64::consts::TAU / 48_000.0;
            #[expect(clippy::cast_possible_truncation, reason = "the amplitude is below the i16 range")]
            let sample = (phase.sin() * amplitude) as i16;
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
    }
    bytes
}

/// A voice packet the listener received, with the time it arrived.
#[derive(Debug, Clone)]
pub(crate) struct Heard {
    pub(crate) at: Instant,
    pub(crate) audio: Audio,
}

/// A raw connection that records the voice relayed to it through the tunnel.
pub(crate) struct Listener {
    heard: Arc<Mutex<Vec<Heard>>>,
    task: JoinHandle<()>,
}

impl Listener {
    /// Connects as `name` and starts listening.
    pub(crate) async fn join<B: Backend>(backend: &B, name: &str) -> Self {
        let mut connection = backend.raw_connection(name).await;
        let heard: Arc<Mutex<Vec<Heard>>> = Arc::default();
        let sink = Arc::clone(&heard);
        let task = tokio::spawn(async move {
            // Murmur drops a client that sends nothing for 30 seconds.
            let mut keepalive = tokio::time::interval(Duration::from_secs(5));
            let mut timestamp = 0;
            loop {
                let event = tokio::select! {
                    event = connection.next_event() => event,
                    _ = keepalive.tick() => {
                        timestamp += 1;
                        if connection.send_ping(timestamp, &PingStats::default()).await.is_err() {
                            return;
                        }
                        continue;
                    }
                };
                let Ok(Event::Message(message)) = event else { return };
                if let Message::UdpTunnel(payload) = *message
                    && let Ok(UdpMessage::Audio(audio)) = udp::decode(&payload)
                {
                    sink.lock().unwrap_or_else(PoisonError::into_inner).push(Heard {
                        at: Instant::now(),
                        audio,
                    });
                }
            }
        });
        Self { heard, task }
    }

    /// What the listener has heard so far.
    pub(crate) fn heard(&self) -> Vec<Heard> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Waits until `done` accepts what has been heard; fails the test after 30 seconds.
    pub(crate) async fn until(&self, what: &str, done: impl Fn(&[Heard]) -> bool) -> Vec<Heard> {
        let waited = timeout(Duration::from_secs(30), async {
            loop {
                let heard = self.heard();
                if done(&heard) {
                    return heard;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        waited.unwrap_or_else(|_| panic!("the listener did not hear {what}: {:?}", self.heard().len()))
    }

    /// Waits for the terminator of the talk spurt in progress.
    pub(crate) async fn until_terminator(&self) -> Vec<Heard> {
        self.until("a terminator", |heard| heard.iter().any(|h| h.audio.is_terminator))
            .await
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A bot plays half a second of a tone in the root channel; a listener there receives every frame in
/// order, in plaintext, with the speaker's session, and then a terminator.
pub(crate) async fn tunnel_voice_is_relayed<B: Backend>(backend: &B) {
    let speaker = backend.bot(Role::Target).await;
    let listener = Listener::join(backend, &unique("listener")).await;
    assert!(listener.heard().is_empty());
    let mut playback = speaker
        .bot
        .play(Cursor::new(tone_pcm(25, 2, 8000.0)), Gain::UNITY)
        .await
        .expect("playback starts");
    assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
    let heard = listener.until_terminator().await;

    assert_eq!(heard.len(), 26, "25 frames and the terminator");
    let numbers: Vec<u64> = heard.iter().map(|h| h.audio.frame_number).collect();
    let expected: Vec<u64> = (0..26).map(|n| n * 2).collect();
    assert_eq!(numbers, expected, "increasing in steps of two, from zero");
    assert!(heard[..25].iter().all(|h| !h.audio.is_terminator));
    assert!(heard[25].audio.is_terminator, "the terminator closes the talk spurt");
    for packet in &heard {
        assert_eq!(packet.audio.sender_session, speaker.session.0);
        assert!(!packet.audio.opus_data.is_empty());
        assert_eq!(
            packet_channels(&packet.audio.opus_data).unwrap(),
            Channels::Stereo,
            "the default configuration is stereo"
        );
    }
    assert_eq!(playback.frames_sent(), 25);
}

/// Like [`tunnel_voice_is_relayed`], with the speaker's voice over UDP. A listener without a UDP path has the server
/// tunnel the voice to it, which shows that the server accepted the speaker's datagrams. Only a backend that has a
/// UDP path to the bot can run it (the fake server has none).
pub(crate) async fn udp_voice_is_relayed<B: Backend>(backend: &B) {
    let speaker = backend.bot(Role::Target).await;
    let listener = Listener::join(backend, &unique("listener")).await;
    // A pong proves that the datagrams reach the server and are accepted, and that the bot is on UDP.
    for _ in 0..200 {
        if speaker.bot.stats().udp_rtt.samples > 0 {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(speaker.bot.stats().udp_rtt.samples > 0, "no UDP pong within 10 s");
    let mut playback = speaker
        .bot
        .play(Cursor::new(tone_pcm(25, 2, 8000.0)), Gain::UNITY)
        .await
        .expect("playback starts");
    assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
    let heard = listener.until_terminator().await;

    assert_eq!(heard.len(), 26, "25 frames and the terminator");
    let numbers: Vec<u64> = heard.iter().map(|h| h.audio.frame_number).collect();
    let expected: Vec<u64> = (0..26).map(|n| n * 2).collect();
    assert_eq!(numbers, expected, "increasing in steps of two, from zero");
    assert!(heard[25].audio.is_terminator, "the terminator closes the talk spurt");
    assert!(heard.iter().all(|h| h.audio.sender_session == speaker.session.0));
}

/// `stop()` ends a playback that has more to say with a terminator, and nothing follows it.
pub(crate) async fn stopped_playback_ends_with_a_terminator<B: Backend>(backend: &B) {
    let speaker = backend.bot(Role::Target).await;
    let listener = Listener::join(backend, &unique("listener")).await;
    // A pipe stands for a live source: it has audio now and never ends by itself.
    let (mut writer, reader) = tokio::io::duplex(1 << 20);
    let mut playback = speaker.bot.play(reader, Gain::UNITY).await.expect("playback starts");
    writer.write_all(&tone_pcm(100, 2, 8000.0)).await.unwrap();
    listener
        .until("some audio", |heard| {
            heard.iter().filter(|h| !h.audio.is_terminator).count() >= 5
        })
        .await;
    playback.stop();
    assert!(matches!(playback.finished().await, PlaybackEnd::Stopped));
    let heard = listener.until_terminator().await;
    assert!(heard.last().is_some_and(|h| h.audio.is_terminator));
    assert_eq!(heard.iter().filter(|h| h.audio.is_terminator).count(), 1);
    // The terminator is the last thing said.
    sleep(Duration::from_millis(300)).await;
    assert_eq!(listener.heard().len(), heard.len());
    drop(writer);
}

/// Waits for the packets of one talk spurt, up to its terminator; fails the test after 30 seconds.
async fn packets_until_terminator(packets: &mut VoicePackets) -> Vec<VoicePacket> {
    timeout(Duration::from_secs(30), async {
        let mut heard = Vec::new();
        loop {
            let packet = packets.recv().await.expect("the bot ended");
            let end = packet.is_terminator;
            heard.push(packet);
            if end {
                return heard;
            }
        }
    })
    .await
    .expect("no terminator within 30 s")
}

/// What a receiver must have been handed for a speaker that played 25 frames of stereo audio.
fn assert_spurt(heard: &[VoicePacket], speaker: mumble_bot::ids::SessionId) {
    assert_eq!(heard.len(), 26, "25 frames and the terminator");
    let numbers: Vec<u64> = heard.iter().map(|packet| packet.frame_number).collect();
    let expected: Vec<u64> = (0..26).map(|n| n * 2).collect();
    assert_eq!(numbers, expected, "increasing in steps of two, from zero");
    assert!(heard[..25].iter().all(|packet| !packet.is_terminator));
    assert!(heard[25].is_terminator, "the terminator closes the talk spurt");
    for packet in heard {
        assert_eq!(packet.sender, speaker, "the id is the speaker's session number");
        assert_eq!(packet.context, 0, "normal speech");
        assert_eq!(
            packet_channels(&packet.opus).unwrap(),
            Channels::Stereo,
            "the speaker encodes stereo"
        );
    }
}

/// A bot that receives raw voice over the TCP tunnel is handed the packets of a speaker in its channel, in order, with
/// the speaker's session number, and then the terminator.
pub(crate) async fn raw_receive_over_the_tunnel<B: Backend>(backend: &B) {
    let speaker = backend.bot(Role::Target).await;
    let receiver = backend.receiver(UdpMode::TunnelOnly).await;
    let mut packets = receiver.bot.voice_packets().expect("raw receive is on");
    assert!(packets.try_recv().is_none());
    let mut playback = speaker
        .bot
        .play(Cursor::new(tone_pcm(25, 2, 8000.0)), Gain::UNITY)
        .await
        .expect("playback starts");
    assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
    let heard = packets_until_terminator(&mut packets).await;
    assert_spurt(&heard, speaker.session);
    let stats = receiver.bot.stats();
    assert_eq!(stats.voice_packets_received, 26);
    assert_eq!(stats.voice_packets_dropped, 0);
    assert_eq!(stats.udp_rtt.samples, 0, "the receiver has no UDP path");
}

/// Like [`raw_receive_over_the_tunnel`] with a receiver that has a UDP path: once the server has seen its datagrams
/// it relays voice to it over UDP, encrypted, which the receiver decrypts. Only a backend that has a UDP path to the
/// bot can run it (the fake server has none).
pub(crate) async fn raw_receive_over_udp<B: Backend>(backend: &B) {
    let speaker = backend.bot(Role::Target).await;
    let receiver = backend.receiver(UdpMode::Auto).await;
    let mut packets = receiver.bot.voice_packets().expect("raw receive is on");
    // A pong proves that the server knows the receiver's UDP address, so it sends voice there.
    for _ in 0..200 {
        if receiver.bot.stats().udp_rtt.samples > 0 {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(receiver.bot.stats().udp_rtt.samples > 0, "no UDP pong within 10 s");
    let mut playback = speaker
        .bot
        .play(Cursor::new(tone_pcm(25, 2, 8000.0)), Gain::UNITY)
        .await
        .expect("playback starts");
    assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
    let heard = packets_until_terminator(&mut packets).await;
    assert_spurt(&heard, speaker.session);
    assert_eq!(receiver.bot.stats().voice_packets_dropped, 0);
}
