//! Command outcomes, targets, denials and the per-command matchers.
//!
//! A command ends in one of three ways, each of which is a definite answer of the server (`Ok`), or in a
//! [`CommandError`] when there is no answer (refused locally, never sent, or the connection was lost). The matchers
//! of this module read the messages of a command's window (everything the server sent between the command and its
//! own barrier ping, see `correlate`) and decide whether the window holds an echo of the command.

use std::fmt;
use std::sync::Arc;

use bytes::Bytes;
use mumble_client::limits::{LimitExceeded, OutgoingMessage};
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp::permission_denied::DenyType;
use mumble_client::mumble_proto::tcp::{
    ChannelRemove, ChannelState, PermissionDenied, RequestBlob, TextMessage, UserRemove, UserState,
};
use thiserror::Error;
use tokio::sync::oneshot;

use crate::ids::{ChannelId, Permissions, SessionId};
use crate::state::{BlobField, Change, Channel, StateMut, TextLimits, User};

/// The result of a command: `Ok` is the server's definite answer, `Err` is "no answer".
pub type CommandResult<T> = Result<Outcome<T>, CommandError>;

/// What the server did with a command.
///
/// The contract has exactly these three results: a fourth would be a breaking change on purpose, so a `match` on this
/// enum stays exhaustive.
#[must_use]
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome<T> {
    /// The server applied the command; `T` is read from the state right after the barrier.
    Applied(T),
    /// The server refused it with a `PermissionDenied` (the first one of the window).
    Denied(Denial),
    /// The server processed the barrier without any attributable effect.
    NoEffect(NoEffectReason),
}

/// Why a command ended without an attributable effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoEffectReason {
    /// The target user or channel was absent after the command's window.
    TargetGone,
    /// The target was already as requested.
    AlreadyInState,
    /// A blob request found no content.
    Empty,
    /// The server stayed silent for a reason the bot cannot see (rate limit, read-only database, text filter).
    Unexplained,
}

/// Why an [`Outcome`] is not [`Outcome::Applied`].
#[derive(Debug, Clone, PartialEq, Error)]
#[non_exhaustive]
pub enum NotApplied {
    /// The server refused the command.
    #[error("the server denied the command: {0}")]
    Denied(Denial),
    /// The command had no attributable effect.
    #[error("the command had no effect: {0}")]
    NoEffect(NoEffectReason),
}

impl<T> Outcome<T> {
    /// The applied value, or why there is none; for callers that only accept success (`?`).
    pub fn applied(self) -> Result<T, NotApplied> {
        match self {
            Self::Applied(value) => Ok(value),
            Self::Denied(denial) => Err(NotApplied::Denied(denial)),
            Self::NoEffect(reason) => Err(NotApplied::NoEffect(reason)),
        }
    }

    /// Whether the server applied the command.
    pub fn is_applied(&self) -> bool {
        matches!(self, Self::Applied(_))
    }

    /// Maps the applied value and keeps the other outcomes.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Outcome<U> {
        match self {
            Self::Applied(value) => Outcome::Applied(f(value)),
            Self::Denied(denial) => Outcome::Denied(denial),
            Self::NoEffect(reason) => Outcome::NoEffect(reason),
        }
    }
}

/// The outcome of a text message.
///
/// A delivered text has no echo (the server does not send a message back to its sender), so delivery is never
/// claimed.
///
/// The contract has exactly these three results: a fourth would be a breaking change on purpose, so a `match` on this
/// enum stays exhaustive.
#[must_use]
#[derive(Debug, Clone, PartialEq)]
pub enum TextOutcome {
    /// No denial in the window and the target still exists. Delivery itself is not observable: a text dropped
    /// silently by the server (rate limit, filter, emptied by filtering) also ends here.
    NotRefused,
    /// The server refused the text.
    Denied(Denial),
    /// The target session or channel was absent after the barrier.
    TargetGone,
}

/// A message over a limit the server announced; nothing was sent.
///
/// Lengths of text are UTF-16 units, as the server counts them; a texture is counted in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum LimitRejection {
    /// The text is longer than the server's message length and carries no markup the server could shorten.
    #[error("text message too long: {length} UTF-16 units, the server allows {limit}")]
    TextTooLong {
        /// Length of the text.
        length: usize,
        /// The limit the server announced.
        limit: u32,
    },
    /// The text is longer than the server's length for messages with images: the server always refuses it.
    #[error("message too long: {length} UTF-16 units, the server allows {limit} including images")]
    MessageTooLong {
        /// Length of the text.
        length: usize,
        /// The limit the server announced.
        limit: u32,
    },
    /// A texture is larger than the server allows.
    #[error("image too large: {length} bytes, the server allows {limit}")]
    TextureTooLarge {
        /// Size of the texture in bytes.
        length: usize,
        /// The limit the server announced, in bytes.
        limit: u32,
    },
    /// The encoded message is larger than one frame of the protocol.
    #[error("message too large for one frame: {length} bytes")]
    FrameTooLarge {
        /// Size of the encoded message in bytes.
        length: usize,
    },
    /// A limit this version of the bot does not know; the library's description is logged at `debug`.
    #[error("the message is over a limit of the server")]
    Unknown,
}

impl LimitRejection {
    /// Reads the library's refusal; a limit the library adds later becomes [`LimitRejection::Unknown`].
    pub(crate) fn from_library(exceeded: LimitExceeded) -> Self {
        match exceeded {
            LimitExceeded::TextTooLong { length, limit } => Self::TextTooLong { length, limit },
            LimitExceeded::MessageTooLong { length, limit } => Self::MessageTooLong { length, limit },
            LimitExceeded::TextureTooLarge { length, limit } => Self::TextureTooLarge { length, limit },
            LimitExceeded::FrameTooLarge { length } => Self::FrameTooLarge { length },
            other => {
                tracing::debug!(limit = %other, "a limit of the library that the bot does not know");
                Self::Unknown
            }
        }
    }
}

/// How long a channel created by [`Bot::create_channel`](crate::bot::Bot::create_channel) lives.
///
/// Exhaustive: the protocol has one boolean for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelLifetime {
    /// The channel stays until it is removed.
    Permanent,
    /// The channel disappears when it is empty; the server moves its creator in.
    Temporary,
}

impl ChannelLifetime {
    /// The protocol's `temporary` flag.
    pub(crate) const fn is_temporary(self) -> bool {
        matches!(self, Self::Temporary)
    }
}

/// A refusal reported by the server in a `PermissionDenied` message.
///
/// Built by the bot from the server's message; [`Denial::new`] builds one for tests and adapters.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Denial {
    /// What was refused.
    pub kind: DenialKind,
    /// The server's textual reason, when it gave one.
    pub reason: Option<String>,
}

/// The type of a [`Denial`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DenialKind {
    /// A permission is missing.
    Permission {
        /// The missing permission.
        permission: Permissions,
        /// The channel in which it is missing (the root when the server named none).
        channel: ChannelId,
        /// The user who was denied, as the server named it (always the requester for the commands of a bot).
        subject: Option<SessionId>,
    },
    /// The super user cannot be modified.
    SuperUser,
    /// The channel name is invalid or already taken.
    ChannelName {
        /// The name, when the server sent it.
        name: Option<String>,
    },
    /// The text is too long.
    TextTooLong,
    /// The server's own placeholder type.
    H9K,
    /// The operation is not allowed in a temporary channel.
    TemporaryChannel,
    /// The operation requires a certificate.
    MissingCertificate {
        /// The session that lacks one, when the server named it.
        session: Option<SessionId>,
    },
    /// The user name is invalid.
    UserName {
        /// The name, when the server sent it.
        name: Option<String>,
    },
    /// The channel is full.
    ChannelFull,
    /// Channels are nested too deeply.
    NestingLimit,
    /// The server's channel count limit is reached.
    ChannelCountLimit,
    /// The channel's listener limit is reached.
    ChannelListenerLimit,
    /// The user's listener limit is reached.
    UserListenerLimit,
    /// Refused for another reason, see [`Denial::reason`].
    Text,
    /// A denial type this crate does not know.
    Unknown(i32),
}

impl Denial {
    /// A denial of `kind` with the server's textual `reason`, if it gave one.
    pub fn new(kind: DenialKind, reason: Option<String>) -> Self {
        Self { kind, reason }
    }

    /// Reads a denial from the server's message.
    pub(crate) fn from_proto(message: &PermissionDenied) -> Self {
        let session = message.session.map(SessionId);
        let name = message.name.clone();
        let kind = match message.r#type {
            None => DenialKind::Text,
            Some(raw) => match DenyType::try_from(raw) {
                Ok(DenyType::Text) => DenialKind::Text,
                Ok(DenyType::Permission) => DenialKind::Permission {
                    permission: Permissions::from_bits(message.permission.unwrap_or(0)),
                    channel: ChannelId(message.channel_id.unwrap_or(0)),
                    subject: session,
                },
                Ok(DenyType::SuperUser) => DenialKind::SuperUser,
                Ok(DenyType::ChannelName) => DenialKind::ChannelName { name },
                Ok(DenyType::TextTooLong) => DenialKind::TextTooLong,
                Ok(DenyType::H9k) => DenialKind::H9K,
                Ok(DenyType::TemporaryChannel) => DenialKind::TemporaryChannel,
                Ok(DenyType::MissingCertificate) => DenialKind::MissingCertificate { session },
                Ok(DenyType::UserName) => DenialKind::UserName { name },
                Ok(DenyType::ChannelFull) => DenialKind::ChannelFull,
                Ok(DenyType::NestingLimit) => DenialKind::NestingLimit,
                Ok(DenyType::ChannelCountLimit) => DenialKind::ChannelCountLimit,
                Ok(DenyType::ChannelListenerLimit) => DenialKind::ChannelListenerLimit,
                Ok(DenyType::UserListenerLimit) => DenialKind::UserListenerLimit,
                Err(_) => DenialKind::Unknown(raw),
            },
        };
        Self {
            kind,
            reason: message.reason.clone(),
        }
    }
}

/// A text for people, in the third person, after the messages of the official client. It never names a channel or a
/// user the server sent in the denial (user content is not logged). The text may change: callers that need the kind
/// match on it.
impl fmt::Display for DenialKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Permission {
                permission,
                channel,
                subject,
            } => {
                write!(f, "permission denied: {permission} in channel {}", channel.0)?;
                if let Some(session) = subject {
                    write!(f, " for session {}", session.0)?;
                }
                Ok(())
            }
            Self::SuperUser => f.write_str("cannot modify the super user"),
            Self::ChannelName { .. } => f.write_str("invalid channel name"),
            Self::TextTooLong => f.write_str("text message too long"),
            Self::H9K => f.write_str("denied (H9K)"),
            Self::TemporaryChannel => f.write_str("operation not permitted in a temporary channel"),
            Self::MissingCertificate { session } => {
                f.write_str("a certificate is required")?;
                if let Some(session) = session {
                    write!(f, " (session {})", session.0)?;
                }
                Ok(())
            }
            Self::UserName { .. } => f.write_str("invalid user name"),
            Self::ChannelFull => f.write_str("channel is full"),
            Self::NestingLimit => f.write_str("channel nesting limit reached"),
            Self::ChannelCountLimit => f.write_str("channel count limit reached"),
            Self::ChannelListenerLimit => f.write_str("no more listeners allowed in this channel"),
            Self::UserListenerLimit => f.write_str("listener limit of the user reached"),
            Self::Text => f.write_str("denied"),
            Self::Unknown(raw) => write!(f, "denied for an unknown reason (type {raw})"),
        }
    }
}

/// A text for people; it may change.
impl fmt::Display for NoEffectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TargetGone => "the target is gone",
            Self::AlreadyInState => "the target was already in the requested state",
            Self::Empty => "the blob has no content",
            Self::Unexplained => "the server ignored the command without a reason",
        })
    }
}

/// The [`DenialKind`] text, then the server's reason in parentheses when it gave one (printed as the server sent it).
impl fmt::Display for Denial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.kind)?;
        if let Some(reason) = &self.reason {
            write!(f, " ({reason})")?;
        }
        Ok(())
    }
}

/// The recipient of a text message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextTarget {
    /// The channel the bot is in when the command is accepted.
    CurrentChannel,
    /// One user.
    User(SessionId),
    /// One channel.
    Channel(ChannelId),
    /// A channel and all its sub-channels.
    Tree(ChannelId),
}

impl TextTarget {
    /// The recipient of the target; `None` for [`TextTarget::CurrentChannel`], which only the actor can resolve
    /// ([`Requested::resolve`]).
    pub(crate) fn recipient(self) -> Option<Recipient> {
        match self {
            Self::CurrentChannel => None,
            Self::User(session) => Some(Recipient::User(session)),
            Self::Channel(channel) => Some(Recipient::Channel(channel)),
            Self::Tree(channel) => Some(Recipient::Tree(channel)),
        }
    }
}

/// The recipient of a text command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recipient {
    User(SessionId),
    Channel(ChannelId),
    Tree(ChannelId),
}

/// An argument the bot refuses to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum InvalidArgument {
    /// The text is empty; the server drops an empty text silently.
    #[error("the text is empty")]
    EmptyText,
}

/// A command that has no answer from the server.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CommandError {
    /// The bot is not connected.
    #[error("the bot is not connected")]
    NotConnected,
    /// The target user is not on the server (as far as the bot's state knows).
    #[error("user {} is not present", .0.0)]
    UserNotPresent(SessionId),
    /// The target channel does not exist (as far as the bot's state knows).
    #[error("channel {} is not present", .0.0)]
    ChannelNotPresent(ChannelId),
    /// An argument was refused before sending.
    #[error("invalid argument: {0}")]
    InvalidArgument(#[from] InvalidArgument),
    /// The message exceeds a limit the server announced; nothing was sent.
    #[error("the message exceeds a server limit: {0}")]
    Rejected(LimitRejection),
    /// The bot's queue for this kind of command is full.
    #[error("the command queue is full")]
    QueueFull,
    /// The connection ended before the answer arrived.
    #[error("the connection was lost ({})", if *.written { "the command may have been applied" } else { "the command was not sent" })]
    ConnectionLost {
        /// Whether the command had been written to the connection; when `false` it is safe to retry.
        written: bool,
    },
    /// The server's replies could not be matched to the commands; the connection is dropped.
    #[error("the server's replies could not be matched to the command")]
    CorrelationLost,
    /// The bot has stopped.
    #[error("the bot has stopped")]
    Terminated,
}

/// What a matcher reads from the state when the command is applied.
///
/// `Debug` prints the lengths of the content, never the content (user content is not logged).
#[derive(Clone, PartialEq)]
pub(crate) enum Payload {
    /// The command has no value.
    Unit,
    /// A user.
    User(Arc<User>),
    /// A channel.
    Channel(Arc<Channel>),
    /// The content of a comment or description.
    Text(Arc<str>),
    /// The content of a texture.
    Bytes(Bytes),
}

impl fmt::Debug for Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unit => f.write_str("Unit"),
            Self::User(user) => f.debug_tuple("User").field(user).finish(),
            Self::Channel(channel) => f.debug_tuple("Channel").field(channel).finish(),
            Self::Text(text) => f.debug_struct("Text").field("len", &text.len()).finish(),
            Self::Bytes(bytes) => f.debug_struct("Bytes").field("len", &bytes.len()).finish(),
        }
    }
}

/// The definite answer of one command, before the `Bot` method types it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Answer {
    /// The answer of every command but a text.
    Outcome(Outcome<Payload>),
    /// The answer of a text.
    Text(TextOutcome),
}

/// The channel on which the actor hands an answer to the waiting `Bot` method.
pub(crate) type Reply = oneshot::Sender<Result<Answer, CommandError>>;

/// What a `Bot` method asks of the actor: a command, or one of the two that name the bot itself or its channel and
/// so can only be completed by the actor, against the connection that accepts it. [`CommandKind`] has no form for
/// them, so nothing past [`Requested::resolve`] can hold an unresolved command.
///
/// `Debug` prints the length of a text, never the text.
#[derive(Clone, PartialEq)]
pub(crate) enum Requested {
    /// Moves the bot itself into the channel.
    JoinChannel(ChannelId),
    /// A text to the channel the bot is in.
    TextToCurrentChannel(String),
    /// A command that is complete as the handle builds it.
    Kind(CommandKind),
}

impl From<CommandKind> for Requested {
    fn from(kind: CommandKind) -> Self {
        Self::Kind(kind)
    }
}

impl fmt::Debug for Requested {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::JoinChannel(channel) => f.debug_tuple("JoinChannel").field(channel).finish(),
            Self::TextToCurrentChannel(message) => f
                .debug_struct("TextToCurrentChannel")
                .field("message_len", &message.len())
                .finish(),
            Self::Kind(kind) => kind.fmt(f),
        }
    }
}

impl Requested {
    /// Completes the request with what the accepting connection knows: a join becomes a move of `own`, and a text
    /// to the current channel goes to the channel `own` is in.
    ///
    /// # Errors
    ///
    /// [`CommandError::NotConnected`] when a text to the current channel finds no own user in the state.
    pub(crate) fn resolve(self, state: &StateMut, own: SessionId) -> Result<CommandKind, CommandError> {
        match self {
            Self::JoinChannel(channel) => Ok(CommandKind::MoveUser { user: own, channel }),
            Self::TextToCurrentChannel(message) => {
                let channel = state
                    .user(own)
                    .map(|user| user.channel)
                    .ok_or(CommandError::NotConnected)?;
                Ok(CommandKind::Text {
                    to: Recipient::Channel(channel),
                    message,
                })
            }
            Self::Kind(kind) => Ok(kind),
        }
    }
}

/// A command the actor accepted, as the `Bot` methods build it.
///
/// `Debug` prints the variant, the ids and the lengths of every text (messages, comments, descriptions, names and
/// reasons are user content and never reach a log).
#[derive(Clone, PartialEq)]
pub(crate) enum CommandKind {
    MoveUser {
        user: SessionId,
        channel: ChannelId,
    },
    SetMute {
        user: SessionId,
        mute: bool,
    },
    SetDeaf {
        user: SessionId,
        deaf: bool,
    },
    SetSelfMute(bool),
    SetSelfDeaf(bool),
    SetOwnComment(String),
    RemoveUser {
        user: SessionId,
        reason: Option<String>,
        ban: bool,
    },
    CreateChannel {
        parent: ChannelId,
        name: String,
        temporary: bool,
    },
    RenameChannel {
        channel: ChannelId,
        name: String,
    },
    SetChannelDescription {
        channel: ChannelId,
        description: String,
    },
    MoveChannel {
        channel: ChannelId,
        parent: ChannelId,
    },
    SetChannelMaxUsers {
        channel: ChannelId,
        max_users: u32,
    },
    RemoveChannel(ChannelId),
    Text {
        to: Recipient,
        message: String,
    },
    UserComment(SessionId),
    UserTexture(SessionId),
    ChannelDescription(ChannelId),
}

/// The message a command sends.
///
/// `Debug` prints the variant only, and the length of a text message's body.
#[derive(Clone, PartialEq)]
pub(crate) enum Wire {
    UserState(UserState),
    UserRemove(UserRemove),
    ChannelState(ChannelState),
    ChannelRemove(ChannelRemove),
    TextMessage(TextMessage),
    RequestBlob(RequestBlob),
}

impl fmt::Debug for CommandKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let len = |text: &str| text.len();
        match self {
            Self::MoveUser { user, channel } => f
                .debug_struct("MoveUser")
                .field("user", user)
                .field("channel", channel)
                .finish(),
            Self::SetMute { user, mute } => f
                .debug_struct("SetMute")
                .field("user", user)
                .field("mute", mute)
                .finish(),
            Self::SetDeaf { user, deaf } => f
                .debug_struct("SetDeaf")
                .field("user", user)
                .field("deaf", deaf)
                .finish(),
            Self::SetSelfMute(value) => f.debug_tuple("SetSelfMute").field(value).finish(),
            Self::SetSelfDeaf(value) => f.debug_tuple("SetSelfDeaf").field(value).finish(),
            Self::SetOwnComment(comment) => f.debug_struct("SetOwnComment").field("len", &len(comment)).finish(),
            Self::RemoveUser { user, reason, ban } => f
                .debug_struct("RemoveUser")
                .field("user", user)
                .field("reason_len", &reason.as_deref().map(len))
                .field("ban", ban)
                .finish(),
            Self::CreateChannel {
                parent,
                name,
                temporary,
            } => f
                .debug_struct("CreateChannel")
                .field("parent", parent)
                .field("name_len", &len(name))
                .field("temporary", temporary)
                .finish(),
            Self::RenameChannel { channel, name } => f
                .debug_struct("RenameChannel")
                .field("channel", channel)
                .field("name_len", &len(name))
                .finish(),
            Self::SetChannelDescription { channel, description } => f
                .debug_struct("SetChannelDescription")
                .field("channel", channel)
                .field("description_len", &len(description))
                .finish(),
            Self::MoveChannel { channel, parent } => f
                .debug_struct("MoveChannel")
                .field("channel", channel)
                .field("parent", parent)
                .finish(),
            Self::SetChannelMaxUsers { channel, max_users } => f
                .debug_struct("SetChannelMaxUsers")
                .field("channel", channel)
                .field("max_users", max_users)
                .finish(),
            Self::RemoveChannel(channel) => f.debug_tuple("RemoveChannel").field(channel).finish(),
            Self::Text { to, message } => f
                .debug_struct("Text")
                .field("to", to)
                .field("message_len", &len(message))
                .finish(),
            Self::UserComment(user) => f.debug_tuple("UserComment").field(user).finish(),
            Self::UserTexture(user) => f.debug_tuple("UserTexture").field(user).finish(),
            Self::ChannelDescription(channel) => f.debug_tuple("ChannelDescription").field(channel).finish(),
        }
    }
}

impl fmt::Debug for Wire {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UserState(_) => f.write_str("UserState"),
            Self::UserRemove(_) => f.write_str("UserRemove"),
            Self::ChannelState(_) => f.write_str("ChannelState"),
            Self::ChannelRemove(_) => f.write_str("ChannelRemove"),
            Self::TextMessage(message) => f
                .debug_struct("TextMessage")
                .field("message_len", &message.message.len())
                .finish(),
            Self::RequestBlob(_) => f.write_str("RequestBlob"),
        }
    }
}

impl Wire {
    /// Checks the message against the server's text limits.
    pub(crate) fn check_limits(&self, limits: &TextLimits) -> Result<(), LimitRejection> {
        let limits = limits.library();
        match self {
            Self::UserState(m) => m.check_limits(limits),
            Self::UserRemove(m) => m.check_limits(limits),
            Self::ChannelState(m) => m.check_limits(limits),
            Self::ChannelRemove(m) => m.check_limits(limits),
            Self::TextMessage(m) => m.check_limits(limits),
            Self::RequestBlob(m) => m.check_limits(limits),
        }
        .map_err(LimitRejection::from_library)
    }
}

impl CommandKind {
    /// Refuses an argument the server would drop silently.
    pub(crate) fn validate(&self) -> Result<(), InvalidArgument> {
        match self {
            Self::Text { message, .. } if message.is_empty() => Err(InvalidArgument::EmptyText),
            _ => Ok(()),
        }
    }

    /// The blob field a blob command asks for, as the state holds it; `None` for any other command and for a
    /// target that is not in the state.
    pub(crate) fn blob_field(&self, state: &StateMut) -> Option<BlobField> {
        match self {
            Self::UserComment(user) => state.user(*user).map(|user| user.comment.clone()),
            Self::UserTexture(user) => state.user(*user).map(|user| user.texture.clone()),
            Self::ChannelDescription(channel) => state.channel(*channel).map(|channel| channel.description.clone()),
            _ => None,
        }
    }

    /// The payload a blob command answers with, from the content of the blob: text for a comment or a
    /// description (invalid UTF-8 is repaired, as the server's own decoding would be), bytes for a texture.
    pub(crate) fn blob_payload(&self, content: &[u8]) -> Payload {
        match self {
            Self::UserTexture(_) => Payload::Bytes(Bytes::copy_from_slice(content)),
            _ => Payload::Text(Arc::from(String::from_utf8_lossy(content).as_ref())),
        }
    }

    /// The sessions and channels the command names, which must exist when it is accepted.
    fn targets(&self) -> (Option<SessionId>, [Option<ChannelId>; 2]) {
        match self {
            Self::MoveUser { user, channel } => (Some(*user), [Some(*channel), None]),
            Self::SetMute { user, .. } | Self::SetDeaf { user, .. } | Self::RemoveUser { user, .. } => {
                (Some(*user), [None, None])
            }
            Self::UserComment(user) | Self::UserTexture(user) => (Some(*user), [None, None]),
            Self::SetSelfMute(_) | Self::SetSelfDeaf(_) | Self::SetOwnComment(_) => (None, [None, None]),
            Self::CreateChannel { parent, .. } => (None, [Some(*parent), None]),
            Self::RenameChannel { channel, .. }
            | Self::SetChannelDescription { channel, .. }
            | Self::SetChannelMaxUsers { channel, .. }
            | Self::RemoveChannel(channel)
            | Self::ChannelDescription(channel) => (None, [Some(*channel), None]),
            Self::MoveChannel { channel, parent } => (None, [Some(*channel), Some(*parent)]),
            Self::Text { to, .. } => match *to {
                Recipient::User(user) => (Some(user), [None, None]),
                Recipient::Channel(channel) | Recipient::Tree(channel) => (None, [Some(channel), None]),
            },
        }
    }

    /// Checks that every named user and channel is in the state: a definite local answer, nothing is sent.
    pub(crate) fn check_present(&self, state: &StateMut) -> Result<(), CommandError> {
        let (user, channels) = self.targets();
        if let Some(user) = user
            && state.user(user).is_none()
        {
            return Err(CommandError::UserNotPresent(user));
        }
        for channel in channels.into_iter().flatten() {
            if state.channel(channel).is_none() {
                return Err(CommandError::ChannelNotPresent(channel));
            }
        }
        Ok(())
    }

    /// Whether the server rate-limits the message (own `UserState`, channel creation, text), so that it goes
    /// through the limited lane.
    pub(crate) fn is_limited(&self, own: SessionId) -> bool {
        match self {
            Self::MoveUser { user, .. } | Self::SetMute { user, .. } | Self::SetDeaf { user, .. } => *user == own,
            Self::SetSelfMute(_)
            | Self::SetSelfDeaf(_)
            | Self::SetOwnComment(_)
            | Self::CreateChannel { .. }
            | Self::Text { .. } => true,
            Self::RemoveUser { .. }
            | Self::RenameChannel { .. }
            | Self::SetChannelDescription { .. }
            | Self::MoveChannel { .. }
            | Self::SetChannelMaxUsers { .. }
            | Self::RemoveChannel(_)
            | Self::UserComment(_)
            | Self::UserTexture(_)
            | Self::ChannelDescription(_) => false,
        }
    }

    /// The message to send. A blob command always yields its `RequestBlob`; the actor skips it when the content
    /// is inline, cached or known to be empty.
    pub(crate) fn wire(&self, own: SessionId) -> Wire {
        let user_state = |session: SessionId| UserState {
            session: Some(session.0),
            ..UserState::default()
        };
        let channel_state = |channel: ChannelId| ChannelState {
            channel_id: Some(channel.0),
            ..ChannelState::default()
        };
        match self {
            Self::MoveUser { user, channel } => Wire::UserState(UserState {
                channel_id: Some(channel.0),
                ..user_state(*user)
            }),
            Self::SetMute { user, mute } => Wire::UserState(UserState {
                mute: Some(*mute),
                ..user_state(*user)
            }),
            Self::SetDeaf { user, deaf } => Wire::UserState(UserState {
                deaf: Some(*deaf),
                ..user_state(*user)
            }),
            Self::SetSelfMute(value) => Wire::UserState(UserState {
                self_mute: Some(*value),
                ..user_state(own)
            }),
            Self::SetSelfDeaf(value) => Wire::UserState(UserState {
                self_deaf: Some(*value),
                ..user_state(own)
            }),
            Self::SetOwnComment(comment) => Wire::UserState(UserState {
                comment: Some(comment.clone()),
                ..user_state(own)
            }),
            Self::RemoveUser { user, reason, ban } => Wire::UserRemove(UserRemove {
                session: user.0,
                reason: reason.clone(),
                ban: ban.then_some(true),
                ..UserRemove::default()
            }),
            Self::CreateChannel {
                parent,
                name,
                temporary,
            } => Wire::ChannelState(ChannelState {
                parent: Some(parent.0),
                name: Some(name.clone()),
                temporary: Some(*temporary),
                ..ChannelState::default()
            }),
            Self::RenameChannel { channel, name } => Wire::ChannelState(ChannelState {
                name: Some(name.clone()),
                ..channel_state(*channel)
            }),
            Self::SetChannelDescription { channel, description } => Wire::ChannelState(ChannelState {
                description: Some(description.clone()),
                ..channel_state(*channel)
            }),
            Self::MoveChannel { channel, parent } => Wire::ChannelState(ChannelState {
                parent: Some(parent.0),
                ..channel_state(*channel)
            }),
            Self::SetChannelMaxUsers { channel, max_users } => Wire::ChannelState(ChannelState {
                max_users: Some(*max_users),
                ..channel_state(*channel)
            }),
            Self::RemoveChannel(channel) => Wire::ChannelRemove(ChannelRemove { channel_id: channel.0 }),
            Self::Text { to, message } => {
                let mut text = TextMessage {
                    message: message.clone(),
                    ..TextMessage::default()
                };
                match *to {
                    Recipient::User(user) => text.session.push(user.0),
                    Recipient::Channel(channel) => text.channel_id.push(channel.0),
                    Recipient::Tree(channel) => text.tree_id.push(channel.0),
                }
                Wire::TextMessage(text)
            }
            Self::UserComment(user) => Wire::RequestBlob(RequestBlob {
                session_comment: vec![user.0],
                ..RequestBlob::default()
            }),
            Self::UserTexture(user) => Wire::RequestBlob(RequestBlob {
                session_texture: vec![user.0],
                ..RequestBlob::default()
            }),
            Self::ChannelDescription(channel) => Wire::RequestBlob(RequestBlob {
                channel_description: vec![channel.0],
                ..RequestBlob::default()
            }),
        }
    }
}

/// What a window attributes to a command, recorded message by message.
///
/// The matcher keeps the first denial (counting further ones), whether an attributable echo was seen, and the
/// value that echo carried. `correlate::finalize` turns it into an answer once the barrier is back.
#[derive(Debug)]
pub(crate) struct Matcher {
    pub(crate) kind: CommandKind,
    pub(crate) own: SessionId,
    pub(crate) denial: Option<Denial>,
    pub(crate) further_denials: u32,
    pub(crate) matched: bool,
    pub(crate) echo: Option<Payload>,
    /// The id of the channel a create command made.
    pub(crate) created: Option<ChannelId>,
}

impl Matcher {
    /// A matcher for `kind`, sent by the bot whose own session is `own`.
    pub(crate) fn new(kind: CommandKind, own: SessionId) -> Self {
        Self {
            kind,
            own,
            denial: None,
            further_denials: 0,
            matched: false,
            echo: None,
            created: None,
        }
    }

    /// Offers one message of the window together with the changes the state made for it.
    pub(crate) fn observe(&mut self, message: &Message, changes: &[Change]) {
        match message {
            Message::PermissionDenied(denied) => {
                if self.denial.is_none() {
                    self.denial = Some(Denial::from_proto(denied));
                } else {
                    self.further_denials = self.further_denials.saturating_add(1);
                }
            }
            Message::UserState(m) => self.observe_user_state(m, changes),
            Message::UserRemove(m) => self.observe_user_remove(m),
            Message::ChannelState(m) => self.observe_channel_state(m, changes),
            Message::ChannelRemove(m) => self.observe_channel_remove(*m),
            _ => {}
        }
    }

    fn record(&mut self, payload: Option<Payload>) {
        self.matched = true;
        if payload.is_some() {
            self.echo = payload;
        }
    }

    fn observe_user_state(&mut self, m: &UserState, changes: &[Change]) {
        let Some(session) = m.session.map(SessionId) else {
            return;
        };
        let by_us = m.actor == Some(self.own.0);
        let matches = match &self.kind {
            CommandKind::MoveUser { user, channel } => by_us && session == *user && m.channel_id == Some(channel.0),
            CommandKind::SetMute { user, .. } => by_us && session == *user && m.mute.is_some(),
            CommandKind::SetDeaf { user, .. } => by_us && session == *user && m.deaf.is_some(),
            CommandKind::SetSelfMute(_) => by_us && session == self.own && m.self_mute.is_some(),
            CommandKind::SetSelfDeaf(_) => by_us && session == self.own && m.self_deaf.is_some(),
            CommandKind::SetOwnComment(_) => {
                by_us && session == self.own && (m.comment.is_some() || m.comment_hash.is_some())
            }
            CommandKind::UserComment(user) => m.actor.is_none() && session == *user && m.comment.is_some(),
            CommandKind::UserTexture(user) => m.actor.is_none() && session == *user && m.texture.is_some(),
            _ => false,
        };
        if !matches {
            return;
        }
        let payload = match &self.kind {
            CommandKind::UserComment(_) => m.comment.as_deref().map(|text| Payload::Text(Arc::from(text))),
            CommandKind::UserTexture(_) => m
                .texture
                .as_ref()
                .map(|bytes| Payload::Bytes(Bytes::from(bytes.clone()))),
            _ => changes.iter().find_map(|change| match change {
                Change::UserUpdated { user, .. } if user.session == session => Some(Payload::User(Arc::clone(user))),
                _ => None,
            }),
        };
        self.record(payload);
    }

    fn observe_user_remove(&mut self, m: &UserRemove) {
        if let CommandKind::RemoveUser { user, .. } = &self.kind
            && m.session == user.0
            && m.actor == Some(self.own.0)
        {
            self.record(Some(Payload::Unit));
        }
    }

    fn observe_channel_state(&mut self, m: &ChannelState, changes: &[Change]) {
        let is_blob_reply = changes.iter().any(|change| matches!(change, Change::BlobReply { .. }));
        let updated = |id: ChannelId| {
            changes.iter().find_map(|change| match change {
                Change::ChannelUpdated { channel, .. } if channel.id == id => {
                    Some(Payload::Channel(Arc::clone(channel)))
                }
                _ => None,
            })
        };
        match &self.kind {
            CommandKind::CreateChannel { parent, name, .. } => {
                let made = changes.iter().find_map(|change| match change {
                    Change::ChannelCreated { channel } if channel.name == *name && channel.parent == Some(*parent) => {
                        Some(Arc::clone(channel))
                    }
                    _ => None,
                });
                if let Some(channel) = made {
                    self.created = Some(channel.id);
                    self.record(Some(Payload::Channel(channel)));
                }
            }
            CommandKind::RenameChannel { channel, name } => {
                if m.channel_id == Some(channel.0) && m.name.as_deref() == Some(name.as_str()) {
                    self.record(updated(*channel));
                }
            }
            CommandKind::SetChannelDescription { channel, .. } => {
                if m.channel_id == Some(channel.0)
                    && !is_blob_reply
                    && (m.description.is_some() || m.description_hash.is_some())
                {
                    self.record(updated(*channel));
                }
            }
            CommandKind::MoveChannel { channel, parent } => {
                if m.channel_id == Some(channel.0) && m.parent == Some(parent.0) {
                    self.record(updated(*channel));
                }
            }
            CommandKind::SetChannelMaxUsers { channel, max_users } => {
                if m.channel_id == Some(channel.0) && m.max_users == Some(*max_users) {
                    self.record(updated(*channel));
                }
            }
            CommandKind::ChannelDescription(channel) => {
                if m.channel_id == Some(channel.0)
                    && let Some(text) = &m.description
                {
                    self.record(Some(Payload::Text(Arc::from(text.as_str()))));
                }
            }
            _ => {}
        }
    }

    fn observe_channel_remove(&mut self, m: ChannelRemove) {
        if let CommandKind::RemoveChannel(channel) = &self.kind
            && m.channel_id == channel.0
        {
            self.record(Some(Payload::Unit));
        }
    }
}

#[cfg(test)]
mod tests {
    use mumble_client::handshake::HandshakeOutcome;

    use super::*;
    use crate::ids::ConnectionSeq;
    use crate::state::StateLimits;

    const OWN: SessionId = SessionId(1);

    fn proto(kind: Option<i32>) -> PermissionDenied {
        PermissionDenied {
            r#type: kind,
            ..PermissionDenied::default()
        }
    }

    #[test]
    fn denial_kinds_map_from_the_wire_type() {
        let cases = [
            (None, DenialKind::Text),
            (Some(DenyType::Text as i32), DenialKind::Text),
            (Some(DenyType::SuperUser as i32), DenialKind::SuperUser),
            (Some(DenyType::TextTooLong as i32), DenialKind::TextTooLong),
            (Some(DenyType::H9k as i32), DenialKind::H9K),
            (Some(DenyType::TemporaryChannel as i32), DenialKind::TemporaryChannel),
            (Some(DenyType::ChannelFull as i32), DenialKind::ChannelFull),
            (Some(DenyType::NestingLimit as i32), DenialKind::NestingLimit),
            (Some(DenyType::ChannelCountLimit as i32), DenialKind::ChannelCountLimit),
            (
                Some(DenyType::ChannelListenerLimit as i32),
                DenialKind::ChannelListenerLimit,
            ),
            (Some(DenyType::UserListenerLimit as i32), DenialKind::UserListenerLimit),
            (Some(4242), DenialKind::Unknown(4242)),
        ];
        for (raw, kind) in cases {
            assert_eq!(Denial::from_proto(&proto(raw)).kind, kind, "{raw:?}");
        }
    }

    #[test]
    fn denial_carries_names_sessions_and_reason() {
        let denial = Denial::from_proto(&PermissionDenied {
            r#type: Some(DenyType::ChannelName as i32),
            name: Some("bad".into()),
            reason: Some("because".into()),
            ..PermissionDenied::default()
        });
        assert_eq!(
            denial.kind,
            DenialKind::ChannelName {
                name: Some("bad".into())
            }
        );
        assert_eq!(denial.reason.as_deref(), Some("because"));
        assert!(denial.to_string().contains("because"));

        let denial = Denial::from_proto(&PermissionDenied {
            r#type: Some(DenyType::MissingCertificate as i32),
            session: Some(9),
            ..PermissionDenied::default()
        });
        assert_eq!(
            denial.kind,
            DenialKind::MissingCertificate {
                session: Some(SessionId(9))
            }
        );
        let denial = Denial::from_proto(&PermissionDenied {
            r#type: Some(DenyType::UserName as i32),
            name: Some("n".into()),
            ..PermissionDenied::default()
        });
        assert_eq!(denial.kind, DenialKind::UserName { name: Some("n".into()) });
    }

    #[test]
    fn permission_denial_defaults_missing_fields() {
        let denial = Denial::from_proto(&proto(Some(DenyType::Permission as i32)));
        assert_eq!(
            denial.kind,
            DenialKind::Permission {
                permission: Permissions::NONE,
                channel: ChannelId(0),
                subject: None,
            }
        );
    }

    #[test]
    fn outcome_helpers() {
        let applied: Outcome<u8> = Outcome::Applied(3);
        assert!(applied.is_applied());
        assert_eq!(applied.clone().map(|v| v + 1), Outcome::Applied(4));
        assert_eq!(applied.applied(), Ok(3));
        let no_effect: Outcome<u8> = Outcome::NoEffect(NoEffectReason::Empty);
        assert!(!no_effect.is_applied());
        assert_eq!(no_effect.applied(), Err(NotApplied::NoEffect(NoEffectReason::Empty)));
        let denial = Denial::new(DenialKind::SuperUser, None);
        let denied: Outcome<u8> = Outcome::Denied(denial.clone());
        assert_eq!(denied.map(|v| v + 1), Outcome::Denied(denial.clone()));
        assert_eq!(
            Outcome::<u8>::Denied(denial.clone()).applied(),
            Err(NotApplied::Denied(denial))
        );
    }

    fn denial(kind: DenialKind) -> Denial {
        Denial { kind, reason: None }
    }

    #[test]
    fn limit_rejection_display_matches_the_library_text() {
        let cases = [
            LimitExceeded::TextTooLong { length: 9, limit: 3 },
            LimitExceeded::MessageTooLong { length: 9, limit: 3 },
            LimitExceeded::TextureTooLarge { length: 9, limit: 3 },
            LimitExceeded::FrameTooLarge { length: 9 },
        ];
        for exceeded in cases {
            let rejection = LimitRejection::from_library(exceeded);
            assert_eq!(rejection.to_string(), exceeded.to_string());
            assert_ne!(rejection, LimitRejection::Unknown, "{exceeded:?}");
        }
        assert_eq!(
            LimitRejection::from_library(LimitExceeded::TextureTooLarge { length: 9, limit: 3 }),
            LimitRejection::TextureTooLarge { length: 9, limit: 3 }
        );
        assert_eq!(
            LimitRejection::Unknown.to_string(),
            "the message is over a limit of the server"
        );
        assert_eq!(
            CommandError::Rejected(LimitRejection::FrameTooLarge { length: 4 }).to_string(),
            "the message exceeds a server limit: message too large for one frame: 4 bytes"
        );
    }

    #[test]
    fn channel_lifetime_maps_to_the_protocol_flag() {
        assert!(ChannelLifetime::Temporary.is_temporary());
        assert!(!ChannelLifetime::Permanent.is_temporary());
    }

    #[test]
    fn denial_new_keeps_its_kind_and_reason() {
        let denial = Denial::new(DenialKind::ChannelFull, Some("full".to_owned()));
        assert_eq!(denial.kind, DenialKind::ChannelFull);
        assert_eq!(denial.reason.as_deref(), Some("full"));
        assert_eq!(Denial::new(DenialKind::SuperUser, None).reason, None);
        assert_ne!(denial, Denial::new(DenialKind::ChannelFull, None));
    }

    #[test]
    fn denial_texts_are_human() {
        let cases = [
            (
                DenialKind::Permission {
                    permission: Permissions::ENTER,
                    channel: ChannelId(3),
                    subject: None,
                },
                "permission denied: Enter in channel 3",
            ),
            (
                DenialKind::Permission {
                    permission: Permissions::MOVE | Permissions::KICK,
                    channel: ChannelId(0),
                    subject: Some(SessionId(7)),
                },
                "permission denied: Move, Kick in channel 0 for session 7",
            ),
            (DenialKind::SuperUser, "cannot modify the super user"),
            (DenialKind::ChannelName { name: None }, "invalid channel name"),
            (DenialKind::TextTooLong, "text message too long"),
            (DenialKind::H9K, "denied (H9K)"),
            (
                DenialKind::TemporaryChannel,
                "operation not permitted in a temporary channel",
            ),
            (
                DenialKind::MissingCertificate { session: None },
                "a certificate is required",
            ),
            (
                DenialKind::MissingCertificate {
                    session: Some(SessionId(9)),
                },
                "a certificate is required (session 9)",
            ),
            (DenialKind::UserName { name: None }, "invalid user name"),
            (DenialKind::ChannelFull, "channel is full"),
            (DenialKind::NestingLimit, "channel nesting limit reached"),
            (DenialKind::ChannelCountLimit, "channel count limit reached"),
            (
                DenialKind::ChannelListenerLimit,
                "no more listeners allowed in this channel",
            ),
            (DenialKind::UserListenerLimit, "listener limit of the user reached"),
            (DenialKind::Text, "denied"),
            (DenialKind::Unknown(42), "denied for an unknown reason (type 42)"),
        ];
        for (kind, text) in cases {
            assert_eq!(kind.to_string(), text);
            assert_eq!(
                denial(kind.clone()).to_string(),
                text,
                "a denial without a reason is its kind"
            );
            assert!(!text.contains("Permissions("), "no Debug text: {text}");
        }
    }

    #[test]
    fn a_denial_prints_the_servers_reason_after_the_kind() {
        let denial = Denial {
            kind: DenialKind::Text,
            reason: Some("Not allowed here".to_owned()),
        };
        assert_eq!(denial.to_string(), "denied (Not allowed here)");
    }

    #[test]
    fn the_bot_adds_no_name_to_a_denial() {
        for kind in [
            DenialKind::ChannelName {
                name: Some("alice-secret".to_owned()),
            },
            DenialKind::UserName {
                name: Some("alice-secret".to_owned()),
            },
        ] {
            let text = denial(kind).to_string();
            assert!(!text.contains("alice-secret"), "{text}");
        }
    }

    #[test]
    fn no_effect_texts() {
        let cases = [
            (NoEffectReason::TargetGone, "the target is gone"),
            (
                NoEffectReason::AlreadyInState,
                "the target was already in the requested state",
            ),
            (NoEffectReason::Empty, "the blob has no content"),
            (
                NoEffectReason::Unexplained,
                "the server ignored the command without a reason",
            ),
        ];
        for (reason, text) in cases {
            assert_eq!(reason.to_string(), text);
            assert_eq!(
                NotApplied::NoEffect(reason).to_string(),
                format!("the command had no effect: {text}")
            );
        }
    }

    #[test]
    fn command_errors_have_messages_without_panicking() {
        let errors = [
            CommandError::NotConnected,
            CommandError::UserNotPresent(SessionId(4)),
            CommandError::ChannelNotPresent(ChannelId(5)),
            CommandError::from(InvalidArgument::EmptyText),
            CommandError::QueueFull,
            CommandError::ConnectionLost { written: true },
            CommandError::ConnectionLost { written: false },
            CommandError::CorrelationLost,
            CommandError::Terminated,
        ];
        assert!(errors[1].to_string().contains('4'));
        assert!(errors[2].to_string().contains('5'));
        assert!(errors[5].to_string().contains("may have been applied"));
        assert!(errors[6].to_string().contains("not sent"));
        assert!(errors.iter().all(|e| !e.to_string().is_empty()));
    }

    #[test]
    fn empty_text_is_invalid_and_non_empty_is_valid() {
        let text = |message: &str| CommandKind::Text {
            to: Recipient::Channel(ChannelId(0)),
            message: message.into(),
        };
        assert_eq!(text("").validate(), Err(InvalidArgument::EmptyText));
        assert_eq!(text("x").validate(), Ok(()));
        assert_eq!(CommandKind::SetSelfMute(true).validate(), Ok(()));
    }

    #[test]
    fn text_targets_map_to_recipients_and_the_current_channel_stays_open() {
        assert_eq!(TextTarget::CurrentChannel.recipient(), None);
        assert_eq!(
            TextTarget::User(SessionId(2)).recipient(),
            Some(Recipient::User(SessionId(2)))
        );
        assert_eq!(
            TextTarget::Channel(ChannelId(3)).recipient(),
            Some(Recipient::Channel(ChannelId(3)))
        );
        assert_eq!(
            TextTarget::Tree(ChannelId(3)).recipient(),
            Some(Recipient::Tree(ChannelId(3)))
        );
    }

    #[test]
    fn lanes_follow_the_plan_table() {
        let other = SessionId(2);
        let c = ChannelId(5);
        let limited = |kind: CommandKind| kind.is_limited(OWN);
        assert!(limited(CommandKind::MoveUser { user: OWN, channel: c }));
        assert!(!limited(CommandKind::MoveUser {
            user: other,
            channel: c
        }));
        assert!(limited(CommandKind::SetMute { user: OWN, mute: true }));
        assert!(!limited(CommandKind::SetDeaf {
            user: other,
            deaf: true
        }));
        assert!(limited(CommandKind::SetSelfMute(true)));
        assert!(limited(CommandKind::SetOwnComment(String::new())));
        assert!(limited(CommandKind::CreateChannel {
            parent: c,
            name: "n".into(),
            temporary: false
        }));
        assert!(limited(CommandKind::Text {
            to: Recipient::User(other),
            message: "m".into()
        }));
        assert!(!limited(CommandKind::RemoveUser {
            user: other,
            reason: None,
            ban: false
        }));
        assert!(!limited(CommandKind::RenameChannel {
            channel: c,
            name: "n".into()
        }));
        assert!(!limited(CommandKind::RemoveChannel(c)));
        assert!(!limited(CommandKind::UserComment(other)));
        assert!(!limited(CommandKind::ChannelDescription(c)));
    }

    fn state() -> StateMut {
        let outcome = HandshakeOutcome {
            session: OWN.0,
            ..HandshakeOutcome::default()
        };
        let limits = StateLimits {
            max_users: 10,
            max_channels: 10,
        };
        let mut state = StateMut::from_handshake(&outcome, ConnectionSeq::new(1), limits).unwrap();
        state
            .apply(&Message::ChannelState(ChannelState {
                channel_id: Some(0),
                name: Some("root".into()),
                ..ChannelState::default()
            }))
            .unwrap();
        state
            .apply(&Message::UserState(UserState {
                session: Some(2),
                channel_id: Some(0),
                ..UserState::default()
            }))
            .unwrap();
        state
    }

    #[test]
    fn absent_targets_are_refused_locally() {
        let state = state();
        let present = CommandKind::MoveUser {
            user: SessionId(2),
            channel: ChannelId(0),
        };
        assert_eq!(present.check_present(&state), Ok(()));
        let no_user = CommandKind::MoveUser {
            user: SessionId(77),
            channel: ChannelId(0),
        };
        assert_eq!(
            no_user.check_present(&state),
            Err(CommandError::UserNotPresent(SessionId(77)))
        );
        let no_channel = CommandKind::MoveUser {
            user: SessionId(2),
            channel: ChannelId(77),
        };
        assert_eq!(
            no_channel.check_present(&state),
            Err(CommandError::ChannelNotPresent(ChannelId(77)))
        );
        let no_parent = CommandKind::MoveChannel {
            channel: ChannelId(0),
            parent: ChannelId(77),
        };
        assert_eq!(
            no_parent.check_present(&state),
            Err(CommandError::ChannelNotPresent(ChannelId(77)))
        );
        let text = CommandKind::Text {
            to: Recipient::User(SessionId(77)),
            message: "m".into(),
        };
        assert_eq!(
            text.check_present(&state),
            Err(CommandError::UserNotPresent(SessionId(77)))
        );
        assert_eq!(CommandKind::SetSelfMute(true).check_present(&state), Ok(()));
    }

    #[test]
    fn wire_messages_carry_exactly_the_requested_fields() {
        let Wire::UserState(m) = (CommandKind::MoveUser {
            user: SessionId(2),
            channel: ChannelId(5),
        })
        .wire(OWN) else {
            panic!("expected UserState");
        };
        assert_eq!(
            m,
            UserState {
                session: Some(2),
                channel_id: Some(5),
                ..UserState::default()
            }
        );
        let Wire::UserState(m) = CommandKind::SetSelfDeaf(true).wire(OWN) else {
            panic!("expected UserState");
        };
        assert_eq!(m.session, Some(OWN.0));
        assert_eq!(m.self_deaf, Some(true));
        let Wire::UserRemove(m) = (CommandKind::RemoveUser {
            user: SessionId(2),
            reason: Some("r".into()),
            ban: false,
        })
        .wire(OWN) else {
            panic!("expected UserRemove");
        };
        assert_eq!((m.session, m.ban, m.reason.as_deref()), (2, None, Some("r")));
        let Wire::ChannelState(m) = (CommandKind::CreateChannel {
            parent: ChannelId(0),
            name: "n".into(),
            temporary: true,
        })
        .wire(OWN) else {
            panic!("expected ChannelState");
        };
        assert_eq!(m.channel_id, None);
        assert_eq!((m.parent, m.temporary), (Some(0), Some(true)));
        let Wire::ChannelState(m) = (CommandKind::RenameChannel {
            channel: ChannelId(5),
            name: "n".into(),
        })
        .wire(OWN) else {
            panic!("expected ChannelState");
        };
        assert_eq!(m.parent, None, "a rename never sends the parent");
        assert_eq!(m.name.as_deref(), Some("n"));
        let Wire::TextMessage(m) = (CommandKind::Text {
            to: Recipient::Tree(ChannelId(3)),
            message: "t".into(),
        })
        .wire(OWN) else {
            panic!("expected TextMessage");
        };
        assert_eq!((m.tree_id, m.channel_id.len(), m.session.len()), (vec![3], 0, 0));
        let Wire::RequestBlob(m) = CommandKind::UserTexture(SessionId(2)).wire(OWN) else {
            panic!("expected RequestBlob");
        };
        assert_eq!(m.session_texture, vec![2]);
        assert!(m.session_comment.is_empty() && m.channel_description.is_empty());
    }

    #[test]
    fn ban_sets_the_ban_flag() {
        let Wire::UserRemove(m) = (CommandKind::RemoveUser {
            user: SessionId(2),
            reason: None,
            ban: true,
        })
        .wire(OWN) else {
            panic!("expected UserRemove");
        };
        assert_eq!(m.ban, Some(true));
    }

    #[test]
    fn text_over_the_limit_is_rejected_by_wire_check() {
        let limits = TextLimits::CLIENT_DEFAULT;
        let long = CommandKind::Text {
            to: Recipient::Channel(ChannelId(0)),
            message: "x".repeat(200_000),
        }
        .wire(OWN);
        assert!(long.check_limits(&limits).is_err());
        let short = CommandKind::SetOwnComment("hi".into()).wire(OWN);
        assert!(short.check_limits(&limits).is_ok());
    }

    // ---- resolution at acceptance --------------------------------------------------------------------------

    /// A state with the root and channel 4, the bot (session 5) in channel 4, and session 1 in the root.
    fn state_of_session_five() -> StateMut {
        use mumble_client::message::Message;
        use mumble_client::mumble_proto::tcp::{ChannelState, UserState};

        let outcome = HandshakeOutcome {
            session: 5,
            ..HandshakeOutcome::default()
        };
        let limits = StateLimits {
            max_users: 10,
            max_channels: 10,
        };
        let mut state = StateMut::from_handshake(&outcome, ConnectionSeq::new(2), limits).unwrap();
        for (id, name) in [(0, "root"), (4, "lounge")] {
            state
                .apply(&Message::ChannelState(ChannelState {
                    channel_id: Some(id),
                    name: Some(name.into()),
                    ..ChannelState::default()
                }))
                .unwrap();
        }
        for (session, name, channel) in [(1, "bob", 0), (5, "alice", 4)] {
            state
                .apply(&Message::UserState(UserState {
                    session: Some(session),
                    name: Some(name.into()),
                    channel_id: Some(channel),
                    ..UserState::default()
                }))
                .unwrap();
        }
        state
    }

    #[test]
    fn join_channel_resolves_to_a_move_of_the_given_own_session() {
        let state = state_of_session_five();
        let resolved = Requested::JoinChannel(ChannelId(0))
            .resolve(&state, SessionId(5))
            .unwrap();
        assert_eq!(
            resolved,
            CommandKind::MoveUser {
                user: SessionId(5),
                channel: ChannelId(0)
            }
        );
        // Whatever session the state names first, the own session of the accepting connection is the one moved.
        let other = Requested::JoinChannel(ChannelId(0))
            .resolve(&state, SessionId(1))
            .unwrap();
        assert_eq!(
            other,
            CommandKind::MoveUser {
                user: SessionId(1),
                channel: ChannelId(0)
            }
        );
    }

    #[test]
    fn the_current_channel_is_the_one_the_given_own_session_is_in() {
        let state = state_of_session_five();
        let text = |channel| CommandKind::Text {
            to: Recipient::Channel(channel),
            message: "hi".into(),
        };
        let request = || Requested::TextToCurrentChannel("hi".into());
        assert_eq!(request().resolve(&state, SessionId(5)), Ok(text(ChannelId(4))));
        // Session 1 is in the root: the answer follows the session, not a remembered channel.
        assert_eq!(request().resolve(&state, SessionId(1)), Ok(text(ChannelId(0))));
        // A session the state does not know is not connected.
        assert_eq!(request().resolve(&state, SessionId(9)), Err(CommandError::NotConnected));
    }

    #[test]
    fn resolution_leaves_every_other_command_alone() {
        let state = state_of_session_five();
        let others = [
            CommandKind::SetSelfMute(true),
            CommandKind::Text {
                to: Recipient::Channel(ChannelId(4)),
                message: "hi".into(),
            },
            CommandKind::MoveUser {
                user: SessionId(1),
                channel: ChannelId(4),
            },
        ];
        for kind in others {
            assert_eq!(Requested::from(kind.clone()).resolve(&state, SessionId(5)), Ok(kind));
        }
    }

    #[test]
    fn a_requested_text_does_not_show_its_content_in_debug() {
        let text = format!("{:?}", Requested::TextToCurrentChannel("secret words".into()));
        assert!(text.contains("12") && !text.contains("secret"), "{text}");
    }
}
