//! Events, change sets and incoming texts.

use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;
use tokio::sync::broadcast;

use crate::command::Denial;
use crate::connect::ConnectError;
use crate::error::ProtocolError;
use crate::ids::{ChannelId, ConnectionSeq, SessionId};
use crate::redact::opt_len;
use crate::state::{Channel, ConnectionInfo, ServerState, User};
use crate::stats::StatsAtomics;

/// A field of a [`User`] that an update can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UserField {
    /// The user name.
    Name,
    /// The id of the user's registration.
    RegisteredId,
    /// The hash of the user's certificate.
    CertHash,
    /// The channel the user is in.
    Channel,
    /// Muted by an administrator.
    Mute,
    /// Deafened by an administrator.
    Deaf,
    /// Suppressed by the server (not allowed to speak in the channel).
    Suppress,
    /// Muted by the user.
    SelfMute,
    /// Deafened by the user.
    SelfDeaf,
    /// Priority speaker.
    PrioritySpeaker,
    /// Recording.
    Recording,
    /// The comment, including a change between inline content and a hash.
    Comment,
    /// The texture, including a change between inline content and a hash.
    Texture,
}

impl UserField {
    /// Every field, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Name,
        Self::RegisteredId,
        Self::CertHash,
        Self::Channel,
        Self::Mute,
        Self::Deaf,
        Self::Suppress,
        Self::SelfMute,
        Self::SelfDeaf,
        Self::PrioritySpeaker,
        Self::Recording,
        Self::Comment,
        Self::Texture,
    ];

    const fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// The set of user fields an update changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UserChanges(u16);

impl UserChanges {
    /// Whether `field` changed.
    pub const fn contains(self, field: UserField) -> bool {
        self.0 & field.bit() != 0
    }

    /// Whether nothing changed.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The changed fields, in declaration order.
    pub fn iter(self) -> impl Iterator<Item = UserField> {
        UserField::ALL
            .iter()
            .copied()
            .filter(move |field| self.contains(*field))
    }

    pub(crate) fn insert(&mut self, field: UserField) {
        self.0 |= field.bit();
    }

    /// Records `field` when `changed` is true.
    pub(crate) fn insert_if(&mut self, changed: bool, field: UserField) {
        if changed {
            self.insert(field);
        }
    }
}

/// A field of a [`Channel`] that an update can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ChannelField {
    /// The parent channel.
    Parent,
    /// The channel name.
    Name,
    /// The description, including a change between inline content and a hash.
    Description,
    /// Whether the channel is temporary.
    Temporary,
    /// The sort position among siblings.
    Position,
    /// The user limit.
    MaxUsers,
    /// The set of linked channels.
    Links,
    /// Whether entering the channel is restricted by an ACL.
    IsEnterRestricted,
    /// Whether the bot may enter the channel.
    CanEnter,
}

impl ChannelField {
    /// Every field, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Parent,
        Self::Name,
        Self::Description,
        Self::Temporary,
        Self::Position,
        Self::MaxUsers,
        Self::Links,
        Self::IsEnterRestricted,
        Self::CanEnter,
    ];

    const fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// The set of fields a channel update changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChannelChanges(u16);

impl ChannelChanges {
    /// Whether `field` changed.
    pub const fn contains(self, field: ChannelField) -> bool {
        self.0 & field.bit() != 0
    }

    /// Whether nothing changed.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The changed fields, in declaration order.
    pub fn iter(self) -> impl Iterator<Item = ChannelField> {
        ChannelField::ALL
            .iter()
            .copied()
            .filter(move |field| self.contains(*field))
    }

    pub(crate) fn insert(&mut self, field: ChannelField) {
        self.0 |= field.bit();
    }

    /// Records `field` when `changed` is true.
    pub(crate) fn insert_if(&mut self, changed: bool, field: ChannelField) {
        if changed {
            self.insert(field);
        }
    }
}

/// A text message the bot received.
///
/// `Debug` prints the length of the body, never the body.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct IncomingText {
    /// The sender, absent for a message the server itself sent.
    pub actor: Option<SessionId>,
    /// The sessions the message was addressed to directly.
    pub sessions: Vec<SessionId>,
    /// The channels the message was addressed to.
    pub channels: Vec<ChannelId>,
    /// The channel trees the message was addressed to (the channel and everything below it).
    pub trees: Vec<ChannelId>,
    /// The message body; Mumble messages are HTML.
    pub html: String,
}

impl fmt::Debug for IncomingText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IncomingText")
            .field("actor", &self.actor)
            .field("sessions", &self.sessions)
            .field("channels", &self.channels)
            .field("trees", &self.trees)
            .field("html_len", &self.html.len())
            .finish()
    }
}

/// Why a connection ended.
#[derive(Clone)]
#[non_exhaustive]
pub enum DisconnectReason {
    /// The server closed the connection (a clean end of stream, or a TLS close without `close_notify`).
    ServerClosed,
    /// The server removed the bot's session.
    Kicked {
        /// Who removed the bot; absent when the server did not say.
        actor: Option<SessionId>,
        /// The reason the server gave.
        reason: Option<String>,
        /// Whether the removal was a ban.
        ban: bool,
    },
    /// A transport error.
    Io(Arc<io::Error>),
    /// The server sent traffic the bot cannot accept: a frame over the limit, a message that does not decode, a state
    /// over a cap.
    Protocol(ProtocolError),
    /// A task of the bot failed (a panic, a lost channel, an outgoing message the bot should not have built): a defect
    /// of the bot, not of the server.
    Internal,
    /// The server stopped answering the keep-alive pings.
    LivenessTimeout,
    /// The server's replies could not be matched to the commands (it does not answer pings in order).
    CorrelationLost,
    /// The bot was shut down.
    Shutdown,
}

/// Something that happened to the bot or on the server.
///
/// An event is broadcast after the snapshot of the batch it belongs to has been published, so every id an event
/// carries can be resolved through [`Bot::state`](crate::bot::Bot::state).
#[derive(Clone)]
#[non_exhaustive]
pub enum Event {
    /// A connection attempt started.
    Connecting {
        /// The number of the attempt since the last stable connection (1 for the first).
        attempt: u32,
    },
    /// A connection attempt failed.
    ConnectFailed {
        /// The number of the attempt.
        attempt: u32,
        /// Why it failed.
        error: Arc<ConnectError>,
        /// The delay before the next attempt; `None` when the bot does not retry.
        retry_in: Option<Duration>,
    },
    /// The bot is connected and its state is complete (the server's configuration has been applied).
    Connected {
        /// The connection.
        connection: ConnectionSeq,
        /// The bot's own session.
        own: SessionId,
        /// The state right after the handshake.
        state: Arc<ServerState>,
        /// The server's welcome text.
        welcome_text: Option<String>,
    },
    /// The connection ended; the state is empty from here on.
    Disconnected {
        /// The connection that ended.
        connection: ConnectionSeq,
        /// Why.
        reason: DisconnectReason,
    },
    /// A user joined the server.
    UserJoined {
        /// The user.
        user: Arc<User>,
    },
    /// A user changed.
    UserUpdated {
        /// The user after the change.
        user: Arc<User>,
        /// The user before the change.
        previous: Arc<User>,
        /// The fields that changed.
        changes: UserChanges,
        /// Who caused the change; absent when the server did not say.
        actor: Option<SessionId>,
    },
    /// A user left the server.
    UserLeft {
        /// The user as it was.
        user: Arc<User>,
        /// Who removed the user; absent for a plain disconnect.
        actor: Option<SessionId>,
        /// The reason of a kick or ban.
        reason: Option<String>,
        /// Whether the removal was a ban.
        ban: bool,
    },
    /// A channel was created.
    ChannelCreated {
        /// The channel.
        channel: Arc<Channel>,
    },
    /// A channel changed.
    ChannelUpdated {
        /// The channel after the change.
        channel: Arc<Channel>,
        /// The channel before the change.
        previous: Arc<Channel>,
        /// The fields that changed.
        changes: ChannelChanges,
    },
    /// A channel was removed.
    ChannelRemoved {
        /// The channel as it was.
        channel: Arc<Channel>,
    },
    /// A text message reached the bot.
    TextMessage(Arc<IncomingText>),
    /// The server's configuration changed.
    ServerInfoChanged {
        /// The connection data after the change.
        info: Arc<ConnectionInfo>,
    },
    /// The server refused something no pending command accounts for.
    UnattributedDenial(Denial),
}

impl fmt::Debug for DisconnectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ServerClosed => f.write_str("ServerClosed"),
            Self::Kicked { actor, reason, ban } => f
                .debug_struct("Kicked")
                .field("actor", actor)
                .field("reason", &opt_len(reason.as_ref()))
                .field("ban", ban)
                .finish(),
            Self::Io(error) => f.debug_tuple("Io").field(error).finish(),
            Self::Protocol(error) => f.debug_tuple("Protocol").field(error).finish(),
            Self::Internal => f.write_str("Internal"),
            Self::LivenessTimeout => f.write_str("LivenessTimeout"),
            Self::CorrelationLost => f.write_str("CorrelationLost"),
            Self::Shutdown => f.write_str("Shutdown"),
        }
    }
}

impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connecting { attempt } => f.debug_struct("Connecting").field("attempt", attempt).finish(),
            Self::ConnectFailed {
                attempt,
                error,
                retry_in,
            } => f
                .debug_struct("ConnectFailed")
                .field("attempt", attempt)
                .field("error", error)
                .field("retry_in", retry_in)
                .finish(),
            Self::Connected {
                connection,
                own,
                state,
                welcome_text,
            } => f
                .debug_struct("Connected")
                .field("connection", connection)
                .field("own", own)
                .field("state", state)
                .field("welcome_text", &opt_len(welcome_text.as_ref()))
                .finish(),
            Self::Disconnected { connection, reason } => f
                .debug_struct("Disconnected")
                .field("connection", connection)
                .field("reason", reason)
                .finish(),
            Self::UserJoined { user } => f.debug_struct("UserJoined").field("user", user).finish(),
            Self::UserUpdated {
                user,
                previous,
                changes,
                actor,
            } => f
                .debug_struct("UserUpdated")
                .field("user", user)
                .field("previous", previous)
                .field("changes", changes)
                .field("actor", actor)
                .finish(),
            Self::UserLeft {
                user,
                actor,
                reason,
                ban,
            } => f
                .debug_struct("UserLeft")
                .field("user", user)
                .field("actor", actor)
                .field("reason", &opt_len(reason.as_ref()))
                .field("ban", ban)
                .finish(),
            Self::ChannelCreated { channel } => f.debug_struct("ChannelCreated").field("channel", channel).finish(),
            Self::ChannelUpdated {
                channel,
                previous,
                changes,
            } => f
                .debug_struct("ChannelUpdated")
                .field("channel", channel)
                .field("previous", previous)
                .field("changes", changes)
                .finish(),
            Self::ChannelRemoved { channel } => f.debug_struct("ChannelRemoved").field("channel", channel).finish(),
            Self::TextMessage(text) => f.debug_tuple("TextMessage").field(text).finish(),
            Self::ServerInfoChanged { info } => f.debug_struct("ServerInfoChanged").field("info", info).finish(),
            Self::UnattributedDenial(denial) => f.debug_tuple("UnattributedDenial").field(denial).finish(),
        }
    }
}

/// An [`Event`] with its position in the bot's event sequence.
#[derive(Debug, Clone)]
pub struct EventEnvelope {
    /// Strictly increasing per bot, across reconnects. [`ServerState::seq`] is the `seq` of the last event a
    /// snapshot reflects, so a consumer that subscribes and then reads a snapshot skips events up to it.
    pub seq: u64,
    /// The connection the event belongs to; `None` for events outside a connection (attempts).
    pub connection: Option<ConnectionSeq>,
    /// The event.
    pub event: Event,
}

/// Why [`Events::recv`] returned no event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum EventsError {
    /// The subscriber fell behind and missed this many events. Resynchronise from [`Bot::state`](crate::bot::Bot::state);
    /// the next call continues with the oldest event still queued.
    #[error("the subscriber missed {0} events")]
    Lagged(u64),
    /// The bot has stopped and every event was delivered.
    #[error("the bot has stopped")]
    Closed,
}

/// A subscription to the events of one bot.
///
/// The bot never waits for a subscriber: a slow one loses events (see [`EventsError::Lagged`]). Keep the
/// consumer free of awaits on slow work and hand the events to queues of its own.
#[derive(Debug)]
pub struct Events {
    receiver: broadcast::Receiver<Arc<EventEnvelope>>,
    stats: Arc<StatsAtomics>,
}

impl Events {
    pub(crate) fn new(receiver: broadcast::Receiver<Arc<EventEnvelope>>, stats: Arc<StatsAtomics>) -> Self {
        Self { receiver, stats }
    }

    /// Waits for the next event.
    ///
    /// # Errors
    ///
    /// [`EventsError::Lagged`] when events were lost, [`EventsError::Closed`] when the bot has stopped.
    pub async fn recv(&mut self) -> Result<Arc<EventEnvelope>, EventsError> {
        match self.receiver.recv().await {
            Ok(envelope) => Ok(envelope),
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                self.stats.add_events_lagged(missed);
                Err(EventsError::Lagged(missed))
            }
            Err(broadcast::error::RecvError::Closed) => Err(EventsError::Closed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The position of each user field, written as an exhaustive `match` so that a new variant fails to compile here.
    const fn user_position(field: UserField) -> usize {
        match field {
            UserField::Name => 0,
            UserField::RegisteredId => 1,
            UserField::CertHash => 2,
            UserField::Channel => 3,
            UserField::Mute => 4,
            UserField::Deaf => 5,
            UserField::Suppress => 6,
            UserField::SelfMute => 7,
            UserField::SelfDeaf => 8,
            UserField::PrioritySpeaker => 9,
            UserField::Recording => 10,
            UserField::Comment => 11,
            UserField::Texture => 12,
        }
    }

    const USER_FIELD_COUNT: usize = 13;

    const fn channel_position(field: ChannelField) -> usize {
        match field {
            ChannelField::Parent => 0,
            ChannelField::Name => 1,
            ChannelField::Description => 2,
            ChannelField::Temporary => 3,
            ChannelField::Position => 4,
            ChannelField::MaxUsers => 5,
            ChannelField::Links => 6,
            ChannelField::IsEnterRestricted => 7,
            ChannelField::CanEnter => 8,
        }
    }

    const CHANNEL_FIELD_COUNT: usize = 9;

    #[test]
    fn all_lists_every_user_field_once_in_declaration_order() {
        assert_eq!(UserField::ALL.len(), USER_FIELD_COUNT);
        for (index, field) in UserField::ALL.iter().enumerate() {
            assert_eq!(user_position(*field), index, "{field:?} is out of place");
        }
    }

    #[test]
    fn all_lists_every_channel_field_once_in_declaration_order() {
        assert_eq!(ChannelField::ALL.len(), CHANNEL_FIELD_COUNT);
        for (index, field) in ChannelField::ALL.iter().enumerate() {
            assert_eq!(channel_position(*field), index, "{field:?} is out of place");
        }
    }

    #[test]
    fn changes_iterate_exactly_the_inserted_fields() {
        let mut user = UserChanges::default();
        user.insert(UserField::Mute);
        user.insert(UserField::Texture);
        assert_eq!(user.iter().collect::<Vec<_>>(), [UserField::Mute, UserField::Texture]);

        let mut channel = ChannelChanges::default();
        channel.insert(ChannelField::Name);
        channel.insert(ChannelField::CanEnter);
        assert_eq!(
            channel.iter().collect::<Vec<_>>(),
            [ChannelField::Name, ChannelField::CanEnter]
        );
    }
}
