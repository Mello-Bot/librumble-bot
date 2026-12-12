//! The voice task over an in-memory datagram pair and an in-memory tunnel lane, under paused time: which transport
//! voice uses, when it switches, what the TCP pings report, and when the task asks for a crypt resync. The rules
//! themselves are librumble's (`transport::TransportPolicy`, `voice::ResyncRule`) and tested there; here the task
//! applies them. Each tick of the rig is followed by the TCP pong with the server's count, as the actor forwards it.
//!
//! The route is observed through audio: `probe_route` plays one frame and says where it went.

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mumble_client::message::SecretCryptSetup;
use mumble_client::mumble_proto::tcp::CryptSetup;
use mumble_client::mumble_proto::udp::{Audio, Ping};
use mumble_client::udp::{self, UdpMessage};
use mumble_client::voice_crypto::VoiceCryptState;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::bitrate::VoiceTransport;
use super::datagram::memory::MemoryPeer;
use super::datagram::memory_pair;
use super::receive_tests::{KNOWN, state_with};
use super::{
    ConnectionVoice, Gain, PlayRequest, Playback, PlaybackEnd, RawSink, VoiceCommand, VoiceLink, VoicePackets,
    VoiceToActor, packet_channel, start_with_path,
};
use crate::config::{AudioChannels, UdpMode};
use crate::io::VoiceJob;
use crate::stats::{CryptCounters, StatsAtomics};

pub(super) const KEY: [u8; 16] = [1; 16];
pub(super) const CLIENT_NONCE: [u8; 16] = [2; 16];
pub(super) const SERVER_NONCE: [u8; 16] = [3; 16];

/// Samples of one 20 ms mono frame.
const FRAME: usize = 960;

pub(super) fn crypt_setup() -> SecretCryptSetup {
    CryptSetup {
        key: Some(KEY.to_vec()),
        client_nonce: Some(CLIENT_NONCE.to_vec()),
        server_nonce: Some(SERVER_NONCE.to_vec()),
    }
    .into()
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

/// What a rig with raw receive keeps alive: the consumer's queue, the state cache the sink reads and the tunnel's
/// sender (the task ends when it is dropped).
#[expect(dead_code, reason = "held only to keep the channels open")]
struct RawKeep {
    packets: VoicePackets,
    state: watch::Sender<Arc<crate::state::ServerState>>,
    tunnel: Option<mpsc::Sender<bytes::Bytes>>,
}

struct Rig {
    commands: mpsc::Sender<VoiceCommand>,
    from_task: mpsc::Receiver<VoiceToActor>,
    /// What the task put on the tunnel lane, in order.
    tunnel: Arc<Mutex<Vec<Audio>>>,
    /// The packets of the tunnel lane that are not plaintext audio: a tunnelled ping would be one.
    tunnel_other: Arc<AtomicUsize>,
    server: Server,
    /// Whether the TCP pongs report the server's count (`true`) or none at all, as a server without counters.
    reports_good: bool,
    /// Raw receive, when the rig has it: the consumer's end and the state cache the sink reads.
    _raw: Option<RawKeep>,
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
    build_rig(known_broken, requested, false)
}

/// A rig whose bot receives raw voice, so that the tunnel carries what a listening bot would send through it.
fn raw_rig(known_broken: Arc<AtomicBool>) -> Rig {
    build_rig(known_broken, 72_000, true)
}

fn build_rig(known_broken: Arc<AtomicBool>, requested: u32, raw: bool) -> Rig {
    let stats = Arc::new(StatsAtomics::default());
    let crypt = Arc::new(CryptCounters::default());
    let (lane, mut lane_rx) = mpsc::channel(64);
    let (path, peer) = memory_pair();
    let setup = crypt_setup();
    let raw_parts = raw.then(|| {
        let (sender, packets) = packet_channel(16);
        let (state_tx, state_rx) = watch::channel(state_with(&[KNOWN]));
        (RawSink::new(sender, state_rx, Arc::clone(&stats)), packets, state_tx)
    });
    let (link, task) = start_with_path(
        AudioChannels::Mono,
        ConnectionVoice {
            bandwidth: &watch::channel(requested).0,
            server_bandwidth: None,
            crypt_setup: Some(&setup),
            server_version: None,
            udp_mode: UdpMode::Auto,
            udp_peer: None,
            known_broken: &known_broken,
            raw: raw_parts.as_ref().map(|(sink, ..)| sink),
        },
        Some(path),
        lane,
        Arc::clone(&stats),
        Arc::clone(&crypt),
    );
    let VoiceLink::Running {
        commands,
        from_task,
        tunnel: raw_tunnel,
        ..
    } = link
    else {
        panic!("voice is unavailable");
    };
    let tunnel: Arc<Mutex<Vec<Audio>>> = Arc::default();
    let tunnel_other: Arc<AtomicUsize> = Arc::default();
    let (sink, other) = (Arc::clone(&tunnel), Arc::clone(&tunnel_other));
    let collector = tokio::spawn(async move {
        while let Some(VoiceJob::Tunnel(packet)) = lane_rx.recv().await {
            match udp::decode(&packet) {
                Ok(UdpMessage::Audio(audio)) => sink.lock().unwrap().push(audio),
                _ => {
                    other.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    });
    Rig {
        commands,
        from_task,
        tunnel,
        tunnel_other,
        server: Server::new(peer),
        reports_good: true,
        _raw: raw_parts.map(|(_, packets, state)| RawKeep {
            packets,
            state,
            tunnel: raw_tunnel,
        }),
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
    /// the server answers the ping at once. Then the TCP pong arrives with the server's count of the bot's datagrams,
    /// read after the server collected the tick's ping: the order of the official client, whose UDP ping comes before
    /// its TCP ping.
    async fn tick_at(&mut self, seconds: u64, answer: bool) {
        self.ping_tick_at(seconds).await;
        if answer {
            self.server.answer();
        } else {
            self.server.collect();
        }
        self.settle().await;
        self.tcp_pong().await;
    }

    /// Like [`Rig::tick_at`], but the TCP pong overtakes the tick's UDP ping: the count it carries, and the bot's own
    /// count when it is read, do not include that ping or its echo yet. The server answers the ping afterwards.
    async fn tick_at_late(&mut self, seconds: u64) {
        self.ping_tick_at(seconds).await;
        self.tcp_pong().await;
        self.server.answer();
        self.settle().await;
    }

    async fn ping_tick_at(&mut self, seconds: u64) {
        sleep_until(self.start + Duration::from_secs(seconds)).await;
        self.commands.send(VoiceCommand::PingTick).await.unwrap();
        self.settle().await;
    }

    /// The TCP pong: the server reports how many of the bot's datagrams it has decrypted so far.
    async fn tcp_pong(&mut self) {
        let remote_good = if self.reports_good { self.server.crypt.good() } else { 0 };
        self.commands.send(VoiceCommand::TcpPong { remote_good }).await.unwrap();
        self.settle().await;
    }

    /// Lets the path deliver again from `seconds` after the start.
    async fn heal_at(&self, seconds: u64) {
        sleep_until(self.start + Duration::from_secs(seconds)).await;
        self.server.peer.link.heal();
    }

    /// Where voice goes now: plays one 20 ms frame and says whether it reached the tunnel or went to UDP (where a
    /// cut link loses it, which costs the server's crypt state two nonces at most: the frame and its terminator).
    async fn probe_route(&mut self) -> VoiceTransport {
        let before = self.tunnel_numbers().len();
        let mut playback = self.play(1).await;
        playback.finished().await;
        self.settle().await;
        if self.tunnel_numbers().len() > before {
            VoiceTransport::Tunnel
        } else {
            VoiceTransport::Udp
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
        assert_eq!(
            self.tunnel_other.load(Ordering::Relaxed),
            0,
            "nothing but plaintext audio went through the tunnel: the bot sends no tunnelled ping"
        );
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
async fn no_fallback_within_20s() {
    let mut rig = rig(false, 72_000);
    rig.server.peer.link.cut();
    let _playback = rig.play(2_000).await;
    for seconds in [5, 10, 15] {
        rig.tick_at(seconds, false).await;
    }
    assert!(!rig.broken(), "15 s without an echo is not more than 20 s");
    assert_eq!(rig.probe_route().await, VoiceTransport::Udp);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn falls_back_at_the_20s_pong_when_nothing_is_received() {
    let mut rig = rig(false, 72_000);
    // The path never worked, in either direction.
    rig.server.peer.link.cut();
    let _playback = rig.play(2_000).await;
    for seconds in [5, 10, 15] {
        rig.tick_at(seconds, false).await;
    }
    assert!(!rig.broken(), "not yet at the 15 s pong");
    rig.tick_at(20, false).await;
    assert!(rig.broken(), "nothing ever counted: the loss is remembered");
    sleep(Duration::from_secs(2)).await;
    let tunnel = rig.tunnel_numbers();
    assert!(tunnel.len() >= 90, "audio goes through the tunnel: {}", tunnel.len());
    assert!(
        tunnel.windows(2).all(|pair| pair[1] == pair[0] + 2),
        "no frame is lost after the switch"
    );
    rig.shutdown().await;
}

/// A path that works both ways, breaks at 12 s while the bot is not talking, and heals at 36 s; `late` puts the TCP
/// pong before the server has read the tick's UDP ping. Returns the rig after the return to UDP.
///
/// The policy sees the last rise at the 10 s pong (the 15 s one when `late`), so the loss is the first pong more than
/// 20 s after it, and the return is the pong that completes four datagrams each way since the fallback.
async fn break_and_heal(late: bool) -> Rig {
    let (falls, returns) = if late { (40, 60) } else { (35, 55) };
    let mut rig = rig(false, 72_000);
    // The path works for the first two ticks.
    rig.server.answer();
    rig.settle().await;
    for seconds in [5, 10] {
        if late {
            rig.tick_at_late(seconds).await;
        } else {
            rig.tick_at(seconds, true).await;
        }
    }
    assert!(!rig.broken());
    // It breaks while the bot is not talking, so that the server's crypt state stays in step.
    sleep_until(rig.start + Duration::from_secs(12)).await;
    rig.server.peer.link.cut();
    for seconds in (15..falls).step_by(5) {
        if late {
            rig.tick_at_late(seconds).await;
        } else {
            rig.tick_at(seconds, true).await;
        }
    }
    assert_eq!(
        rig.probe_route().await,
        VoiceTransport::Udp,
        "the pong at {} s is not more than 20 s after the last rise",
        falls - 5
    );
    if late {
        // The path heals before the pong that finds the loss: the loss is found all the same, from the counts.
        rig.heal_at(36).await;
        rig.tick_at_late(falls).await;
    } else {
        rig.tick_at(falls, true).await;
    }
    assert_eq!(
        rig.probe_route().await,
        VoiceTransport::Tunnel,
        "on the tunnel after the {falls} s pong"
    );
    assert!(!rig.broken(), "UDP had worked both ways: the server is not marked");
    // Voice after the switch: every frame goes through the tunnel.
    let sent = rig.tunnel_numbers().len();
    let mut playback = rig.play(25).await;
    playback.finished().await;
    assert_eq!(
        rig.tunnel_numbers().len() - sent,
        26,
        "25 frames and the terminator, none lost"
    );
    assert!(rig.udp_numbers().is_empty());
    // The path heals: voice returns once four datagrams got through each way since the fallback.
    if !late {
        rig.heal_at(36).await;
    }
    for seconds in (falls + 5..returns).step_by(5) {
        if late {
            rig.tick_at_late(seconds).await;
        } else {
            rig.tick_at(seconds, true).await;
        }
    }
    assert_eq!(
        rig.probe_route().await,
        VoiceTransport::Tunnel,
        "still on the tunnel at the pong before {returns} s"
    );
    if late {
        rig.tick_at_late(returns).await;
    } else {
        rig.tick_at(returns, true).await;
    }
    assert!(!rig.broken(), "a return clears nothing that was not set");
    rig
}

#[tokio::test(start_paused = true)]
async fn mid_connection_break_falls_back_and_recovers() {
    let mut rig = break_and_heal(false).await;
    let tunnel = rig.tunnel_numbers().len();
    let mut playback = rig.play(10).await;
    playback.finished().await;
    rig.settle().await;
    assert_eq!(rig.udp_numbers().len(), 11, "voice is back on UDP");
    assert_eq!(
        rig.tunnel_numbers().len(),
        tunnel,
        "and the tunnel carried nothing more"
    );
    assert_eq!(rig.server.failures, 0);
    rig.shutdown().await;
}

/// The same scenario with each TCP pong ahead of the tick's UDP ping, which the actor's order makes unusual but not
/// impossible: the loss and the return come one tick later, and nothing else changes.
#[tokio::test(start_paused = true)]
async fn mid_connection_break_falls_back_and_recovers_when_the_pong_comes_first() {
    let mut rig = break_and_heal(true).await;
    let tunnel = rig.tunnel_numbers().len();
    let mut playback = rig.play(10).await;
    playback.finished().await;
    rig.settle().await;
    assert_eq!(rig.udp_numbers().len(), 11, "voice is back on UDP");
    assert_eq!(
        rig.tunnel_numbers().len(),
        tunnel,
        "and the tunnel carried nothing more"
    );
    assert_eq!(rig.server.failures, 0);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_transient_receive_error_does_not_stop_udp_from_recovering() {
    // The server is known to be broken, so voice starts on the tunnel and needs four datagrams each way to return.
    let mut rig = rig(true, 72_000);
    // One datagram is lost with a host-unreachable error, as a firewall reload reports an ICMP message. The first
    // tick answers two pings (the one of the connection start and its own): the first echo meets the error.
    rig.server.peer.link.fail_next_recv();
    for seconds in [5, 10, 15] {
        rig.tick_at(seconds, true).await;
        assert!(rig.broken(), "fewer than four echoes by the {seconds} s pong");
    }
    rig.tick_at(20, true).await;
    assert!(!rig.broken(), "the fourth echo: UDP receiving survived the error");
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
    assert_eq!(rig.crypt.load().good, 2, "two pongs read after the error, within 10 ms");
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
    // Voice stays on the tunnel, and nothing but audio ever goes through it (`shutdown` checks): the bot sends no
    // tunnelled ping.
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_lossy_path_returns_once_four_echoes_arrived() {
    let mut rig = rig(true, 72_000);
    rig.settle().await;
    rig.server.answer();
    rig.settle().await;
    // From here on every other ping is answered; the server counts all of them. A path that loses pongs does not
    // flap.
    for seconds in [5, 10, 15, 20, 25] {
        rig.tick_at(seconds, seconds % 10 == 0).await;
        assert!(rig.broken(), "fewer than four echoes at {seconds} s");
    }
    rig.tick_at(30, true).await;
    assert!(!rig.broken(), "the fourth echo at 30 s");
    rig.shutdown().await;
}

/// A path whose round trip exceeds a tick: each ping is answered only after the next tick's TCP pong, so every echo
/// reaches the bot a full tick late. The echoes count all the same, one pong later each: the start ping's echo and
/// the echoes of the pings of 5, 10 and 15 s make four at the 25 s pong (in time they make four at 15 s).
#[tokio::test(start_paused = true)]
async fn an_echo_later_than_a_tick_still_counts_towards_the_return() {
    let mut rig = rig(true, 72_000);
    rig.settle().await;
    rig.server.answer();
    rig.settle().await;
    let mut held: Vec<u64> = Vec::new();
    for seconds in [5, 10, 15, 20] {
        rig.ping_tick_at(seconds).await;
        let sent: Vec<u64> = rig
            .server
            .collect()
            .into_iter()
            .filter_map(|message| match message {
                UdpMessage::Ping(ping) => Some(ping.timestamp),
                UdpMessage::Audio(_) => None,
            })
            .collect();
        rig.settle().await;
        rig.tcp_pong().await;
        for stamp in std::mem::replace(&mut held, sent) {
            rig.server.pong(stamp);
        }
        rig.settle().await;
        assert!(rig.broken(), "fewer than four echoes at {seconds} s");
    }
    rig.ping_tick_at(25).await;
    rig.settle().await;
    rig.tcp_pong().await;
    assert!(!rig.broken(), "four echoes, each one tick late, at 25 s");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_stray_pong_is_not_a_round_trip() {
    let mut rig = rig(false, 72_000);
    rig.settle().await;
    rig.server.answer();
    rig.settle().await;
    assert_eq!(rig.stats.snapshot().udp_rtt.samples, 1);
    // A pong that answers no ping of ours.
    rig.server.pong(777_777);
    rig.settle().await;
    assert_eq!(rig.stats.snapshot().udp_rtt.samples, 1, "no round trip for it");
    assert_eq!(rig.crypt.load().good, 2, "but it decrypted");
    rig.shutdown().await;
}

/// A connection of a bot that found UDP broken on an earlier one starts on the tunnel, probes, and returns to UDP
/// when four datagrams each way got through: at the `returns` s pong.
async fn remembered_broken_start(late: bool, returns: u64) {
    let flag = Arc::new(AtomicBool::new(false));
    let mut first = rig_with_flag(Arc::clone(&flag), 72_000);
    first.server.peer.link.cut();
    for seconds in [5, 10, 15, 20] {
        first.tick_at(seconds, false).await;
    }
    assert!(flag.load(Ordering::Relaxed), "the first connection never had UDP");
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
    for seconds in (5..returns).step_by(5) {
        if late {
            second.tick_at_late(seconds).await;
        } else {
            second.tick_at(seconds, true).await;
        }
        assert!(flag.load(Ordering::Relaxed), "fewer than four echoes at {seconds} s");
    }
    if late {
        second.tick_at_late(returns).await;
    } else {
        second.tick_at(returns, true).await;
    }
    assert!(!flag.load(Ordering::Relaxed), "four datagrams each way bring UDP back");
    assert_eq!(second.probe_route().await, VoiceTransport::Udp);
    second.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn known_broken_server_starts_on_tunnel_after_reconnect_and_recovers() {
    remembered_broken_start(false, 15).await;
}

/// With each TCP pong ahead of the tick's UDP ping the return comes one tick later.
#[tokio::test(start_paused = true)]
async fn known_broken_server_starts_on_tunnel_after_reconnect_and_recovers_when_the_pong_comes_first() {
    remembered_broken_start(true, 20).await;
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
    let message = SecretCryptSetup::from(CryptSetup {
        server_nonce: Some(vec![7; 16]),
        ..CryptSetup::default()
    });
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

#[tokio::test(start_paused = true)]
async fn stays_on_udp_while_both_directions_count() {
    let mut rig = rig(false, 72_000);
    rig.server.answer();
    rig.settle().await;
    let _playback = rig.play(20_000).await;
    for seconds in (5..=300).step_by(5) {
        rig.tick_at(seconds, true).await;
        assert!(!rig.broken(), "UDP works both ways: nothing is marked at {seconds} s");
    }
    assert_eq!(rig.probe_route().await, VoiceTransport::Udp, "voice never left UDP");
    assert!(rig.tunnel_numbers().is_empty());
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_ping_that_cannot_be_sent_still_counts_as_attempted() {
    let mut rig = rig(false, 72_000);
    // The route vanished: every send fails and nothing arrives.
    rig.server.peer.link.fail_sends(u32::MAX);
    for seconds in [5, 10, 15] {
        rig.tick_at(seconds, false).await;
    }
    assert!(!rig.broken(), "not yet at the 15 s pong");
    rig.tick_at(20, false).await;
    assert!(
        rig.broken(),
        "the attempts count, so the loss is found at the 20 s pong"
    );
    assert_eq!(rig.probe_route().await, VoiceTransport::Tunnel);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_server_that_counts_nothing_falls_back_while_echoes_arrive() {
    let mut rig = rig(false, 72_000);
    // The server echoes every ping, but its TCP pongs carry no count, as a server without counters.
    rig.reports_good = false;
    rig.server.answer();
    rig.settle().await;
    for seconds in [5, 10, 15] {
        rig.tick_at(seconds, true).await;
    }
    assert!(!rig.broken(), "not yet at the 15 s pong");
    rig.tick_at(20, true).await;
    assert!(
        rig.broken(),
        "the server never counted a datagram of ours: the loss is remembered"
    );
    assert_eq!(rig.probe_route().await, VoiceTransport::Tunnel);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_datagram_shorter_than_a_header_asks_for_no_resync() {
    let mut rig = rig(false, 72_000);
    let mut requests = Vec::new();
    // Three bytes are shorter than the wire header: neither a failure nor a good datagram. The 24 bytes after them
    // do not decrypt.
    for (seconds, datagram) in [(6, &[1_u8; 3][..]), (7, &[0xAB_u8; 24][..])] {
        sleep_until(rig.start + Duration::from_secs(seconds)).await;
        rig.server.peer.send(datagram);
        rig.settle().await;
        while rig.from_task.try_recv().is_ok() {
            requests.push(seconds);
        }
    }
    assert_eq!(requests, [7], "one request, for the datagram that was rejected");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn oversize_datagrams_are_dropped_without_counting() {
    let mut rig = rig(false, 72_000);
    // A datagram one byte over the limit is dropped before decryption: it is no good datagram, so it postpones no
    // resync, and no failure, so it asks for none either.
    sleep_until(rig.start + Duration::from_secs(4)).await;
    rig.server
        .peer
        .send(&vec![0xAB; mumble_client::voice_crypto::MAX_DATAGRAM_LEN + 1]);
    rig.settle().await;
    assert!(
        rig.from_task.try_recv().is_err(),
        "an oversize datagram asks for no resync"
    );
    // Had it counted as decrypted at 4 s, this rejected datagram at 8 s would be within 5 s of a good one.
    sleep_until(rig.start + Duration::from_secs(8)).await;
    rig.server.peer.send(&[0xAB; 24]);
    rig.settle().await;
    assert!(
        rig.from_task.try_recv().is_ok(),
        "the rejected datagram asks for a resync: nothing decrypted since the start"
    );
    rig.shutdown().await;
}

/// The official client never tunnels a ping, and the bot does not either, with raw receive on: not at the fallback,
/// not while on the tunnel, and not at a start that remembers UDP broken.
#[tokio::test(start_paused = true)]
async fn a_fallback_sends_no_tunnelled_ping() {
    let flag = Arc::new(AtomicBool::new(false));
    let mut rig = raw_rig(Arc::clone(&flag));
    rig.server.peer.link.cut();
    for seconds in [5, 10, 15, 20] {
        rig.tick_at(seconds, false).await;
    }
    assert!(flag.load(Ordering::Relaxed), "the fallback happened");
    for seconds in [25, 30, 35, 40, 45] {
        rig.tick_at(seconds, false).await;
    }
    assert_eq!(
        rig.probe_route().await,
        VoiceTransport::Tunnel,
        "five ticks on the tunnel"
    );
    assert_eq!(
        rig.tunnel_other.load(Ordering::Relaxed),
        0,
        "the lane carries audio only"
    );
    assert_eq!(rig.tunnel_numbers().len(), 2, "the probe's frame and its terminator");
    rig.shutdown().await;

    // A connection that starts on the tunnel because UDP is remembered broken sends none either.
    let mut second = raw_rig(flag);
    for seconds in [5, 10, 15, 20, 25] {
        second.tick_at(seconds, false).await;
    }
    assert_eq!(second.probe_route().await, VoiceTransport::Tunnel);
    assert_eq!(
        second.tunnel_other.load(Ordering::Relaxed),
        0,
        "the lane carries audio only"
    );
    second.shutdown().await;
}
