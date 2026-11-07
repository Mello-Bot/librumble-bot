//! The voice task over an in-memory datagram pair and an in-memory tunnel lane, under paused time: which transport
//! voice uses, when it switches, what the TCP pings report, and when the task asks for a crypt resync. The pure
//! rules are tested in `udp`; here the task applies them.

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mumble_client::mumble_proto::tcp::CryptSetup;
use mumble_client::mumble_proto::udp::{Audio, Ping};
use mumble_client::udp::{self, UdpMessage};
use mumble_client::voice_crypto::VoiceCryptState;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::datagram::memory::MemoryPeer;
use super::datagram::memory_pair;
use super::{
    ConnectionVoice, Gain, PlayRequest, Playback, PlaybackEnd, VoiceCommand, VoiceLink, VoiceToActor, start_with_path,
};
use crate::config::{AudioChannels, UdpMode};
use crate::io::VoiceJob;
use crate::stats::{CryptCounters, StatsAtomics};

pub(super) const KEY: [u8; 16] = [1; 16];
pub(super) const CLIENT_NONCE: [u8; 16] = [2; 16];
pub(super) const SERVER_NONCE: [u8; 16] = [3; 16];

/// Samples of one 20 ms mono frame.
const FRAME: usize = 960;

pub(super) fn crypt_setup() -> CryptSetup {
    CryptSetup {
        key: Some(KEY.to_vec()),
        client_nonce: Some(CLIENT_NONCE.to_vec()),
        server_nonce: Some(SERVER_NONCE.to_vec()),
    }
}

/// The server's end of the datagram pair: it decrypts with the nonces the other way round.
pub(super) struct Server {
    pub(super) peer: MemoryPeer,
    crypt: VoiceCryptState,
    seen: Vec<(Instant, UdpMessage)>,
    /// Datagrams that did not decrypt.
    failures: usize,
}

impl Server {
    pub(super) fn new(peer: MemoryPeer) -> Self {
        Self {
            peer,
            crypt: VoiceCryptState::new(&KEY, SERVER_NONCE, CLIENT_NONCE),
            seen: Vec::new(),
            failures: 0,
        }
    }

    /// Reads and decrypts what the bot sent; returns the new messages.
    pub(super) fn collect(&mut self) -> Vec<UdpMessage> {
        let mut fresh = Vec::new();
        while let Some(datagram) = self.peer.try_recv() {
            match self.crypt.decrypt(&datagram) {
                Ok(plain) => fresh.push(udp::decode(&plain).expect("a valid message")),
                Err(_) => self.failures += 1,
            }
        }
        let now = Instant::now();
        self.seen.extend(fresh.iter().cloned().map(|message| (now, message)));
        fresh
    }

    pub(super) fn send(&mut self, message: &UdpMessage) {
        let datagram = self.crypt.encrypt(&udp::encode(message)).expect("encryptable");
        self.peer.send(&datagram);
    }

    pub(super) fn pong(&mut self, timestamp: u64) {
        self.send(&UdpMessage::Ping(Ping {
            timestamp,
            ..Ping::default()
        }));
    }

    /// Collects and answers every new ping; returns the timestamps answered.
    fn answer(&mut self) -> Vec<u64> {
        let stamps: Vec<u64> = self
            .collect()
            .into_iter()
            .filter_map(|message| match message {
                UdpMessage::Ping(ping) => Some(ping.timestamp),
                UdpMessage::Audio(_) => None,
            })
            .collect();
        for &stamp in &stamps {
            self.pong(stamp);
        }
        stamps
    }

    fn audio(&self) -> Vec<Audio> {
        self.seen
            .iter()
            .filter_map(|(_, message)| match message {
                UdpMessage::Audio(audio) => Some(audio.clone()),
                UdpMessage::Ping(_) => None,
            })
            .collect()
    }

    fn ping_stamps(&self) -> Vec<u64> {
        self.seen
            .iter()
            .filter_map(|(_, message)| match message {
                UdpMessage::Ping(ping) => Some(ping.timestamp),
                UdpMessage::Audio(_) => None,
            })
            .collect()
    }
}

struct Rig {
    commands: mpsc::Sender<VoiceCommand>,
    from_task: mpsc::Receiver<VoiceToActor>,
    /// What the task put on the tunnel lane, in order.
    tunnel: Arc<Mutex<Vec<Audio>>>,
    server: Server,
    stats: Arc<StatsAtomics>,
    crypt: Arc<CryptCounters>,
    known_broken: Arc<AtomicBool>,
    /// The virtual time the task started.
    start: Instant,
    task: JoinHandle<()>,
    collector: JoinHandle<()>,
}

fn rig(known_broken: bool, requested: u32) -> Rig {
    rig_with_flag(Arc::new(AtomicBool::new(known_broken)), requested)
}

fn rig_with_flag(known_broken: Arc<AtomicBool>, requested: u32) -> Rig {
    let stats = Arc::new(StatsAtomics::default());
    let crypt = Arc::new(CryptCounters::default());
    let (lane, mut lane_rx) = mpsc::channel(64);
    let (path, peer) = memory_pair();
    let setup = crypt_setup();
    let (link, task) = start_with_path(
        AudioChannels::Mono,
        ConnectionVoice {
            requested_bandwidth: requested,
            server_bandwidth: None,
            crypt_setup: Some(&setup),
            server_version: None,
            udp_mode: UdpMode::Auto,
            udp_peer: None,
            known_broken: &known_broken,
            raw: None,
        },
        Some(path),
        lane,
        Arc::clone(&stats),
        Arc::clone(&crypt),
    );
    let VoiceLink::Running {
        commands, from_task, ..
    } = link
    else {
        panic!("voice is unavailable");
    };
    let tunnel: Arc<Mutex<Vec<Audio>>> = Arc::default();
    let sink = Arc::clone(&tunnel);
    let collector = tokio::spawn(async move {
        while let Some(VoiceJob::Tunnel(packet)) = lane_rx.recv().await {
            let Ok(UdpMessage::Audio(audio)) = udp::decode(&packet) else {
                panic!("not a plaintext audio packet");
            };
            sink.lock().unwrap().push(audio);
        }
    });
    Rig {
        commands,
        from_task,
        tunnel,
        server: Server::new(peer),
        stats,
        crypt,
        known_broken,
        start: Instant::now(),
        task: tokio::spawn(task.expect("a voice task").run()),
        collector,
    }
}

/// `frames` frames of a sawtooth, 16-bit little-endian mono.
fn pcm(frames: usize) -> Cursor<Vec<u8>> {
    let mut bytes = Vec::with_capacity(frames * FRAME * 2);
    for n in 0..frames * FRAME {
        // `n % 100` is below 100, so the conversion never fails.
        let sample = (i16::try_from(n % 100).unwrap_or(0) - 50) * 100;
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    Cursor::new(bytes)
}

impl Rig {
    async fn play(&self, frames: usize) -> Playback {
        let (reply, answer) = oneshot::channel();
        let request = PlayRequest {
            source: Box::new(pcm(frames)),
            gain: Gain::UNITY,
            reply,
        };
        self.commands.send(VoiceCommand::Play(Box::new(request))).await.unwrap();
        answer.await.unwrap().expect("playback starts")
    }

    /// Lets the task and the collector run for a moment of virtual time.
    async fn settle(&self) {
        sleep(Duration::from_millis(10)).await;
    }

    /// Waits until `seconds` after the start, then sends the actor's ping tick and lets it be handled. With `answer`
    /// the server answers the ping at once.
    async fn tick_at(&mut self, seconds: u64, answer: bool) {
        sleep_until(self.start + Duration::from_secs(seconds)).await;
        self.commands.send(VoiceCommand::PingTick).await.unwrap();
        self.settle().await;
        if answer {
            self.server.answer();
            self.settle().await;
        } else {
            self.server.collect();
        }
    }

    /// The frame numbers heard on the tunnel.
    fn tunnel_numbers(&self) -> Vec<u64> {
        self.tunnel
            .lock()
            .unwrap()
            .iter()
            .map(|audio| audio.frame_number)
            .collect()
    }

    fn udp_numbers(&mut self) -> Vec<u64> {
        self.server.collect();
        self.server.audio().iter().map(|audio| audio.frame_number).collect()
    }

    fn broken(&self) -> bool {
        self.known_broken.load(Ordering::Relaxed)
    }

    async fn shutdown(self) {
        drop(self.commands);
        timeout(Duration::from_secs(5), self.task).await.unwrap().unwrap();
        self.collector.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn udp_used_from_the_start() {
    let mut rig = rig(false, 72_000);
    let mut playback = rig.play(5).await;
    playback.finished().await;
    rig.settle().await;
    rig.server.collect();
    assert_eq!(rig.server.failures, 0, "every datagram decrypts");
    let audio = rig.server.audio();
    assert_eq!(audio.len(), 6, "five frames and the terminator");
    assert!(audio[5].is_terminator);
    assert_eq!(rig.server.ping_stamps().len(), 1, "one ping when the connection starts");
    assert!(rig.tunnel_numbers().is_empty(), "nothing goes through the tunnel");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn no_fallback_within_15s_grace() {
    let mut rig = rig(false, 72_000);
    let _playback = rig.play(2_000).await;
    for seconds in [5, 10, 15] {
        rig.tick_at(seconds, false).await;
    }
    assert!(!rig.broken(), "15 s without a pong is not more than 15 s");
    assert!(rig.tunnel_numbers().is_empty());
    assert!(!rig.udp_numbers().is_empty());
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn falls_back_after_15s_without_good_pong_at_start() {
    let mut rig = rig(false, 72_000);
    let _playback = rig.play(2_000).await;
    for seconds in [5, 10, 15] {
        rig.tick_at(seconds, false).await;
    }
    rig.tick_at(20, false).await;
    assert!(rig.broken(), "the loss is remembered");
    let udp_before = rig.udp_numbers();
    sleep(Duration::from_secs(2)).await;
    assert_eq!(rig.udp_numbers(), udp_before, "no datagram of audio after the switch");
    let tunnel = rig.tunnel_numbers();
    assert!(tunnel.len() >= 90, "audio goes through the tunnel: {}", tunnel.len());
    assert!(
        tunnel.windows(2).all(|pair| pair[1] == pair[0] + 2),
        "no frame is lost after the switch"
    );
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn mid_connection_break_falls_back_and_recovers() {
    let mut rig = rig(false, 72_000);
    // The path works for the first two ticks.
    rig.server.answer();
    rig.settle().await;
    rig.tick_at(5, true).await;
    rig.tick_at(10, true).await;
    assert!(!rig.broken());
    // It breaks while the bot is not talking, so that the server's crypt state stays in step.
    sleep_until(rig.start + Duration::from_secs(12)).await;
    rig.server.peer.link.cut();
    for seconds in [15, 20, 25] {
        rig.tick_at(seconds, true).await;
        assert!(
            !rig.broken(),
            "the last pong was at 10 s: {seconds} s is within the grace"
        );
    }
    rig.tick_at(30, true).await;
    assert!(rig.broken(), "more than 15 s since the last good pong");
    // Voice after the switch: every frame goes through the tunnel.
    let mut playback = rig.play(25).await;
    playback.finished().await;
    assert_eq!(
        rig.tunnel_numbers().len(),
        26,
        "25 frames and the terminator, none lost"
    );
    assert!(rig.udp_numbers().is_empty());
    // The path heals: the first good pong is not enough, the second returns voice to UDP.
    rig.server.peer.link.heal();
    rig.tick_at(35, true).await;
    assert!(rig.broken(), "one good pong");
    rig.tick_at(40, true).await;
    assert!(!rig.broken(), "two consecutive good pongs");
    let mut playback = rig.play(10).await;
    playback.finished().await;
    rig.settle().await;
    assert_eq!(rig.udp_numbers().len(), 11, "voice is back on UDP");
    assert_eq!(rig.tunnel_numbers().len(), 26, "and the tunnel carried nothing more");
    assert_eq!(rig.server.failures, 0);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_transient_receive_error_does_not_stop_udp_from_recovering() {
    // The server is known to be broken, so voice starts on the tunnel and needs two good pongs to return.
    let mut rig = rig(true, 72_000);
    // One datagram is lost with a host-unreachable error, as a firewall reload reports an ICMP message. The first
    // tick answers two pings (the one of the connection start and its own): the first pong meets the error.
    rig.server.peer.link.fail_next_recv();
    rig.tick_at(5, true).await;
    assert!(rig.broken(), "one good pong after the error");
    rig.tick_at(10, true).await;
    assert!(!rig.broken(), "the second good pong: UDP receiving survived the error");
    let mut playback = rig.play(10).await;
    playback.finished().await;
    rig.settle().await;
    assert_eq!(rig.udp_numbers().len(), 11, "voice is back on UDP");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_single_receive_error_is_retried_at_once() {
    let mut rig = rig(true, 72_000);
    // Three pings are outstanding: the one of the connection start and two ticks.
    for _ in 0..2 {
        rig.commands.send(VoiceCommand::PingTick).await.unwrap();
        rig.settle().await;
    }
    rig.server.peer.link.fail_next_recv();
    // The first pong is lost with the error, the other two are read without waiting.
    assert_eq!(rig.server.answer().len(), 3);
    rig.settle().await;
    assert!(!rig.broken(), "two good pongs after the error, within 10 ms");
    assert_eq!(rig.server.peer.link.pending_recv_failures(), 0);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn repeated_receive_errors_are_limited_to_one_attempt_per_second() {
    let rig = rig(true, 72_000);
    let link = rig.server.peer.link.clone();
    link.fail_recvs(100);
    for _ in 0..5 {
        rig.server.peer.send(&[0; 8]);
    }
    rig.settle().await;
    assert_eq!(
        link.pending_recv_failures(),
        98,
        "the first error is retried at once, the second pauses"
    );
    sleep(Duration::from_millis(500)).await;
    assert_eq!(link.pending_recv_failures(), 98, "nothing is read during the pause");
    sleep(Duration::from_millis(600)).await;
    assert_eq!(link.pending_recv_failures(), 97, "one attempt after the pause");
    sleep(Duration::from_secs(1)).await;
    assert_eq!(link.pending_recv_failures(), 96, "and one per second after that");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_play_whose_caller_is_gone_leaves_the_running_playback_alone() {
    let rig = rig(false, 72_000);
    let mut first = rig.play(100).await;
    sleep(Duration::from_millis(500)).await;
    // The caller of a second play stopped waiting before the task handled the request.
    let (reply, answer) = oneshot::channel();
    drop(answer);
    let request = PlayRequest {
        source: Box::new(pcm(10)),
        gain: Gain::UNITY,
        reply,
    };
    rig.commands.send(VoiceCommand::Play(Box::new(request))).await.unwrap();
    rig.settle().await;
    assert!(
        timeout(Duration::from_millis(1), first.finished()).await.is_err(),
        "the first playback is still running"
    );
    let end = first.finished().await;
    assert!(matches!(end, PlaybackEnd::SourceEnded), "{end:?}");
    assert!(first.frames_sent() >= 100, "it played to its end");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn udp_pings_continue_while_on_tunnel() {
    let mut rig = rig(true, 72_000);
    for seconds in [5, 10, 15] {
        rig.tick_at(seconds, false).await;
    }
    let stamps = rig.server.ping_stamps();
    assert_eq!(stamps.len(), 4, "the first ping and one per tick: {stamps:?}");
    assert!(stamps.windows(2).all(|pair| pair[0] < pair[1]), "timestamps increase");
    assert_eq!(stamps[1], 5_000, "milliseconds since the connection");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn single_pong_on_lossy_path_does_not_switch_back() {
    let mut rig = rig(true, 72_000);
    rig.settle().await;
    rig.server.answer();
    rig.settle().await;
    // From here on every other ping is answered: never two good pongs in a row.
    for (n, seconds) in (5..=60).step_by(5).enumerate() {
        rig.tick_at(seconds, n % 2 == 1).await;
        assert!(rig.broken(), "still on the tunnel at {seconds} s");
    }
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn mismatched_pong_resets_consecutive_good() {
    let mut rig = rig(true, 72_000);
    rig.settle().await;
    rig.server.answer();
    rig.settle().await;
    // A pong that answers no ping of ours.
    rig.server.pong(777_777);
    rig.settle().await;
    rig.tick_at(5, true).await;
    assert!(
        rig.broken(),
        "the stray pong broke the run, so this is the first good one again"
    );
    rig.tick_at(10, true).await;
    assert!(!rig.broken(), "two in a row");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn known_broken_server_starts_on_tunnel_after_reconnect_and_recovers() {
    let flag = Arc::new(AtomicBool::new(false));
    let mut first = rig_with_flag(Arc::clone(&flag), 72_000);
    for seconds in [5, 10, 15, 20] {
        first.tick_at(seconds, false).await;
    }
    assert!(flag.load(Ordering::Relaxed), "the first connection lost UDP");
    first.shutdown().await;

    // The next connection of the same bot starts on the tunnel and still probes.
    let mut second = rig_with_flag(Arc::clone(&flag), 72_000);
    second.settle().await;
    second.server.answer();
    second.settle().await;
    let mut playback = second.play(5).await;
    playback.finished().await;
    second.settle().await;
    assert_eq!(second.tunnel_numbers().len(), 6, "voice starts on the tunnel");
    assert!(second.udp_numbers().is_empty());
    assert!(flag.load(Ordering::Relaxed), "one good pong is not enough");
    second.tick_at(5, true).await;
    assert!(!flag.load(Ordering::Relaxed), "two good pongs bring UDP back");
    second.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn known_broken_is_not_persisted() {
    // The flag belongs to the running bot: a connection built with a fresh one starts on UDP.
    let mut broken = rig(false, 72_000);
    for seconds in [5, 10, 15, 20] {
        broken.tick_at(seconds, false).await;
    }
    assert!(broken.broken());
    broken.shutdown().await;
    let mut fresh = rig(false, 72_000);
    let mut playback = fresh.play(3).await;
    playback.finished().await;
    fresh.settle().await;
    assert_eq!(fresh.udp_numbers().len(), 4);
    assert!(fresh.tunnel_numbers().is_empty());
    fresh.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn bitrate_recomputed_on_transport_switch() {
    // 40 kb/s leaves 25.2 kb/s (63 bytes a frame) over UDP and 20.4 kb/s (51 bytes) through the tunnel.
    let mut rig = rig(false, 40_000);
    let _playback = rig.play(2_000).await;
    sleep(Duration::from_secs(1)).await;
    rig.server.collect();
    let udp_sizes: Vec<usize> = rig.server.audio().iter().map(|audio| audio.opus_data.len()).collect();
    assert!(!udp_sizes.is_empty());
    assert!(udp_sizes.iter().all(|size| size.abs_diff(63) <= 2), "{udp_sizes:?}");
    for seconds in [5, 10, 15, 20] {
        rig.tick_at(seconds, false).await;
    }
    sleep(Duration::from_secs(1)).await;
    let tunnel_sizes: Vec<usize> = rig
        .tunnel
        .lock()
        .unwrap()
        .iter()
        .map(|audio| audio.opus_data.len())
        .collect();
    assert!(!tunnel_sizes.is_empty());
    assert!(
        tunnel_sizes.iter().all(|size| size.abs_diff(51) <= 2),
        "{tunnel_sizes:?}"
    );
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn crypt_counters_and_rtt_are_published_for_the_pings() {
    let mut rig = rig(false, 72_000);
    rig.settle().await;
    rig.server.answer();
    rig.settle().await;
    let counters = rig.crypt.load();
    assert_eq!(counters.good, 1, "the pong decrypted");
    assert_eq!((counters.late, counters.lost, counters.resync), (0, 0, 0));
    let rtt = rig.stats.snapshot().udp_rtt;
    assert_eq!(rtt.samples, 1);
    assert!(
        (rtt.mean_ms - 10.0).abs() < 1.0,
        "the server answered 10 ms after the ping: {}",
        rtt.mean_ms
    );
    // A datagram that does not decrypt changes no counter.
    rig.server.peer.send(&[9; 32]);
    rig.settle().await;
    assert_eq!(rig.crypt.load().good, 1);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_decrypt_iv_resync_of_the_server_is_counted() {
    let rig = rig(false, 72_000);
    let message = CryptSetup {
        server_nonce: Some(vec![7; 16]),
        ..CryptSetup::default()
    };
    rig.commands
        .send(VoiceCommand::CryptSetup(Box::new(message)))
        .await
        .unwrap();
    rig.settle().await;
    assert_eq!(rig.crypt.load().resync, 1);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn resync_request_follows_upstream_5s_rule() {
    let mut rig = rig(false, 72_000);
    let garbage = [0xAB; 24];
    let mut requests = Vec::new();
    for seconds in [3, 6, 8, 12] {
        sleep_until(rig.start + Duration::from_secs(seconds)).await;
        rig.server.peer.send(&garbage);
        rig.settle().await;
        while let Ok(request) = rig.from_task.try_recv() {
            let VoiceToActor::SendCryptSetup(message) = request;
            assert_eq!(
                *message,
                mumble_client::voice::build_resync_request(),
                "an empty CryptSetup"
            );
            requests.push(seconds);
        }
    }
    // Quiet for more than 5 s at 6 s; the next request is more than 5 s after that.
    assert_eq!(requests, [6, 12]);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_good_datagram_postpones_the_resync_request() {
    let mut rig = rig(false, 72_000);
    sleep_until(rig.start + Duration::from_secs(4)).await;
    rig.server.answer();
    rig.settle().await;
    rig.server.answer();
    rig.settle().await;
    sleep_until(rig.start + Duration::from_secs(8)).await;
    rig.server.peer.send(&[0xAB; 24]);
    rig.settle().await;
    assert!(rig.from_task.try_recv().is_err(), "a datagram decrypted 4 s ago");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_long_outage_is_repaired_by_the_resync_through_the_actor() {
    let mut rig = rig(false, 72_000);
    rig.settle().await;
    rig.server.answer();
    rig.settle().await;
    let playback = rig.play(10_000).await;
    // 4 s of audio is lost: more datagrams than the nonce byte can span, so the server can no longer decrypt.
    sleep(Duration::from_secs(1)).await;
    rig.server.collect();
    rig.server.peer.link.cut();
    sleep(Duration::from_secs(4)).await;
    rig.server.peer.link.heal();
    sleep(Duration::from_millis(500)).await;
    rig.server.collect();
    assert!(rig.server.failures > 0, "the server lost the nonce");
    // The server asks for the client's IV with an empty CryptSetup, as Murmur does; the actor hands it to the task
    // and sends the reply back.
    rig.commands
        .send(VoiceCommand::CryptSetup(Box::default()))
        .await
        .unwrap();
    let VoiceToActor::SendCryptSetup(reply) = timeout(Duration::from_secs(1), rig.from_task.recv())
        .await
        .unwrap()
        .unwrap();
    let nonce: [u8; 16] = reply
        .client_nonce
        .as_deref()
        .expect("the encrypt IV")
        .try_into()
        .unwrap();
    rig.server.crypt.apply_decrypt_iv_resync(&nonce);
    let failures = rig.server.failures;
    let heard = rig.server.audio().len();
    sleep(Duration::from_secs(1)).await;
    rig.server.collect();
    assert_eq!(rig.server.failures, failures, "everything decrypts again");
    assert!(
        rig.server.audio().len() > heard + 40,
        "the audio after the repair arrives"
    );
    playback.stop();
    rig.shutdown().await;
}
