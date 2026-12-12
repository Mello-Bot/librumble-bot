//! Acceptance, lanes and dispatch of commands.
//!
//! A command that a [`Bot`](crate::bot::Bot) method sends is checked locally ([`Actor::accept`]: target presence,
//! arguments, the server's text limits) and queued on one of two lanes. The unlimited lane is dispatched whenever
//! the ping FIFO and the writer's control lane have room. The limited lane (own `UserState`, channel creation,
//! text: the messages Murmur's leaky bucket counts) is dispatched in groups sized by the
//! [`BucketBound`](crate::ratelimit::BucketBound), and only while no group is in flight, so that the server's
//! bucket never overflows. There is no order between the lanes; within a lane commands are written in the order
//! they were accepted.
//!
//! The limited lane is dispatched first, so that it is never behind the unlimited lane for a free slot, and the
//! unlimited lane then stops short of the window by as many slots as the limited lane can use at once (the commands
//! it holds, at most the bucket's burst and at most all but one slot). Without that a lane of blob requests refills
//! every slot a pong frees before the limited lane is looked at, and texts would wait until the blob requests ran
//! out. A limited command that arrives when the window is already full of unlimited commands waits for the answers
//! that free its slots, one window at most, and not for the backlog of the unlimited lane; the commands of its group
//! that did not find room wait for the answer of the first part of the group, which is one more window.
//!
//! The actor only ever `try_send`s to the writer. A full control lane leaves the command at the head of its lane
//! and the next event (a pong frees a slot) dispatches again.
//!
//! A blob command (`user_comment`, `user_texture`, `channel_description`) is answered without the server when the
//! content is inline, empty or in the in-memory cache. When only the on-disk cache can have it, the command is
//! parked while the blob store reads the file, and joins the unlimited lane as a `RequestBlob` on a miss.

use std::collections::VecDeque;
use std::sync::Arc;

use tokio::sync::mpsc::error::TrySendError;
use tokio::time::Instant;
use tracing::{debug, error};

use super::Actor;
use super::live::Live;
use crate::blob_store::BlobRead;
use crate::command::{Answer, CommandError, CommandKind, Matcher, NoEffectReason, Outcome, Reply, Requested, Wire};
use crate::correlate::InFlight;
use crate::ids::BlobHash;
use crate::io::WriterJob;
use crate::state::BlobField;

/// A command that passed the local checks and waits for its turn on a lane.
#[derive(Debug)]
struct Queued {
    wire: Box<Wire>,
    kind: CommandKind,
    reply: Reply,
}

/// A blob command that waits for the blob store to read its file.
#[derive(Debug)]
struct Parked {
    id: u64,
    /// The hash whose file is being read: the content is cached under it, whatever the field holds when the read
    /// returns.
    hash: BlobHash,
    kind: CommandKind,
    reply: Reply,
}

/// The two queues of accepted commands that have not been written yet, and the commands parked on a disk read.
#[derive(Debug, Default)]
pub(super) struct Lanes {
    limited: VecDeque<Queued>,
    unlimited: VecDeque<Queued>,
    parked: Vec<Parked>,
}

impl Lanes {
    /// Whether nothing waits on either lane or on the blob store.
    pub(super) fn is_empty(&self) -> bool {
        self.limited.is_empty() && self.unlimited.is_empty() && self.parked.is_empty()
    }

    fn lane(&mut self, limited: bool) -> &mut VecDeque<Queued> {
        if limited {
            &mut self.limited
        } else {
            &mut self.unlimited
        }
    }

    /// Drops the commands at the head of the limited lane whose caller stopped waiting.
    fn skip_cancelled_limited(&mut self) {
        while self.limited.front().is_some_and(|queued| queued.reply.is_closed()) {
            self.limited.pop_front();
        }
    }

    /// Fails every queued command: the connection ended before any of them was written.
    pub(super) fn fail_all(&mut self) {
        for queued in self.unlimited.drain(..).chain(self.limited.drain(..)) {
            let _ = queued.reply.send(Err(CommandError::ConnectionLost { written: false }));
        }
        for parked in self.parked.drain(..) {
            let _ = parked.reply.send(Err(CommandError::ConnectionLost { written: false }));
        }
    }
}

/// What the cheapest source of a blob command's content is.
enum BlobRoute {
    /// Answered without the server or the disk.
    Answered(Answer),
    /// Only the disk cache may have it.
    Disk(BlobHash),
    /// The server has to be asked.
    Server,
}

/// What sending the head of a lane came to.
enum Step {
    Sent,
    /// The lane holds nothing to send.
    Empty,
    /// The writer's control lane has no room (or is gone); the command stays at the head.
    Blocked,
}

impl Actor {
    /// Checks a command and queues it, or answers it at once with the reason it cannot be sent.
    pub(super) fn accept(&mut self, live: &mut Live, requested: impl Into<Requested>, reply: Reply) {
        if live.closing.is_some() {
            let _ = reply.send(Err(CommandError::Terminated));
            return;
        }
        let kind = match requested.into().resolve(&self.state, live.own) {
            Ok(kind) => kind,
            Err(error) => {
                debug!(%error, "command refused locally");
                let _ = reply.send(Err(error));
                return;
            }
        };
        let wire = match self.admit(live, &kind) {
            Ok(wire) => wire,
            Err(error) => {
                debug!(?kind, %error, "command refused locally");
                let _ = reply.send(Err(error));
                return;
            }
        };
        if let Some((kind, reply)) = self.route_blob(live, kind, reply) {
            self.enqueue(live, wire, kind, reply);
        }
    }

    /// Puts an accepted command on its lane, or refuses it when the lane is full.
    fn enqueue(&self, live: &mut Live, wire: Wire, kind: CommandKind, reply: Reply) {
        let limited = self.config.rate_limit.enabled && kind.is_limited(live.own);
        let lane = live.lanes.lane(limited);
        if lane.len() >= self.config.limits.lane_capacity {
            let _ = reply.send(Err(CommandError::QueueFull));
            return;
        }
        lane.push_back(Queued {
            wire: Box::new(wire),
            kind,
            reply,
        });
    }

    /// Answers or parks a blob command that the server need not be asked for. Any other command, and a blob
    /// command that needs the server, is handed back.
    fn route_blob(&mut self, live: &mut Live, kind: CommandKind, reply: Reply) -> Option<(CommandKind, Reply)> {
        let Some(route) = self.blob_route(&kind) else {
            return Some((kind, reply));
        };
        match route {
            BlobRoute::Answered(answer) => {
                let _ = reply.send(Ok(answer));
                None
            }
            BlobRoute::Server => Some((kind, reply)),
            BlobRoute::Disk(hash) => {
                if live.lanes.parked.len() >= self.config.limits.lane_capacity {
                    let _ = reply.send(Err(CommandError::QueueFull));
                    return None;
                }
                let Some(store) = &self.store else {
                    return Some((kind, reply));
                };
                let id = live.next_read_id();
                if store.try_read(id, hash.clone(), live.blob_sender()) {
                    live.lanes.parked.push(Parked { id, hash, kind, reply });
                    None
                } else {
                    // A full queue is a miss.
                    Some((kind, reply))
                }
            }
        }
    }

    /// Where the content of a blob command can come from; `None` for a command that is not a blob command.
    fn blob_route(&mut self, kind: &CommandKind) -> Option<BlobRoute> {
        let field = kind.blob_field(&self.state)?;
        let applied =
            |content: &[u8]| BlobRoute::Answered(Answer::Outcome(Outcome::Applied(kind.blob_payload(content))));
        Some(match field {
            BlobField::Inline(content) => applied(&content),
            BlobField::Empty => BlobRoute::Answered(Answer::Outcome(Outcome::NoEffect(NoEffectReason::Empty))),
            BlobField::Hash(hash) => match self.blobs.get(&hash) {
                Some(content) => applied(&content),
                None if self.store.is_some() => BlobRoute::Disk(hash),
                None => BlobRoute::Server,
            },
        })
    }

    /// The blob store answered a read. The content is cached under the hash that was read. The command is then
    /// routed against the state as it is now: answered from the content when the field still holds that hash,
    /// sent to the server on a miss, and routed again from scratch when the field changed while the file was read.
    pub(super) fn blob_read(&mut self, live: &mut Live, read: BlobRead) {
        let Some(position) = live.lanes.parked.iter().position(|parked| parked.id == read.id) else {
            return;
        };
        let Parked { hash, kind, reply, .. } = live.lanes.parked.swap_remove(position);
        if reply.is_closed() {
            debug!(?kind, "blob command cancelled while its file was read");
            return;
        }
        let content = read.content;
        if let Some(content) = &content {
            self.blobs.insert(hash.clone(), Arc::clone(content));
        }
        let still_requested = kind
            .blob_field(&self.state)
            .and_then(|field| field.hash().cloned())
            .is_some_and(|current| current == hash);
        if still_requested {
            if let Some(content) = content {
                let answer = match kind.check_present(&self.state) {
                    Ok(()) => Outcome::Applied(kind.blob_payload(&content)),
                    Err(_) => Outcome::NoEffect(NoEffectReason::TargetGone),
                };
                let _ = reply.send(Ok(Answer::Outcome(answer)));
            } else {
                // A miss: ask the server, which answers either way.
                let wire = kind.wire(live.own);
                self.enqueue(live, wire, kind, reply);
            }
            return;
        }
        // The field changed while the file was read: what was read answers another blob.
        if kind.check_present(&self.state).is_err() {
            let _ = reply.send(Ok(Answer::Outcome(Outcome::NoEffect(NoEffectReason::TargetGone))));
        } else if let Some((kind, reply)) = self.route_blob(live, kind, reply) {
            let wire = kind.wire(live.own);
            self.enqueue(live, wire, kind, reply);
        }
    }

    /// The local checks of the plan's accept step; the state is read as of the last message received.
    fn admit(&self, live: &Live, kind: &CommandKind) -> Result<Wire, CommandError> {
        kind.validate()?;
        kind.check_present(&self.state)?;
        let wire = kind.wire(live.own);
        if let Some(info) = self.state.connection() {
            wire.check_limits(&info.text_limits).map_err(CommandError::Rejected)?;
        }
        Ok(wire)
    }

    /// Writes what the lanes and the limiter allow: the limited lane first, then the unlimited lane up to the
    /// window less the slots the limited lane keeps.
    pub(super) fn dispatch(&mut self, live: &mut Live) {
        self.dispatch_limited(live);
        let max_in_flight = self.config.limits.max_in_flight;
        // A window of one slot has nothing to keep: the unlimited lane would never be sent. The limited lane is
        // paced by the bucket, so it does not shut the other lane out either.
        let burst = usize::try_from(self.config.rate_limit.burst).unwrap_or(usize::MAX);
        let kept = live.lanes.limited.len().min(burst).min(max_in_flight.saturating_sub(1));
        while live.fifo.len() < max_in_flight - kept {
            if !matches!(self.send_head(live, false), Step::Sent) {
                break;
            }
        }
    }

    /// Sends one group of the limited lane when the bucket bound allows it and arms the wake-up otherwise.
    fn dispatch_limited(&mut self, live: &mut Live) {
        let now = Instant::now();
        live.lanes.skip_cancelled_limited();
        live.limiter_wake = None;
        if live.lanes.limited.is_empty() || live.bound.in_flight() > 0 {
            return;
        }
        let room = self.config.limits.max_in_flight.saturating_sub(live.fifo.len());
        let allowed = usize::try_from(live.bound.available(now)).unwrap_or(usize::MAX);
        let wanted = live.lanes.limited.len().min(allowed).min(room);
        let mut sent = 0_u32;
        for _ in 0..wanted {
            if !matches!(self.send_head(live, true), Step::Sent) {
                break;
            }
            sent += 1;
        }
        if sent > 0 {
            if !live.bound.begin_group(now, sent) {
                error!(sent, "the limiter refused a group that was already sent");
            }
            live.limiter_waiting = false;
            live.lanes.skip_cancelled_limited();
        }
        if live.lanes.limited.is_empty() || live.bound.in_flight() > 0 || live.bound.available(now) > 0 {
            return;
        }
        // The bound allows nothing yet: wake up when it does.
        live.limiter_wake = live.bound.next_available(now);
        if !live.limiter_waiting {
            live.limiter_waiting = true;
            self.stats.add_limiter_wait();
        }
    }

    /// Writes the command at the head of a lane (cancelled ones are dropped on the way) and registers its window.
    fn send_head(&mut self, live: &mut Live, limited: bool) -> Step {
        loop {
            let Some(queued) = live.lanes.lane(limited).pop_front() else {
                return Step::Empty;
            };
            if queued.reply.is_closed() {
                debug!(kind = ?queued.kind, "command cancelled before it was sent");
                continue;
            }
            let Queued { wire, kind, reply } = queued;
            let barrier = live.next_ping_id();
            let job = WriterJob::Command { message: wire, barrier };
            match live.control.try_send(job) {
                Ok(()) => {
                    let now = Instant::now();
                    debug!(?kind, barrier, "command sent");
                    let matcher = Matcher::new(kind, live.own);
                    live.fifo.push(InFlight::command(barrier, now, limited, matcher, reply));
                    self.stats.observe_in_flight(live.fifo.len());
                    return Step::Sent;
                }
                Err(TrySendError::Full(job) | TrySendError::Closed(job)) => {
                    // The job is the one just built, so it still holds the message.
                    let WriterJob::Command { message, .. } = job else {
                        let _ = reply.send(Err(CommandError::ConnectionLost { written: false }));
                        return Step::Blocked;
                    };
                    live.lanes.lane(limited).push_front(Queued {
                        wire: message,
                        kind,
                        reply,
                    });
                    return Step::Blocked;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    use mumble_client::message::Message;
    use mumble_client::mumble_proto::tcp::UserState;
    use tokio::sync::{broadcast, mpsc, oneshot, watch};

    use super::*;
    use crate::bot::ConnectionStatus;
    use crate::budget::ConnectionBudget;
    use crate::command::{Answer, Payload, Wire};
    use crate::config::{BotConfig, RateLimitConfig, ResourceLimits, ServerAddress};
    use crate::connect::{ConnectError, Connector, Transport};
    use crate::ids::SessionId;
    use crate::state::ServerState;
    use crate::stats::StatsAtomics;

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

    type Answers = oneshot::Receiver<Result<Answer, CommandError>>;

    fn actor_with(config: BotConfig) -> (Actor, Arc<BotConfig>) {
        let config = Arc::new(config);
        let (_request_tx, requests) = mpsc::channel(1);
        let (status, _) = watch::channel(ConnectionStatus::Stopped);
        let (state, _) = watch::channel(Arc::new(ServerState::disconnected(0)));
        let (events, _) = broadcast::channel(4);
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
        (actor, config)
    }

    fn self_mute(actor: &mut Actor, live: &mut Live, value: bool) -> Answers {
        let (reply, answers) = oneshot::channel();
        actor.accept(live, CommandKind::SetSelfMute(value), reply);
        answers
    }

    fn muted(job: WriterJob) -> (bool, u64) {
        let WriterJob::Command { message, barrier } = job else {
            panic!("not a command");
        };
        let Wire::UserState(UserState {
            self_mute: Some(value), ..
        }) = *message
        else {
            panic!("not a self mute");
        };
        (value, barrier)
    }

    #[tokio::test]
    async fn writer_full_keeps_command_at_lane_head() {
        // The limiter is off, so the commands share the unlimited lane, and the writer's lane holds one job.
        let limits = ResourceLimits {
            lane_capacity: 4,
            ..ResourceLimits::default()
        };
        let config = BotConfig::new("mumble.example.org", 64738, "alice")
            .with_limits(limits)
            .with_rate_limit(RateLimitConfig {
                enabled: false,
                ..RateLimitConfig::default()
            });
        let (mut actor, config) = actor_with(config);
        let (control, mut writer) = mpsc::channel(1);
        let mut live = Live::detached(&config, SessionId(1), control);
        let mut answers: Vec<Answers> = (0..4)
            .map(|index| self_mute(&mut actor, &mut live, index % 2 == 0))
            .collect();
        actor.dispatch(&mut live);
        // One job fits; the rest wait in order, and nothing was registered for them.
        assert_eq!(live.fifo.len(), 1);
        let (value, first) = muted(writer.try_recv().unwrap());
        assert!(value);
        assert!(writer.try_recv().is_err());
        for (expected, registered) in [(false, 2), (true, 3), (false, 4)] {
            actor.dispatch(&mut live);
            assert_eq!(live.fifo.len(), registered, "the head moved, the others stayed");
            let (value, barrier) = muted(writer.try_recv().unwrap());
            assert_eq!(value, expected);
            assert!(barrier > first, "barriers follow the submission order");
        }
        assert!(live.lanes.is_empty());
        // A fifth command finds room in the lane again.
        drop(self_mute(&mut actor, &mut live, true));
        assert!(!live.lanes.is_empty());
        for answer in &mut answers {
            assert!(answer.try_recv().is_err(), "nobody was answered, nobody was failed");
        }
    }

    #[tokio::test]
    async fn a_full_lane_refuses_with_queue_full() {
        let limits = ResourceLimits {
            lane_capacity: 2,
            ..ResourceLimits::default()
        };
        let config = BotConfig::new("mumble.example.org", 64738, "alice")
            .with_limits(limits)
            .with_rate_limit(RateLimitConfig {
                enabled: false,
                ..RateLimitConfig::default()
            });
        let (mut actor, config) = actor_with(config);
        let (control, _writer) = mpsc::channel(1);
        let mut live = Live::detached(&config, SessionId(1), control);
        let _first = self_mute(&mut actor, &mut live, true);
        let _second = self_mute(&mut actor, &mut live, false);
        let mut third = self_mute(&mut actor, &mut live, true);
        assert_eq!(third.try_recv().unwrap().unwrap_err(), CommandError::QueueFull);
    }

    #[tokio::test]
    async fn cancelled_commands_are_dropped_at_the_head_and_not_sent() {
        let config = BotConfig::new("mumble.example.org", 64738, "alice");
        let (mut actor, config) = actor_with(config);
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let cancelled = self_mute(&mut actor, &mut live, true);
        let kept = self_mute(&mut actor, &mut live, false);
        drop(cancelled);
        actor.dispatch(&mut live);
        let (value, _) = muted(writer.try_recv().unwrap());
        assert!(!value, "the cancelled command was skipped");
        assert!(writer.try_recv().is_err());
        assert_eq!(live.fifo.len(), 1);
        drop(kept);
    }

    #[tokio::test]
    async fn a_command_cancelled_inside_a_group_is_not_sent() {
        let config = BotConfig::new("mumble.example.org", 64738, "alice");
        let (mut actor, config) = actor_with(config);
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let first = self_mute(&mut actor, &mut live, true);
        let middle = self_mute(&mut actor, &mut live, false);
        let last = self_mute(&mut actor, &mut live, true);
        drop(middle);
        actor.dispatch(&mut live);
        assert!(muted(writer.try_recv().unwrap()).0);
        assert!(
            muted(writer.try_recv().unwrap()).0,
            "the next one sent is the last, not the cancelled middle one"
        );
        assert!(writer.try_recv().is_err());
        assert_eq!(live.fifo.len(), 2);
        // The limiter was told about the two that went out, not three.
        assert_eq!(live.bound.in_flight(), 2);
        drop((first, last));
    }

    #[tokio::test]
    async fn a_cancelled_command_of_the_unlimited_lane_is_not_sent() {
        let config = BotConfig::new("mumble.example.org", 64738, "alice").with_rate_limit(RateLimitConfig {
            enabled: false,
            ..RateLimitConfig::default()
        });
        let (mut actor, config) = actor_with(config);
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let cancelled = self_mute(&mut actor, &mut live, false);
        let kept = self_mute(&mut actor, &mut live, true);
        drop(cancelled);
        actor.dispatch(&mut live);
        assert!(muted(writer.try_recv().unwrap()).0);
        assert!(writer.try_recv().is_err());
        drop(kept);
    }

    // ---- blob commands -------------------------------------------------------------------------------------

    use mumble_client::handshake::HandshakeOutcome;
    use mumble_client::mumble_proto::tcp::{ChannelState, UserState as ProtoUserState};

    use crate::ids::{ChannelId, ConnectionSeq};
    use crate::state::{StateLimits, StateMut};

    const BOB: SessionId = SessionId(2);

    /// The actor's state with the root, the bot (session 1) and `bob` (session 2) holding `comment` (inline when
    /// short, announced as a hash when long).
    fn actor_knowing_bob(actor: &mut Actor, comment: Option<&str>, hash: Option<&[u8]>) {
        let outcome = HandshakeOutcome {
            session: 1,
            ..HandshakeOutcome::default()
        };
        let limits = StateLimits {
            max_users: 10,
            max_channels: 10,
        };
        let mut state = StateMut::from_handshake(&outcome, ConnectionSeq::new(1), limits).unwrap();
        let mut feed = |message: Message| state.apply(&message).unwrap();
        feed(Message::ChannelState(ChannelState {
            channel_id: Some(0),
            name: Some("root".into()),
            ..ChannelState::default()
        }));
        for (session, name) in [(1, "alice"), (2, "bob")] {
            feed(Message::UserState(ProtoUserState {
                session: Some(session),
                name: Some(name.into()),
                channel_id: Some(0),
                ..ProtoUserState::default()
            }));
        }
        feed(Message::UserState(ProtoUserState {
            session: Some(BOB.0),
            comment: comment.map(str::to_owned),
            comment_hash: hash.map(<[u8]>::to_vec),
            ..ProtoUserState::default()
        }));
        actor.state = state;
    }

    fn comment_of_bob(actor: &mut Actor, live: &mut Live) -> Answers {
        let (reply, answers) = oneshot::channel();
        actor.accept(live, CommandKind::UserComment(BOB), reply);
        answers
    }

    fn text_of(answer: Answer) -> String {
        match answer {
            Answer::Outcome(Outcome::Applied(Payload::Text(text))) => text.to_string(),
            other => panic!("not an applied text: {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_inline_comment_is_answered_without_a_lane_or_a_message() {
        let (mut actor, config) = actor_with(BotConfig::new("mumble.example.org", 64738, "alice"));
        actor_knowing_bob(&mut actor, Some("<b>hi</b>"), None);
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let mut answers = comment_of_bob(&mut actor, &mut live);
        assert_eq!(text_of(answers.try_recv().unwrap().unwrap()), "<b>hi</b>");
        assert!(live.lanes.is_empty());
        actor.dispatch(&mut live);
        assert!(writer.try_recv().is_err(), "nothing was sent");
    }

    #[tokio::test]
    async fn a_missing_comment_is_answered_empty() {
        let (mut actor, config) = actor_with(BotConfig::new("mumble.example.org", 64738, "alice"));
        actor_knowing_bob(&mut actor, None, None);
        let (control, _writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let mut answers = comment_of_bob(&mut actor, &mut live);
        assert_eq!(
            answers.try_recv().unwrap().unwrap(),
            Answer::Outcome(Outcome::NoEffect(NoEffectReason::Empty))
        );
        assert!(live.lanes.is_empty());
    }

    #[tokio::test]
    async fn a_cached_blob_is_answered_and_an_unknown_one_is_requested() {
        let (mut actor, config) = actor_with(BotConfig::new("mumble.example.org", 64738, "alice"));
        actor_knowing_bob(&mut actor, None, Some(&[0xab; 20]));
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        // Unknown hash: a `RequestBlob` on the unlimited lane, written at dispatch.
        let mut requested = comment_of_bob(&mut actor, &mut live);
        assert!(requested.try_recv().is_err(), "not answered yet");
        actor.dispatch(&mut live);
        let WriterJob::Command { message, .. } = writer.try_recv().unwrap() else {
            panic!("not a command");
        };
        let Wire::RequestBlob(request) = *message else {
            panic!("not a blob request");
        };
        assert_eq!(request.session_comment, [BOB.0]);
        assert_eq!(live.bound.in_flight(), 0, "a blob request does not touch the limiter");
        // The same hash, once the content is cached: answered at once, nothing more is sent.
        actor
            .blobs
            .insert(BlobHash::new(&[0xab; 20]), Arc::from(&b"<p>long</p>"[..]));
        let mut cached = comment_of_bob(&mut actor, &mut live);
        assert_eq!(text_of(cached.try_recv().unwrap().unwrap()), "<p>long</p>");
        actor.dispatch(&mut live);
        assert!(writer.try_recv().is_err());
    }

    fn actor_with_store(dir: &std::path::Path) -> (Actor, Arc<BotConfig>) {
        actor_with(BotConfig::new("mumble.example.org", 64738, "alice").with_blob_dir(dir))
    }

    fn scratch_dir(name: &str) -> crate::test_dir::TestDir {
        crate::test_dir::TestDir::new(&format!("actor-{name}"))
    }

    #[tokio::test]
    async fn a_blob_is_parked_while_its_file_is_read_and_answered_from_it() {
        let dir = scratch_dir("parked");
        let (mut actor, config) = actor_with_store(&dir);
        actor_knowing_bob(&mut actor, None, Some(&[0xcd; 20]));
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let mut answers = comment_of_bob(&mut actor, &mut live);
        assert!(!live.lanes.is_empty(), "parked");
        actor.dispatch(&mut live);
        assert!(writer.try_recv().is_err(), "nothing is written while the file is read");
        assert!(answers.try_recv().is_err());
        let id = live.lanes.parked[0].id;
        actor.blob_read(
            &mut live,
            BlobRead {
                id,
                content: Some(Arc::from(&b"from disk"[..])),
            },
        );
        assert_eq!(text_of(answers.try_recv().unwrap().unwrap()), "from disk");
        assert!(live.lanes.is_empty());
        // The content is in memory now.
        let mut again = comment_of_bob(&mut actor, &mut live);
        assert_eq!(text_of(again.try_recv().unwrap().unwrap()), "from disk");
        assert!(live.lanes.parked.is_empty(), "no second read");
    }

    #[tokio::test]
    async fn a_read_is_cached_and_answered_under_the_hash_it_read() {
        let dir = scratch_dir("hash-changed");
        let (mut actor, config) = actor_with_store(&dir);
        let old = [0x61; 20];
        let new = [0x62; 20];
        actor_knowing_bob(&mut actor, None, Some(&old));
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let mut answers = comment_of_bob(&mut actor, &mut live);
        let id = live.lanes.parked[0].id;
        // Bob changes his comment while the file of the old hash is read.
        actor
            .state
            .apply(&Message::UserState(ProtoUserState {
                session: Some(BOB.0),
                comment_hash: Some(new.to_vec()),
                ..ProtoUserState::default()
            }))
            .unwrap();
        actor.blob_read(
            &mut live,
            BlobRead {
                id,
                content: Some(Arc::from(&b"old comment"[..])),
            },
        );
        assert_eq!(
            actor.blobs.get(&BlobHash::new(&new)),
            None,
            "the new hash is not given the old content"
        );
        assert!(
            actor.blobs.get(&BlobHash::new(&old)).is_some(),
            "the old content is cached under its own hash"
        );
        assert!(
            answers.try_recv().is_err(),
            "the old content does not answer the new comment"
        );
        assert_eq!(
            live.lanes.parked.len(),
            1,
            "the command is routed again and waits for the new file"
        );
        // The new file is missing: the server is asked.
        let id = live.lanes.parked[0].id;
        actor.blob_read(&mut live, BlobRead { id, content: None });
        actor.dispatch(&mut live);
        let WriterJob::Command { message, .. } = writer.try_recv().unwrap() else {
            panic!("not a command");
        };
        assert!(matches!(*message, Wire::RequestBlob(_)));
    }

    #[tokio::test]
    async fn a_missing_file_sends_the_parked_blob_to_the_server() {
        let dir = scratch_dir("miss");
        let (mut actor, config) = actor_with_store(&dir);
        actor_knowing_bob(&mut actor, None, Some(&[0xef; 20]));
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let mut answers = comment_of_bob(&mut actor, &mut live);
        let id = live.lanes.parked[0].id;
        actor.blob_read(&mut live, BlobRead { id, content: None });
        assert!(answers.try_recv().is_err(), "the server answers it now");
        actor.dispatch(&mut live);
        let WriterJob::Command { message, .. } = writer.try_recv().unwrap() else {
            panic!("not a command");
        };
        assert!(matches!(*message, Wire::RequestBlob(_)));
        // A result nobody waits for any more is ignored.
        actor.blob_read(&mut live, BlobRead { id, content: None });
        assert!(writer.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_command_cancelled_while_its_file_is_read_is_dropped() {
        let dir = scratch_dir("cancelled");
        let (mut actor, config) = actor_with_store(&dir);
        actor_knowing_bob(&mut actor, None, Some(&[0x12; 20]));
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let answers = comment_of_bob(&mut actor, &mut live);
        let id = live.lanes.parked[0].id;
        drop(answers);
        actor.blob_read(&mut live, BlobRead { id, content: None });
        assert!(live.lanes.is_empty(), "neither parked nor queued");
        actor.dispatch(&mut live);
        assert!(writer.try_recv().is_err(), "a cancelled blob request is not sent");
    }

    #[tokio::test]
    async fn parked_blobs_fail_when_the_connection_ends_and_hold_the_drain() {
        let dir = scratch_dir("teardown");
        let (mut actor, config) = actor_with_store(&dir);
        actor_knowing_bob(&mut actor, None, Some(&[0x34; 20]));
        let (control, _writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let mut answers = comment_of_bob(&mut actor, &mut live);
        assert!(
            !live.lanes.is_empty(),
            "a parked command keeps the shutdown drain waiting"
        );
        live.lanes.fail_all();
        assert_eq!(
            answers.try_recv().unwrap().unwrap_err(),
            CommandError::ConnectionLost { written: false }
        );
    }

    #[tokio::test]
    async fn parked_blobs_are_bounded_by_the_lane_capacity() {
        let dir = scratch_dir("bounded");
        let limits = ResourceLimits {
            lane_capacity: 2,
            ..ResourceLimits::default()
        };
        let (mut actor, config) = actor_with(
            BotConfig::new("mumble.example.org", 64738, "alice")
                .with_limits(limits)
                .with_blob_dir(&*dir),
        );
        actor_knowing_bob(&mut actor, None, Some(&[0x56; 20]));
        let (control, _writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, SessionId(1), control);
        let _first = comment_of_bob(&mut actor, &mut live);
        let _second = comment_of_bob(&mut actor, &mut live);
        let mut third = comment_of_bob(&mut actor, &mut live);
        assert_eq!(third.try_recv().unwrap().unwrap_err(), CommandError::QueueFull);
    }

    // ---- resolution against the accepting connection -------------------------------------------------------

    const NEW_OWN: SessionId = SessionId(5);

    /// The state of a reconnected bot: it is session 5 in channel 4, and session 1 (the bot's number on the
    /// connection before) belongs to bob in the root.
    fn actor_after_reconnect(actor: &mut Actor) {
        let outcome = HandshakeOutcome {
            session: NEW_OWN.0,
            ..HandshakeOutcome::default()
        };
        let limits = StateLimits {
            max_users: 10,
            max_channels: 10,
        };
        let mut state = StateMut::from_handshake(&outcome, ConnectionSeq::new(2), limits).unwrap();
        let mut feed = |message: Message| state.apply(&message).unwrap();
        for (id, name) in [(0, "root"), (4, "lounge")] {
            feed(Message::ChannelState(ChannelState {
                channel_id: Some(id),
                name: Some(name.into()),
                ..ChannelState::default()
            }));
        }
        for (session, name, channel) in [(1, "bob", 0), (NEW_OWN.0, "alice", 4)] {
            feed(Message::UserState(ProtoUserState {
                session: Some(session),
                name: Some(name.into()),
                channel_id: Some(channel),
                ..ProtoUserState::default()
            }));
        }
        actor.state = state;
    }

    fn accept_kind(actor: &mut Actor, live: &mut Live, kind: impl Into<Requested>) -> Answers {
        let (reply, answers) = oneshot::channel();
        actor.accept(live, kind, reply);
        answers
    }

    fn written(writer: &mut mpsc::Receiver<WriterJob>) -> Wire {
        let WriterJob::Command { message, .. } = writer.try_recv().unwrap() else {
            panic!("not a command");
        };
        *message
    }

    #[tokio::test]
    async fn join_channel_moves_the_own_session_of_the_accepting_connection() {
        let (mut actor, config) = actor_with(BotConfig::new("mumble.example.org", 64738, "alice"));
        actor_after_reconnect(&mut actor);
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, NEW_OWN, control);
        let answers = accept_kind(&mut actor, &mut live, Requested::JoinChannel(ChannelId(0)));
        actor.dispatch(&mut live);
        let Wire::UserState(message) = written(&mut writer) else {
            panic!("not a user state");
        };
        assert_eq!(message.session, Some(NEW_OWN.0), "the bot moves, not bob");
        assert_eq!(message.channel_id, Some(0));
        assert_eq!(live.bound.in_flight(), 1, "a move of the bot is rate limited");
        drop(answers);
    }

    #[tokio::test]
    async fn join_channel_of_an_unknown_channel_is_refused_locally() {
        let (mut actor, config) = actor_with(BotConfig::new("mumble.example.org", 64738, "alice"));
        actor_after_reconnect(&mut actor);
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, NEW_OWN, control);
        let mut answers = accept_kind(&mut actor, &mut live, Requested::JoinChannel(ChannelId(77)));
        assert_eq!(
            answers.try_recv().unwrap().unwrap_err(),
            CommandError::ChannelNotPresent(ChannelId(77))
        );
        actor.dispatch(&mut live);
        assert!(writer.try_recv().is_err());
    }

    fn text_to_current(actor: &mut Actor, live: &mut Live) -> Answers {
        accept_kind(actor, live, Requested::TextToCurrentChannel("hello".into()))
    }

    #[tokio::test]
    async fn a_text_to_the_current_channel_goes_to_the_channel_of_the_accepting_connections_own_session() {
        let (mut actor, config) = actor_with(BotConfig::new("mumble.example.org", 64738, "alice"));
        actor_after_reconnect(&mut actor);
        let (control, mut writer) = mpsc::channel(8);
        let mut live = Live::detached(&config, NEW_OWN, control);
        let answers = text_to_current(&mut actor, &mut live);
        actor.dispatch(&mut live);
        let Wire::TextMessage(message) = written(&mut writer) else {
            panic!("not a text");
        };
        assert_eq!(
            message.channel_id,
            [4],
            "the lounge, where session 5 is; bob's root is not it"
        );
        assert!(message.session.is_empty() && message.tree_id.is_empty());
        drop(answers);
    }

    #[tokio::test]
    async fn a_text_to_the_current_channel_without_an_own_user_is_not_connected() {
        let (mut actor, config) = actor_with(BotConfig::new("mumble.example.org", 64738, "alice"));
        actor_after_reconnect(&mut actor);
        let (control, mut writer) = mpsc::channel(8);
        // The connection's own session is not in the state (the state of another connection is held).
        let mut live = Live::detached(&config, SessionId(9), control);
        let mut answers = text_to_current(&mut actor, &mut live);
        assert_eq!(answers.try_recv().unwrap().unwrap_err(), CommandError::NotConnected);
        actor.dispatch(&mut live);
        assert!(writer.try_recv().is_err());
        assert!(live.lanes.is_empty());
    }

    // ---- the limited lane against a lane of blob requests --------------------------------------------------

    /// A bot with a window of `max_in_flight` commands and a bucket of `burst` that knows `bob` holding an announced
    /// comment, so that every `comment_of_bob` is a blob request on the unlimited lane (no store, nothing cached).
    fn window_of(max_in_flight: usize, burst: u32) -> (Actor, Live, Written) {
        let limits = ResourceLimits {
            max_in_flight,
            ..ResourceLimits::default()
        };
        let config = BotConfig::new("mumble.example.org", 64738, "alice")
            .with_limits(limits)
            .with_rate_limit(RateLimitConfig {
                burst,
                ..RateLimitConfig::default()
            });
        let (mut actor, config) = actor_with(config);
        actor_knowing_bob(&mut actor, None, Some(&[0x77; 20]));
        let (control, writer) = mpsc::channel(64);
        let live = Live::detached(&config, SessionId(1), control);
        (
            actor,
            live,
            Written {
                writer,
                pending: VecDeque::new(),
            },
        )
    }

    /// What the writer received, with the barriers of the commands still waiting for their pong.
    struct Written {
        writer: mpsc::Receiver<WriterJob>,
        pending: VecDeque<u64>,
    }

    impl Written {
        /// The kinds of the commands written since the last call, in order of writing.
        fn written(&mut self) -> Vec<&'static str> {
            let mut kinds = Vec::new();
            while let Ok(WriterJob::Command { message, barrier }) = self.writer.try_recv() {
                self.pending.push_back(barrier);
                kinds.push(match *message {
                    Wire::RequestBlob(_) => "blob",
                    Wire::UserState(_) => "user",
                    _ => "other",
                });
            }
            kinds
        }

        /// Answers the oldest command in flight, as the server's pong does.
        fn pong(&mut self, live: &mut Live) {
            let barrier = self.pending.pop_front().unwrap();
            let crate::correlate::PongResult::Closed(closed) = live.fifo.on_pong(barrier, Instant::now()) else {
                panic!("no window closed");
            };
            if closed.limited {
                live.bound.on_pong(Instant::now());
            }
        }
    }

    fn blobs(actor: &mut Actor, live: &mut Live, count: usize) -> Vec<Answers> {
        (0..count).map(|_| comment_of_bob(actor, live)).collect()
    }

    #[tokio::test]
    async fn the_limited_lane_is_written_before_the_unlimited_lane() {
        let (mut actor, mut live, mut wire) = window_of(4, 5);
        let _mutes: Vec<_> = (0..3).map(|_| self_mute(&mut actor, &mut live, true)).collect();
        let _blobs = blobs(&mut actor, &mut live, 6);
        actor.dispatch(&mut live);
        assert_eq!(
            wire.written(),
            ["user", "user", "user", "blob"],
            "the whole group of the limited lane, then what is left of the window"
        );
        assert_eq!(live.bound.in_flight(), 3);
    }

    #[tokio::test]
    async fn without_a_limited_command_the_unlimited_lane_uses_every_slot() {
        let (mut actor, mut live, mut wire) = window_of(4, 5);
        let _blobs = blobs(&mut actor, &mut live, 6);
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["blob"; 4]);
    }

    #[tokio::test]
    async fn a_cancelled_limited_command_keeps_no_slot() {
        let (mut actor, mut live, mut wire) = window_of(4, 5);
        let _blobs = blobs(&mut actor, &mut live, 6);
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["blob"; 4]);
        drop(self_mute(&mut actor, &mut live, true));
        wire.pong(&mut live);
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["blob"], "the freed slot goes to the unlimited lane");
        assert_eq!(live.fifo.len(), 4);
    }

    #[tokio::test]
    async fn texts_queued_behind_a_full_window_wait_for_one_window_not_for_the_backlog() {
        // The window is full of blob requests when three texts arrive and the unlimited lane holds 14 more.
        let (mut actor, mut live, mut wire) = window_of(6, 5);
        let _blobs = blobs(&mut actor, &mut live, 20);
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["blob"; 6]);
        let _mutes: Vec<_> = (0..3).map(|_| self_mute(&mut actor, &mut live, true)).collect();
        actor.dispatch(&mut live);
        assert!(wire.written().is_empty(), "the window is full");
        // The first answer frees a slot: the first text takes it at once.
        wire.pong(&mut live);
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["user"]);
        // The answers of the five blob requests ahead of it free the other slots, which the unlimited lane only
        // fills up to the slots the other two texts need.
        let mut written = Vec::new();
        for _ in 0..5 {
            wire.pong(&mut live);
            actor.dispatch(&mut live);
            written.extend(wire.written());
        }
        assert!(
            !written.contains(&"user"),
            "a text of the group waits for the group's answer"
        );
        // The answer of the first text lets the other two out together.
        wire.pong(&mut live);
        actor.dispatch(&mut live);
        let after = wire.written();
        assert_eq!(&after[..2], ["user", "user"], "{after:?}");
        assert!(
            live.lanes.unlimited.len() >= 8,
            "the texts were written while {} blob requests still wait",
            live.lanes.unlimited.len()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_slot_is_kept_while_the_bucket_is_closed() {
        // The bucket holds three, one of them taken by the handshake, and is spent by two texts; the third text has to wait for it, and the window fills
        // with blob requests meanwhile. When the bucket opens the text is written at once, without any answer.
        let (mut actor, mut live, mut wire) = window_of(4, 3);
        let _first: Vec<_> = (0..2).map(|_| self_mute(&mut actor, &mut live, true)).collect();
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["user", "user"]);
        wire.pong(&mut live);
        wire.pong(&mut live);
        let _third = self_mute(&mut actor, &mut live, true);
        let _blobs = blobs(&mut actor, &mut live, 10);
        actor.dispatch(&mut live);
        assert_eq!(
            wire.written(),
            ["blob"; 3],
            "the bucket is closed; one slot is kept for the text"
        );
        let wake = live.limiter_wake.expect("the limiter waits for the bucket");
        tokio::time::sleep_until(wake).await;
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["user"], "no answer was needed");
    }

    #[tokio::test]
    async fn the_slots_are_kept_while_a_group_is_in_flight() {
        // Text A is in flight when texts B and C arrive. The blob requests ahead of A answer first; while they do,
        // the unlimited lane leaves the slots B and C need, so that A's answer lets both out together.
        let (mut actor, mut live, mut wire) = window_of(6, 5);
        let _blobs = blobs(&mut actor, &mut live, 20);
        actor.dispatch(&mut live);
        let _a = self_mute(&mut actor, &mut live, true);
        wire.written();
        wire.pong(&mut live);
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["user"]);
        let _rest: Vec<_> = (0..2).map(|_| self_mute(&mut actor, &mut live, true)).collect();
        for _ in 0..5 {
            wire.pong(&mut live);
            actor.dispatch(&mut live);
            wire.written();
        }
        assert_eq!(live.fifo.len(), 4, "A and the three blob requests the window allows");
        wire.pong(&mut live);
        actor.dispatch(&mut live);
        assert_eq!(&wire.written()[..2], ["user", "user"]);
    }

    #[tokio::test]
    async fn a_window_of_one_gives_the_limited_lane_the_slot_first() {
        let (mut actor, mut live, mut wire) = window_of(1, 5);
        let _mute = self_mute(&mut actor, &mut live, true);
        let _blobs = blobs(&mut actor, &mut live, 2);
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["user"]);
        wire.pong(&mut live);
        actor.dispatch(&mut live);
        assert_eq!(wire.written(), ["blob"], "the unlimited lane is not shut out");
    }
}
