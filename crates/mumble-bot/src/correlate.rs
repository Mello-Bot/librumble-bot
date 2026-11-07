//! Command correlation: ping FIFO, window observation, finalisation and diagnosis.
//!
//! Every command is followed by a barrier `Ping`, and every keepalive is a `Ping` too. All of them go through one
//! counter and one FIFO, so each pong closes exactly one window: the messages the server sent between the
//! previous pong and this one. The server processes a client's messages in order and answers a ping after
//! everything it sent because of the earlier messages, so the window of a command holds every reply to it. The
//! [`PingFifo`] routes the window's messages to the matcher of the entry at its front and, when the pong arrives,
//! [`Closed::finish`] turns the matcher into the command's answer by [`finalize`].

use std::collections::VecDeque;
use std::time::Duration;

use mumble_client::limits::LimitExceeded;
use mumble_client::message::Message;
use tokio::time::Instant;
use tracing::{debug, error, warn};

use crate::command::{
    Answer, CommandError, CommandKind, Denial, Matcher, NoEffectReason, Outcome, Payload, Recipient, Reply, TextOutcome,
};
use crate::ids::{ChannelId, SessionId};
use crate::state::{Change, StateMut};

/// A command waiting for its window to close.
#[derive(Debug)]
pub(crate) struct Pending {
    pub(crate) matcher: Matcher,
    pub(crate) reply: Reply,
}

/// One ping in flight: a keepalive, or the barrier of a command.
///
/// The ping's timestamp is also the id the writer reports `Written` and `Rejected` with.
#[derive(Debug)]
pub(crate) struct InFlight {
    ts: u64,
    queued_at: Instant,
    limited: bool,
    written: bool,
    rejected: Option<LimitExceeded>,
    command: Option<Pending>,
}

impl InFlight {
    /// The entry of a keepalive ping.
    pub(crate) fn keepalive(ts: u64, now: Instant) -> Self {
        Self {
            ts,
            queued_at: now,
            limited: false,
            written: true,
            rejected: None,
            command: None,
        }
    }

    /// The entry of a command and its barrier. `limited` tells that the command went through the limited lane.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the command pipeline creates command entries")
    )]
    pub(crate) fn command(ts: u64, now: Instant, limited: bool, matcher: Matcher, reply: Reply) -> Self {
        Self {
            ts,
            queued_at: now,
            limited,
            written: false,
            rejected: None,
            command: Some(Pending { matcher, reply }),
        }
    }
}

/// A closed window.
#[derive(Debug)]
pub(crate) struct Closed {
    /// The timestamp of the pong.
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the command pipeline"))]
    pub(crate) ts: u64,
    /// The time from queueing the ping to the pong.
    pub(crate) rtt: Duration,
    /// Whether the entry was a command of the limited lane.
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the command pipeline"))]
    pub(crate) limited: bool,
    rejected: Option<LimitExceeded>,
    command: Option<Pending>,
}

impl Closed {
    /// Answers the command of the window, if there is one, from the state as of the pong. The state must already
    /// include every message of the window and none after it.
    pub(crate) fn finish(self, state: &StateMut) {
        let Some(Pending { matcher, reply }) = self.command else {
            return;
        };
        let answer = match self.rejected {
            Some(limit) => Err(CommandError::Rejected(limit)),
            None => Ok(finalize(&matcher, state)),
        };
        // A closed receiver is a command whose caller stopped waiting; the window is consumed all the same.
        let _ = reply.send(answer);
    }
}

/// What a pong did to the FIFO.
#[derive(Debug)]
pub(crate) enum PongResult {
    /// The pong closed the entry at the front.
    Closed(Box<Closed>),
    /// The pong belongs to a later entry: the server does not answer in order. The entries before it were
    /// failed with [`CommandError::CorrelationLost`]; the matching entry and the later ones stay, and the
    /// connection must be torn down.
    Lost {
        /// How many entries were failed.
        failed: usize,
    },
    /// No entry has this timestamp.
    Unknown,
}

/// The pings in flight, oldest first.
#[derive(Debug, Default)]
pub(crate) struct PingFifo {
    entries: VecDeque<InFlight>,
}

impl PingFifo {
    /// An empty FIFO.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// How many pings are in flight.
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the command pipeline"))]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether a command (not only a keepalive) is still waiting for its window to close.
    pub(crate) fn has_commands(&self) -> bool {
        self.entries.iter().any(|entry| entry.command.is_some())
    }

    /// Whether no ping is in flight.
    #[cfg_attr(not(test), expect(dead_code, reason = "read by tests"))]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Appends an entry; its ping is sent right after (or with) its command.
    pub(crate) fn push(&mut self, entry: InFlight) {
        self.entries.push_back(entry);
    }

    /// Notes that the writer put the command of `ts` on the connection.
    pub(crate) fn mark_written(&mut self, ts: u64) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.ts == ts) {
            entry.written = true;
        }
    }

    /// Notes that the writer refused the command of `ts` against a lowered limit. Its barrier was sent all the
    /// same, so the entry stays and its window ends in [`CommandError::Rejected`].
    pub(crate) fn mark_rejected(&mut self, ts: u64, limit: LimitExceeded) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.ts == ts) {
            entry.rejected = Some(limit);
        }
    }

    /// Offers a message the server sent to the command at the front. `changes` are the changes the state made
    /// for it.
    ///
    /// A denial that no command owns (the front is a keepalive, or the FIFO is empty) is returned so that it can
    /// become an event.
    pub(crate) fn observe(&mut self, message: &Message, changes: &[Change]) -> Option<Denial> {
        match self.entries.front_mut().and_then(|entry| entry.command.as_mut()) {
            Some(pending) => {
                pending.matcher.observe(message, changes);
                None
            }
            None => match message {
                Message::PermissionDenied(denied) => {
                    let denial = Denial::from_proto(denied);
                    warn!(?denial, "denial outside any command window");
                    Some(denial)
                }
                _ => None,
            },
        }
    }

    /// Handles a pong carrying `ts`.
    pub(crate) fn on_pong(&mut self, ts: u64, now: Instant) -> PongResult {
        let Some(position) = self.entries.iter().position(|entry| entry.ts == ts) else {
            warn!(ts, "pong with an unknown timestamp ignored");
            return PongResult::Unknown;
        };
        if position > 0 {
            error!(
                skipped = position,
                "pong for a later ping: the server does not answer in order"
            );
            for entry in self.entries.drain(..position) {
                if let Some(Pending { reply, .. }) = entry.command {
                    let _ = reply.send(Err(CommandError::CorrelationLost));
                }
            }
            return PongResult::Lost { failed: position };
        }
        let Some(entry) = self.entries.pop_front() else {
            return PongResult::Unknown;
        };
        PongResult::Closed(Box::new(Closed {
            ts,
            rtt: now.saturating_duration_since(entry.queued_at),
            limited: entry.limited,
            rejected: entry.rejected,
            command: entry.command,
        }))
    }

    /// Ends every window at connection teardown.
    ///
    /// The front window is finalised from its matcher when it already holds a denial or an echo (a `kick` whose
    /// echo arrived before the server closed the socket still gets its definite answer); every other command
    /// fails with [`CommandError::ConnectionLost`], carrying whether it was written. A command the writer refused
    /// reports that instead, as it was never sent.
    pub(crate) fn teardown(&mut self) {
        for (index, entry) in self.entries.drain(..).enumerate() {
            let Some(Pending { matcher, reply }) = entry.command else {
                continue;
            };
            let answer = if let Some(limit) = entry.rejected {
                Err(CommandError::Rejected(limit))
            } else if let Some(answer) = (index == 0).then(|| finalize_teardown(matcher)).flatten() {
                Ok(answer)
            } else {
                Err(CommandError::ConnectionLost { written: entry.written })
            };
            let _ = reply.send(answer);
        }
    }
}

/// The answer of a text or of any other command that the server refused.
fn denied(kind: &CommandKind, denial: Denial) -> Answer {
    match kind {
        CommandKind::Text { .. } => Answer::Text(TextOutcome::Denied(denial)),
        _ => Answer::Outcome(Outcome::Denied(denial)),
    }
}

/// Turns a window's matcher into the command's answer once the barrier is back.
///
/// Precedence: `Denied`, then `Applied`, then `NoEffect`. Murmur never sends both a denial and an echo for the
/// commands of this crate, so seeing both is logged.
pub(crate) fn finalize(matcher: &Matcher, state: &StateMut) -> Answer {
    if let Some(denial) = matcher.denial.clone() {
        if matcher.matched {
            warn!(kind = ?matcher.kind, "window holds both a denial and an echo, reporting the denial");
        }
        if matcher.further_denials > 0 {
            debug!(further = matcher.further_denials, "further denials in the window");
        }
        return denied(&matcher.kind, denial);
    }
    if let CommandKind::Text { to, .. } = &matcher.kind {
        return Answer::Text(if recipient_present(*to, state) {
            TextOutcome::NotRefused
        } else {
            TextOutcome::TargetGone
        });
    }
    if matcher.matched
        && let Some(payload) = applied_payload(matcher, state)
    {
        return Answer::Outcome(Outcome::Applied(payload));
    }
    Answer::Outcome(Outcome::NoEffect(diagnose(&matcher.kind, state)))
}

/// The answer of the front window at teardown, when it is already definite.
pub(crate) fn finalize_teardown(matcher: Matcher) -> Option<Answer> {
    if let Some(denial) = matcher.denial {
        return Some(denied(&matcher.kind, denial));
    }
    match (matcher.matched, matcher.echo) {
        (true, Some(payload)) => Some(Answer::Outcome(Outcome::Applied(payload))),
        _ => None,
    }
}

/// The value of an applied command: the entity as the state holds it after the window, else the echo.
fn applied_payload(matcher: &Matcher, state: &StateMut) -> Option<Payload> {
    let user = |session: SessionId| state.user(session).map(|user| Payload::User(user.clone()));
    let channel = |id: ChannelId| state.channel(id).map(|channel| Payload::Channel(channel.clone()));
    let current = match &matcher.kind {
        CommandKind::MoveUser { user: session, .. }
        | CommandKind::SetMute { user: session, .. }
        | CommandKind::SetDeaf { user: session, .. } => user(*session),
        CommandKind::SetSelfMute(_) | CommandKind::SetSelfDeaf(_) | CommandKind::SetOwnComment(_) => user(matcher.own),
        CommandKind::CreateChannel { .. } => matcher.created.and_then(channel),
        CommandKind::RenameChannel { channel: id, .. }
        | CommandKind::SetChannelDescription { channel: id, .. }
        | CommandKind::MoveChannel { channel: id, .. }
        | CommandKind::SetChannelMaxUsers { channel: id, .. } => channel(*id),
        CommandKind::RemoveUser { .. }
        | CommandKind::RemoveChannel(_)
        | CommandKind::Text { .. }
        | CommandKind::UserComment(_)
        | CommandKind::UserTexture(_)
        | CommandKind::ChannelDescription(_) => None,
    };
    current.or_else(|| matcher.echo.clone())
}

fn recipient_present(to: Recipient, state: &StateMut) -> bool {
    match to {
        Recipient::User(session) => state.user(session).is_some(),
        Recipient::Channel(channel) | Recipient::Tree(channel) => state.channel(channel).is_some(),
    }
}

/// Explains a window without an attributable effect from the state after the barrier.
pub(crate) fn diagnose(kind: &CommandKind, state: &StateMut) -> NoEffectReason {
    let user_gone = |session: &SessionId| state.user(*session).is_none();
    let channel_gone = |id: &ChannelId| state.channel(*id).is_none();
    match kind {
        CommandKind::MoveUser { user, channel } => {
            if user_gone(user) || channel_gone(channel) {
                NoEffectReason::TargetGone
            } else if state.user(*user).is_some_and(|u| u.channel == *channel) {
                NoEffectReason::AlreadyInState
            } else {
                NoEffectReason::Unexplained
            }
        }
        CommandKind::SetMute { user, .. }
        | CommandKind::SetDeaf { user, .. }
        | CommandKind::RemoveUser { user, .. } => {
            if user_gone(user) {
                NoEffectReason::TargetGone
            } else {
                NoEffectReason::Unexplained
            }
        }
        CommandKind::SetSelfMute(_) | CommandKind::SetSelfDeaf(_) | CommandKind::SetOwnComment(_) => {
            NoEffectReason::Unexplained
        }
        CommandKind::CreateChannel { parent: channel, .. }
        | CommandKind::RenameChannel { channel, .. }
        | CommandKind::SetChannelDescription { channel, .. }
        | CommandKind::SetChannelMaxUsers { channel, .. }
        | CommandKind::RemoveChannel(channel) => {
            if channel_gone(channel) {
                NoEffectReason::TargetGone
            } else {
                NoEffectReason::Unexplained
            }
        }
        CommandKind::MoveChannel { channel, parent } => {
            if channel_gone(channel) || channel_gone(parent) {
                NoEffectReason::TargetGone
            } else if state.channel(*channel).is_some_and(|c| c.parent == Some(*parent)) {
                NoEffectReason::AlreadyInState
            } else {
                NoEffectReason::Unexplained
            }
        }
        CommandKind::UserComment(user) | CommandKind::UserTexture(user) => {
            if user_gone(user) {
                NoEffectReason::TargetGone
            } else {
                NoEffectReason::Empty
            }
        }
        CommandKind::ChannelDescription(channel) => {
            if channel_gone(channel) {
                NoEffectReason::TargetGone
            } else {
                NoEffectReason::Empty
            }
        }
        // A text never ends in `NoEffect`; its answer is a `TextOutcome`.
        CommandKind::Text { .. } => NoEffectReason::Unexplained,
    }
}

#[cfg(test)]
mod tests {
    use mumble_client::handshake::HandshakeOutcome;
    use mumble_client::mumble_proto::tcp::permission_denied::DenyType;
    use mumble_client::mumble_proto::tcp::{ChannelRemove, ChannelState, PermissionDenied, UserRemove, UserState};
    use tokio::sync::oneshot::{self, Receiver};

    use super::*;
    use crate::command::DenialKind;
    use crate::ids::{ConnectionSeq, Permissions};
    use crate::state::StateLimits;

    const OWN: SessionId = SessionId(1);

    struct Rig {
        state: StateMut,
        fifo: PingFifo,
        next_ts: u64,
        unattributed: Vec<Denial>,
    }

    type Answers = Receiver<Result<Answer, CommandError>>;

    fn rig() -> Rig {
        let outcome = HandshakeOutcome {
            session: OWN.0,
            ..HandshakeOutcome::default()
        };
        let limits = StateLimits {
            max_users: 100,
            max_channels: 100,
        };
        let mut state = StateMut::from_handshake(&outcome, ConnectionSeq::new(1), limits).unwrap();
        let mut feed = |m: Message| state.apply(&m).unwrap();
        feed(Message::ChannelState(channel(0, None, "root")));
        feed(Message::ChannelState(channel(5, Some(0), "five")));
        feed(Message::ChannelState(channel(6, Some(0), "six")));
        feed(Message::UserState(user(1, 0)));
        feed(Message::UserState(user(2, 5)));
        Rig {
            state,
            fifo: PingFifo::new(),
            next_ts: 100,
            unattributed: Vec::new(),
        }
    }

    fn channel(id: u32, parent: Option<u32>, name: &str) -> ChannelState {
        ChannelState {
            channel_id: Some(id),
            parent,
            name: Some(name.into()),
            ..ChannelState::default()
        }
    }

    fn user(session: u32, channel: u32) -> UserState {
        UserState {
            session: Some(session),
            name: Some(format!("u{session}")),
            channel_id: Some(channel),
            ..UserState::default()
        }
    }

    fn denial(kind: DenyType) -> Message {
        Message::PermissionDenied(PermissionDenied {
            r#type: Some(kind as i32),
            ..PermissionDenied::default()
        })
    }

    impl Rig {
        /// Queues a command and its barrier; returns the barrier's timestamp and the answer channel.
        fn send(&mut self, kind: CommandKind) -> (u64, Answers) {
            let ts = self.next_ts;
            self.next_ts += 1;
            let (tx, rx) = oneshot::channel();
            let limited = kind.is_limited(OWN);
            self.fifo.push(InFlight::command(
                ts,
                Instant::now(),
                limited,
                Matcher::new(kind, OWN),
                tx,
            ));
            self.fifo.mark_written(ts);
            (ts, rx)
        }

        fn keepalive(&mut self) -> u64 {
            let ts = self.next_ts;
            self.next_ts += 1;
            self.fifo.push(InFlight::keepalive(ts, Instant::now()));
            ts
        }

        /// Delivers a server message the way the actor does: state first, then the matcher.
        fn deliver(&mut self, message: &Message) {
            let changes = self.state.apply(message).unwrap();
            if let Some(denial) = self.fifo.observe(message, &changes) {
                self.unattributed.push(denial);
            }
        }

        fn pong(&mut self, ts: u64) {
            match self.fifo.on_pong(ts, Instant::now()) {
                PongResult::Closed(closed) => closed.finish(&self.state),
                other => panic!("expected a closed window, got {other:?}"),
            }
        }
    }

    fn outcome(rx: &mut Answers) -> Outcome<Payload> {
        match rx.try_recv().expect("no answer yet").expect("command error") {
            Answer::Outcome(outcome) => outcome,
            Answer::Text(text) => panic!("unexpected text outcome {text:?}"),
        }
    }

    fn text_outcome(rx: &mut Answers) -> TextOutcome {
        match rx.try_recv().expect("no answer yet").expect("command error") {
            Answer::Text(text) => text,
            Answer::Outcome(outcome) => panic!("unexpected outcome {outcome:?}"),
        }
    }

    fn move_user(user: u32, channel: u32) -> CommandKind {
        CommandKind::MoveUser {
            user: SessionId(user),
            channel: ChannelId(channel),
        }
    }

    fn user_echo(session: u32, actor: Option<u32>) -> UserState {
        UserState {
            session: Some(session),
            actor,
            ..UserState::default()
        }
    }

    fn text_to(to: Recipient) -> CommandKind {
        CommandKind::Text {
            to,
            message: "hi".into(),
        }
    }

    fn remove_user(session: u32) -> Message {
        Message::UserRemove(UserRemove {
            session,
            ..UserRemove::default()
        })
    }

    #[test]
    fn move_with_echo_is_applied_with_the_user_from_state() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(move_user(2, 6));
        rig.deliver(&Message::UserState(UserState {
            channel_id: Some(6),
            ..user_echo(2, Some(1))
        }));
        rig.pong(ts);
        let Outcome::Applied(Payload::User(user)) = outcome(&mut rx) else {
            panic!("expected Applied(User)");
        };
        assert_eq!(user.channel, ChannelId(6));
    }

    #[test]
    fn w1_denial_for_mute_of_other_user_is_attributed() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::SetMute {
            user: SessionId(2),
            mute: true,
        });
        rig.deliver(&Message::PermissionDenied(PermissionDenied {
            r#type: Some(DenyType::Permission as i32),
            permission: Some(Permissions::MUTE_DEAFEN.bits()),
            channel_id: Some(5),
            session: Some(1),
            ..PermissionDenied::default()
        }));
        rig.pong(ts);
        let Outcome::Denied(denial) = outcome(&mut rx) else {
            panic!("expected Denied");
        };
        assert_eq!(
            denial.kind,
            DenialKind::Permission {
                permission: Permissions::MUTE_DEAFEN,
                channel: ChannelId(5),
                subject: Some(SessionId(1)),
            }
        );
    }

    #[test]
    fn w1_denial_subject_is_requester() {
        // The denial names the requester, not the target (user 2): the window, not `subject`, attributes it.
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::SetDeaf {
            user: SessionId(2),
            deaf: true,
        });
        rig.deliver(&Message::PermissionDenied(PermissionDenied {
            r#type: Some(DenyType::Permission as i32),
            session: Some(OWN.0),
            ..PermissionDenied::default()
        }));
        rig.pong(ts);
        let Outcome::Denied(Denial {
            kind: DenialKind::Permission { subject, .. },
            ..
        }) = outcome(&mut rx)
        else {
            panic!("expected a permission denial");
        };
        assert_eq!(subject, Some(OWN));
    }

    #[test]
    fn w2_noop_move_is_no_effect_already_in_state() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(move_user(2, 5));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::AlreadyInState));
    }

    #[test]
    fn w2_target_leaving_in_window_is_target_gone() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(move_user(2, 6));
        rig.deliver(&remove_user(2));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::TargetGone));
    }

    #[test]
    fn w2_rate_limited_drop_is_unexplained() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::SetSelfMute(true));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::Unexplained));
    }

    #[test]
    fn read_only_server_gives_unexplained() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::RenameChannel {
            channel: ChannelId(5),
            name: "x".into(),
        });
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::Unexplained));
    }

    #[test]
    fn w3_cancelled_command_does_not_shift_later_results() {
        let mut rig = rig();
        let (ts1, rx1) = rig.send(move_user(2, 6));
        let (ts2, mut rx2) = rig.send(CommandKind::SetMute {
            user: SessionId(2),
            mute: true,
        });
        drop(rx1);
        rig.pong(ts1);
        rig.deliver(&Message::UserState(UserState {
            mute: Some(true),
            ..user_echo(2, Some(1))
        }));
        rig.pong(ts2);
        let Outcome::Applied(Payload::User(user)) = outcome(&mut rx2) else {
            panic!("expected Applied(User)");
        };
        assert!(user.mute);
    }

    #[test]
    fn w4_actorless_move_of_self_is_not_an_echo() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(move_user(1, 6));
        rig.deliver(&Message::UserState(UserState {
            channel_id: Some(6),
            ..user_echo(1, None)
        }));
        rig.pong(ts);
        // The state moved, but nothing is attributed to the command.
        assert!(matches!(outcome(&mut rx), Outcome::NoEffect(_)));
    }

    #[test]
    fn echo_with_another_actor_is_not_ours() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(move_user(2, 6));
        rig.deliver(&Message::UserState(UserState {
            channel_id: Some(6),
            ..user_echo(2, Some(3))
        }));
        rig.pong(ts);
        assert!(matches!(outcome(&mut rx), Outcome::NoEffect(_)));
    }

    #[test]
    fn w7_type_only_denial_is_attributed() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::CreateChannel {
            parent: ChannelId(0),
            name: "five".into(),
            temporary: false,
        });
        rig.deliver(&denial(DenyType::ChannelName));
        rig.pong(ts);
        assert!(matches!(
            outcome(&mut rx),
            Outcome::Denied(Denial {
                kind: DenialKind::ChannelName { .. },
                ..
            })
        ));
    }

    #[test]
    fn rename_to_same_name_is_denied_channel_name() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::RenameChannel {
            channel: ChannelId(5),
            name: "five".into(),
        });
        rig.deliver(&denial(DenyType::ChannelName));
        rig.pong(ts);
        assert!(matches!(outcome(&mut rx), Outcome::Denied(_)));
    }

    #[test]
    fn concurrent_create_with_same_name_reports_denied() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::CreateChannel {
            parent: ChannelId(0),
            name: "new".into(),
            temporary: false,
        });
        // The other client's channel with our name and parent, then our denial.
        rig.deliver(&Message::ChannelState(channel(9, Some(0), "new")));
        rig.deliver(&denial(DenyType::ChannelName));
        rig.pong(ts);
        assert!(matches!(outcome(&mut rx), Outcome::Denied(_)));
    }

    #[test]
    fn create_is_applied_with_the_new_channel() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::CreateChannel {
            parent: ChannelId(5),
            name: "made".into(),
            temporary: false,
        });
        rig.deliver(&Message::ChannelState(channel(9, Some(5), "made")));
        rig.pong(ts);
        let Outcome::Applied(Payload::Channel(channel)) = outcome(&mut rx) else {
            panic!("expected Applied(Channel)");
        };
        assert_eq!(channel.id, ChannelId(9));
    }

    #[test]
    fn create_with_other_name_or_parent_is_not_ours() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::CreateChannel {
            parent: ChannelId(5),
            name: "made".into(),
            temporary: false,
        });
        rig.deliver(&Message::ChannelState(channel(9, Some(5), "other")));
        rig.deliver(&Message::ChannelState(channel(10, Some(6), "made")));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::Unexplained));
    }

    #[test]
    fn temporary_channel_create_moves_creator_in_window() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::CreateChannel {
            parent: ChannelId(0),
            name: "tmp".into(),
            temporary: true,
        });
        rig.deliver(&Message::ChannelState(channel(9, Some(0), "tmp")));
        rig.deliver(&Message::UserState(UserState {
            channel_id: Some(9),
            ..user_echo(1, None)
        }));
        rig.pong(ts);
        assert!(matches!(outcome(&mut rx), Outcome::Applied(Payload::Channel(_))));
    }

    #[test]
    fn w8_text_denial_is_reported() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(text_to(Recipient::Channel(ChannelId(5))));
        rig.deliver(&denial(DenyType::TextTooLong));
        rig.pong(ts);
        assert!(matches!(text_outcome(&mut rx), TextOutcome::Denied(_)));
    }

    #[test]
    fn text_without_denial_is_not_refused() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(text_to(Recipient::User(SessionId(2))));
        rig.pong(ts);
        assert_eq!(text_outcome(&mut rx), TextOutcome::NotRefused);
    }

    #[test]
    fn text_to_departed_session_is_target_gone() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(text_to(Recipient::User(SessionId(2))));
        rig.deliver(&remove_user(2));
        rig.pong(ts);
        assert_eq!(text_outcome(&mut rx), TextOutcome::TargetGone);
    }

    #[test]
    fn text_to_removed_channel_tree_is_target_gone() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(text_to(Recipient::Tree(ChannelId(6))));
        rig.deliver(&Message::ChannelRemove(ChannelRemove { channel_id: 6 }));
        rig.pong(ts);
        assert_eq!(text_outcome(&mut rx), TextOutcome::TargetGone);
    }

    #[test]
    fn w9_blob_of_departed_user_is_target_gone() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::UserComment(SessionId(2)));
        rig.deliver(&remove_user(2));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::TargetGone));
    }

    #[test]
    fn w9_empty_blob_is_empty() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::ChannelDescription(ChannelId(5)));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::Empty));
    }

    #[test]
    fn blob_reply_is_applied_with_content() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::UserComment(SessionId(2)));
        rig.deliver(&Message::UserState(UserState {
            comment: Some("hello".into()),
            ..user_echo(2, None)
        }));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::Applied(Payload::Text("hello".into())));

        let (ts, mut rx) = rig.send(CommandKind::UserTexture(SessionId(2)));
        rig.deliver(&Message::UserState(UserState {
            texture: Some(vec![1, 2, 3]),
            ..user_echo(2, None)
        }));
        rig.pong(ts);
        assert_eq!(
            outcome(&mut rx),
            Outcome::Applied(Payload::Bytes(bytes::Bytes::from_static(&[1, 2, 3])))
        );
    }

    #[test]
    fn w10_noop_detected_after_barrier_not_before() {
        // The diagnosis reads the state when the pong arrives: a user that lands in channel 6 inside the window
        // (moved by someone else) makes the move `AlreadyInState`, which a check before sending could not know.
        let mut rig = rig();
        let (ts, mut rx) = rig.send(move_user(2, 6));
        rig.deliver(&Message::UserState(UserState {
            channel_id: Some(6),
            ..user_echo(2, Some(3))
        }));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::AlreadyInState));
    }

    #[test]
    fn diagnosis_reads_state_after_own_window_only() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(move_user(2, 5));
        rig.pong(ts);
        // A later message cannot change an answer already given.
        rig.deliver(&remove_user(2));
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::AlreadyInState));
    }

    #[test]
    fn other_client_edit_in_window_is_not_our_echo() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::RenameChannel {
            channel: ChannelId(5),
            name: "ours".into(),
        });
        rig.deliver(&Message::ChannelState(channel(5, None, "theirs")));
        rig.deliver(&Message::ChannelState(ChannelState {
            channel_id: Some(5),
            max_users: Some(3),
            ..ChannelState::default()
        }));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::Unexplained));
    }

    #[test]
    fn other_client_remove_in_window_reports_applied() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::RemoveChannel(ChannelId(6)));
        rig.deliver(&Message::ChannelRemove(ChannelRemove { channel_id: 6 }));
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::Applied(Payload::Unit));
    }

    #[test]
    fn move_channel_matches_parent_and_noop_is_already_in_state() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::MoveChannel {
            channel: ChannelId(5),
            parent: ChannelId(6),
        });
        rig.deliver(&Message::ChannelState(ChannelState {
            channel_id: Some(5),
            parent: Some(6),
            ..ChannelState::default()
        }));
        rig.pong(ts);
        assert!(matches!(outcome(&mut rx), Outcome::Applied(Payload::Channel(_))));

        let (ts, mut rx) = rig.send(CommandKind::MoveChannel {
            channel: ChannelId(5),
            parent: ChannelId(6),
        });
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::AlreadyInState));
    }

    #[test]
    fn description_echo_is_applied_but_blob_reply_is_not() {
        let mut rig = rig();
        // The channel announces only a hash; a message carrying the content is a reply, not an echo.
        rig.deliver(&Message::ChannelState(ChannelState {
            channel_id: Some(5),
            description_hash: Some(vec![7u8; 20]),
            ..ChannelState::default()
        }));
        let (ts, mut rx) = rig.send(CommandKind::SetChannelDescription {
            channel: ChannelId(5),
            description: "x".into(),
        });
        rig.deliver(&Message::ChannelState(ChannelState {
            channel_id: Some(5),
            description: Some("d".repeat(300)),
            ..ChannelState::default()
        }));
        rig.pong(ts);
        assert!(matches!(outcome(&mut rx), Outcome::NoEffect(_)));

        let (ts, mut rx) = rig.send(CommandKind::SetChannelDescription {
            channel: ChannelId(5),
            description: "x".into(),
        });
        rig.deliver(&Message::ChannelState(ChannelState {
            channel_id: Some(5),
            description_hash: Some(vec![8u8; 20]),
            ..ChannelState::default()
        }));
        rig.pong(ts);
        assert!(matches!(outcome(&mut rx), Outcome::Applied(Payload::Channel(_))));
    }

    #[test]
    fn kick_matches_actor_and_session() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::RemoveUser {
            user: SessionId(2),
            reason: None,
            ban: false,
        });
        rig.deliver(&Message::UserRemove(UserRemove {
            session: 2,
            actor: Some(3),
            ..UserRemove::default()
        }));
        rig.pong(ts);
        // The user left, but another actor removed it.
        assert_eq!(outcome(&mut rx), Outcome::NoEffect(NoEffectReason::TargetGone));
    }

    #[test]
    fn async_second_user_remove_after_kick_is_idempotent() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::RemoveUser {
            user: SessionId(2),
            reason: None,
            ban: true,
        });
        let removal = || {
            Message::UserRemove(UserRemove {
                session: 2,
                actor: Some(1),
                ..UserRemove::default()
            })
        };
        rig.deliver(&removal());
        rig.pong(ts);
        assert_eq!(outcome(&mut rx), Outcome::Applied(Payload::Unit));
        // The socket close produces a second removal after the window.
        let keepalive = rig.keepalive();
        rig.deliver(&removal());
        rig.pong(keepalive);
        assert!(rig.unattributed.is_empty());
    }

    #[test]
    fn denial_and_echo_reports_denied() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(move_user(2, 6));
        rig.deliver(&Message::UserState(UserState {
            channel_id: Some(6),
            ..user_echo(2, Some(1))
        }));
        rig.deliver(&denial(DenyType::Permission));
        rig.pong(ts);
        assert!(matches!(outcome(&mut rx), Outcome::Denied(_)));
    }

    #[test]
    fn first_denial_wins() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(move_user(2, 6));
        rig.deliver(&denial(DenyType::SuperUser));
        rig.deliver(&denial(DenyType::ChannelFull));
        rig.pong(ts);
        assert!(matches!(
            outcome(&mut rx),
            Outcome::Denied(Denial {
                kind: DenialKind::SuperUser,
                ..
            })
        ));
    }

    #[test]
    fn unattributed_denial_is_returned() {
        let mut rig = rig();
        rig.deliver(&denial(DenyType::Permission));
        assert_eq!(rig.unattributed.len(), 1);
        let keepalive = rig.keepalive();
        rig.deliver(&denial(DenyType::SuperUser));
        assert_eq!(rig.unattributed.len(), 2);
        rig.pong(keepalive);
    }

    #[test]
    fn pipelined_commands_resolve_in_order() {
        let mut rig = rig();
        let (ts1, mut rx1) = rig.send(CommandKind::SetMute {
            user: SessionId(2),
            mute: true,
        });
        let (ts2, mut rx2) = rig.send(CommandKind::SetDeaf {
            user: SessionId(2),
            deaf: true,
        });
        rig.deliver(&Message::UserState(UserState {
            mute: Some(true),
            ..user_echo(2, Some(1))
        }));
        rig.pong(ts1);
        assert!(outcome(&mut rx1).is_applied());
        assert!(rx2.try_recv().is_err(), "the second window is still open");
        rig.deliver(&denial(DenyType::Permission));
        rig.pong(ts2);
        assert!(matches!(outcome(&mut rx2), Outcome::Denied(_)));
    }

    #[test]
    fn pong_mismatch_is_correlation_lost() {
        let mut rig = rig();
        let (_ts1, mut rx1) = rig.send(move_user(2, 6));
        let (ts2, mut rx2) = rig.send(move_user(2, 5));
        match rig.fifo.on_pong(ts2, Instant::now()) {
            PongResult::Lost { failed } => assert_eq!(failed, 1),
            other => panic!("expected Lost, got {other:?}"),
        }
        assert_eq!(rx1.try_recv().unwrap(), Err(CommandError::CorrelationLost));
        assert!(rx2.try_recv().is_err(), "the matching entry stays for the teardown");
        assert_eq!(rig.fifo.len(), 1);
    }

    #[test]
    fn unknown_pong_is_ignored() {
        let mut rig = rig();
        let (_ts, mut rx) = rig.send(move_user(2, 6));
        assert!(matches!(rig.fifo.on_pong(9999, Instant::now()), PongResult::Unknown));
        assert_eq!(rig.fifo.len(), 1);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn echo_before_teardown_is_reported() {
        let mut rig = rig();
        let (_ts1, mut rx1) = rig.send(CommandKind::RemoveUser {
            user: SessionId(2),
            reason: None,
            ban: false,
        });
        let (_ts2, mut rx2) = rig.send(move_user(2, 6));
        rig.deliver(&Message::UserRemove(UserRemove {
            session: 2,
            actor: Some(1),
            ..UserRemove::default()
        }));
        rig.fifo.teardown();
        assert_eq!(outcome(&mut rx1), Outcome::Applied(Payload::Unit));
        assert_eq!(
            rx2.try_recv().unwrap(),
            Err(CommandError::ConnectionLost { written: true })
        );
        assert!(rig.fifo.is_empty());
    }

    #[test]
    fn keepalives_are_not_commands() {
        let mut rig = rig();
        assert!(!rig.fifo.has_commands());
        let ts = rig.keepalive();
        assert!(!rig.fifo.has_commands());
        let (barrier, _rx) = rig.send(move_user(2, 6));
        assert!(rig.fifo.has_commands());
        rig.pong(ts);
        assert!(rig.fifo.has_commands());
        rig.pong(barrier);
        assert!(!rig.fifo.has_commands());
    }

    #[test]
    fn teardown_without_echo_fails_with_written_flag() {
        let mut rig = rig();
        let (_ts1, mut rx1) = rig.send(move_user(2, 6));
        let ts2 = rig.next_ts;
        let (tx, mut rx2) = oneshot::channel();
        rig.fifo.push(InFlight::command(
            ts2,
            Instant::now(),
            false,
            Matcher::new(move_user(2, 5), OWN),
            tx,
        ));
        rig.fifo.teardown();
        assert_eq!(
            rx1.try_recv().unwrap(),
            Err(CommandError::ConnectionLost { written: true })
        );
        assert_eq!(
            rx2.try_recv().unwrap(),
            Err(CommandError::ConnectionLost { written: false })
        );
    }

    #[test]
    fn teardown_reports_denial_of_front_window() {
        let mut rig = rig();
        let (_ts, mut rx) = rig.send(text_to(Recipient::Channel(ChannelId(5))));
        rig.deliver(&denial(DenyType::TextTooLong));
        rig.fifo.teardown();
        assert!(matches!(text_outcome(&mut rx), TextOutcome::Denied(_)));
    }

    #[test]
    fn teardown_does_not_claim_not_refused_for_text() {
        let mut rig = rig();
        let (_ts, mut rx) = rig.send(text_to(Recipient::Channel(ChannelId(5))));
        rig.fifo.teardown();
        assert_eq!(
            rx.try_recv().unwrap(),
            Err(CommandError::ConnectionLost { written: true })
        );
    }

    #[test]
    fn rejected_command_ends_in_rejected_at_its_barrier() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::SetOwnComment("c".into()));
        let limit = LimitExceeded::TextTooLong { length: 9, limit: 3 };
        rig.fifo.mark_rejected(ts, limit);
        rig.pong(ts);
        assert_eq!(rx.try_recv().unwrap(), Err(CommandError::Rejected(limit)));
    }

    #[test]
    fn pong_reports_rtt_and_lane() {
        let mut rig = rig();
        let (ts, _rx) = rig.send(CommandKind::SetSelfDeaf(true));
        let PongResult::Closed(closed) = rig.fifo.on_pong(ts, Instant::now()) else {
            panic!("expected Closed");
        };
        assert!(closed.limited);
        assert_eq!(closed.ts, ts);
    }

    #[test]
    fn self_commands_match_own_echo() {
        let mut rig = rig();
        let (ts, mut rx) = rig.send(CommandKind::SetOwnComment("c".into()));
        rig.deliver(&Message::UserState(UserState {
            comment: Some("c".into()),
            ..user_echo(1, Some(1))
        }));
        rig.pong(ts);
        assert!(matches!(outcome(&mut rx), Outcome::Applied(Payload::User(_))));
    }
}
