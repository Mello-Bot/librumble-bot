//! Per-connection wiring of the actor and its teardown.
//!
//! [`Live`] holds what exists only while a connection is up: the reader and writer tasks, the channel they feed,
//! the ping FIFO and the keep-alive clock. The actor processes the inbound channel in batches (see
//! [`Actor::handle_inbound`]) and tears the connection down when anything ends it.

use std::sync::Arc;

use mumble_client::connection::Connection;
use mumble_client::message::Message;
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinSet};
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at, sleep_until, timeout_at};
use tracing::{Instrument as _, debug, info, info_span, warn};

use super::commands::Lanes;
use super::{Actor, Phase, Request};
use crate::blob_store::BlobRead;
use crate::connect::BoxStream;
use crate::correlate::{InFlight, PongResult};
use crate::event::{DisconnectReason, Event};
use crate::ids::{ConnectionSeq, SessionId};
use crate::io::{ByteBudget, Inbound, ReaderEnd, WriterEnd, WriterJob, run_reader, run_writer};
use crate::ratelimit::BucketBound;
use crate::state::{Change, Kicked};
use crate::stats::{CryptCounters, PingSource, StatsAtomics};
use crate::voice::{self, ConnectionVoice, PlayError, VoiceCommand, VoiceLink, VoiceToActor};

/// Capacity of the channel from the reader and writer to the actor.
const INBOUND_CAPACITY: usize = 256;

/// Capacity of the channel on which the blob store reports finished reads.
const BLOB_READ_CAPACITY: usize = 16;

/// Capacity of the writer's voice lane.
const VOICE_LANE_CAPACITY: usize = 16;

/// Requests taken from the request channel in one go.
const REQUEST_BATCH_LIMIT: usize = 64;

/// Messages processed before the actor publishes what they changed and looks at its other inputs again.
const BATCH_LIMIT: usize = 64;

/// A live connection.
#[derive(Debug)]
pub(super) struct Live {
    connection: ConnectionSeq,
    started: Instant,
    tasks: JoinSet<()>,
    inbound: mpsc::Receiver<Inbound>,
    pub(super) control: mpsc::Sender<WriterJob>,
    pub(super) fifo: crate::correlate::PingFifo,
    next_ping: u64,
    /// Keep-alive pings sent since a pong of any ping last arrived.
    unanswered: u32,
    keepalive: Interval,
    /// Set once a shutdown has begun: the time at which commands that are still in flight are given up on.
    pub(super) closing: Option<Instant>,
    /// The bot's own session on this connection.
    pub(super) own: SessionId,
    /// Accepted commands that have not been written.
    pub(super) lanes: Lanes,
    /// The upper bound of the server's rate-limit bucket (see [`crate::ratelimit`]).
    pub(super) bound: BucketBound,
    /// When the limited lane may send again, while it waits for the bucket.
    pub(super) limiter_wake: Option<Instant>,
    /// Whether the current wait for the bucket has been counted in the statistics.
    pub(super) limiter_waiting: bool,
    /// The sender the blob store reports finished reads on; the store holds clones, so a read that outlives
    /// the connection finds the receiver gone.
    blob_reads: mpsc::Sender<BlobRead>,
    blob_results: mpsc::Receiver<BlobRead>,
    next_read: u64,
    /// The voice of this connection.
    pub(super) voice: VoiceLink,
}

impl Live {
    /// Splits `link` and starts the reader and the writer.
    pub(super) fn start(
        link: Connection<BoxStream>,
        config: &crate::config::BotConfig,
        connection: ConnectionSeq,
        own: SessionId,
        stats: Arc<StatsAtomics>,
        connection_voice: ConnectionVoice<'_>,
    ) -> Self {
        let (reader, writer) = link.into_split();
        let (inbound_tx, inbound) = mpsc::channel(INBOUND_CAPACITY);
        let (control, control_rx) = mpsc::channel(config.limits.lane_capacity);
        let (voice_tx, voice_rx) = mpsc::channel(VOICE_LANE_CAPACITY);
        let budget = ByteBudget::new(config.limits.inbound_bytes);
        let span = info_span!("connection", seq = connection.get());
        let mut tasks = JoinSet::new();
        let reader_inbound = inbound_tx.clone();
        let floor = config.limits.frame_limit;
        let crypt = Arc::new(CryptCounters::default());
        let pings = PingSource::new(Arc::clone(&crypt), Arc::clone(&stats));
        let (voice, voice_task) = voice::start(
            config.voice.channels,
            connection_voice,
            voice_tx,
            Arc::clone(&stats),
            crypt,
        );
        if let Some(voice_task) = voice_task {
            tasks.spawn(voice_task.run().instrument(span.clone()));
        }
        tasks.spawn(
            async move {
                run_reader(reader, reader_inbound, budget, floor, stats).await;
            }
            .instrument(span.clone()),
        );
        tasks.spawn(
            async move {
                run_writer(writer, control_rx, voice_rx, inbound_tx, pings).await;
            }
            .instrument(span),
        );
        let (blob_reads, blob_results) = mpsc::channel(BLOB_READ_CAPACITY);
        let period = config.timeouts.ping_interval;
        let mut keepalive = interval_at(Instant::now() + period, period);
        keepalive.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Self {
            connection,
            started: Instant::now(),
            tasks,
            inbound,
            control,
            fifo: crate::correlate::PingFifo::new(),
            next_ping: 1,
            unanswered: 0,
            keepalive,
            closing: None,
            own,
            lanes: Lanes::default(),
            bound: BucketBound::new(
                config.rate_limit.messages_per_second,
                config.rate_limit.burst,
                Instant::now(),
            ),
            limiter_wake: None,
            limiter_waiting: false,
            blob_reads,
            blob_results,
            next_read: 0,
            voice,
        }
    }

    /// A `Live` without tasks or a connection, for tests of the command lanes: commands go to `control`.
    #[cfg(test)]
    pub(super) fn detached(
        config: &crate::config::BotConfig,
        own: SessionId,
        control: mpsc::Sender<WriterJob>,
    ) -> Self {
        let (_inbound_tx, inbound) = mpsc::channel(1);
        let (blob_reads, blob_results) = mpsc::channel(BLOB_READ_CAPACITY);
        let period = config.timeouts.ping_interval;
        Self {
            connection: ConnectionSeq::new(1),
            started: Instant::now(),
            tasks: JoinSet::new(),
            inbound,
            control,
            fifo: crate::correlate::PingFifo::new(),
            next_ping: 1,
            unanswered: 0,
            keepalive: interval_at(Instant::now() + period, period),
            closing: None,
            own,
            lanes: Lanes::default(),
            bound: BucketBound::new(
                config.rate_limit.messages_per_second,
                config.rate_limit.burst,
                Instant::now(),
            ),
            limiter_wake: None,
            limiter_waiting: false,
            blob_reads,
            blob_results,
            next_read: 0,
            voice: VoiceLink::Unavailable(voice::VoiceUnavailable::NoCryptSetup),
        }
    }

    /// The id of the next blob read.
    pub(super) fn next_read_id(&mut self) -> u64 {
        self.next_read += 1;
        self.next_read
    }

    /// A sender for the result of a blob read.
    pub(super) fn blob_sender(&self) -> mpsc::Sender<BlobRead> {
        self.blob_reads.clone()
    }

    /// The next ping timestamp; keep-alives and barriers draw from the same counter.
    pub(super) fn next_ping_id(&mut self) -> u64 {
        let id = self.next_ping;
        self.next_ping += 1;
        id
    }
}

/// What the actor does after handling an event of a live connection.
pub(super) enum Flow {
    Continue,
    Teardown(DisconnectReason),
}

/// What woke the actor while a connection is up.
enum LiveEvent {
    Request(Option<Request>),
    Inbound(Option<Inbound>),
    Keepalive,
    Task(Result<(), JoinError>),
    DrainElapsed,
    LimiterDue,
    BlobRead(Option<BlobRead>),
    Voice(VoiceToActor),
}

impl Actor {
    pub(super) async fn step_connected(&mut self) {
        let Phase::Connected(mut live) = std::mem::replace(&mut self.phase, Phase::Stopped) else {
            return;
        };
        let drain_deadline = live.closing;
        let limiter_wake = live.limiter_wake;
        let event = tokio::select! {
            request = self.requests.recv(), if self.requests_open => LiveEvent::Request(request),
            item = live.inbound.recv() => LiveEvent::Inbound(item),
            read = live.blob_results.recv() => LiveEvent::BlobRead(read),
            request = live.voice.recv() => LiveEvent::Voice(request),
            _ = live.keepalive.tick() => LiveEvent::Keepalive,
            Some(joined) = live.tasks.join_next() => LiveEvent::Task(joined),
            () = sleep_until(drain_deadline.unwrap_or_else(Instant::now)), if drain_deadline.is_some() => {
                LiveEvent::DrainElapsed
            }
            () = sleep_until(limiter_wake.unwrap_or_else(Instant::now)), if limiter_wake.is_some() => {
                LiveEvent::LimiterDue
            }
        };
        let flow = match event {
            LiveEvent::Request(request) => self.live_request(&mut live, request),
            LiveEvent::Inbound(Some(item)) => self.handle_inbound(&mut live, item),
            LiveEvent::Inbound(None) => Flow::Teardown(DisconnectReason::Protocol(
                "the connection tasks ended without a report".to_owned(),
            )),
            LiveEvent::Keepalive => self.keepalive(&mut live),
            LiveEvent::Task(Err(error)) if error.is_panic() => {
                warn!(%error, "a connection task panicked");
                Flow::Teardown(DisconnectReason::Protocol("a connection task panicked".to_owned()))
            }
            // The limiter's wake-up only needs the dispatch that follows every event.
            LiveEvent::Task(_) | LiveEvent::LimiterDue => Flow::Continue,
            LiveEvent::DrainElapsed => Flow::Teardown(DisconnectReason::Shutdown),
            LiveEvent::Voice(VoiceToActor::SendCryptSetup(message)) => {
                if let Err(error) = live.control.try_send(WriterJob::CryptSetup(message)) {
                    debug!(%error, "a CryptSetup of the voice task was not queued");
                }
                Flow::Continue
            }
            LiveEvent::BlobRead(read) => {
                // The live connection holds a sender, so the channel stays open.
                if let Some(read) = read {
                    self.blob_read(&mut live, read);
                }
                Flow::Continue
            }
        };
        let flow = match flow {
            Flow::Continue => {
                self.dispatch(&mut live);
                drained(&live)
            }
            teardown @ Flow::Teardown(_) => teardown,
        };
        match flow {
            Flow::Continue => self.phase = Phase::Connected(live),
            Flow::Teardown(reason) => self.teardown(live, reason).await,
        }
    }

    /// Handles a request and the commands already queued behind it, so that a burst of commands reaches the lanes
    /// before the first dispatch and the limiter can send it as one group.
    fn live_request(&mut self, live: &mut Live, request: Option<Request>) -> Flow {
        let mut next = request;
        // A request is only read when there is room to handle it: what stays in the channel is read by the next
        // round of the event loop.
        for handled in 1..=REQUEST_BATCH_LIMIT {
            match next {
                Some(Request::Command { kind, reply }) => self.accept(live, kind, reply),
                Some(Request::Play(request)) => {
                    if live.closing.is_some() {
                        let _ = request.reply.send(Err(PlayError::Terminated));
                    } else {
                        live.voice.play(*request);
                    }
                }
                Some(Request::SetBandwidth { bits_per_second, reply }) => {
                    self.bandwidth = bits_per_second;
                    live.voice.notify(VoiceCommand::Bandwidth(bits_per_second));
                    let _ = reply.send(());
                }
                Some(Request::Shutdown) => return self.begin_shutdown(live),
                None => {
                    self.requests_open = false;
                    return self.begin_shutdown(live);
                }
                #[cfg(test)]
                Some(Request::Panic) => super::panic_for_test(),
            }
            if handled == REQUEST_BATCH_LIMIT {
                break;
            }
            next = match self.requests.try_recv() {
                Ok(request) => Some(request),
                Err(mpsc::error::TryRecvError::Empty) => return Flow::Continue,
                Err(mpsc::error::TryRecvError::Disconnected) => None,
            };
        }
        Flow::Continue
    }

    /// Starts the drain: no command is accepted from now on, those in flight get `shutdown_drain` to finish.
    fn begin_shutdown(&mut self, live: &mut Live) -> Flow {
        self.stopping = true;
        if live.closing.is_none() {
            live.closing = Some(Instant::now() + self.config.timeouts.shutdown_drain);
        }
        Flow::Continue
    }

    /// One tick of the keep-alive clock: drops the connection when too many pings went unanswered, else pings.
    fn keepalive(&mut self, live: &mut Live) -> Flow {
        let limit = self.config.timeouts.max_in_flight_pings;
        if limit > 0 && live.unanswered >= limit {
            warn!(unanswered = live.unanswered, "the server stopped answering pings");
            return Flow::Teardown(DisconnectReason::LivenessTimeout);
        }
        // A ping the full lane cannot take still counts: a writer that does not drain is as dead as a server
        // that does not answer.
        live.unanswered = live.unanswered.saturating_add(1);
        let timestamp = live.next_ping_id();
        match live.control.try_send(WriterJob::Ping { timestamp }) {
            Ok(()) => live.fifo.push(InFlight::keepalive(timestamp, Instant::now())),
            Err(error) => debug!(%error, "keep-alive ping not queued"),
        }
        // The voice task pings over UDP with the same clock and applies its loss rule.
        live.voice.notify(VoiceCommand::PingTick);
        Flow::Continue
    }

    /// Processes one batch of the inbound channel starting with `first`.
    ///
    /// The batch ends at a pong, after [`BATCH_LIMIT`] messages, at the end of the connection, or when the channel
    /// is empty. Then, in this order: the snapshot is published, the batch's events are broadcast, and the
    /// command whose window the pong closed is answered. Ending the batch at each pong makes an answer read the
    /// state exactly after its own window, never after messages of the next one.
    fn handle_inbound(&mut self, live: &mut Live, first: Inbound) -> Flow {
        let mut events = Vec::new();
        let mut pong = None;
        let mut end = None;
        let mut error = None;
        let mut item = Some(first);
        let mut count = 0_usize;
        while let Some(current) = item.take() {
            match current {
                Inbound::Message { message, permit } => {
                    // The bytes go back to the budget once the actor has taken the message.
                    drop(permit);
                    count += 1;
                    if let Message::Ping(ping) = *message {
                        pong = Some(ping.timestamp);
                        break;
                    }
                    forward_to_voice(live, &message, &self.stats);
                    match self.state.apply(&message) {
                        Ok(changes) => {
                            self.keep_blobs(&changes);
                            if let Some(denial) = live.fifo.observe(&message, &changes) {
                                events.push(Event::UnattributedDenial(denial));
                            }
                            events.extend(changes.into_iter().filter_map(event_of));
                        }
                        Err(state_error) => {
                            error = Some(DisconnectReason::Protocol(state_error.to_string()));
                            break;
                        }
                    }
                }
                Inbound::Written { id } => live.fifo.mark_written(id),
                Inbound::Rejected { id, error } => live.fifo.mark_rejected(id, error),
                Inbound::ReaderEnded(reason) => {
                    end = Some(reader_reason(reason));
                    break;
                }
                Inbound::WriterEnded(reason) => {
                    end = Some(writer_reason(reason));
                    break;
                }
            }
            if count >= BATCH_LIMIT {
                break;
            }
            item = live.inbound.try_recv().ok();
        }
        self.publish(Some(live.connection), events);
        if let Some(reason) = error.or(end) {
            return Flow::Teardown(reason);
        }
        if let Some(timestamp) = pong
            && let Some(reason) = self.on_pong(live, timestamp)
        {
            return Flow::Teardown(reason);
        }
        match self.state.take_kicked() {
            Some(kicked) => Flow::Teardown(kicked_reason(kicked)),
            None => Flow::Continue,
        }
    }

    /// Keeps the content of the blob replies among `changes` in the caches.
    fn keep_blobs(&mut self, changes: &[Change]) {
        for change in changes {
            if let Change::BlobReply { hash, content } = change {
                self.blobs.insert(hash.clone(), Arc::clone(content));
                if let Some(store) = &self.store {
                    store.write(hash.clone(), Arc::clone(content));
                }
            }
        }
    }

    /// Closes the window a pong ends. Returns the reason to tear down when the server answers out of order.
    fn on_pong(&mut self, live: &mut Live, timestamp: Option<u64>) -> Option<DisconnectReason> {
        // Any pong proves that the server is alive, whether or not a window is waiting for it.
        live.unanswered = 0;
        let Some(timestamp) = timestamp else {
            warn!("pong without a timestamp ignored");
            return None;
        };
        match live.fifo.on_pong(timestamp, Instant::now()) {
            PongResult::Closed(closed) => {
                if closed.limited {
                    live.bound.on_pong(Instant::now());
                }
                self.rtt.push(closed.rtt.as_secs_f64() * 1000.0);
                self.stats.set_tcp_rtt(&self.rtt);
                closed.finish(&self.state);
                None
            }
            PongResult::Lost { failed } => {
                warn!(failed, "the server answers pings out of order");
                Some(DisconnectReason::CorrelationLost)
            }
            PongResult::Unknown => None,
        }
    }

    /// Ends the connection for `reason` and decides what comes next: a wait before the next attempt, or the end.
    pub(super) async fn teardown(&mut self, mut live: Box<Live>, reason: DisconnectReason) {
        let reason = match self.state.take_kicked() {
            Some(kicked) if !matches!(reason, DisconnectReason::Shutdown) => kicked_reason(kicked),
            _ => reason,
        };
        if matches!(reason, DisconnectReason::Shutdown) {
            // The terminator of a playback in progress is queued before the writer closes.
            // One deadline for both steps: the shutdown after the drain takes `shutdown_drain` at most.
            let deadline = Instant::now() + self.config.timeouts.shutdown_drain;
            live.voice.close(deadline).await;
            self.close_gracefully(&mut live, deadline).await;
        }
        live.tasks.abort_all();
        // Windows that already hold an echo or a denial are answered; every other command fails as lost.
        live.fifo.teardown();
        live.lanes.fail_all();
        let connection = live.connection;
        let uptime = live.started.elapsed();
        drop(live);
        self.backoff.connection_ended(uptime);
        if uptime >= self.config.reconnect.reset_after {
            self.attempt = 0;
        }
        self.state.clear();
        info!(connection = connection.get(), ?reason, ?uptime, "disconnected");
        self.publish(Some(connection), vec![Event::Disconnected { connection, reason }]);
        if self.stopping || !self.config.reconnect.enabled {
            self.phase = Phase::Stopped;
            return;
        }
        let delay = self.backoff.next_delay();
        self.wait(delay);
    }

    /// Asks the writer to flush and close the stream (`close_notify` on TLS) and waits for it, for at most
    /// `deadline`. What the reader delivers meanwhile is dropped.
    async fn close_gracefully(&mut self, live: &mut Live, deadline: Instant) {
        if live.control.try_send(WriterJob::Close).is_err() {
            return;
        }
        loop {
            match timeout_at(deadline, live.inbound.recv()).await {
                Ok(Some(Inbound::WriterEnded(_)) | None) | Err(_) => return,
                Ok(Some(_)) => {}
            }
        }
    }
}

/// Tells the voice task about the messages it cares for: `CryptSetup`, the server's bandwidth and, with raw receive,
/// the packets of the TCP tunnel.
fn forward_to_voice(live: &Live, message: &Message, stats: &StatsAtomics) {
    match message {
        // A reference-counted handle, not a copy of the bytes.
        Message::UdpTunnel(packet) => live.voice.tunnel_packet(packet.clone(), stats),
        Message::CryptSetup(setup) => live
            .voice
            .notify_control(VoiceCommand::CryptSetup(Box::new(setup.clone()))),
        Message::ServerConfig(config) => {
            if let Some(bandwidth) = config.max_bandwidth {
                live.voice.notify(VoiceCommand::ServerBandwidth(Some(bandwidth)));
            }
        }
        _ => {}
    }
}

/// `Continue` unless a shutdown is under way and nothing is left to wait for.
fn drained(live: &Live) -> Flow {
    match live.closing {
        Some(deadline) if Instant::now() >= deadline || (!live.fifo.has_commands() && live.lanes.is_empty()) => {
            Flow::Teardown(DisconnectReason::Shutdown)
        }
        _ => Flow::Continue,
    }
}

fn event_of(change: Change) -> Option<Event> {
    Some(match change {
        Change::UserJoined { user } => Event::UserJoined { user },
        Change::UserUpdated {
            user,
            previous,
            changes,
            actor,
        } => Event::UserUpdated {
            user,
            previous,
            changes,
            actor,
        },
        Change::UserLeft {
            user,
            actor,
            reason,
            ban,
        } => Event::UserLeft {
            user,
            actor,
            reason,
            ban,
        },
        Change::ChannelCreated { channel } => Event::ChannelCreated { channel },
        Change::ChannelUpdated {
            channel,
            previous,
            changes,
        } => Event::ChannelUpdated {
            channel,
            previous,
            changes,
        },
        Change::ChannelRemoved { channel } => Event::ChannelRemoved { channel },
        Change::Text(text) => Event::TextMessage(Arc::new(text)),
        Change::InfoChanged { info } => Event::ServerInfoChanged { info },
        // A blob reply fills the blob cache and is no event.
        Change::BlobReply { .. } => return None,
    })
}

fn kicked_reason(kicked: Kicked) -> DisconnectReason {
    DisconnectReason::Kicked {
        actor: kicked.actor,
        reason: kicked.reason,
        ban: kicked.ban,
    }
}

fn reader_reason(end: ReaderEnd) -> DisconnectReason {
    match end {
        ReaderEnd::Closed => DisconnectReason::ServerClosed,
        ReaderEnd::Io(error) => DisconnectReason::Io(error),
        ReaderEnd::Protocol(text) => DisconnectReason::Protocol(text),
        ReaderEnd::Detached => DisconnectReason::Protocol("the reader lost the actor".to_owned()),
    }
}

fn writer_reason(end: WriterEnd) -> DisconnectReason {
    match end {
        // The writer only closes on the actor's request, which is a shutdown.
        WriterEnd::Closed => DisconnectReason::Shutdown,
        WriterEnd::Io(error) => DisconnectReason::Io(error),
        WriterEnd::Protocol(text) => DisconnectReason::Protocol(text),
        WriterEnd::Detached => DisconnectReason::Protocol("the writer lost the actor".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::time::Duration;

    use mumble_client::mumble_proto::tcp::CryptSetup;
    use tokio::sync::watch;

    use super::*;
    use crate::bot::ConnectionStatus;
    use crate::budget::ConnectionBudget;
    use crate::config::{BotConfig, ServerAddress};
    use crate::connect::{ConnectError, Connector, Transport};
    use crate::state::ServerState;

    struct NeverConnects;

    impl Connector for NeverConnects {
        fn connect<'a>(
            &'a self,
            _server: &'a ServerAddress,
            _budget: &'a ConnectionBudget,
        ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
            Box::pin(std::future::pending())
        }
    }

    /// A shutdown takes `shutdown_drain` at most for the voice close and the writer close together, also when the
    /// voice task never answers and the writer never ends.
    #[tokio::test(start_paused = true)]
    async fn a_shutdown_with_a_stuck_voice_task_and_writer_ends_at_one_deadline() {
        let drain = Duration::from_secs(2);
        let mut config = BotConfig::new("mumble.example.org", 64738, "alice");
        config.timeouts.shutdown_drain = drain;
        let config = Arc::new(config);
        let (_request_tx, requests) = mpsc::channel(1);
        let (status, _) = watch::channel(ConnectionStatus::Stopped);
        let (state, _) = watch::channel(Arc::new(ServerState::disconnected(0)));
        let (events, _) = tokio::sync::broadcast::channel(4);
        let mut actor = Actor::new(super::super::Args {
            config: Arc::clone(&config),
            connector: Arc::new(NeverConnects),
            requests,
            status,
            state,
            events,
            stats: Arc::new(StatsAtomics::default()),
            voice_packets: None,
            first: None,
        });
        actor.stopping = true;
        // The writer's lane has room for the close request and is never read; the reader never ends.
        let (control, _writer) = mpsc::channel(4);
        let mut live = Live::detached(&config, SessionId(1), control);
        let (_inbound_tx, inbound) = mpsc::channel(1);
        live.inbound = inbound;
        // The voice task is built but never run, so it never acknowledges the close.
        let setup = CryptSetup {
            key: Some(vec![1; 16]),
            client_nonce: Some(vec![2; 16]),
            server_nonce: Some(vec![3; 16]),
        };
        let (lane, _lane_rx) = mpsc::channel(4);
        let (voice, _stuck) = voice::start(
            crate::config::AudioChannels::Mono,
            ConnectionVoice {
                requested_bandwidth: 72_000,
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
        live.voice = voice;
        let start = Instant::now();
        actor.teardown(Box::new(live), DisconnectReason::Shutdown).await;
        assert_eq!(start.elapsed(), drain, "one deadline for both steps");
    }
}
