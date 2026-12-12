//! The voice task: paces the frames of the playback in progress and sends them over UDP or through the TCP tunnel.
//!
//! The task owns the [`VoiceSession`] (single owner, no lock). Its select loop waits for a command of the actor, a
//! stop request, the first frame of a new playback, the next 20 ms deadline and, last, a datagram from the server;
//! every arm is cancel-safe. The two arms for incoming voice come last, the datagram first, so that a flood of
//! incoming voice never delays the pacing.
//!
//! Which transport carries voice is decided by librumble's [`TransportPolicy`] (ADR-0052), the official client's
//! rule. The task sends one UDP ping with every ping tick of the actor and tells the policy so; the actor hands it
//! the server's `good` count at each keep-alive pong ([`VoiceCommand::TcpPong`]), and the policy compares it, and the
//! count of datagrams that decrypted here, with the clock. The task sends no tunnelled ping, as the official client
//! does not: [`PingPlan::tunnel`](mumble_client::transport::PingPlan::tunnel) is not read. Every datagram is
//! decrypted, so that the crypt state stays in step with the server and the counters are accurate; a datagram that
//! the decryption rejects may ask the server, through the actor, to resynchronise (librumble's [`ResyncRule`]).
//! Tunnelled packets are never decrypted: the tunnel is inside TLS and carries the plain packet (ADR-0015), so
//! decrypting one would fail and skew the crypt counters. With raw receive on, the audio of both paths goes to the
//! [`RawSink`].
//!
//! A playback starts when the source has delivered its first frame, so a slow reader does not count as underruns.
//! From then on one frame is due every 20 ms ([`Pacer`]): a ready frame is amplified, encoded and sent; a tick
//! without a frame advances the frame number and counts as an underrun, and the fifth in a row sends one
//! terminator. The end of the source, a stop and a shutdown send a terminator too, so other clients stop showing the
//! bot as talking. No buffer is allocated per frame: PCM buffers circulate through the source's pool and the tunnel
//! packet is encoded into a reused [`BytesMut`].

use std::future::pending;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use mumble_client::codec::Bitrate;
use mumble_client::ping::PingStats;
use mumble_client::transport::{TransportChange, TransportMode, TransportPolicy, VoiceRoute};
use mumble_client::voice::{
    CryptSetupUpdate, MAX_UDP_PACKET_SIZE, RawVoiceEventRef, ResyncRule, VoiceSession, build_decrypt_iv_reply,
    build_resync_request,
};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until};
use tracing::{debug, info, warn};
use zeroize::Zeroize;

use super::bitrate::{BandwidthTooLow, VoiceTransport, plan_bitrate};
use super::datagram::DatagramPath;
use super::pacer::{FrameCounter, Pacer};
use super::playback::{EndGuard, Playback, PlaybackEnd, PlaybackShared};
use super::receive::RawSink;
use super::source::{self, FRAME_SAMPLES, Source, SourceItem};
use super::udp::PingClock;
use super::{PlayError, PlayRequest, VoiceCommand, VoiceToActor, VoiceUnavailable};
use crate::io::VoiceJob;
use crate::stats::{CryptCounters, StatsAtomics, Welford};

/// Consecutive ticks without a frame (100 ms) after which one terminator is sent.
const UNDERRUN_TICKS: u32 = 5;

/// The unit of the frame number and of the bitrate overhead: 10 ms. Frames are two units long.
const FRAME_10MS: u32 = 2;

/// The audio target of voice meant for the channel: normal talking.
const TARGET_NORMAL: u32 = 0;

/// How long the UDP receive pauses after an error that repeats. Errors of a connected UDP socket are one-shot reports
/// of ICMP messages (host or administratively prohibited, unreachable) and the socket keeps working, so the first
/// error is retried at once and datagrams queued meanwhile are not left to overflow the socket buffer; the pause only
/// keeps an error that never clears from spinning.
const RECV_ERROR_BACKOFF: Duration = Duration::from_secs(1);

/// Room for the longest datagram the server sends; a longer one is cut and fails to decrypt.
const DATAGRAM_BUFFER: usize = 2 * MAX_UDP_PACKET_SIZE;

/// The UDP side of a connection's voice.
pub(super) struct UdpParts {
    pub(super) path: DatagramPath,
    /// Whether UDP was found broken at the end of an earlier connection; the task keeps it up to date.
    pub(super) known_broken: Arc<AtomicBool>,
}

/// The raw receive side of a connection's voice.
pub(super) struct RawParts {
    pub(super) sink: RawSink,
    /// The packets the actor read from the TCP tunnel.
    pub(super) tunnel: mpsc::Receiver<Bytes>,
}

/// What the voice task is built from.
pub(super) struct TaskParts {
    pub(super) session: VoiceSession,
    pub(super) commands: mpsc::Receiver<VoiceCommand>,
    pub(super) to_actor: mpsc::Sender<VoiceToActor>,
    pub(super) lane: mpsc::Sender<VoiceJob>,
    pub(super) stats: Arc<StatsAtomics>,
    pub(super) crypt: Arc<CryptCounters>,
    /// `None` in tunnel-only mode, without a peer address, or when the socket could not be set up.
    pub(super) udp: Option<UdpParts>,
    /// `None` unless the bot receives raw voice.
    pub(super) raw: Option<RawParts>,
    pub(super) channels: usize,
    /// The bandwidth the bot asks for; the task reads it when it starts and again at every change.
    pub(super) bandwidth: watch::Receiver<u32>,
    pub(super) server_bandwidth: Option<u32>,
}

/// The datagram path of a connection with the policy and bookkeeping that go with it.
struct UdpState {
    path: DatagramPath,
    /// The transport rule: librumble's, driven by the pings sent and the TCP pongs.
    policy: TransportPolicy,
    /// The timestamps of the UDP pings and the matching of their pongs, which the library leaves to the caller.
    clock: PingClock,
    /// When a datagram that does not decrypt asks for a resync: librumble's rule.
    resync: ResyncRule,
    known_broken: Arc<AtomicBool>,
    /// The receive buffer, reused for every datagram.
    rx: Vec<u8>,
    /// Round trips of the UDP pings of this connection.
    rtt: Welford,
    /// Whether the last receive failed: a second failure in a row sets `retry_at`.
    errored: bool,
    /// Set when the socket reported an error right after another one: the next receive waits until then, so that
    /// an error that persists costs one attempt per [`RECV_ERROR_BACKOFF`] instead of a busy loop.
    retry_at: Option<Instant>,
}

impl UdpState {
    /// Waits out the back-off after an error, then for the next datagram. Cancel-safe.
    async fn recv(&mut self) -> io::Result<usize> {
        if let Some(until) = self.retry_at {
            sleep_until(until).await;
            // Cleared only after the sleep, so that a cancellation during it keeps the pause.
            self.retry_at = None;
        }
        self.path.recv(&mut self.rx).await
    }
}

/// The voice task of one connection; see the module documentation.
pub(crate) struct VoiceTask {
    session: VoiceSession,
    commands: mpsc::Receiver<VoiceCommand>,
    to_actor: mpsc::Sender<VoiceToActor>,
    lane: mpsc::Sender<VoiceJob>,
    stats: Arc<StatsAtomics>,
    crypt: Arc<CryptCounters>,
    udp: Option<UdpState>,
    raw: Option<RawParts>,
    channels: usize,
    /// The bandwidth the bot asks for, as last read from `bandwidth`.
    requested: u32,
    /// The latest value of the bandwidth the bot asks for: a change never queues and never gets lost.
    bandwidth: watch::Receiver<u32>,
    /// Whether `bandwidth` can still change (its sender is the actor's; a task that outlives it keeps the last value).
    bandwidth_open: bool,
    server_max: Option<u32>,
    transport: VoiceTransport,
    /// The Opus bitrate for the bandwidth in force, or why there is none.
    plan: Result<i32, BandwidthTooLow>,
    /// The bitrate the encoder was last given.
    applied: Option<i32>,
    frames: FrameCounter,
    /// The tunnel packet being encoded; split off and frozen for each frame.
    out: BytesMut,
    /// The UDP datagram being encoded, cleared before each one: sending over UDP allocates nothing.
    datagram_out: BytesMut,
    /// One frame of silence, the payload of terminators.
    silence: Vec<i16>,
    active: Option<Active>,
}

/// The playback in progress.
struct Active {
    shared: Arc<PlaybackShared>,
    end: EndGuard,
    source: Source,
    /// An item taken from the source while priming, consumed by the first tick.
    head: Option<SourceItem>,
    /// `None` until the source delivered its first frame.
    pacer: Option<Pacer>,
    empty_ticks: u32,
}

/// What woke the voice task.
enum Wake {
    Command(Option<VoiceCommand>),
    /// The bandwidth the bot asks for changed (`Err`: the actor's sender is gone).
    Bandwidth(Result<(), watch::error::RecvError>),
    Stop,
    Primed(Option<SourceItem>),
    Tick,
    /// A datagram of `len` bytes is in the receive buffer, or the socket failed.
    Datagram(io::Result<usize>),
    /// A packet from the TCP tunnel (`None`: the actor dropped its end).
    Tunnel(Option<Bytes>),
}

/// What a tick decided.
enum Step {
    Continue,
    End(PlaybackEnd),
}

/// How the sending of one frame ended.
enum Sent {
    Queued,
    /// The writer's voice lane was full; the frame is dropped and counted.
    Dropped,
    /// The writer is gone: the connection is ending.
    Gone,
    Failed(io::Error),
}

impl VoiceTask {
    pub(super) fn new(parts: TaskParts) -> Self {
        let TaskParts {
            session,
            commands,
            to_actor,
            lane,
            stats,
            crypt,
            udp,
            raw,
            channels,
            mut bandwidth,
            server_bandwidth,
        } = parts;
        let requested = *bandwidth.borrow_and_update();
        let now = Instant::now();
        let udp = udp.map(|parts| {
            let known_broken = parts.known_broken.load(Ordering::Relaxed);
            UdpState {
                policy: TransportPolicy::new(TransportMode::Auto, known_broken, now),
                clock: PingClock::new(now),
                resync: ResyncRule::new(now),
                path: parts.path,
                known_broken: parts.known_broken,
                rx: vec![0; DATAGRAM_BUFFER],
                rtt: Welford::default(),
                errored: false,
                retry_at: None,
            }
        });
        let transport = udp
            .as_ref()
            .map_or(VoiceTransport::Tunnel, |udp| transport_of(udp.policy.route()));
        // The previous connection's round trips do not describe this one.
        stats.set_udp_rtt(&Welford::default());
        let mut task = Self {
            session,
            commands,
            to_actor,
            lane,
            stats,
            crypt,
            udp,
            raw,
            channels,
            requested,
            bandwidth,
            bandwidth_open: true,
            server_max: server_bandwidth,
            transport,
            plan: Ok(0),
            applied: None,
            frames: FrameCounter::new(),
            out: BytesMut::with_capacity(16 * MAX_UDP_PACKET_SIZE),
            datagram_out: BytesMut::with_capacity(MAX_UDP_PACKET_SIZE),
            silence: vec![0; FRAME_SAMPLES * channels],
            active: None,
        };
        task.replan();
        task
    }

    /// Runs until the actor closes the voice or drops its end.
    pub(crate) async fn run(mut self) {
        // The first UDP ping lets the server learn the bot's address.
        self.ping_tick();
        loop {
            let wake = self.wait().await;
            match wake {
                Wake::Command(Some(command)) => {
                    if self.command(command) {
                        return;
                    }
                }
                // The actor is gone: its connection tasks are being aborted. Its end of the tunnel closes with it.
                Wake::Command(None) | Wake::Tunnel(None) => return,
                Wake::Bandwidth(Ok(())) => self.bandwidth_changed(),
                Wake::Bandwidth(Err(_)) => self.bandwidth_open = false,
                Wake::Stop => self.stop(),
                Wake::Primed(item) => self.prime(item),
                Wake::Tick => self.tick(),
                Wake::Datagram(received) => self.datagram(received),
                Wake::Tunnel(Some(packet)) => self.tunnel(&packet),
            }
        }
    }

    async fn wait(&mut self) -> Wake {
        let (deadline, priming, shared) = match &self.active {
            Some(active) => (
                active.pacer.as_ref().map(Pacer::next_deadline),
                active.pacer.is_none(),
                Some(Arc::clone(&active.shared)),
            ),
            None => (None, false, None),
        };
        let Self {
            commands,
            bandwidth,
            bandwidth_open,
            active,
            udp,
            raw,
            ..
        } = self;
        let bandwidth_open = *bandwidth_open;
        // Commands come before datagrams. When a `TcpPong` and the echo of the same tick's ping are both ready in one
        // poll, the policy reads the local count before the echo is decrypted, so a rise shows one tick later. This is
        // a second source, inside the process, of the one tick of lag that the documented bounds of the fallback and
        // the return already include (besides the race between the server's count and its TCP pong).
        tokio::select! {
            biased;
            command = commands.recv() => Wake::Command(command),
            changed = async {
                if bandwidth_open {
                    bandwidth.changed().await
                } else {
                    pending().await
                }
            } => Wake::Bandwidth(changed),
            () = async {
                match &shared {
                    Some(shared) => shared.stop_signal().await,
                    None => pending().await,
                }
            } => Wake::Stop,
            item = async {
                match active.as_mut() {
                    Some(active) if priming => active.source.filled.recv().await,
                    _ => pending().await,
                }
            } => Wake::Primed(item),
            () = async {
                match deadline {
                    Some(deadline) => sleep_until(deadline).await,
                    None => pending().await,
                }
            } => Wake::Tick,
            received = async {
                match udp.as_mut() {
                    Some(udp) => udp.recv().await,
                    _ => pending().await,
                }
            } => Wake::Datagram(received),
            packet = async {
                match raw.as_mut() {
                    Some(raw) => raw.tunnel.recv().await,
                    None => pending().await,
                }
            } => Wake::Tunnel(packet),
        }
    }

    /// Handles a command; returns `true` when the task must end.
    fn command(&mut self, command: VoiceCommand) -> bool {
        match command {
            VoiceCommand::Play(request) => self.play(*request),
            VoiceCommand::ServerBandwidth(max) => {
                self.server_max = max;
                self.replan();
            }
            VoiceCommand::CryptSetup(mut message) => self.crypt_setup(&mut message),
            VoiceCommand::PingTick => self.ping_tick(),
            VoiceCommand::TcpPong { remote_good } => self.tcp_pong(remote_good),
            VoiceCommand::Close { done } => {
                self.close();
                // The actor may have stopped waiting.
                let _ = done.send(());
                return true;
            }
        }
        false
    }

    // ---- bandwidth ------------------------------------------------------------------------------------------

    /// Takes the latest bandwidth the bot asks for and plans the bitrate for it.
    fn bandwidth_changed(&mut self) {
        self.requested = *self.bandwidth.borrow_and_update();
        self.replan();
    }

    /// Recomputes the bitrate from the bandwidth in force and applies it. A bandwidth below what voice needs ends
    /// the playback in progress.
    fn replan(&mut self) {
        self.plan = plan_bitrate(self.requested, self.server_max, self.transport, FRAME_10MS);
        match self.plan {
            Ok(rate) => {
                if self.applied != Some(rate) {
                    match self.session.set_encoder_bitrate(Bitrate::Bits(rate)) {
                        Ok(()) => self.applied = Some(rate),
                        Err(error) => warn!(?error, rate, "the Opus bitrate was not applied"),
                    }
                }
            }
            Err(low) => {
                debug!(
                    available = low.available,
                    needed = low.needed,
                    "bandwidth too low for voice"
                );
                if let Some(active) = self.active.take() {
                    self.finish(&active, PlaybackEnd::BandwidthTooLow, true);
                }
            }
        }
    }

    // ---- crypto ---------------------------------------------------------------------------------------------

    /// Applies a `CryptSetup` of the server and wipes `message`: it carries key material and is dropped by the caller.
    fn crypt_setup(&mut self, message: &mut mumble_client::message::SecretCryptSetup) {
        let applied = self.session.apply_crypt_setup_update(message);
        message.zeroize();
        match applied {
            // The server asked for the decrypt IV: the reply goes out on the control lane, whose only producer is
            // the actor.
            Ok(CryptSetupUpdate::UnexpectedShape) => {
                let reply = build_decrypt_iv_reply(self.session.crypt_state());
                self.send_crypt_setup(Box::new(reply), "the decrypt IV reply was not queued");
            }
            Ok(_) => {}
            Err(error) => warn!(?error, "a CryptSetup of the server was not applied"),
        }
        self.publish_crypt();
    }

    /// Hands a `CryptSetup` to the actor for the control lane; one that does not fit is wiped where it is recovered.
    fn send_crypt_setup(&self, message: Box<mumble_client::mumble_proto::tcp::CryptSetup>, not_queued: &str) {
        if let Err(error) = self.to_actor.try_send(VoiceToActor::SendCryptSetup(message)) {
            warn!("{not_queued}");
            let VoiceToActor::SendCryptSetup(mut message) = error.into_inner();
            message.zeroize();
        }
    }

    /// Publishes the crypt counters for the TCP pings.
    fn publish_crypt(&self) {
        self.crypt.store(PingStats::from(self.session.crypt_state()));
    }

    // ---- transport ------------------------------------------------------------------------------------------

    /// One tick of the actor's keep-alive clock: sends one UDP ping, whichever route voice is on, and tells the policy
    /// that it was attempted.
    ///
    /// The policy's plan also has a `tunnel` flag, a ping through the TCP tunnel for clients that play incoming
    /// voice. It is not read: the bot sends no tunnelled ping, as the official client does not (ADR-0014 D11, ADR-0052
    /// D-10 as amended). A tunnelled message makes Murmur send this client's voice over TCP, which a bot that plays
    /// does with its first tunnelled frame.
    fn ping_tick(&mut self) {
        let Some(udp) = self.udp.as_mut() else {
            return;
        };
        let now = Instant::now();
        if !udp.policy.ping_plan().udp {
            return;
        }
        let timestamp = udp.clock.next(now);
        self.datagram_out.clear();
        match self.session.encode_ping_into(timestamp, &mut self.datagram_out) {
            Ok(()) => {
                if let Err(error) = udp.path.try_send(&self.datagram_out) {
                    debug!(%error, "a UDP ping was not sent");
                }
                // An attempt counts, whatever the send result: a route that vanished is a loss to detect.
                udp.policy.on_udp_ping_sent();
            }
            // The session is never legacy here, so this does not happen; a ping that was not sent is not counted.
            Err(error) => warn!(?error, "a UDP ping could not be encoded"),
        }
    }

    /// The pong of a keep-alive ping arrived with the server's count of the bot's datagrams that decrypted: applies the
    /// loss and return rule.
    fn tcp_pong(&mut self, remote_good: u32) {
        let Some(udp) = self.udp.as_mut() else {
            return;
        };
        let local_good = self.session.crypt_state().good();
        if let Some(change) = udp.policy.on_tcp_pong(remote_good, local_good, Instant::now()) {
            self.switched(change);
        }
    }

    /// Voice moved as `change` says: follows the route, keeps the in-memory mark of a broken UDP as the policy asks,
    /// and recomputes the bitrate for the new overhead.
    fn switched(&mut self, change: TransportChange) {
        self.transport = match change {
            TransportChange::FellBack { .. } => VoiceTransport::Tunnel,
            TransportChange::Recovered => VoiceTransport::Udp,
        };
        if let Some(udp) = &self.udp
            && let Some(broken) = change.memory_update()
        {
            udp.known_broken.store(broken, Ordering::Relaxed);
        }
        match change {
            TransportChange::FellBack { cause, remember } => {
                info!(
                    ?cause,
                    remember, "UDP stopped working: voice goes through the TCP tunnel"
                );
            }
            TransportChange::Recovered => info!("UDP works again: voice goes over UDP"),
        }
        self.replan();
    }

    /// Handles the result of waiting for a datagram.
    fn datagram(&mut self, received: io::Result<usize>) {
        let len = match received {
            Ok(len) => {
                if let Some(udp) = self.udp.as_mut() {
                    udp.errored = false;
                }
                len
            }
            // A one-shot report of an ICMP message about an earlier datagram (a refusal, a prohibition by a firewall,
            // an unreachable host). The socket keeps working: the policy finds out about a path that is really
            // gone by the missing pongs. Receiving goes on at once; only an error that follows an error, with no
            // datagram in between, waits for the back-off.
            Err(error) => {
                debug!(%error, "the UDP socket reported an error; receiving goes on");
                if let Some(udp) = self.udp.as_mut() {
                    if udp.errored {
                        udp.retry_at = Some(Instant::now() + RECV_ERROR_BACKOFF);
                    }
                    udp.errored = true;
                }
                return;
            }
        };
        let now = Instant::now();
        let Some(udp) = self.udp.as_mut() else {
            return;
        };
        let mut rtt = None;
        // The event borrows the session's plaintext buffer; it ends with this block, before the counters are read.
        // The resync rule reads the result first: a datagram that decrypted counts as good, a rejected one as a
        // failure, and one dropped before decryption (too short, too long) as neither.
        let result = self.session.decode_packet_raw_ref(&udp.rx[..len]);
        let resync_due = udp.resync.observe_datagram(&result, now);
        if let Ok(event) = result {
            if let RawVoiceEventRef::Ping { timestamp } = event {
                rtt = udp.clock.pong(timestamp, now);
            } else if let Some(raw) = &self.raw {
                raw.sink.deliver_ref(event);
            }
        }
        if resync_due {
            debug!("datagrams do not decrypt: asking the server to resynchronise");
            self.send_crypt_setup(Box::new(build_resync_request()), "the resync request was not queued");
        }
        self.publish_crypt();
        if let Some(rtt) = rtt
            && let Some(udp) = self.udp.as_mut()
        {
            udp.rtt.push(rtt.as_secs_f64() * 1000.0);
            self.stats.set_udp_rtt(&udp.rtt);
        }
    }

    /// Handles a packet from the TCP tunnel: plaintext, so it is parsed and never decrypted, which leaves the crypt
    /// state and its counters alone. Only audio is of use; a tunnelled ping is ignored, as the official client does.
    fn tunnel(&mut self, packet: &Bytes) {
        let Some(raw) = &self.raw else {
            return;
        };
        match self.session.decode_tunnel_packet_raw_ref(packet) {
            Ok(event) => {
                raw.sink.deliver_ref(event);
            }
            Err(error) => debug!(?error, len = packet.len(), "a tunnelled voice packet was not usable"),
        }
    }

    // ---- playback -------------------------------------------------------------------------------------------

    fn play(&mut self, request: PlayRequest) {
        let PlayRequest { source, gain, reply } = request;
        if let Err(low) = self.plan {
            let reason = VoiceUnavailable::BandwidthTooLow {
                available: low.available,
                needed: low.needed,
            };
            // The caller may have stopped waiting.
            let _ = reply.send(Err(PlayError::VoiceUnavailable(reason)));
            return;
        }
        let shared = Arc::new(PlaybackShared::new(gain));
        let (end_tx, end_rx) = watch::channel(None);
        // The reply goes first: a caller that dropped the future leaves the playback in progress untouched, so the
        // command has either its whole effect or none.
        if reply.send(Ok(Playback::new(Arc::clone(&shared), end_rx))).is_err() {
            return;
        }
        if let Some(previous) = self.active.take() {
            // The new playback continues the same talk spurt: no terminator in between.
            self.finish(&previous, PlaybackEnd::Replaced, false);
        }
        let source = source::spawn(source, self.channels);
        self.active = Some(Active {
            shared,
            end: EndGuard::new(end_tx),
            source,
            head: None,
            pacer: None,
            empty_ticks: 0,
        });
    }

    /// The source delivered its first item: the schedule starts now.
    fn prime(&mut self, item: Option<SourceItem>) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        active.head = Some(item.unwrap_or_else(|| {
            SourceItem::End(Some(Arc::new(io::Error::other("the source task ended unexpectedly"))))
        }));
        active.pacer = Some(Pacer::new(Instant::now()));
    }

    fn stop(&mut self) {
        if let Some(active) = self.active.take() {
            self.finish(&active, PlaybackEnd::Stopped, true);
        }
    }

    fn close(&mut self) {
        if let Some(active) = self.active.take() {
            self.finish(&active, PlaybackEnd::Shutdown, true);
        }
    }

    /// Ends `active` with `end`, after a terminator when audio was sent and `terminator` is set.
    fn finish(&mut self, active: &Active, end: PlaybackEnd, terminator: bool) {
        if terminator && active.pacer.is_some() {
            self.terminate();
        }
        active.end.finish(end);
    }

    /// One tick of the playback in progress.
    fn tick(&mut self) {
        let now = Instant::now();
        let Some(mut active) = self.active.take() else {
            return;
        };
        match self.step(&mut active, now) {
            Step::Continue => self.active = Some(active),
            Step::End(end) => active.end.finish(end),
        }
    }

    fn step(&mut self, active: &mut Active, now: Instant) -> Step {
        let item = match active.head.take() {
            Some(item) => Ok(item),
            None => active.source.filled.try_recv(),
        };
        match item {
            Ok(SourceItem::Frame(mut samples)) => {
                active.empty_ticks = 0;
                active.shared.gain().apply(&mut samples);
                let sent = self.send(&samples, false);
                // The pool has room for every buffer; a failure only means the source is gone.
                let _ = active.source.recycle.try_send(samples);
                match sent {
                    Sent::Queued => {
                        active.shared.add_frame_sent();
                        self.stats.add_voice_frames_sent(1);
                    }
                    Sent::Dropped => self.stats.add_voice_frames_dropped(1),
                    Sent::Gone => return Step::End(PlaybackEnd::Disconnected),
                    Sent::Failed(error) => return Step::End(PlaybackEnd::SourceError(Arc::new(error))),
                }
            }
            Ok(SourceItem::End(error)) => {
                self.terminate();
                return Step::End(error.map_or(PlaybackEnd::SourceEnded, PlaybackEnd::SourceError));
            }
            Err(mpsc::error::TryRecvError::Empty) => {
                self.stats.add_voice_underrun();
                active.empty_ticks = active.empty_ticks.saturating_add(1);
                if active.empty_ticks == UNDERRUN_TICKS {
                    self.terminate();
                } else {
                    self.frames.skip(1);
                }
            }
            Err(mpsc::error::TryRecvError::Disconnected) => {
                let error = io::Error::other("the source task ended unexpectedly");
                return Step::End(PlaybackEnd::SourceError(Arc::new(error)));
            }
        }
        if let Some(pacer) = active.pacer.as_mut() {
            let missed = pacer.complete(now);
            if missed > 0 {
                debug!(
                    missed,
                    total = pacer.skipped_ticks(),
                    "the voice task woke late; the schedule restarts"
                );
                self.frames.skip(missed);
            }
        }
        Step::Continue
    }

    // ---- sending --------------------------------------------------------------------------------------------

    /// Sends one terminator: a frame of encoded silence that ends the talk spurt.
    fn terminate(&mut self) {
        let silence = std::mem::take(&mut self.silence);
        let sent = self.send(&silence, true);
        self.silence = silence;
        if let Sent::Failed(error) = sent {
            warn!(%error, "the terminator was not encoded");
        }
    }

    /// Encodes `pcm` and sends it over the transport voice is on.
    fn send(&mut self, pcm: &[i16], terminator: bool) -> Sent {
        let number = self.frames.take();
        if self.transport == VoiceTransport::Udp
            && let Some(udp) = &self.udp
        {
            self.datagram_out.clear();
            let encoded =
                self.session
                    .encode_audio_frame_into(pcm, TARGET_NORMAL, number, terminator, &mut self.datagram_out);
            return match encoded {
                Ok(()) => match udp.path.try_send(&self.datagram_out) {
                    Ok(()) => Sent::Queued,
                    Err(error) => {
                        debug!(%error, "a voice datagram was not sent");
                        Sent::Dropped
                    }
                },
                Err(error) => Sent::Failed(io::Error::other(format!("the frame could not be encoded: {error}"))),
            };
        }
        // After the previous packet was split off, the buffer is reclaimed once the writer has dropped it, so a
        // steady stream allocates only when the writer holds on to many packets.
        self.out.reserve(MAX_UDP_PACKET_SIZE);
        if let Err(error) =
            self.session
                .encode_tunnel_audio_frame_into(pcm, TARGET_NORMAL, number, terminator, &mut self.out)
        {
            self.out.clear();
            return Sent::Failed(io::Error::other(format!("the frame could not be encoded: {error}")));
        }
        let packet = self.out.split().freeze();
        match self.lane.try_send(VoiceJob::Tunnel(packet)) {
            Ok(()) => Sent::Queued,
            Err(mpsc::error::TrySendError::Full(_)) => Sent::Dropped,
            Err(mpsc::error::TrySendError::Closed(_)) => Sent::Gone,
        }
    }
}

/// The bitrate planner's name for a route.
fn transport_of(route: VoiceRoute) -> VoiceTransport {
    match route {
        VoiceRoute::Udp => VoiceTransport::Udp,
        VoiceRoute::Tunnel => VoiceTransport::Tunnel,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::pin::Pin;
    use std::sync::Mutex;
    use std::task::{Context, Poll};
    use std::time::Duration;

    use mumble_client::codec::{Channels, Decoder, packet_channels};
    use mumble_client::message::SecretCryptSetup;
    use mumble_client::mumble_proto::tcp::CryptSetup;
    use mumble_client::mumble_proto::udp::Audio;
    use mumble_client::udp::{self, UdpMessage};
    use mumble_client::voice_crypto::VoiceCryptState;
    use tokio::io::{AsyncRead, AsyncWriteExt, DuplexStream, ReadBuf};
    use tokio::task::JoinHandle;
    use tokio::time::{advance, sleep, timeout};

    use super::*;
    use crate::config::AudioChannels;
    use crate::test_alloc::allocations_in;
    use crate::voice::VoicePackets;
    use crate::voice::receive_tests::{KNOWN, STRANGER, relayed, state_with};
    use crate::voice::udp_tests::{CLIENT_NONCE, KEY, SERVER_NONCE};
    use crate::voice::{ConnectionVoice, Gain, VoiceLink, start};

    /// What the voice task put on the lane, with the virtual time of each packet.
    type Heard = Arc<Mutex<Vec<(Instant, Audio)>>>;

    struct Rig {
        commands: mpsc::Sender<VoiceCommand>,
        /// The bandwidth the bot asks for, as the actor sets it.
        bandwidth: watch::Sender<u32>,
        from_task: mpsc::Receiver<VoiceToActor>,
        heard: Heard,
        stats: Arc<StatsAtomics>,
        task: JoinHandle<()>,
        collector: JoinHandle<()>,
        channels: usize,
    }

    fn crypt_setup() -> SecretCryptSetup {
        CryptSetup {
            key: Some(vec![1; 16]),
            client_nonce: Some(vec![2; 16]),
            server_nonce: Some(vec![3; 16]),
        }
        .into()
    }

    /// A voice task over an in-memory lane that a collector drains, unless `lane_capacity` says to leave it.
    fn rig_with(channels: AudioChannels, requested: u32, server: Option<u32>, lane_capacity: Option<usize>) -> Rig {
        let stats = Arc::new(StatsAtomics::default());
        let (lane, mut lane_rx) = mpsc::channel(lane_capacity.unwrap_or(64));
        let setup = crypt_setup();
        let bandwidth = watch::channel(requested).0;
        let (link, task) = start(
            channels,
            ConnectionVoice {
                bandwidth: &bandwidth,
                server_bandwidth: server,
                crypt_setup: Some(&setup),
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            lane,
            Arc::clone(&stats),
            Arc::default(),
        );
        let VoiceLink::Running {
            commands, from_task, ..
        } = link
        else {
            panic!("voice is unavailable");
        };
        let heard: Heard = Arc::default();
        let sink = Arc::clone(&heard);
        let collector = if lane_capacity.is_some() {
            // Keeps the lane's receiver alive without reading it.
            tokio::spawn(async move {
                let _held = lane_rx;
                pending::<()>().await;
            })
        } else {
            tokio::spawn(async move {
                while let Some(VoiceJob::Tunnel(packet)) = lane_rx.recv().await {
                    let Ok(UdpMessage::Audio(audio)) = udp::decode(&packet) else {
                        panic!("not a plaintext audio packet");
                    };
                    sink.lock().unwrap().push((Instant::now(), audio));
                }
            })
        };
        Rig {
            commands,
            bandwidth,
            from_task,
            heard,
            stats,
            task: tokio::spawn(task.expect("a voice task").run()),
            collector,
            channels: match channels {
                AudioChannels::Mono => 1,
                AudioChannels::Stereo => 2,
            },
        }
    }

    fn rig() -> Rig {
        rig_with(AudioChannels::Mono, 72_000, None, None)
    }

    impl Rig {
        async fn play(&self, source: impl AsyncRead + Send + Unpin + 'static, gain: Gain) -> Playback {
            self.try_play(source, gain).await.expect("playback starts")
        }

        async fn try_play(
            &self,
            source: impl AsyncRead + Send + Unpin + 'static,
            gain: Gain,
        ) -> Result<Playback, PlayError> {
            let (reply, answer) = tokio::sync::oneshot::channel();
            let request = PlayRequest {
                source: Box::new(source),
                gain,
                reply,
            };
            self.commands.send(VoiceCommand::Play(Box::new(request))).await.unwrap();
            answer.await.unwrap()
        }

        fn audio(&self) -> Vec<Audio> {
            self.heard
                .lock()
                .unwrap()
                .iter()
                .map(|(_, audio)| audio.clone())
                .collect()
        }

        fn times(&self) -> Vec<Instant> {
            self.heard.lock().unwrap().iter().map(|(at, _)| *at).collect()
        }

        /// The numbers of the frames heard, terminators included.
        fn numbers(&self) -> Vec<u64> {
            self.audio().iter().map(|audio| audio.frame_number).collect()
        }

        /// The terminator flags of the frames heard, as a string of `a` (audio) and `T` (terminator).
        fn shape(&self) -> String {
            self.audio()
                .iter()
                .map(|audio| if audio.is_terminator { 'T' } else { 'a' })
                .collect()
        }

        async fn stop(self) {
            drop(self.commands);
            timeout(Duration::from_secs(5), self.task).await.unwrap().unwrap();
            self.collector.abort();
        }
    }

    /// `frames` frames of a tone, `channels` interleaved; the right channel is a different tone.
    fn tone(frames: usize, channels: usize, amplitude: f64) -> Vec<u8> {
        let mut bytes = Vec::new();
        for n in 0..frames * FRAME_SAMPLES {
            for channel in 0..channels {
                let hz = if channel == 0 { 440.0 } else { 660.0 };
                #[expect(clippy::cast_precision_loss, reason = "test sample indexes are small")]
                let phase = (n as f64) * hz * std::f64::consts::TAU / 48_000.0;
                #[expect(clippy::cast_possible_truncation, reason = "the amplitude is below the i16 range")]
                let sample = (phase.sin() * amplitude) as i16;
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
        }
        bytes
    }

    fn decode(channels: u8, packets: &[Audio]) -> Vec<Vec<i16>> {
        let layout = if channels == 2 {
            Channels::Stereo
        } else {
            Channels::Mono
        };
        let mut decoder = Decoder::new(layout, 48_000).unwrap();
        packets
            .iter()
            .map(|audio| {
                let mut out = vec![0_i16; FRAME_SAMPLES * usize::from(channels)];
                let samples = decoder.decode_i16(&audio.opus_data, &mut out, false).unwrap();
                out.truncate(samples * usize::from(channels));
                out
            })
            .collect()
    }

    fn rms(samples: &[i16]) -> f64 {
        let sum: f64 = samples.iter().map(|&s| f64::from(s).powi(2)).sum();
        #[expect(clippy::cast_precision_loss, reason = "test sample counts are small")]
        let len = samples.len().max(1) as f64;
        (sum / len).sqrt()
    }

    async fn ended(playback: &mut Playback) -> PlaybackEnd {
        timeout(Duration::from_mins(5), playback.finished())
            .await
            .expect("the playback ends")
    }

    /// A source that never ends and is fed by the test.
    fn live_source() -> (DuplexStream, DuplexStream) {
        // The pipe holds more than any test writes, so a write never blocks.
        tokio::io::duplex(1 << 20)
    }

    // ---- pacing and framing ---------------------------------------------------------------------------------

    #[tokio::test(start_paused = true)]
    async fn frames_follow_every_20ms_with_frame_numbers_in_steps_of_two() {
        let rig = rig();
        let start = Instant::now();
        let mut playback = rig.play(Cursor::new(tone(50, 1, 8000.0)), Gain::UNITY).await;
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::SourceEnded));
        // 50 audio frames and the terminator.
        let expected: Vec<u64> = (0..=50).map(|n| n * 2).collect();
        assert_eq!(rig.numbers(), expected);
        assert_eq!(rig.shape(), format!("{}T", "a".repeat(50)));
        let times = rig.times();
        assert_eq!(
            times[0], start,
            "the first frame goes out as soon as the source delivered it"
        );
        for pair in times.windows(2) {
            assert_eq!(pair[1] - pair[0], Duration::from_millis(20));
        }
        assert_eq!(playback.frames_sent(), 50, "terminators are not counted");
        assert_eq!(playback.position(), Duration::from_secs(1));
        let stats = rig.stats.snapshot();
        assert_eq!((stats.voice_frames_sent, stats.voice_frames_dropped), (50, 0));
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn terminator_at_end_of_source_with_padding() {
        let rig = rig();
        // A frame and a half: the second frame is padded.
        let mut bytes = tone(1, 1, 8000.0);
        bytes.extend_from_slice(&tone(1, 1, 8000.0)[..FRAME_SAMPLES]);
        let mut playback = rig.play(Cursor::new(bytes), Gain::UNITY).await;
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::SourceEnded));
        assert_eq!(rig.shape(), "aaT");
        assert_eq!(rig.numbers(), [0, 2, 4]);
        assert_eq!(playback.frames_sent(), 2);
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_empty_source_ends_without_audio() {
        let rig = rig();
        let mut playback = rig.play(Cursor::new(Vec::new()), Gain::UNITY).await;
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::SourceEnded));
        assert_eq!(
            rig.shape(),
            "T",
            "only the terminator: nothing was said, and the others are told so"
        );
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_playback_waits_for_its_first_frame_without_counting_underruns() {
        let rig = rig();
        let (mut writer, reader) = live_source();
        let mut playback = rig.play(reader, Gain::UNITY).await;
        sleep(Duration::from_secs(2)).await;
        assert!(rig.audio().is_empty());
        assert_eq!(rig.stats.snapshot().voice_underruns, 0);
        let written_at = Instant::now();
        writer.write_all(&tone(2, 1, 8000.0)).await.unwrap();
        drop(writer);
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::SourceEnded));
        assert_eq!(rig.numbers(), [0, 2, 4], "the schedule starts with the first frame");
        assert_eq!(rig.times()[0], written_at);
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn underrun_sends_one_terminator_then_resumes() {
        let rig = rig();
        let (mut writer, reader) = live_source();
        let mut playback = rig.play(reader, Gain::UNITY).await;
        writer.write_all(&tone(3, 1, 8000.0)).await.unwrap();
        sleep(Duration::from_millis(500)).await;
        // Three frames, then five empty ticks, then one terminator, however long the pause lasts.
        assert_eq!(rig.shape(), "aaaT");
        let underruns = rig.stats.snapshot().voice_underruns;
        assert!(underruns >= 20, "every empty tick counts: {underruns}");
        writer.write_all(&tone(2, 1, 8000.0)).await.unwrap();
        drop(writer);
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::SourceEnded));
        assert_eq!(rig.shape(), "aaaTaaT");
        let numbers = rig.numbers();
        assert!(
            numbers.windows(2).all(|pair| pair[0] < pair[1]),
            "monotonic: {numbers:?}"
        );
        // The pause shows as a gap that receivers can see: ticks 4 to 8 are numbers 6 to 14, the terminator is 14.
        assert_eq!(&numbers[..4], [0, 2, 4, 14]);
        assert!(
            numbers[4] >= 14 + 2 * 15,
            "the quiet ticks advance the numbers: {numbers:?}"
        );
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn stop_sends_terminator_and_ends_stopped() {
        let rig = rig();
        let (mut writer, reader) = live_source();
        let mut playback = rig.play(reader, Gain::UNITY).await;
        writer.write_all(&tone(10, 1, 8000.0)).await.unwrap();
        sleep(Duration::from_millis(70)).await;
        playback.stop();
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::Stopped));
        let shape = rig.shape();
        assert!(shape.ends_with("aT") && shape.matches('T').count() == 1, "{shape}");
        // Nothing follows, although the source still has frames.
        let heard = rig.audio().len();
        sleep(Duration::from_secs(1)).await;
        assert_eq!(rig.audio().len(), heard);
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn stop_before_the_first_frame_ends_without_a_terminator() {
        let rig = rig();
        let (_writer, reader) = live_source();
        let mut playback = rig.play(reader, Gain::UNITY).await;
        playback.stop();
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::Stopped));
        assert!(rig.audio().is_empty());
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn second_play_replaces_first() {
        let rig = rig();
        let (mut first_writer, first_reader) = live_source();
        let mut first = rig.play(first_reader, Gain::UNITY).await;
        first_writer.write_all(&tone(100, 1, 8000.0)).await.unwrap();
        sleep(Duration::from_millis(100)).await;
        let before = rig.audio().len();
        assert!(before >= 5);
        let mut second = rig.play(Cursor::new(tone(5, 1, 8000.0)), Gain::UNITY).await;
        assert!(matches!(ended(&mut first).await, PlaybackEnd::Replaced));
        assert!(matches!(ended(&mut second).await, PlaybackEnd::SourceEnded));
        let shape = rig.shape();
        assert_eq!(
            shape.matches('T').count(),
            1,
            "the replaced playback sends no terminator: {shape}"
        );
        assert!(shape.ends_with("aaaaaT"));
        // The frame numbers of the connection go on.
        let numbers = rig.numbers();
        assert!(numbers.windows(2).all(|pair| pair[0] < pair[1]), "{numbers:?}");
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn frame_numbers_are_monotonic_across_playbacks_of_a_connection() {
        let rig = rig();
        let mut one = rig.play(Cursor::new(tone(3, 1, 8000.0)), Gain::UNITY).await;
        ended(&mut one).await;
        sleep(Duration::from_secs(5)).await;
        let mut two = rig.play(Cursor::new(tone(3, 1, 8000.0)), Gain::UNITY).await;
        ended(&mut two).await;
        assert_eq!(rig.numbers(), [0, 2, 4, 6, 8, 10, 12, 14]);
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn pacer_resyncs_after_100ms_stall() {
        let rig = rig();
        let mut playback = rig.play(Cursor::new(tone(30, 1, 8000.0)), Gain::UNITY).await;
        // The first frame goes out at once; the clock then jumps 150 ms, 130 ms past the next deadline.
        sleep(Duration::from_millis(5)).await;
        advance(Duration::from_millis(145)).await;
        ended(&mut playback).await;
        let numbers = rig.numbers();
        // Frame 1 is late by 130 ms: six whole ticks were missed, so the numbers jump by twelve.
        assert_eq!(&numbers[..3], [0, 2, 16]);
        assert!(numbers.windows(2).all(|pair| pair[0] < pair[1]));
        // After the resynchronisation the 20 ms cadence holds.
        let times = rig.times();
        for pair in times[2..].windows(2) {
            assert_eq!(pair[1] - pair[0], Duration::from_millis(20));
        }
        rig.stop().await;
    }

    // ---- ends of a playback ---------------------------------------------------------------------------------

    /// Yields `data`, then fails.
    struct Failing(Cursor<Vec<u8>>);

    impl AsyncRead for Failing {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            let before = buf.filled().len();
            let result = Pin::new(&mut self.0).poll_read(cx, buf);
            if matches!(result, Poll::Ready(Ok(()))) && buf.filled().len() == before {
                return Poll::Ready(Err(io::Error::other("the pipe broke")));
            }
            result
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_source_ends_after_the_frames_it_delivered() {
        let rig = rig();
        let mut playback = rig.play(Failing(Cursor::new(tone(3, 1, 8000.0))), Gain::UNITY).await;
        match ended(&mut playback).await {
            PlaybackEnd::SourceError(error) => assert_eq!(error.to_string(), "the pipe broke"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            rig.shape(),
            "aaaT",
            "the delivered audio is played and a terminator closes it"
        );
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn close_ends_playback_with_shutdown_after_a_terminator() {
        let rig = rig();
        let (mut writer, reader) = live_source();
        let mut playback = rig.play(reader, Gain::UNITY).await;
        writer.write_all(&tone(10, 1, 8000.0)).await.unwrap();
        sleep(Duration::from_millis(50)).await;
        let (done, acknowledged) = tokio::sync::oneshot::channel();
        rig.commands.send(VoiceCommand::Close { done }).await.unwrap();
        acknowledged.await.unwrap();
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::Shutdown));
        let shape = rig.shape();
        assert!(shape.ends_with("aT"), "{shape}");
        timeout(Duration::from_secs(5), rig.task).await.unwrap().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_command_channel_still_takes_a_crypt_setup_and_close() {
        let setup = crypt_setup();
        let (lane, _lane_rx) = mpsc::channel(4);
        let (link, task) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &watch::channel(72_000).0,
                server_bandwidth: None,
                crypt_setup: Some(&setup),
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            lane,
            Arc::default(),
            Arc::default(),
        );
        // The task is never run, so nothing drains the channel.
        let mut task = task.expect("a voice task");
        for _ in 0..40 {
            link.notify(VoiceCommand::PingTick);
        }
        link.notify_control(VoiceCommand::CryptSetup(Box::new(setup.clone())));
        link.close(Instant::now() + Duration::from_secs(1)).await;
        let mut kinds = Vec::new();
        while let Ok(command) = task.commands.try_recv() {
            kinds.push(match command {
                VoiceCommand::PingTick => "tick",
                VoiceCommand::CryptSetup(_) => "crypt",
                VoiceCommand::Close { .. } => "close",
                other => panic!("{other:?}"),
            });
        }
        assert_eq!(
            kinds.iter().filter(|kind| **kind == "tick").count(),
            14,
            "the hot path leaves the reserve free"
        );
        assert_eq!(&kinds[14..], ["crypt", "close"], "{kinds:?}");
    }

    /// A link whose task never runs, with its command channel full: 14 ticks and two crypt setups.
    fn full_link() -> (VoiceLink, VoiceTask) {
        let setup = crypt_setup();
        let (lane, _lane_rx) = mpsc::channel(4);
        let (link, task) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &watch::channel(72_000).0,
                server_bandwidth: None,
                crypt_setup: Some(&setup),
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            lane,
            Arc::default(),
            Arc::default(),
        );
        for _ in 0..40 {
            link.notify(VoiceCommand::PingTick);
        }
        for _ in 0..4 {
            link.notify_control(VoiceCommand::CryptSetup(Box::new(setup.clone())));
        }
        (link, task.expect("a voice task"))
    }

    /// Handles what `task` wakes for, as [`VoiceTask::run`] does, until the bandwidth wakes it.
    async fn until_the_bandwidth_wakes(task: &mut VoiceTask) {
        loop {
            match task.wait().await {
                Wake::Command(Some(command)) => {
                    task.command(command);
                }
                Wake::Bandwidth(Ok(())) => return task.bandwidth_changed(),
                _ => panic!("another wake"),
            }
        }
    }

    /// A bandwidth change reaches a voice task whose command channel is full down to the reserve: it does not travel
    /// through that channel.
    #[tokio::test(start_paused = true)]
    async fn set_bandwidth_reaches_a_voice_task_whose_queue_is_full() {
        let setup = crypt_setup();
        let bandwidth = watch::channel(72_000).0;
        let (lane, _lane_rx) = mpsc::channel(4);
        let (link, task) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &bandwidth,
                server_bandwidth: None,
                crypt_setup: Some(&setup),
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            lane,
            Arc::default(),
            Arc::default(),
        );
        let mut task = task.expect("a voice task");
        for _ in 0..40 {
            link.notify(VoiceCommand::PingTick);
        }
        assert_eq!(
            link_capacity(&link),
            super::super::CONTROL_RESERVE,
            "the queue is full down to the reserve"
        );
        bandwidth.send_replace(30_000);
        assert_eq!(task.requested, 72_000);
        until_the_bandwidth_wakes(&mut task).await;
        assert_eq!(task.requested, 30_000);
        assert!(task.plan.is_ok_and(|rate| rate < 11_000), "{:?}", task.plan);
    }

    /// Changes made while nothing reads coalesce to the last value: one wake, no queue.
    #[tokio::test(start_paused = true)]
    async fn bandwidth_changes_coalesce_to_the_last_value() {
        let setup = crypt_setup();
        let bandwidth = watch::channel(72_000).0;
        let (lane, _lane_rx) = mpsc::channel(4);
        let (_link, task) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &bandwidth,
                server_bandwidth: None,
                crypt_setup: Some(&setup),
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            lane,
            Arc::default(),
            Arc::default(),
        );
        let mut task = task.expect("a voice task");
        for bits in [60_000, 50_000, 40_000, 30_000] {
            bandwidth.send_replace(bits);
        }
        until_the_bandwidth_wakes(&mut task).await;
        assert_eq!(task.requested, 30_000);
        // Nothing else is pending: the next wake is a timeout, not a second change.
        let again = timeout(Duration::from_secs(1), task.wait()).await;
        assert!(again.is_err());
    }

    /// A task that starts after the value was set begins with it, not with the configured one.
    #[tokio::test(start_paused = true)]
    async fn a_task_starts_with_the_latest_bandwidth() {
        let rig = rig_with(AudioChannels::Mono, 72_000, None, None);
        rig.bandwidth.send_replace(20_000);
        let setup = crypt_setup();
        let (lane, _lane_rx) = mpsc::channel(4);
        let (_link, task) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &rig.bandwidth,
                server_bandwidth: None,
                crypt_setup: Some(&setup),
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            lane,
            Arc::default(),
            Arc::default(),
        );
        assert_eq!(task.expect("a voice task").requested, 20_000);
        rig.stop().await;
    }

    fn link_capacity(link: &VoiceLink) -> usize {
        match link {
            VoiceLink::Running { commands, .. } => commands.capacity(),
            VoiceLink::Unavailable(_) => panic!("voice is unavailable"),
        }
    }

    /// The `CryptSetup` a task is given is wiped once it is applied, and the key material it carried is in force.
    #[tokio::test(start_paused = true)]
    async fn a_forwarded_crypt_setup_is_wiped_after_it_is_applied() {
        let (_link, mut task) = full_link();
        let before = task.session.crypt_state().encrypt_iv();
        // A server nonce update: the shape the session applies.
        let mut update = SecretCryptSetup::from(CryptSetup {
            server_nonce: Some(vec![9; 16]),
            ..CryptSetup::default()
        });
        task.crypt_setup(&mut update);
        assert_eq!(update, SecretCryptSetup::default(), "nothing of the update is left");
        // A full setup, with the key.
        let mut setup = crypt_setup();
        task.crypt_setup(&mut setup);
        assert_eq!(
            setup,
            SecretCryptSetup::default(),
            "nothing of the key material is left"
        );
        assert_ne!(task.session.crypt_state().encrypt_iv(), [0; 16], "{before:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn close_waits_for_a_slot_of_a_completely_full_channel() {
        let (link, mut task) = full_link();
        let deadline = Instant::now() + Duration::from_secs(1);
        // A slot frees up halfway to the deadline.
        let freeing = async {
            sleep(Duration::from_millis(500)).await;
            assert!(task.commands.try_recv().is_ok());
        };
        tokio::join!(link.close(deadline), freeing);
        let mut last = None;
        while let Ok(command) = task.commands.try_recv() {
            last = Some(command);
        }
        assert!(matches!(last, Some(VoiceCommand::Close { .. })), "{last:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn close_gives_up_at_the_deadline_when_no_slot_frees_up() {
        let (link, mut task) = full_link();
        let deadline = Instant::now() + Duration::from_secs(1);
        link.close(deadline).await;
        assert_eq!(
            Instant::now(),
            deadline,
            "the wait for a slot lasted until the deadline"
        );
        while let Ok(command) = task.commands.try_recv() {
            assert!(
                !matches!(command, VoiceCommand::Close { .. }),
                "no close after the deadline"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_waits_until_the_deadline_it_is_given_and_no_longer() {
        let setup = crypt_setup();
        let (lane, _lane_rx) = mpsc::channel(4);
        let (link, _task) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &watch::channel(72_000).0,
                server_bandwidth: None,
                crypt_setup: Some(&setup),
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            lane,
            Arc::default(),
            Arc::default(),
        );
        // The task never runs, so the acknowledgement never comes.
        let deadline = Instant::now() + Duration::from_secs(2);
        sleep(Duration::from_millis(1500)).await;
        link.close(deadline).await;
        assert_eq!(
            Instant::now(),
            deadline,
            "the time already spent counts against the wait"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn aborting_the_task_reports_disconnected() {
        let rig = rig();
        let (_writer, reader) = live_source();
        let mut playback = rig.play(reader, Gain::UNITY).await;
        rig.task.abort();
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::Disconnected));
    }

    #[tokio::test(start_paused = true)]
    async fn a_closed_lane_ends_the_playback_disconnected() {
        let stats = Arc::new(StatsAtomics::default());
        let (lane, lane_rx) = mpsc::channel(4);
        let setup = crypt_setup();
        let (link, task) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &watch::channel(72_000).0,
                server_bandwidth: None,
                crypt_setup: Some(&setup),
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            lane,
            stats,
            Arc::default(),
        );
        let VoiceLink::Running { commands, .. } = link else {
            panic!("voice is unavailable");
        };
        tokio::spawn(task.unwrap().run());
        drop(lane_rx);
        let (reply, answer) = tokio::sync::oneshot::channel();
        let request = PlayRequest {
            source: Box::new(Cursor::new(tone(5, 1, 8000.0))),
            gain: Gain::UNITY,
            reply,
        };
        commands.send(VoiceCommand::Play(Box::new(request))).await.unwrap();
        let mut playback = answer.await.unwrap().unwrap();
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::Disconnected));
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_lane_drops_frames_and_counts_them() {
        // Nobody drains the lane of capacity two: the first two packets queue, the rest are dropped.
        let rig = rig_with(AudioChannels::Mono, 72_000, None, Some(2));
        let mut playback = rig.play(Cursor::new(tone(10, 1, 8000.0)), Gain::UNITY).await;
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::SourceEnded));
        let stats = rig.stats.snapshot();
        assert_eq!((stats.voice_frames_sent, stats.voice_frames_dropped), (2, 8));
        assert_eq!(playback.frames_sent(), 2);
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_the_play_future_plays_nothing() {
        let rig = rig();
        let (reply, answer) = tokio::sync::oneshot::channel();
        drop(answer);
        let request = PlayRequest {
            source: Box::new(Cursor::new(tone(10, 1, 8000.0))),
            gain: Gain::UNITY,
            reply,
        };
        rig.commands.send(VoiceCommand::Play(Box::new(request))).await.unwrap();
        sleep(Duration::from_secs(1)).await;
        assert!(rig.audio().is_empty());
        // The task is healthy and plays the next request.
        let mut playback = rig.play(Cursor::new(tone(2, 1, 8000.0)), Gain::UNITY).await;
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::SourceEnded));
        rig.stop().await;
    }

    // ---- gain and channels ----------------------------------------------------------------------------------

    #[tokio::test(start_paused = true)]
    async fn gain_reaches_the_encoder_and_can_change_live() {
        let rig = rig();
        let (mut writer, reader) = live_source();
        let playback = rig.play(reader, Gain::SILENT).await;
        writer.write_all(&tone(10, 1, 12_000.0)).await.unwrap();
        sleep(Duration::from_millis(200)).await;
        let silent = rig.audio().len();
        assert!(silent >= 8);
        playback.set_gain(Gain::UNITY);
        writer.write_all(&tone(20, 1, 12_000.0)).await.unwrap();
        sleep(Duration::from_millis(500)).await;
        let decoded = decode(1, &rig.audio());
        let before: Vec<i16> = decoded[..silent.min(10)].concat();
        let after: Vec<i16> = decoded[silent + 2..].concat();
        assert!(rms(&before) < 50.0, "silenced: {}", rms(&before));
        assert!(rms(&after) > 4000.0, "audible: {}", rms(&after));
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn mono_config_encodes_mono_opus() {
        let rig = rig_with(AudioChannels::Mono, 72_000, None, None);
        let mut playback = rig.play(Cursor::new(tone(3, 1, 8000.0)), Gain::UNITY).await;
        ended(&mut playback).await;
        for audio in rig.audio() {
            assert_eq!(packet_channels(&audio.opus_data).unwrap(), Channels::Mono);
        }
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn stereo_config_encodes_stereo_opus() {
        let rig = rig_with(AudioChannels::Stereo, 72_000, None, None);
        assert_eq!(rig.channels, 2);
        let mut playback = rig.play(Cursor::new(tone(5, 2, 8000.0)), Gain::UNITY).await;
        ended(&mut playback).await;
        let audio = rig.audio();
        assert_eq!(audio.len(), 6);
        for packet in &audio[..5] {
            assert_eq!(packet_channels(&packet.opus_data).unwrap(), Channels::Stereo);
        }
        // Two channels of 960 samples are one frame: the pacing is the same as for mono.
        assert_eq!(playback.position(), Duration::from_millis(100));
        rig.stop().await;
    }

    // ---- bandwidth ------------------------------------------------------------------------------------------

    /// The size of the Opus payloads of the frames heard so far (terminators excluded), as a (min, max) pair.
    fn payload_sizes(rig: &Rig) -> (usize, usize) {
        let sizes: Vec<usize> = rig
            .audio()
            .iter()
            .filter(|audio| !audio.is_terminator)
            .map(|audio| audio.opus_data.len())
            .collect();
        (
            sizes.iter().copied().min().unwrap_or(0),
            sizes.iter().copied().max().unwrap_or(0),
        )
    }

    /// A constant-bitrate packet is the bitrate times 20 ms in bytes, give or take the table of contents.
    fn near(size: usize, bits_per_second: usize) -> bool {
        let expected = bits_per_second / 400;
        size.abs_diff(expected) <= 2
    }

    #[tokio::test(start_paused = true)]
    async fn bitrate_follows_server_max_and_transport() {
        // 72 kb/s through the tunnel leaves 52.4 kb/s of Opus: 131 bytes a frame.
        let rig = rig_with(AudioChannels::Mono, 72_000, None, None);
        let mut playback = rig.play(Cursor::new(tone(10, 1, 8000.0)), Gain::UNITY).await;
        ended(&mut playback).await;
        let (min, max) = payload_sizes(&rig);
        assert!(near(min, 52_400) && near(max, 52_400), "{min}..{max}");
        rig.stop().await;

        // The server's maximum is the lower bound of the request: 40 kb/s leaves 20.4 kb/s, 51 bytes.
        let rig = rig_with(AudioChannels::Mono, 72_000, Some(40_000), None);
        let mut playback = rig.play(Cursor::new(tone(10, 1, 8000.0)), Gain::UNITY).await;
        ended(&mut playback).await;
        let (min, max) = payload_sizes(&rig);
        assert!(near(min, 20_400) && near(max, 20_400), "{min}..{max}");
        rig.stop().await;

        // A request below the server's maximum wins.
        let rig = rig_with(AudioChannels::Mono, 40_000, Some(72_000), None);
        let mut playback = rig.play(Cursor::new(tone(10, 1, 8000.0)), Gain::UNITY).await;
        ended(&mut playback).await;
        let (min, max) = payload_sizes(&rig);
        assert!(near(min, 20_400) && near(max, 20_400), "{min}..{max}");
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_bitrate_ceiling_is_the_largest_payload() {
        // A request of 10 Mb/s is capped at 384 kb/s, so no packet exceeds 960 bytes of Opus.
        let rig = rig_with(AudioChannels::Stereo, 10_000_000, None, None);
        let mut playback = rig.play(Cursor::new(tone(10, 2, 20_000.0)), Gain::UNITY).await;
        ended(&mut playback).await;
        let (_, max) = payload_sizes(&rig);
        assert!((900..=960).contains(&max), "{max}");
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn too_low_bandwidth_is_voice_unavailable() {
        // 27 599 b/s is one below what the tunnel needs.
        let rig = rig_with(AudioChannels::Mono, 27_599, None, None);
        let error = rig
            .try_play(Cursor::new(tone(1, 1, 8000.0)), Gain::UNITY)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            PlayError::VoiceUnavailable(VoiceUnavailable::BandwidthTooLow {
                available: 27_599,
                needed: 27_600
            })
        );
        // The server's maximum counts too.
        let rig2 = rig_with(AudioChannels::Mono, 72_000, Some(20_000), None);
        let error = rig2
            .try_play(Cursor::new(tone(1, 1, 8000.0)), Gain::UNITY)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            PlayError::VoiceUnavailable(VoiceUnavailable::BandwidthTooLow {
                available: 20_000,
                needed: 27_600
            })
        );
        // Exactly the minimum works, at the lowest bitrate.
        let rig3 = rig_with(AudioChannels::Mono, 27_600, None, None);
        let mut playback = rig3.play(Cursor::new(tone(5, 1, 8000.0)), Gain::UNITY).await;
        ended(&mut playback).await;
        let (min, max) = payload_sizes(&rig3);
        assert!(near(min, 8_000) && near(max, 8_000), "{min}..{max}");
        assert!(rig.audio().is_empty() && rig2.audio().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn bandwidth_falling_too_low_ends_the_playback_and_raising_it_allows_the_next() {
        let rig = rig();
        let (mut writer, reader) = live_source();
        let mut playback = rig.play(reader, Gain::UNITY).await;
        writer.write_all(&tone(50, 1, 8000.0)).await.unwrap();
        sleep(Duration::from_millis(100)).await;
        rig.commands
            .send(VoiceCommand::ServerBandwidth(Some(20_000)))
            .await
            .unwrap();
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::BandwidthTooLow));
        let shape = rig.shape();
        assert!(shape.ends_with("aT"), "{shape}");
        let heard = rig.audio().len();
        sleep(Duration::from_secs(1)).await;
        assert_eq!(rig.audio().len(), heard, "nothing is sent below the minimum");
        let error = rig
            .try_play(Cursor::new(tone(1, 1, 8000.0)), Gain::UNITY)
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            PlayError::VoiceUnavailable(VoiceUnavailable::BandwidthTooLow { available: 20_000, .. })
        ));
        rig.commands
            .send(VoiceCommand::ServerBandwidth(Some(72_000)))
            .await
            .unwrap();
        let mut playback = rig.play(Cursor::new(tone(2, 1, 8000.0)), Gain::UNITY).await;
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::SourceEnded));
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn set_bandwidth_changes_the_bitrate_of_a_running_playback() {
        let rig = rig();
        let (mut writer, reader) = live_source();
        let _playback = rig.play(reader, Gain::UNITY).await;
        writer.write_all(&tone(100, 1, 8000.0)).await.unwrap();
        sleep(Duration::from_millis(100)).await;
        let first = rig.audio().len();
        rig.bandwidth.send_replace(30_000);
        sleep(Duration::from_millis(200)).await;
        let audio = rig.audio();
        // 30 kb/s leaves 10.4 kb/s of Opus in the tunnel: 26 bytes.
        let before = audio[..first].iter().map(|a| a.opus_data.len()).max().unwrap();
        let after = audio[first + 2..].iter().map(|a| a.opus_data.len()).max().unwrap();
        assert!(near(before, 52_400), "{before}");
        assert!(near(after, 10_400), "{after}");
        rig.stop().await;
    }

    // ---- crypto ---------------------------------------------------------------------------------------------

    #[tokio::test(start_paused = true)]
    async fn an_empty_crypt_setup_is_answered_with_the_decrypt_iv() {
        let mut rig = rig();
        rig.commands
            .send(VoiceCommand::CryptSetup(Box::default()))
            .await
            .unwrap();
        let VoiceToActor::SendCryptSetup(reply) = timeout(Duration::from_secs(1), rig.from_task.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            reply.client_nonce.as_deref(),
            Some(&[2_u8; 16][..]),
            "our encrypt IV, as the server asks"
        );
        assert!(reply.key.is_none() && reply.server_nonce.is_none());
        rig.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_nonce_resync_needs_no_reply() {
        let mut rig = rig();
        rig.commands
            .send(VoiceCommand::CryptSetup(Box::new(
                CryptSetup {
                    server_nonce: Some(vec![9; 16]),
                    ..CryptSetup::default()
                }
                .into(),
            )))
            .await
            .unwrap();
        // A malformed one is refused without ending the task.
        rig.commands
            .send(VoiceCommand::CryptSetup(Box::new(
                CryptSetup {
                    server_nonce: Some(vec![9; 3]),
                    ..CryptSetup::default()
                }
                .into(),
            )))
            .await
            .unwrap();
        sleep(Duration::from_millis(50)).await;
        assert!(rig.from_task.try_recv().is_err());
        let mut playback = rig.play(Cursor::new(tone(1, 1, 8000.0)), Gain::UNITY).await;
        assert!(matches!(ended(&mut playback).await, PlaybackEnd::SourceEnded));
        rig.stop().await;
    }

    // ---- availability ---------------------------------------------------------------------------------------

    #[test]
    fn no_crypt_setup_is_voice_unavailable() {
        let (link, task) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &watch::channel(72_000).0,
                server_bandwidth: None,
                crypt_setup: None,
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            mpsc::channel(1).0,
            Arc::default(),
            Arc::default(),
        );
        assert!(task.is_none());
        assert!(matches!(link, VoiceLink::Unavailable(VoiceUnavailable::NoCryptSetup)));
    }

    #[test]
    fn a_crypt_setup_of_the_wrong_shape_is_voice_unavailable() {
        let wrong = SecretCryptSetup::from(CryptSetup {
            key: Some(vec![1; 3]),
            client_nonce: Some(vec![2; 16]),
            server_nonce: Some(vec![3; 16]),
        });
        let (link, _) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &watch::channel(72_000).0,
                server_bandwidth: None,
                crypt_setup: Some(&wrong),
                server_version: None,
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            mpsc::channel(1).0,
            Arc::default(),
            Arc::default(),
        );
        assert!(matches!(link, VoiceLink::Unavailable(VoiceUnavailable::NoCryptSetup)));
    }

    #[test]
    fn a_legacy_server_is_voice_unavailable() {
        use mumble_client::handshake::pack_version_v2;
        let version = mumble_client::mumble_proto::tcp::Version {
            version_v2: Some(pack_version_v2(1, 4, 287)),
            ..Default::default()
        };
        let setup = crypt_setup();
        let (link, task) = start(
            AudioChannels::Mono,
            ConnectionVoice {
                bandwidth: &watch::channel(72_000).0,
                server_bandwidth: None,
                crypt_setup: Some(&setup),
                server_version: Some(&version),
                udp_mode: crate::config::UdpMode::Auto,
                udp_peer: None,
                known_broken: &Arc::default(),
                raw: None,
            },
            mpsc::channel(1).0,
            Arc::default(),
            Arc::default(),
        );
        assert!(task.is_none());
        assert!(matches!(link, VoiceLink::Unavailable(VoiceUnavailable::LegacyServer)));
    }

    #[tokio::test(start_paused = true)]
    async fn the_receive_pause_is_cleared_once_it_is_over() {
        let (path, peer) = crate::voice::datagram::memory_pair();
        let now = Instant::now();
        let mut state = UdpState {
            path,
            policy: TransportPolicy::new(TransportMode::Auto, false, now),
            clock: PingClock::new(now),
            resync: ResyncRule::new(now),
            known_broken: Arc::default(),
            rx: vec![0; DATAGRAM_BUFFER],
            rtt: Welford::default(),
            errored: true,
            retry_at: Some(now + RECV_ERROR_BACKOFF),
        };
        peer.send(&[7; 4]);
        // Cancelled during the pause: the pause stays.
        assert!(timeout(Duration::from_millis(500), state.recv()).await.is_err());
        assert!(state.retry_at.is_some(), "a cancelled wait keeps the pause");
        let len = state.recv().await.expect("the datagram is received");
        assert_eq!(len, 4);
        assert!(
            state.retry_at.is_none(),
            "the pause is cleared after it, so no timer is registered again"
        );
        assert!(Instant::now() >= now + RECV_ERROR_BACKOFF, "the pause was waited out");
    }

    // ---- allocations of the UDP hot path -------------------------------------------------------------------

    /// A voice task over a real loopback UDP socket, driven by the test thread through its synchronous methods, and
    /// the server's end: its socket and its crypt state.
    struct Alloc {
        task: VoiceTask,
        server: std::net::UdpSocket,
        crypt: VoiceCryptState,
        counters: Arc<CryptCounters>,
        packets: VoicePackets,
        _state: watch::Sender<Arc<crate::state::ServerState>>,
        _lane: mpsc::Receiver<VoiceJob>,
        _commands: mpsc::Sender<VoiceCommand>,
        _from_task: mpsc::Receiver<VoiceToActor>,
        _tunnel: mpsc::Sender<Bytes>,
    }

    /// `raw`: whether the bot receives raw voice; the state cache knows [`KNOWN`].
    fn alloc_rig(raw: bool) -> Alloc {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let path = DatagramPath::bind(server.local_addr().unwrap()).unwrap();
        let stats = Arc::new(StatsAtomics::default());
        let counters = Arc::new(CryptCounters::default());
        let (lane, lane_rx) = mpsc::channel(64);
        let (commands_tx, commands) = mpsc::channel(8);
        let (to_actor, from_task) = mpsc::channel(8);
        let (state_tx, state_rx) = watch::channel(state_with(&[KNOWN]));
        let (sender, packets) = crate::voice::packet_channel(128);
        let (tunnel_tx, tunnel_rx) = mpsc::channel(128);
        let setup = crypt_setup();
        let session = crate::voice::build_session(AudioChannels::Mono, Some(&setup), None).unwrap();
        let task = VoiceTask::new(TaskParts {
            session,
            commands,
            to_actor,
            lane,
            stats: Arc::clone(&stats),
            crypt: Arc::clone(&counters),
            udp: Some(UdpParts {
                path,
                known_broken: Arc::default(),
            }),
            raw: raw.then(|| RawParts {
                sink: RawSink::new(sender, state_rx, stats),
                tunnel: tunnel_rx,
            }),
            channels: 1,
            bandwidth: watch::channel(72_000).1,
            server_bandwidth: None,
        });
        Alloc {
            task,
            server,
            crypt: VoiceCryptState::new(&KEY, SERVER_NONCE, CLIENT_NONCE),
            counters,
            packets,
            _state: state_tx,
            _lane: lane_rx,
            _commands: commands_tx,
            _from_task: from_task,
            _tunnel: tunnel_tx,
        }
    }

    impl Alloc {
        /// The datagrams the server's socket holds.
        fn received_by_server(&self) -> usize {
            let mut buffer = [0_u8; 2048];
            std::iter::from_fn(|| self.server.recv_from(&mut buffer).ok()).count()
        }

        /// `count` datagrams the server relays, alternating audio of `sender` and pings, encrypted in advance.
        fn relayed_datagrams(&mut self, sender: u32, count: u64) -> Vec<Vec<u8>> {
            (0..count)
                .map(|n| {
                    let message = if n % 2 == 0 {
                        UdpMessage::Audio(relayed(sender, n, &[7; 60]))
                    } else {
                        UdpMessage::Ping(mumble_client::mumble_proto::udp::Ping {
                            timestamp: n,
                            ..Default::default()
                        })
                    };
                    self.crypt.encrypt(&udp::encode(&message)).unwrap()
                })
                .collect()
        }

        /// Hands each datagram to the task as if the socket had received it.
        fn feed(&mut self, datagrams: &[Vec<u8>]) {
            for datagram in datagrams {
                let udp = self.task.udp.as_mut().unwrap();
                udp.rx[..datagram.len()].copy_from_slice(datagram);
                self.task.datagram(Ok(datagram.len()));
            }
        }

        fn delivered(&mut self) -> usize {
            std::iter::from_fn(|| self.packets.try_recv()).count()
        }
    }

    #[tokio::test]
    async fn the_udp_send_path_allocates_nothing() {
        let mut rig = alloc_rig(false);
        let pcm = vec![0_i16; FRAME_SAMPLES];
        // Warm-up: the reused buffers reach their size.
        for count in 1..=5 {
            assert!(matches!(rig.task.send(&pcm, false), Sent::Queued));
            rig.task.ping_tick();
            rig.task.tcp_pong(count);
        }
        assert_eq!(rig.received_by_server(), 10);
        let (allocations, ()) = allocations_in(|| {
            for _ in 0..50 {
                assert!(matches!(rig.task.send(&pcm, false), Sent::Queued));
            }
            // Each ping is followed by the TCP pong of its tick, with a rising count; the clock has not moved by 20 s,
            // so the route stays.
            for count in 6..56 {
                rig.task.ping_tick();
                rig.task.tcp_pong(count);
            }
        });
        assert_eq!(
            allocations, 0,
            "50 audio frames, 50 pings and 50 evaluations of the transport rule"
        );
        assert_eq!(rig.received_by_server(), 100, "every datagram reached the server");
    }

    #[tokio::test]
    async fn the_udp_receive_path_allocates_nothing() {
        let mut rig = alloc_rig(false);
        let datagrams = rig.relayed_datagrams(KNOWN, 110);
        rig.feed(&datagrams[..10]);
        let (allocations, ()) = allocations_in(|| rig.feed(&datagrams[10..]));
        assert_eq!(allocations, 0, "100 datagrams, audio and pings");
        assert_eq!(rig.counters.load().good, 110, "each one decrypted");
    }

    #[tokio::test]
    async fn raw_receive_from_an_unknown_sender_allocates_nothing() {
        let mut rig = alloc_rig(true);
        let datagrams = rig.relayed_datagrams(STRANGER, 110);
        rig.feed(&datagrams[..10]);
        let (allocations, ()) = allocations_in(|| rig.feed(&datagrams[10..]));
        assert_eq!(
            allocations, 0,
            "no payload is copied for a session the cache does not know"
        );
        assert_eq!(rig.delivered(), 0);
        assert_eq!(rig.counters.load().good, 110);
    }

    #[tokio::test]
    async fn a_delivered_raw_packet_costs_its_own_buffer_only() {
        let mut rig = alloc_rig(true);
        // 50 audio packets and 50 pings; the audio is delivered, the queue is drained between batches.
        let datagrams = rig.relayed_datagrams(KNOWN, 280);
        // Warm-up past two blocks of the queue (32 slots each), so that its blocks are recycled.
        for batch in datagrams[..180].chunks(20) {
            rig.feed(batch);
            assert_eq!(rig.delivered(), 10);
        }
        let mut delivered = 0;
        let mut allocations = 0;
        for batch in datagrams[180..].chunks(20) {
            let (count, ()) = allocations_in(|| rig.feed(batch));
            allocations += count;
            delivered += rig.delivered();
        }
        assert_eq!(delivered, 50);
        assert_eq!(allocations, 50, "one `Bytes` per delivered audio packet, nothing else");
    }

    #[tokio::test]
    async fn raw_packets_dropped_on_a_full_queue_allocate_nothing() {
        let mut rig = alloc_rig(true);
        let datagrams = rig.relayed_datagrams(KNOWN, 360);
        // 130 audio packets from a known sender meet a queue of 128 that nobody drains.
        rig.feed(&datagrams[..260]);
        let (allocations, ()) = allocations_in(|| rig.feed(&datagrams[260..]));
        assert_eq!(
            allocations, 0,
            "50 audio packets dropped on the full queue cost nothing"
        );
        assert_eq!(rig.delivered(), 128, "only the queue's capacity was delivered");
        assert_eq!(rig.counters.load().good, 360);
    }

    #[tokio::test]
    async fn tunnel_receive_allocates_only_for_a_delivered_packet() {
        let mut rig = alloc_rig(true);
        let packets = |sender: u32| -> Vec<Bytes> {
            (0..100)
                .map(|n| udp::encode(&UdpMessage::Audio(relayed(sender, n, &[7; 60]))))
                .collect()
        };
        let unknown = packets(STRANGER);
        let known = packets(KNOWN);
        // Warm-up past two blocks of the queue (32 slots each), so that its blocks are recycled.
        for batch in known.chunks(20) {
            for packet in batch {
                rig.task.tunnel(packet);
            }
            assert_eq!(rig.delivered(), 20);
        }
        let (allocations, ()) = allocations_in(|| {
            for packet in &unknown {
                rig.task.tunnel(packet);
            }
        });
        assert_eq!(allocations, 0, "an unknown sender costs nothing");
        assert_eq!(rig.delivered(), 0);
        let mut allocations = 0;
        let mut delivered = 0;
        for batch in known.chunks(20) {
            let (count, ()) = allocations_in(|| {
                for packet in batch {
                    rig.task.tunnel(packet);
                }
            });
            allocations += count;
            delivered += rig.delivered();
        }
        assert_eq!(delivered, 100);
        assert_eq!(allocations, 100, "one `Bytes` per delivered packet");
    }
}
