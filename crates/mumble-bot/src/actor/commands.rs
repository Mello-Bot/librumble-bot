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
//! The actor only ever `try_send`s to the writer. A full control lane leaves the command at the head of its lane
//! and the next event (a pong frees a slot) dispatches again.

use std::collections::VecDeque;

use tokio::sync::mpsc::error::TrySendError;
use tokio::time::Instant;
use tracing::{debug, error};

use super::Actor;
use super::live::Live;
use crate::command::{CommandError, CommandKind, Matcher, Reply, Wire};
use crate::correlate::InFlight;
use crate::io::WriterJob;

/// A command that passed the local checks and waits for its turn on a lane.
#[derive(Debug)]
struct Queued {
    wire: Box<Wire>,
    kind: CommandKind,
    reply: Reply,
}

/// The two queues of accepted commands that have not been written yet.
#[derive(Debug, Default)]
pub(super) struct Lanes {
    limited: VecDeque<Queued>,
    unlimited: VecDeque<Queued>,
}

impl Lanes {
    /// Whether nothing waits on either lane.
    pub(super) fn is_empty(&self) -> bool {
        self.limited.is_empty() && self.unlimited.is_empty()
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
    }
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
    pub(super) fn accept(&mut self, live: &mut Live, kind: CommandKind, reply: Reply) {
        if live.closing.is_some() {
            let _ = reply.send(Err(CommandError::Terminated));
            return;
        }
        let wire = match self.admit(live, &kind) {
            Ok(wire) => wire,
            Err(error) => {
                debug!(?kind, %error, "command refused locally");
                let _ = reply.send(Err(error));
                return;
            }
        };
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

    /// Writes what the lanes and the limiter allow.
    pub(super) fn dispatch(&mut self, live: &mut Live) {
        let max_in_flight = self.config.limits.max_in_flight;
        while live.fifo.len() < max_in_flight {
            if !matches!(self.send_head(live, false), Step::Sent) {
                break;
            }
        }
        self.dispatch_limited(live);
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

    use mumble_client::mumble_proto::tcp::UserState;
    use tokio::sync::{broadcast, mpsc, oneshot, watch};

    use super::*;
    use crate::bot::ConnectionStatus;
    use crate::budget::ConnectionBudget;
    use crate::command::{Answer, Wire};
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
            first: None,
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
}
