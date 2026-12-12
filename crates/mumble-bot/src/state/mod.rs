//! Public snapshot types of the server state cache.

mod apply;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

pub use mumble_client::limits::{LimitExceeded, ServerTextLimits};

use crate::ids::{BlobHash, ChannelId, ConnectionSeq, Permissions, SessionId};
use crate::redact::opt_len;
use crate::trust::ServerCertificate;

pub(crate) use apply::{Change, Kicked, StateError, StateLimits, StateMut};

/// A comment, texture or channel description as the server announced it.
///
/// `Debug` prints the length of inline content, never the content.
#[derive(Clone, PartialEq, Eq)]
pub enum BlobField {
    /// No content.
    Empty,
    /// The content, sent inline by the server (short blobs).
    Inline(Arc<[u8]>),
    /// Only the hash of the content; fetch it on request.
    Hash(BlobHash),
}

impl fmt::Debug for BlobField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Empty"),
            Self::Inline(content) => f.debug_struct("Inline").field("len", &content.len()).finish(),
            Self::Hash(hash) => f.debug_tuple("Hash").field(hash).finish(),
        }
    }
}

impl BlobField {
    /// The inline content as text, `None` when the field is empty, only a hash, or not valid UTF-8.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Inline(bytes) => std::str::from_utf8(bytes).ok(),
            Self::Empty | Self::Hash(_) => None,
        }
    }

    /// The inline content, `None` when the field is empty or only a hash.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Inline(bytes) => Some(bytes),
            Self::Empty | Self::Hash(_) => None,
        }
    }

    /// The announced hash, when the content is not inline.
    pub fn hash(&self) -> Option<&BlobHash> {
        match self {
            Self::Hash(hash) => Some(hash),
            Self::Empty | Self::Inline(_) => None,
        }
    }

    /// Whether the field is known to have no content.
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
}

/// A user on the server.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent UserState flags of the protocol"
)]
pub struct User {
    /// The session number.
    pub session: SessionId,
    /// The user name.
    pub name: String,
    /// The id of the user's registration, when registered.
    pub registered_id: Option<u32>,
    /// The hash of the user's certificate, when it has one.
    pub cert_hash: Option<String>,
    /// The channel the user is in.
    pub channel: ChannelId,
    /// Muted by an administrator.
    pub mute: bool,
    /// Deafened by an administrator.
    pub deaf: bool,
    /// Suppressed by the server.
    pub suppress: bool,
    /// Muted by the user.
    pub self_mute: bool,
    /// Deafened by the user.
    pub self_deaf: bool,
    /// Priority speaker.
    pub priority_speaker: bool,
    /// Recording.
    pub recording: bool,
    /// The comment (HTML).
    pub comment: BlobField,
    /// The texture (an image).
    pub texture: BlobField,
}

impl User {
    pub(crate) fn new(session: SessionId) -> Self {
        Self {
            session,
            name: String::new(),
            registered_id: None,
            cert_hash: None,
            channel: ChannelId(0),
            mute: false,
            deaf: false,
            suppress: false,
            self_mute: false,
            self_deaf: false,
            priority_speaker: false,
            recording: false,
            comment: BlobField::Empty,
            texture: BlobField::Empty,
        }
    }
}

/// A channel on the server.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Channel {
    /// The channel id; the root is `ChannelId(0)`.
    pub id: ChannelId,
    /// The parent channel, `None` for the root.
    pub parent: Option<ChannelId>,
    /// The channel name.
    pub name: String,
    /// The description (HTML).
    pub description: BlobField,
    /// Whether the channel disappears when it is empty.
    pub temporary: bool,
    /// The sort position among siblings.
    pub position: i32,
    /// The user limit, 0 when the server default applies.
    pub max_users: u32,
    /// The channels this one is linked to.
    pub links: BTreeSet<ChannelId>,
    /// Whether entering the channel is restricted by an ACL.
    pub is_enter_restricted: bool,
    /// Whether the bot may enter the channel.
    pub can_enter: bool,
}

impl Channel {
    pub(crate) fn new(id: ChannelId) -> Self {
        Self {
            id,
            parent: None,
            name: String::new(),
            description: BlobField::Empty,
            temporary: false,
            position: 0,
            max_users: 0,
            links: BTreeSet::new(),
            is_enter_restricted: false,
            can_enter: true,
        }
    }
}

/// The version a server reported.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerVersion {
    /// Major version.
    pub major: u16,
    /// Minor version.
    pub minor: u16,
    /// Patch version.
    pub patch: u16,
    /// The release string, when the server sent one.
    pub release: Option<String>,
}

impl ServerVersion {
    /// Reads the version from a server's `Version` message; `None` when it carries no version at all.
    pub(crate) fn from_proto(version: &mumble_client::mumble_proto::tcp::Version) -> Option<Self> {
        let packed = mumble_client::handshake::negotiated_version(version)?;
        // The fields are 16 bits wide in the packed layout, so every conversion succeeds.
        let field = |shift: u32| u16::try_from((packed >> shift) & 0xFFFF).unwrap_or(u16::MAX);
        Some(Self {
            major: field(48),
            minor: field(32),
            patch: field(16),
            release: version.release.clone(),
        })
    }
}

/// What the bot knows about the server and its own connection.
///
/// `Debug` prints the length of the welcome text, never the text.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct ConnectionInfo {
    /// The diagnostic counter of this connection.
    pub connection: ConnectionSeq,
    /// The bot's own session.
    pub own_session: SessionId,
    /// The welcome text (HTML).
    pub welcome_text: Option<String>,
    /// The bandwidth the server allows per user, in bits per second.
    pub max_bandwidth: Option<u32>,
    /// The bot's permissions in the root channel, as announced at synchronisation.
    pub root_permissions: Option<Permissions>,
    /// The version the server reported.
    pub server_version: Option<ServerVersion>,
    /// The text and image limits in force.
    pub text_limits: ServerTextLimits,
    /// The server's user limit.
    pub max_users: Option<u32>,
    /// Whether the server allows recording.
    pub recording_allowed: Option<bool>,
    /// The certificate the server presented and why it was accepted; `None` when the connector reports nothing (an
    /// in-memory connector, such as the fake server's).
    pub server_certificate: Option<ServerCertificate>,
}

impl fmt::Debug for ConnectionInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionInfo")
            .field("connection", &self.connection)
            .field("own_session", &self.own_session)
            .field("welcome_text", &opt_len(self.welcome_text.as_ref()))
            .field("max_bandwidth", &self.max_bandwidth)
            .field("root_permissions", &self.root_permissions)
            .field("server_version", &self.server_version)
            .field("text_limits", &self.text_limits)
            .field("max_users", &self.max_users)
            .field("recording_allowed", &self.recording_allowed)
            .field("server_certificate", &self.server_certificate)
            .finish()
    }
}

/// An immutable snapshot of the users and channels of a server.
///
/// Snapshots are cheap to clone: entries are shared through `Arc`.
#[derive(Debug, Clone)]
pub struct ServerState {
    seq: u64,
    connection: Option<Arc<ConnectionInfo>>,
    users: HashMap<SessionId, Arc<User>>,
    channels: BTreeMap<ChannelId, Arc<Channel>>,
}

impl ServerState {
    pub(crate) fn new(
        seq: u64,
        connection: Option<Arc<ConnectionInfo>>,
        users: HashMap<SessionId, Arc<User>>,
        channels: BTreeMap<ChannelId, Arc<Channel>>,
    ) -> Self {
        Self {
            seq,
            connection,
            users,
            channels,
        }
    }

    /// The snapshot of a bot that is not connected.
    pub(crate) fn disconnected(seq: u64) -> Self {
        Self::new(seq, None, HashMap::new(), BTreeMap::new())
    }

    /// The sequence number of the last event this snapshot includes.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// The connection data, `None` while the bot is not connected.
    pub fn connection(&self) -> Option<&ConnectionInfo> {
        self.connection.as_deref()
    }

    /// The bot's own user.
    pub fn own_user(&self) -> Option<&Arc<User>> {
        self.user(self.connection()?.own_session)
    }

    /// The user of `session`.
    pub fn user(&self, session: SessionId) -> Option<&Arc<User>> {
        self.users.get(&session)
    }

    /// Every user, in no particular order.
    pub fn users(&self) -> impl Iterator<Item = &Arc<User>> {
        self.users.values()
    }

    /// The channel `id`.
    pub fn channel(&self, id: ChannelId) -> Option<&Arc<Channel>> {
        self.channels.get(&id)
    }

    /// Every channel, ordered by id.
    pub fn channels(&self) -> impl Iterator<Item = &Arc<Channel>> {
        self.channels.values()
    }

    /// The users in channel `id`, in no particular order.
    pub fn users_in(&self, id: ChannelId) -> impl Iterator<Item = &Arc<User>> {
        self.users.values().filter(move |user| user.channel == id)
    }

    /// The direct sub-channels of `id`, ordered by channel id.
    pub fn children(&self, id: ChannelId) -> impl Iterator<Item = &Arc<Channel>> {
        self.channels.values().filter(move |channel| channel.parent == Some(id))
    }
}
