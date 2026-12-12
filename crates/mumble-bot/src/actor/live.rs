//! Per-connection wiring of the actor and its teardown.
//!
//! [`Live`] holds what exists only while a connection is up: the reader and writer tasks, the channel they feed,
//! the ping FIFO and the keep-alive clock. The actor processes the inbound channel in batches (see
//! [`Actor::handle_inbound`]) and tears the connection down when anything ends it.
//!
//! # The order of the event loop
//!
//! [`Actor::step_connected`] selects with `biased;`: the arms that are rarely ready come first and the high-volume arms
//! last, so that a stream of messages from the server can never starve the shutdown, the connection tasks or the
//! keep-alive. The order is: requests (a shutdown), connection tasks, the keep-alive tick, the drain deadline, the
//! limiter, and then the inbound messages, the voice task and the blob reads. The keep-alive comes before the inbound
//! messages because the ping it writes is what keeps the server from dropping a client it has heard nothing from: a
//! long burst from a large server (inbound ready at every poll) must not delay it. Requests come from the local
//! process through a bounded queue and at most [`REQUEST_BATCH_LIMIT`] are taken per round, so they can delay the
//! inbound processing but not the keep-alive.
//!
//! With the keep-alive first, a tick can win against a pong that is already queued in the same poll. A tick that the
//! rule declares dead therefore first takes what the inbound channel already holds (never awaiting), and the
//! connection ends only if no pong was among it.

use std::sync::Arc;

use mumble_client::connection::Connection;
use mumble_client::message::Message;
use mumble_client::ping::{KeepAlive, Tick};
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinSet};
use tokio::time::{Instant, sleep_until, timeout_at};
use tracing::{Instrument as _, debug, info, info_span, warn};
use zeroize::Zeroize;

use super::commands::Lanes;
use super::{Actor, Phase, Request};
use crate::blob_store::BlobRead;
use crate::clock;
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
    /// The keep-alive clock and the count of keep-alive pings unanswered since a pong of any ping arrived.
    keepalive: KeepAlive,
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
        let floor = config.limits.frame_limit();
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
        Self {
            connection,
            started: Instant::now(),
            tasks,
            inbound,
            control,
            fifo: crate::correlate::PingFifo::new(),
            next_ping: 1,
            keepalive: KeepAlive::new(&config.timeouts.to_link()),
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
        Self {
            connection: ConnectionSeq::new(1),
            started: Instant::now(),
            tasks: JoinSet::new(),
            inbound,
            control,
            fifo: crate::correlate::PingFifo::new(),
            next_ping: 1,
            keepalive: KeepAlive::new(&config.timeouts.to_link()),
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

    /// One tick of the keep-alive clock that is not dead: counts it, asks the voice task for its UDP ping and writes a
    /// TCP ping. [`Tick::Dead`] is the actor's to handle ([`Actor::keepalive_event`]).
    fn keepalive_tick(&mut self, tick: Tick) -> Flow {
        match tick {
            Tick::Dead { unanswered } => {
                warn!(unanswered, "the server stopped answering pings");
                Flow::Teardown(DisconnectReason::LivenessTimeout)
            }
            // Counted already: a ping the full lane cannot take still counts, a writer that does not drain is as
            // dead as a server that does not answer.
            Tick::Ping => {
                // The voice task pings over UDP with the same clock. Its UDP ping is asked for before the TCP ping of
                // the tick, as the official client sends it (`ServerHandler::sendPingInternal`) and as librumble's
                // `TransportPolicy` documents, so the server has usually counted it when it answers the TCP ping. The
                // two channels are independent: the order only makes the usual case likely, and the rule tolerates a
                // tick of lag.
                self.voice.notify(VoiceCommand::PingTick);
                let timestamp = self.next_ping_id();
                match self.control.try_send(WriterJob::Ping { timestamp }) {
                    Ok(()) => self.fifo.push(InFlight::keepalive(timestamp, Instant::now())),
                    Err(error) => debug!(%error, "keep-alive ping not queued"),
                }
                Flow::Continue
            }
        }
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
    Keepalive(Tick),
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
        // `biased;`: rarely ready arms first, the high-volume arms last (see the module documentation).
        let event = tokio::select! {
            biased;
            request = self.requests.recv(), if self.requests_open => LiveEvent::Request(request),
            Some(joined) = live.tasks.join_next() => LiveEvent::Task(joined),
            tick = live.keepalive.tick() => LiveEvent::Keepalive(tick),
            () = sleep_until(drain_deadline.unwrap_or_else(Instant::now)), if drain_deadline.is_some() => {
                LiveEvent::DrainElapsed
            }
            () = sleep_until(limiter_wake.unwrap_or_else(Instant::now)), if limiter_wake.is_some() => {
                LiveEvent::LimiterDue
            }
            item = live.inbound.recv() => LiveEvent::Inbound(item),
            request = live.voice.recv() => LiveEvent::Voice(request),
            read = live.blob_results.recv() => LiveEvent::BlobRead(read),
        };
        let flow = match event {
            LiveEvent::Request(request) => self.live_request(&mut live, request),
            LiveEvent::Inbound(Some(item)) => self.handle_inbound(&mut live, item),
            LiveEvent::Inbound(None) => {
                warn!("the connection tasks ended without a report");
                Flow::Teardown(DisconnectReason::Internal)
            }
            LiveEvent::Keepalive(tick) => self.keepalive_event(&mut live, tick),
            LiveEvent::Task(Err(error)) if error.is_panic() => {
                warn!(%error, "a connection task panicked");
                Flow::Teardown(DisconnectReason::Internal)
            }
            // The limiter's wake-up only needs the dispatch that follows every event.
            LiveEvent::Task(_) | LiveEvent::LimiterDue => Flow::Continue,
            LiveEvent::DrainElapsed => Flow::Teardown(DisconnectReason::Shutdown),
            LiveEvent::Voice(VoiceToActor::SendCryptSetup(message)) => {
                if let Err(error) = live.control.try_send(WriterJob::CryptSetup(message)) {
                    debug!(%error, "a CryptSetup of the voice task was not queued");
                    // Recovered here, so that it is wiped instead of freed with its contents.
                    if let WriterJob::CryptSetup(mut message) = error.into_inner() {
                        message.zeroize();
                    }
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
                    self.bandwidth.send_replace(bits_per_second);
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

    /// One tick of the keep-alive clock. A tick the rule declares dead first takes the pongs already queued: the
    /// keep-alive arm comes before the inbound arm, so a pong that is ready in the same poll as the tick has not been
    /// read yet. The connection ends only if the count of unanswered pings is still at the limit afterwards; when a
    /// pong was among the queued items the tick is a missed one (no ping is written for it, the next tick follows one
    /// interval later).
    ///
    /// The drain never awaits and takes at most [`BATCH_LIMIT`] batches of what the channel already holds.
    fn keepalive_event(&mut self, live: &mut Live, tick: Tick) -> Flow {
        let Tick::Dead { unanswered } = tick else {
            return live.keepalive_tick(tick);
        };
        for _ in 0..BATCH_LIMIT {
            if live.keepalive.in_flight() < unanswered {
                break;
            }
            let Ok(item) = live.inbound.try_recv() else { break };
            if let teardown @ Flow::Teardown(_) = self.handle_inbound(live, item) {
                return teardown;
            }
        }
        if live.keepalive.in_flight() < unanswered {
            debug!(unanswered, "a pong was queued behind the dead tick; the tick is missed");
            return Flow::Continue;
        }
        live.keepalive_tick(tick)
    }

    /// Starts the drain: no command is accepted from now on, those in flight get `shutdown_drain` to finish.
    fn begin_shutdown(&mut self, live: &mut Live) -> Flow {
        self.stopping = true;
        if live.closing.is_none() {
            live.closing = Some(clock::deadline(Instant::now(), self.config.timeouts.shutdown_drain));
        }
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
        let mut pong: Option<(Option<u64>, Option<u32>)> = None;
        let mut end = None;
        let mut error = None;
        let mut item = Some(first);
        let mut count = 0_usize;
        while let Some(current) = item.take() {
            match current {
                Inbound::Message { mut message, permit } => {
                    // The bytes go back to the budget once the actor has taken the message.
                    drop(permit);
                    count += 1;
                    if let Message::Ping(ping) = *message {
                        pong = Some((ping.timestamp, ping.good));
                        break;
                    }
                    forward_to_voice(live, &message, &self.stats);
                    let applied = self.state.apply(&message);
                    // A `CryptSetup` carries key material: the voice task has its own copy, and this one is wiped.
                    if let Message::CryptSetup(setup) = &mut *message {
                        setup.zeroize();
                    }
                    match applied {
                        Ok(changes) => {
                            self.keep_blobs(&changes);
                            if let Some(denial) = live.fifo.observe(&message, &changes) {
                                events.push(Event::UnattributedDenial(denial));
                            }
                            events.extend(changes.into_iter().filter_map(event_of));
                        }
                        Err(state_error) => {
                            error = Some(DisconnectReason::Protocol(state_error.protocol_error()));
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
        if let Some((timestamp, good)) = pong
            && let Some(reason) = self.on_pong(live, timestamp, good)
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
    ///
    /// The pong of a keep-alive ping goes on to the voice task with the server's `good` count (absent: 0), where the
    /// transport rule reads it. The pongs of command barriers do not: the rule evaluates at the keep-alive's own
    /// pace, and a burst of barrier pongs would fill the voice task's command channel up to its control reserve.
    fn on_pong(&mut self, live: &mut Live, timestamp: Option<u64>, good: Option<u32>) -> Option<DisconnectReason> {
        // Any pong proves that the server is alive, whether or not a window is waiting for it.
        live.keepalive.on_pong();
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
                if closed.is_keepalive() {
                    live.voice.notify(VoiceCommand::TcpPong {
                        remote_good: good.unwrap_or(0),
                    });
                }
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
            let deadline = clock::deadline(Instant::now(), self.config.timeouts.shutdown_drain);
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
        let limit_refusal = matches!(&reason, DisconnectReason::Protocol(error) if error.is_limit_refusal());
        self.publish(Some(connection), vec![Event::Disconnected { connection, reason }]);
        if self.stopping || !self.config.reconnect.enabled {
            self.phase = Phase::Stopped;
            return;
        }
        // A cap hit after the sync is as deterministic as one hit during the handshake: the policy for rejections applies.
        let delay = if limit_refusal {
            super::reject_delay(&self.config.reconnect, &mut self.backoff)
        } else {
            Some(self.backoff.next_delay())
        };
        match delay {
            Some(delay) => self.wait(delay),
            None => self.phase = Phase::Stopped,
        }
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
        ReaderEnd::Protocol(error) => DisconnectReason::Protocol(error),
        ReaderEnd::Detached => DisconnectReason::Internal,
    }
}

fn writer_reason(end: WriterEnd) -> DisconnectReason {
    match end {
        // The writer only closes on the actor's request, which is a shutdown.
        WriterEnd::Closed => DisconnectReason::Shutdown,
        WriterEnd::Io(error) => DisconnectReason::Io(error),
        WriterEnd::Internal | WriterEnd::Detached => DisconnectReason::Internal,
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ProtocolError;

    #[test]
    fn a_lost_task_is_a_defect_of_the_bot_not_of_the_server() {
        assert!(matches!(reader_reason(ReaderEnd::Detached), DisconnectReason::Internal));
        assert!(matches!(writer_reason(WriterEnd::Detached), DisconnectReason::Internal));
        assert!(matches!(writer_reason(WriterEnd::Internal), DisconnectReason::Internal));
    }

    #[test]
    fn what_the_server_sent_is_a_protocol_error_and_a_transport_error_is_io() {
        let broken = ProtocolError::FrameTooLarge { length: 9 };
        assert!(matches!(
            reader_reason(ReaderEnd::Protocol(broken)),
            DisconnectReason::Protocol(ProtocolError::FrameTooLarge { length: 9 })
        ));
        assert!(matches!(
            reader_reason(ReaderEnd::Io(Arc::new(std::io::Error::other("reset")))),
            DisconnectReason::Io(_)
        ));
    }
    use std::future::Future;
    use std::pin::Pin;
    use std::time::Duration;

    use mumble_client::message::SecretCryptSetup;
    use mumble_client::mumble_proto::tcp::CryptSetup;
    use tokio::sync::watch;

    use super::*;
    use crate::bot::ConnectionStatus;
    use crate::budget::ConnectionBudget;
    use crate::command::CommandKind;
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
            certificate: watch::channel(None).0,
        });
        actor.stopping = true;
        // The writer's lane has room for the close request and is never read; the reader never ends.
        let (control, _writer) = mpsc::channel(4);
        let mut live = Live::detached(&config, SessionId(1), control);
        let (_inbound_tx, inbound) = mpsc::channel(1);
        live.inbound = inbound;
        // The voice task is built but never run, so it never acknowledges the close.
        let setup = SecretCryptSetup::from(CryptSetup {
            key: Some(vec![1; 16]),
            client_nonce: Some(vec![2; 16]),
            server_nonce: Some(vec![3; 16]),
        });
        let (lane, _lane_rx) = mpsc::channel(4);
        let (voice, _stuck) = voice::start(
            crate::config::AudioChannels::Mono,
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
        live.voice = voice;
        let start = Instant::now();
        actor.teardown(Box::new(live), DisconnectReason::Shutdown).await;
        assert_eq!(start.elapsed(), drain, "one deadline for both steps");
    }

    /// The actor, `Live` with a running-voice link whose commands the test reads, and the writer's end of the
    /// control lane. Nothing runs: the test drives the actor's methods.
    fn rig() -> (Actor, Live, mpsc::Receiver<VoiceCommand>, mpsc::Receiver<WriterJob>) {
        let (actor, live, commands, writer, _requests) = rig_with_requests();
        (actor, live, commands, writer)
    }

    /// Like [`rig`], and the sender of the actor's request channel, which the caller keeps open (a closed channel is
    /// a request to shut down).
    fn rig_with_requests() -> (
        Actor,
        Live,
        mpsc::Receiver<VoiceCommand>,
        mpsc::Receiver<WriterJob>,
        mpsc::Sender<Request>,
    ) {
        let config = Arc::new(BotConfig::new("mumble.example.org", 64738, "alice").with_rate_limit(
            crate::config::RateLimitConfig {
                enabled: false,
                ..crate::config::RateLimitConfig::default()
            },
        ));
        let (request_tx, requests) = mpsc::channel(8);
        let (status, _) = watch::channel(ConnectionStatus::Stopped);
        let (state, _) = watch::channel(Arc::new(ServerState::disconnected(0)));
        let (events, _) = tokio::sync::broadcast::channel(4);
        let actor = Actor::new(super::super::Args {
            config: Arc::clone(&config),
            connector: Arc::new(NeverConnects),
            requests,
            status,
            state,
            events,
            stats: Arc::new(StatsAtomics::default()),
            voice_packets: None,
            first: None,
            certificate: watch::channel(None).0,
        });
        let (control, writer) = mpsc::channel(64);
        let mut live = Live::detached(&config, SessionId(1), control);
        let (commands, command_rx) = mpsc::channel(16);
        let (_to_actor, from_task) = mpsc::channel(16);
        live.voice = VoiceLink::Running {
            commands,
            from_task,
            tunnel: None,
            sink: None,
        };
        (actor, live, command_rx, writer, request_tx)
    }

    /// Delivers a pong of `timestamp` carrying `good` the way the reader does.
    async fn pong(actor: &mut Actor, live: &mut Live, timestamp: u64, good: Option<u32>) -> Flow {
        let ping = mumble_client::mumble_proto::tcp::Ping {
            timestamp: Some(timestamp),
            good,
            ..Default::default()
        };
        let permit = ByteBudget::new(16).acquire(1).await;
        actor.handle_inbound(
            live,
            Inbound::Message {
                message: Box::new(Message::Ping(ping)),
                permit,
            },
        )
    }

    fn keepalive_timestamp(writer: &mut mpsc::Receiver<WriterJob>) -> u64 {
        match writer.try_recv().expect("a keep-alive ping was queued") {
            WriterJob::Ping { timestamp } => timestamp,
            _ => panic!("not a ping"),
        }
    }

    /// The pong of a keep-alive ping reaches the voice task after the tick's `PingTick`, with the server's count
    /// (absent: 0).
    #[tokio::test]
    async fn a_keepalive_pong_hands_the_servers_count_to_the_voice_task() {
        let (mut actor, mut live, mut voice, mut writer) = rig();
        for (good, expected) in [(Some(7), 7), (None, 0)] {
            assert!(matches!(live.keepalive_tick(Tick::Ping), Flow::Continue));
            let timestamp = keepalive_timestamp(&mut writer);
            assert!(matches!(voice.try_recv(), Ok(VoiceCommand::PingTick)));
            assert!(voice.try_recv().is_err(), "nothing before the pong");
            assert!(matches!(
                pong(&mut actor, &mut live, timestamp, good).await,
                Flow::Continue
            ));
            match voice.try_recv() {
                Ok(VoiceCommand::TcpPong { remote_good }) => assert_eq!(remote_good, expected),
                other => panic!("expected the pong for {good:?}, got {other:?}"),
            }
            assert!(voice.try_recv().is_err(), "one command per pong");
        }
    }

    /// The pong of a command's barrier closes its window and goes no further: the transport rule evaluates at the
    /// keep-alive's own pace.
    #[tokio::test]
    async fn a_barrier_pong_is_not_handed_to_the_voice_task() {
        let (mut actor, mut live, mut voice, mut writer) = rig();
        let (reply, mut answer) = tokio::sync::oneshot::channel();
        actor.accept(&mut live, CommandKind::SetSelfMute(true), reply);
        actor.dispatch(&mut live);
        let WriterJob::Command { barrier, .. } = writer.try_recv().expect("the command was written") else {
            panic!("not a command");
        };
        assert!(matches!(
            pong(&mut actor, &mut live, barrier, Some(9)).await,
            Flow::Continue
        ));
        assert!(answer.try_recv().is_ok(), "the barrier's window was closed");
        assert!(voice.try_recv().is_err(), "a barrier pong is not a keep-alive pong");
    }

    /// Thirty-two barrier pongs while the voice task does not run leave the command channel with room: a play
    /// request still reaches it. Handing every pong over would fill the channel up to its control reserve, and
    /// `play` would answer `NotConnected`.
    #[tokio::test]
    async fn a_burst_of_barrier_pongs_does_not_crowd_out_a_play() {
        let (mut actor, mut live, mut voice, mut writer) = rig();
        let mut answers = Vec::new();
        for index in 0..32 {
            let (reply, answer) = tokio::sync::oneshot::channel();
            actor.accept(&mut live, CommandKind::SetSelfMute(index % 2 == 0), reply);
            actor.dispatch(&mut live);
            let WriterJob::Command { barrier, .. } = writer.try_recv().expect("the command was written") else {
                panic!("not a command");
            };
            pong(&mut actor, &mut live, barrier, Some(1)).await;
            answers.push(answer);
        }
        assert!(answers.iter_mut().all(|answer| answer.try_recv().is_ok()));
        let (reply, mut played) = tokio::sync::oneshot::channel();
        live.voice.play(voice::PlayRequest {
            source: Box::new(std::io::Cursor::new(Vec::new())),
            gain: voice::Gain::UNITY,
            reply,
        });
        assert!(matches!(voice.try_recv(), Ok(VoiceCommand::Play(_))));
        assert!(played.try_recv().is_err(), "the request was queued, not refused");
    }

    const INTERVAL: Duration = Duration::from_secs(5);

    /// Gives `actor` the connection `live` with a fresh inbound channel, whose sender is returned.
    fn connect(actor: &mut Actor, mut live: Live) -> mpsc::Sender<Inbound> {
        let (inbound_tx, inbound) = mpsc::channel(INBOUND_CAPACITY);
        live.inbound = inbound;
        actor.phase = Phase::Connected(Box::new(live));
        inbound_tx
    }

    /// Runs `ticks` keep-alive ticks of a connection that nobody answers, the way the actor does, and returns the
    /// timestamp of the first ping: the
    /// server answers in order, so its pong is the next to arrive.
    async fn unanswered_ticks(live: &mut Live, writer: &mut mpsc::Receiver<WriterJob>, ticks: u32) -> u64 {
        let mut first = None;
        for _ in 0..ticks {
            tokio::time::advance(INTERVAL).await;
            let tick = live.keepalive.tick().await;
            assert!(matches!(tick, Tick::Ping), "{tick:?}");
            assert!(matches!(live.keepalive_tick(tick), Flow::Continue));
            let timestamp = keepalive_timestamp(writer);
            first.get_or_insert(timestamp);
        }
        first.unwrap_or_default()
    }

    fn pong_message(timestamp: u64, permit: tokio::sync::OwnedSemaphorePermit) -> Inbound {
        Inbound::Message {
            message: Box::new(Message::Ping(mumble_client::mumble_proto::tcp::Ping {
                timestamp: Some(timestamp),
                ..Default::default()
            })),
            permit,
        }
    }

    /// The fifth tick of a connection whose first ping was answered in the same poll: the pong is queued, the tick is
    /// due. The connection stays up whatever the order of the two, so the test repeats against a random select.
    #[tokio::test(start_paused = true)]
    async fn a_queued_pong_beats_a_simultaneous_fifth_tick() {
        for round in 0..64 {
            let (mut actor, mut live, _voice, mut writer, _requests) = rig_with_requests();
            let first = unanswered_ticks(&mut live, &mut writer, 4).await;
            assert_eq!(live.keepalive.in_flight(), 4);
            let inbound = connect(&mut actor, live);
            let permit = ByteBudget::new(16).acquire(1).await;
            inbound.send(pong_message(first, permit)).await.unwrap();
            tokio::time::advance(INTERVAL).await;
            actor.step_connected().await;
            let Phase::Connected(live) = &actor.phase else {
                panic!("round {round}: the connection was torn down although a pong was queued");
            };
            assert_eq!(live.keepalive.in_flight(), 0, "round {round}: the pong was read");
            assert!(
                writer.try_recv().is_err(),
                "round {round}: a missed tick writes no ping"
            );
        }
    }

    /// With no pong queued, the fifth tick ends the connection.
    #[tokio::test(start_paused = true)]
    async fn a_dead_tick_without_a_queued_pong_still_tears_down() {
        let (mut actor, mut live, _voice, mut writer, _requests) = rig_with_requests();
        unanswered_ticks(&mut live, &mut writer, 4).await;
        let _inbound = connect(&mut actor, live);
        tokio::time::advance(INTERVAL).await;
        actor.step_connected().await;
        assert!(
            matches!(actor.phase, Phase::Waiting { .. }),
            "the connection ended and a retry is scheduled"
        );
    }

    /// Items that are not pongs do not save the connection: the drain looks at the count, not at the queue.
    #[tokio::test(start_paused = true)]
    async fn a_dead_tick_with_other_queued_items_still_tears_down() {
        let (mut actor, mut live, _voice, mut writer, _requests) = rig_with_requests();
        unanswered_ticks(&mut live, &mut writer, 4).await;
        let inbound = connect(&mut actor, live);
        for _ in 0..8 {
            inbound.send(Inbound::Written { id: 999 }).await.unwrap();
        }
        tokio::time::advance(INTERVAL).await;
        actor.step_connected().await;
        assert!(matches!(actor.phase, Phase::Waiting { .. }));
    }

    /// A server that keeps the inbound channel full does not delay the keep-alive: a ping is written at every interval.
    #[tokio::test(start_paused = true)]
    async fn a_flooding_server_does_not_stop_the_keep_alive() {
        for round in 0..16 {
            let (mut actor, live, _voice, mut writer, _requests) = rig_with_requests();
            let inbound = connect(&mut actor, live);
            for interval in 0..3 {
                // Full before every step: the inbound arm is ready at every poll.
                while inbound.try_send(Inbound::Written { id: 999 }).is_ok() {}
                tokio::time::advance(INTERVAL).await;
                actor.step_connected().await;
                assert!(
                    matches!(writer.try_recv(), Ok(WriterJob::Ping { .. })),
                    "round {round}, interval {interval}: no keep-alive ping while the server floods"
                );
            }
        }
    }

    /// A shutdown request is taken before the inbound messages that are ready in the same poll.
    #[tokio::test(start_paused = true)]
    async fn a_shutdown_beats_ready_inbound() {
        for round in 0..16 {
            let (mut actor, live, _voice, _writer, requests) = rig_with_requests();
            let inbound = connect(&mut actor, live);
            while inbound.try_send(Inbound::Written { id: 999 }).is_ok() {}
            requests.send(Request::Shutdown).await.unwrap();
            actor.step_connected().await;
            assert!(
                matches!(actor.phase, Phase::Stopped),
                "round {round}: the shutdown waited behind the inbound messages"
            );
        }
    }

    /// Two bandwidth changes on a voice queue that is full down to the reserve leave the reserve for the `CryptSetup`
    /// of the server: a change takes no slot of the queue.
    #[tokio::test(start_paused = true)]
    async fn two_bandwidth_changes_on_a_full_queue_do_not_take_the_crypt_setup_slot() {
        let (mut actor, mut live, mut voice, _writer, _requests) = rig_with_requests();
        for _ in 0..40 {
            live.voice.notify(VoiceCommand::PingTick);
        }
        let mut receiver = actor.bandwidth.subscribe();
        for bits_per_second in [50_000, 30_000] {
            let (reply, mut answered) = tokio::sync::oneshot::channel();
            let flow = actor.live_request(&mut live, Some(Request::SetBandwidth { bits_per_second, reply }));
            assert!(matches!(flow, Flow::Continue));
            assert_eq!(answered.try_recv(), Ok(()));
        }
        assert_eq!(
            *receiver.borrow_and_update(),
            30_000,
            "the voice task sees the last value"
        );
        forward_to_voice(
            &live,
            &Message::CryptSetup(
                CryptSetup {
                    key: Some(vec![1; 16]),
                    client_nonce: Some(vec![2; 16]),
                    server_nonce: Some(vec![3; 16]),
                }
                .into(),
            ),
            &actor.stats,
        );
        let mut kinds = Vec::new();
        while let Ok(command) = voice.try_recv() {
            kinds.push(match command {
                VoiceCommand::PingTick => "tick",
                VoiceCommand::CryptSetup(_) => "crypt",
                other => panic!("{other:?}"),
            });
        }
        assert_eq!(kinds.iter().filter(|kind| **kind == "crypt").count(), 1, "{kinds:?}");
        assert_eq!(
            kinds.len(),
            15,
            "the 14 ticks the hot path may take and the CryptSetup: {kinds:?}"
        );
    }

    /// A value set while no connection is up is the one the next connection starts with.
    #[tokio::test(start_paused = true)]
    async fn a_bandwidth_set_while_disconnected_is_kept_for_the_next_connection() {
        let (mut actor, _live, _voice, _writer, _requests) = rig_with_requests();
        let (reply, mut answered) = tokio::sync::oneshot::channel();
        actor.idle_request(Some(Request::SetBandwidth {
            bits_per_second: 41_000,
            reply,
        }));
        assert_eq!(answered.try_recv(), Ok(()));
        assert_eq!(*actor.bandwidth.subscribe().borrow(), 41_000);
    }
}
