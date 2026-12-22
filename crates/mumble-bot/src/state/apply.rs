//! The single-writer state machine: applies server messages to the cache and reports what changed.
//!
//! Everything here is crate-private. The actor owns one [`StateMut`], feeds it every message the reader delivers,
//! turns the returned [`Change`]s into events and publishes [`StateMut::snapshot`]s. The server is untrusted:
//! walks over the channel tree are iterative with a depth cap, the number of users and channels is capped, and no
//! removal leaves an id behind that points at nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use mumble_client::blob::{BlobKnown, BlobUpdate};
use mumble_client::handshake::HandshakeOutcome;
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp::{ChannelRemove, ChannelState, ServerConfig, TextMessage, UserRemove, UserState};
use thiserror::Error;
use tracing::{debug, warn};

use super::{BlobField, Channel, ConnectionInfo, ServerState, ServerVersion, TextLimits, User};
use crate::config::ResourceLimits;
use crate::error::ProtocolError;
use crate::event::{ChannelChanges, ChannelField, IncomingText, UserChanges, UserField};
use crate::ids::{BlobHash, ChannelId, ConnectionSeq, Permissions, SessionId};
use crate::redact::{Len, opt_len};
use crate::trust::ServerCertificate;

/// The deepest channel chain any walk follows.
const MAX_DEPTH: usize = 1024;

/// The root channel.
const ROOT: ChannelId = ChannelId(0);

/// The entity caps of the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StateLimits {
    /// Most users kept.
    pub(crate) max_users: usize,
    /// Most channels kept.
    pub(crate) max_channels: usize,
}

impl From<&ResourceLimits> for StateLimits {
    fn from(limits: &ResourceLimits) -> Self {
        Self {
            max_users: limits.max_users,
            max_channels: limits.max_channels,
        }
    }
}

/// A server message the cache cannot absorb; the connection must be torn down.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum StateError {
    /// The server announced more users than the configured cap.
    #[error("the server announced more than {limit} users")]
    TooManyUsers {
        /// The cap.
        limit: usize,
    },
    /// The server announced more channels than the configured cap.
    #[error("the server announced more than {limit} channels")]
    TooManyChannels {
        /// The cap.
        limit: usize,
    },
}

impl StateError {
    /// The error as the public API reports it.
    pub(crate) fn protocol_error(&self) -> ProtocolError {
        match *self {
            Self::TooManyUsers { limit } => ProtocolError::TooManyUsers { limit },
            Self::TooManyChannels { limit } => ProtocolError::TooManyChannels { limit },
        }
    }
}

/// Why the bot's own session was removed.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Kicked {
    /// Who removed the bot.
    pub(crate) actor: Option<SessionId>,
    /// The reason the server gave.
    pub(crate) reason: Option<String>,
    /// Whether the removal was a ban.
    pub(crate) ban: bool,
}

impl fmt::Debug for Kicked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Kicked")
            .field("actor", &self.actor)
            .field("reason", &opt_len(self.reason.as_ref()))
            .field("ban", &self.ban)
            .finish()
    }
}

/// One observable change a message caused, in message order.
///
/// `Debug` prints lengths for user content (kick reasons, texts, blob contents).
#[derive(Clone, PartialEq)]
pub(crate) enum Change {
    /// A user appeared.
    UserJoined { user: Arc<User> },
    /// A known user changed.
    UserUpdated {
        user: Arc<User>,
        previous: Arc<User>,
        changes: UserChanges,
        actor: Option<SessionId>,
    },
    /// A user left.
    UserLeft {
        user: Arc<User>,
        actor: Option<SessionId>,
        reason: Option<String>,
        ban: bool,
    },
    /// A channel appeared.
    ChannelCreated { channel: Arc<Channel> },
    /// A known channel changed.
    ChannelUpdated {
        channel: Arc<Channel>,
        previous: Arc<Channel>,
        changes: ChannelChanges,
    },
    /// A channel was removed.
    ChannelRemoved { channel: Arc<Channel> },
    /// A text message arrived.
    Text(IncomingText),
    /// The server's configuration changed.
    InfoChanged { info: Arc<ConnectionInfo> },
    /// The content of a blob the server announced only by hash. It is no event: the field keeps its hash, the
    /// actor stores the content in the blob cache.
    BlobReply { hash: BlobHash, content: Arc<[u8]> },
}

impl fmt::Debug for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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
            Self::Text(text) => f.debug_tuple("Text").field(text).finish(),
            Self::InfoChanged { info } => f.debug_struct("InfoChanged").field("info", info).finish(),
            Self::BlobReply { hash, content } => f
                .debug_struct("BlobReply")
                .field("hash", hash)
                .field("content", &Len(content.len()))
                .finish(),
        }
    }
}

/// The changes of one message.
pub(crate) type Changes = Vec<Change>;

/// Why a channel's new parent is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParentRejected {
    Root,
    Missing,
    Cycle,
    TooDeep,
}

/// The writable cache of users, channels and connection data.
#[derive(Debug)]
pub(crate) struct StateMut {
    connection: Option<Arc<ConnectionInfo>>,
    users: HashMap<SessionId, Arc<User>>,
    channels: BTreeMap<ChannelId, Arc<Channel>>,
    limits: StateLimits,
    kicked: Option<Kicked>,
}

impl StateMut {
    /// An empty cache of a bot that is not connected.
    pub(crate) fn disconnected(limits: StateLimits) -> Self {
        Self {
            connection: None,
            users: HashMap::new(),
            channels: BTreeMap::new(),
            limits,
            kicked: None,
        }
    }

    /// The cache of a fresh connection: the handshake's channels, then its users, through the rules of
    /// [`StateMut::apply`] and without reporting changes.
    pub(crate) fn from_handshake(
        outcome: &HandshakeOutcome,
        connection: ConnectionSeq,
        limits: StateLimits,
    ) -> Result<Self, StateError> {
        let info = ConnectionInfo {
            connection,
            own_session: SessionId(outcome.session),
            welcome_text: outcome.welcome_text.clone(),
            max_bandwidth: outcome.max_bandwidth,
            root_permissions: outcome
                .permissions
                .and_then(|bits| u32::try_from(bits).ok())
                .map(Permissions::from_bits),
            server_version: outcome.server_version.as_ref().and_then(ServerVersion::from_proto),
            text_limits: TextLimits::CLIENT_DEFAULT,
            max_users: None,
            recording_allowed: None,
            server_certificate: None,
        };
        let mut state = Self::disconnected(limits);
        state.connection = Some(Arc::new(info));
        let mut discarded = Changes::new();
        for channel in &outcome.channel_states {
            state.apply_channel_state(channel, &mut discarded)?;
        }
        for user in &outcome.user_states {
            state.apply_user_state(user, &mut discarded)?;
        }
        Ok(state)
    }

    /// Records the certificate the server presented in the connection data.
    pub(crate) fn set_server_certificate(&mut self, certificate: Option<ServerCertificate>) {
        if let Some(info) = self.connection.as_mut() {
            Arc::make_mut(info).server_certificate = certificate;
        }
    }

    /// Forgets everything (the connection ended).
    pub(crate) fn clear(&mut self) {
        self.connection = None;
        self.users.clear();
        self.channels.clear();
        self.kicked = None;
    }

    /// The connection data.
    pub(crate) fn connection(&self) -> Option<&Arc<ConnectionInfo>> {
        self.connection.as_ref()
    }

    /// The user of `session`.
    pub(crate) fn user(&self, session: SessionId) -> Option<&Arc<User>> {
        self.users.get(&session)
    }

    /// The channel `id`.
    pub(crate) fn channel(&self, id: ChannelId) -> Option<&Arc<Channel>> {
        self.channels.get(&id)
    }

    /// Takes the record of the bot's own removal, if the server removed it.
    pub(crate) fn take_kicked(&mut self) -> Option<Kicked> {
        self.kicked.take()
    }

    /// A snapshot that reflects every event up to `seq`. Copies two maps of `Arc`s, not the entries.
    pub(crate) fn snapshot(&self, seq: u64) -> ServerState {
        ServerState::new(seq, self.connection.clone(), self.users.clone(), self.channels.clone())
    }

    /// Applies one message and reports what it changed; a message that changes nothing reports nothing.
    ///
    /// # Errors
    ///
    /// [`StateError`] when the message would exceed an entity cap; the cache is left as it was before the entity.
    pub(crate) fn apply(&mut self, message: &Message) -> Result<Changes, StateError> {
        let mut changes = Changes::new();
        match message {
            Message::UserState(m) => self.apply_user_state(m, &mut changes)?,
            Message::UserRemove(m) => self.apply_user_remove(m, &mut changes),
            Message::ChannelState(m) => self.apply_channel_state(m, &mut changes)?,
            Message::ChannelRemove(m) => self.apply_channel_remove(*m, &mut changes),
            Message::TextMessage(m) => changes.push(Change::Text(incoming_text(m))),
            Message::ServerConfig(m) => self.apply_server_config(m, &mut changes),
            _ => debug!("message type is not part of the state"),
        }
        Ok(changes)
    }

    fn apply_user_state(&mut self, message: &UserState, out: &mut Changes) -> Result<(), StateError> {
        let Some(session) = message.session.map(SessionId) else {
            warn!("UserState without a session ignored");
            return Ok(());
        };
        let actor = message.actor.map(SessionId);
        let Some(existing) = self.users.get(&session).cloned() else {
            if self.users.len() >= self.limits.max_users {
                return Err(StateError::TooManyUsers {
                    limit: self.limits.max_users,
                });
            }
            let mut user = User::new(session);
            merge_user(&mut user, message, &self.channels, out);
            let user = Arc::new(user);
            self.users.insert(session, Arc::clone(&user));
            out.push(Change::UserJoined { user });
            return Ok(());
        };
        let mut updated = (*existing).clone();
        let changes = merge_user(&mut updated, message, &self.channels, out);
        if !changes.is_empty() {
            let user = Arc::new(updated);
            self.users.insert(session, Arc::clone(&user));
            out.push(Change::UserUpdated {
                user,
                previous: existing,
                changes,
                actor,
            });
        }
        Ok(())
    }

    fn apply_user_remove(&mut self, message: &UserRemove, out: &mut Changes) {
        let session = SessionId(message.session);
        let Some(user) = self.users.remove(&session) else {
            debug!("UserRemove of an unknown session ignored");
            return;
        };
        let actor = message.actor.map(SessionId);
        let ban = message.ban.unwrap_or(false);
        if self.connection.as_ref().is_some_and(|info| info.own_session == session) {
            self.kicked = Some(Kicked {
                actor,
                reason: message.reason.clone(),
                ban,
            });
        }
        out.push(Change::UserLeft {
            user,
            actor,
            reason: message.reason.clone(),
            ban,
        });
    }

    fn apply_channel_state(&mut self, message: &ChannelState, out: &mut Changes) -> Result<(), StateError> {
        let Some(id) = message.channel_id.map(ChannelId) else {
            warn!("ChannelState without a channel id ignored");
            return Ok(());
        };
        let Some(existing) = self.channels.get(&id).cloned() else {
            if self.channels.len() >= self.limits.max_channels {
                return Err(StateError::TooManyChannels {
                    limit: self.limits.max_channels,
                });
            }
            let mut channel = Channel::new(id);
            channel.parent = self.parent_of_new_channel(id, message.parent.map(ChannelId));
            merge_channel(&mut channel, message, &self.channels, out);
            let channel = Arc::new(channel);
            self.channels.insert(id, Arc::clone(&channel));
            let links = channel.links.clone();
            out.push(Change::ChannelCreated { channel });
            self.mirror_links(id, &BTreeSet::new(), &links, out);
            return Ok(());
        };
        let mut updated = (*existing).clone();
        let mut changes = merge_channel(&mut updated, message, &self.channels, out);
        if let Some(parent) = message.parent.map(ChannelId) {
            match self.check_parent(id, parent) {
                Ok(()) => changes.insert_if(set(&mut updated.parent, Some(parent)), ChannelField::Parent),
                Err(reason) => warn!(
                    channel = id.0,
                    parent = parent.0,
                    ?reason,
                    "channel parent change rejected"
                ),
            }
        }
        if !changes.is_empty() {
            let channel = Arc::new(updated);
            self.channels.insert(id, Arc::clone(&channel));
            let (before, after) = (existing.links.clone(), channel.links.clone());
            out.push(Change::ChannelUpdated {
                channel,
                previous: existing,
                changes,
            });
            self.mirror_links(id, &before, &after, out);
        }
        Ok(())
    }

    /// Brings the other end of the links of `id` in line, after they changed from `before` to `after`: Murmur announces a
    /// link, and its end, on one of the two channels only.
    fn mirror_links(
        &mut self,
        id: ChannelId,
        before: &BTreeSet<ChannelId>,
        after: &BTreeSet<ChannelId>,
        out: &mut Changes,
    ) {
        for other in before.symmetric_difference(after).copied() {
            let linked = after.contains(&other);
            let in_line = self
                .channels
                .get(&other)
                .is_none_or(|channel| channel.links.contains(&id) == linked);
            if !in_line {
                self.update_channel(other, ChannelField::Links, out, |channel| {
                    if linked {
                        channel.links.insert(id);
                    } else {
                        channel.links.remove(&id);
                    }
                });
            }
        }
    }

    fn apply_channel_remove(&mut self, message: ChannelRemove, out: &mut Changes) {
        let id = ChannelId(message.channel_id);
        if id == ROOT {
            warn!("removal of the root channel ignored");
            return;
        }
        let Some(removed) = self.channels.get(&id).cloned() else {
            debug!("ChannelRemove of an unknown channel ignored");
            return;
        };
        // Murmur removes children and moves users before it sends the removal; this only guards against a server
        // that does not, so that no id is left pointing at the removed channel.
        let new_parent = removed.parent;
        let orphans: Vec<ChannelId> = self
            .channels
            .values()
            .filter(|channel| channel.parent == Some(id))
            .map(|channel| channel.id)
            .collect();
        for orphan in orphans {
            warn!(
                channel = orphan.0,
                removed = id.0,
                "channel reparented because its parent was removed"
            );
            self.update_channel(orphan, ChannelField::Parent, out, |channel| channel.parent = new_parent);
        }
        let mut moved: Vec<SessionId> = self
            .users
            .values()
            .filter(|user| user.channel == id)
            .map(|user| user.session)
            .collect();
        moved.sort_unstable();
        let destination = new_parent.unwrap_or(ROOT);
        for session in moved {
            warn!(
                session = session.0,
                removed = id.0,
                "user moved because its channel was removed"
            );
            if let Some(previous) = self.users.get(&session).cloned() {
                let mut user = (*previous).clone();
                user.channel = destination;
                let user = Arc::new(user);
                self.users.insert(session, Arc::clone(&user));
                let mut changes = UserChanges::default();
                changes.insert(UserField::Channel);
                out.push(Change::UserUpdated {
                    user,
                    previous,
                    changes,
                    actor: None,
                });
            }
        }
        let linked: Vec<ChannelId> = self
            .channels
            .values()
            .filter(|channel| channel.links.contains(&id))
            .map(|channel| channel.id)
            .collect();
        for other in linked {
            self.update_channel(other, ChannelField::Links, out, |channel| {
                channel.links.remove(&id);
            });
        }
        self.channels.remove(&id);
        out.push(Change::ChannelRemoved { channel: removed });
    }

    /// Replaces channel `id` by a modified copy and reports `field` as changed.
    fn update_channel(
        &mut self,
        id: ChannelId,
        field: ChannelField,
        out: &mut Changes,
        edit: impl FnOnce(&mut Channel),
    ) {
        let Some(previous) = self.channels.get(&id).cloned() else {
            return;
        };
        let mut channel = (*previous).clone();
        edit(&mut channel);
        let channel = Arc::new(channel);
        self.channels.insert(id, Arc::clone(&channel));
        let mut changes = ChannelChanges::default();
        changes.insert(field);
        out.push(Change::ChannelUpdated {
            channel,
            previous,
            changes,
        });
    }

    fn apply_server_config(&mut self, message: &ServerConfig, out: &mut Changes) {
        let Some(current) = &mut self.connection else {
            return;
        };
        let mut info = (**current).clone();
        info.text_limits.apply_server_config(message);
        if let Some(bandwidth) = message.max_bandwidth {
            info.max_bandwidth = Some(bandwidth);
        }
        if let Some(welcome) = &message.welcome_text {
            info.welcome_text = Some(welcome.clone());
        }
        if let Some(max_users) = message.max_users {
            info.max_users = Some(max_users);
        }
        if let Some(allowed) = message.recording_allowed {
            info.recording_allowed = Some(allowed);
        }
        if info != **current {
            *current = Arc::new(info);
            out.push(Change::InfoChanged {
                info: Arc::clone(current),
            });
        }
    }

    /// The parent a channel is created with: the announced one when it exists, else the root, so that a created
    /// channel never points at an unknown channel.
    fn parent_of_new_channel(&self, id: ChannelId, announced: Option<ChannelId>) -> Option<ChannelId> {
        let parent = announced?;
        if id == ROOT {
            return None;
        }
        if parent != id && self.channels.contains_key(&parent) {
            return Some(parent);
        }
        warn!(
            channel = id.0,
            parent = parent.0,
            "channel created under an unknown parent"
        );
        self.channels.contains_key(&ROOT).then_some(ROOT)
    }

    /// Whether `id` may become a child of `parent`: the walk up from `parent` must not meet `id` within
    /// [`MAX_DEPTH`] steps.
    fn check_parent(&self, id: ChannelId, parent: ChannelId) -> Result<(), ParentRejected> {
        if id == ROOT {
            return Err(ParentRejected::Root);
        }
        if !self.channels.contains_key(&parent) {
            return Err(ParentRejected::Missing);
        }
        let mut current = parent;
        for _ in 0..MAX_DEPTH {
            if current == id {
                return Err(ParentRejected::Cycle);
            }
            match self.channels.get(&current).and_then(|channel| channel.parent) {
                Some(next) => current = next,
                None => return Ok(()),
            }
        }
        Err(ParentRejected::TooDeep)
    }
}

/// Stores `value` in `slot`; whether it differed.
fn set<T: PartialEq>(slot: &mut T, value: T) -> bool {
    if *slot == value {
        false
    } else {
        *slot = value;
        true
    }
}

fn incoming_text(message: &TextMessage) -> IncomingText {
    IncomingText {
        actor: message.actor.map(SessionId),
        sessions: message.session.iter().copied().map(SessionId).collect(),
        channels: message.channel_id.iter().copied().map(ChannelId).collect(),
        trees: message.tree_id.iter().copied().map(ChannelId).collect(),
        html: message.message.clone(),
    }
}

/// Merges the fields `message` carries into `user` and reports which changed. Blob replies go to `out`.
///
/// A `channel_id` that names a channel not in `channels` is ignored and logged, as a parent change to an unknown parent
/// is: a known user stays where it is, a new user is in the root (`User::new`), so no user ever points at a channel
/// the state does not hold.
fn merge_user(
    user: &mut User,
    message: &UserState,
    channels: &BTreeMap<ChannelId, Arc<Channel>>,
    out: &mut Changes,
) -> UserChanges {
    let mut changes = UserChanges::default();
    if let Some(name) = &message.name {
        changes.insert_if(set(&mut user.name, name.clone()), UserField::Name);
    }
    if let Some(id) = message.user_id {
        // Murmur writes -1 when a registration is removed.
        let id = Some(id).filter(|id| *id != u32::MAX);
        changes.insert_if(set(&mut user.registered_id, id), UserField::RegisteredId);
    }
    if let Some(hash) = &message.hash {
        changes.insert_if(set(&mut user.cert_hash, Some(hash.clone())), UserField::CertHash);
    }
    if let Some(channel) = message.channel_id.map(ChannelId) {
        if channels.contains_key(&channel) {
            changes.insert_if(set(&mut user.channel, channel), UserField::Channel);
        } else {
            warn!(
                session = user.session.0,
                channel = channel.0,
                "user state names an unknown channel; ignored"
            );
        }
    }
    let flags = [
        (message.mute, &mut user.mute, UserField::Mute),
        (message.deaf, &mut user.deaf, UserField::Deaf),
        (message.suppress, &mut user.suppress, UserField::Suppress),
        (message.self_mute, &mut user.self_mute, UserField::SelfMute),
        (message.self_deaf, &mut user.self_deaf, UserField::SelfDeaf),
        (
            message.priority_speaker,
            &mut user.priority_speaker,
            UserField::PrioritySpeaker,
        ),
        (message.recording, &mut user.recording, UserField::Recording),
    ];
    for (value, slot, field) in flags {
        if let Some(value) = value {
            changes.insert_if(set(slot, value), field);
        }
    }
    let comment = BlobUpdate::comment(message, known(&user.comment));
    changes.insert_if(merge_blob(&mut user.comment, comment, out), UserField::Comment);
    let texture = BlobUpdate::texture(message, known(&user.texture));
    changes.insert_if(merge_blob(&mut user.texture, texture, out), UserField::Texture);
    changes
}

/// Merges every field of `message` except the parent into `channel`.
///
/// The ids of `links` and `links_add` that are not in `channels` are dropped (a link is cosmetic): Murmur sends every
/// channel before any link, so a conformant server loses nothing.
fn merge_channel(
    channel: &mut Channel,
    message: &ChannelState,
    channels: &BTreeMap<ChannelId, Arc<Channel>>,
    out: &mut Changes,
) -> ChannelChanges {
    let mut changes = ChannelChanges::default();
    if let Some(name) = &message.name {
        changes.insert_if(set(&mut channel.name, name.clone()), ChannelField::Name);
    }
    let description = BlobUpdate::description(message, known(&channel.description));
    changes.insert_if(
        merge_blob(&mut channel.description, description, out),
        ChannelField::Description,
    );
    if let Some(temporary) = message.temporary {
        changes.insert_if(set(&mut channel.temporary, temporary), ChannelField::Temporary);
    }
    if let Some(position) = message.position {
        changes.insert_if(set(&mut channel.position, position), ChannelField::Position);
    }
    if let Some(max_users) = message.max_users {
        changes.insert_if(set(&mut channel.max_users, max_users), ChannelField::MaxUsers);
    }
    if let Some(restricted) = message.is_enter_restricted {
        changes.insert_if(
            set(&mut channel.is_enter_restricted, restricted),
            ChannelField::IsEnterRestricted,
        );
    }
    if let Some(can_enter) = message.can_enter {
        changes.insert_if(set(&mut channel.can_enter, can_enter), ChannelField::CanEnter);
    }
    // An empty `links` list means "not sent": the protocol cannot tell it from a list that is empty.
    let mut links: BTreeSet<ChannelId> = if message.links.is_empty() {
        channel.links.clone()
    } else {
        known_ids(&message.links, channels)
    };
    links.extend(known_ids(&message.links_add, channels));
    for removed in &message.links_remove {
        links.remove(&ChannelId(*removed));
    }
    changes.insert_if(set(&mut channel.links, links), ChannelField::Links);
    changes
}

/// The ids of `raw` that name a channel of `channels`; the others are logged and dropped.
fn known_ids(raw: &[u32], channels: &BTreeMap<ChannelId, Arc<Channel>>) -> BTreeSet<ChannelId> {
    raw.iter()
        .copied()
        .map(ChannelId)
        .filter(|id| {
            let known = channels.contains_key(id);
            if !known {
                debug!(channel = id.0, "link to an unknown channel dropped");
            }
            known
        })
        .collect()
}

/// What librumble must know about `field` to read the next message about it.
fn known(field: &BlobField) -> BlobKnown {
    match field {
        BlobField::Hash(_) => BlobKnown::Hash,
        BlobField::Empty | BlobField::Inline(_) => BlobKnown::Content,
    }
}

/// Merges a blob (comment, texture or description) into `field`; whether the field changed.
///
/// The answer to a `RequestBlob` goes to `out` and the field keeps its hash.
fn merge_blob(field: &mut BlobField, update: BlobUpdate<'_>, out: &mut Changes) -> bool {
    let value = match update {
        BlobUpdate::Unchanged => return false,
        BlobUpdate::Answer(content) => {
            if let BlobField::Hash(hash) = field {
                out.push(Change::BlobReply {
                    hash: hash.clone(),
                    content: Arc::from(content),
                });
            }
            return false;
        }
        BlobUpdate::Cleared => BlobField::Empty,
        BlobUpdate::Inline(content) => BlobField::Inline(Arc::from(content)),
        BlobUpdate::Announced(hash) => BlobField::Hash(BlobHash::new(hash)),
    };
    set(field, value)
}

#[cfg(test)]
mod tests {
    use mumble_client::mumble_proto::tcp::Version;

    use super::*;

    fn limits() -> StateLimits {
        StateLimits {
            max_users: 100,
            max_channels: 100,
        }
    }

    fn connected() -> StateMut {
        let mut outcome = HandshakeOutcome::default();
        outcome.session = 7;
        outcome.max_bandwidth = Some(72_000);
        outcome.welcome_text = Some("hello".into());
        outcome.permissions = Some(0x1f);
        StateMut::from_handshake(&outcome, ConnectionSeq::new(1), limits()).unwrap()
    }

    fn user_msg(session: u32) -> UserState {
        UserState {
            session: Some(session),
            ..UserState::default()
        }
    }

    fn channel_msg(id: u32, parent: Option<u32>) -> ChannelState {
        ChannelState {
            channel_id: Some(id),
            parent,
            name: Some(format!("c{id}")),
            ..ChannelState::default()
        }
    }

    fn apply_user(state: &mut StateMut, msg: UserState) -> Changes {
        state.apply(&Message::UserState(msg)).unwrap()
    }

    fn apply_channel(state: &mut StateMut, msg: ChannelState) -> Changes {
        state.apply(&Message::ChannelState(msg)).unwrap()
    }

    fn long_text() -> String {
        "x".repeat(200)
    }

    #[test]
    fn user_state_creates_unknown_session() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(3, None));
        let changes = apply_user(
            &mut state,
            UserState {
                name: Some("alice".into()),
                user_id: Some(4),
                hash: Some("abc".into()),
                channel_id: Some(3),
                self_mute: Some(true),
                ..user_msg(10)
            },
        );
        let [Change::UserJoined { user }] = changes.as_slice() else {
            panic!("expected one UserJoined, got {changes:?}");
        };
        assert_eq!(user.session, SessionId(10));
        assert_eq!(user.name, "alice");
        assert_eq!(user.registered_id, Some(4));
        assert_eq!(user.cert_hash.as_deref(), Some("abc"));
        assert_eq!(user.channel, ChannelId(3));
        assert!(user.self_mute && !user.mute);
        assert!(Arc::ptr_eq(user, state.user(SessionId(10)).unwrap()));
    }

    #[test]
    fn a_removed_registration_is_forgotten() {
        let mut state = connected();
        let with_id = |id| UserState {
            user_id: Some(id),
            ..user_msg(10)
        };
        apply_user(&mut state, with_id(4));
        let changes = apply_user(&mut state, with_id(u32::MAX));
        assert_eq!(changes.len(), 1);
        assert_eq!(state.user(SessionId(10)).unwrap().registered_id, None);
    }

    #[test]
    fn missing_channel_id_places_a_new_user_in_the_root() {
        let mut state = connected();
        apply_user(&mut state, user_msg(10));
        assert_eq!(state.user(SessionId(10)).unwrap().channel, ROOT);
    }

    /// Every user of the state is in a channel the state holds.
    fn assert_users_resolve(state: &StateMut) {
        for user in state.snapshot(0).users() {
            assert!(
                state.channel(user.channel).is_some(),
                "user {} points at the missing channel {}",
                user.session.0,
                user.channel.0
            );
        }
    }

    #[test]
    fn a_known_user_moved_to_an_unknown_channel_stays() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(2, Some(0)));
        apply_user(
            &mut state,
            UserState {
                channel_id: Some(2),
                ..user_msg(10)
            },
        );
        let changes = apply_user(
            &mut state,
            UserState {
                channel_id: Some(99),
                ..user_msg(10)
            },
        );
        assert!(changes.is_empty(), "an ignored move is no change: {changes:?}");
        assert_eq!(state.user(SessionId(10)).unwrap().channel, ChannelId(2));
        assert_users_resolve(&state);
    }

    #[test]
    fn a_known_user_moved_to_an_unknown_channel_still_takes_the_other_fields() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_user(&mut state, user_msg(10));
        let changes = apply_user(
            &mut state,
            UserState {
                channel_id: Some(99),
                mute: Some(true),
                ..user_msg(10)
            },
        );
        let [Change::UserUpdated { changes, user, .. }] = changes.as_slice() else {
            panic!("expected one UserUpdated, got {changes:?}");
        };
        assert_eq!(changes.iter().collect::<Vec<_>>(), [UserField::Mute]);
        assert_eq!(user.channel, ROOT);
    }

    #[test]
    fn a_new_user_in_an_unknown_channel_is_in_the_root() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        let changes = apply_user(
            &mut state,
            UserState {
                channel_id: Some(99),
                ..user_msg(10)
            },
        );
        assert!(matches!(changes.as_slice(), [Change::UserJoined { .. }]));
        assert_eq!(state.user(SessionId(10)).unwrap().channel, ROOT);
        assert_users_resolve(&state);
    }

    #[test]
    fn a_user_moved_to_a_known_channel_moves() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(2, Some(0)));
        apply_user(&mut state, user_msg(10));
        apply_user(
            &mut state,
            UserState {
                channel_id: Some(2),
                ..user_msg(10)
            },
        );
        assert_eq!(state.user(SessionId(10)).unwrap().channel, ChannelId(2));
        assert_users_resolve(&state);
    }

    #[test]
    fn links_to_unknown_channels_are_dropped() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(1, Some(0)));
        apply_channel(&mut state, channel_msg(2, Some(0)));
        let links = |state: &StateMut| {
            state
                .channel(ChannelId(1))
                .unwrap()
                .links
                .iter()
                .map(|c| c.0)
                .collect::<Vec<_>>()
        };
        // `links`: the known id stays, the unknown one goes.
        apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(1),
                links: vec![2, 99],
                ..ChannelState::default()
            },
        );
        assert_eq!(links(&state), [2]);
        // `links_add`: an unknown id is not added.
        apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(1),
                links_add: vec![98],
                ..ChannelState::default()
            },
        );
        assert_eq!(links(&state), [2]);
        // A new channel's own links follow the same rule.
        apply_channel(
            &mut state,
            ChannelState {
                links: vec![1, 97],
                links_add: vec![96, 2],
                ..channel_msg(3, Some(0))
            },
        );
        let links3: Vec<u32> = state.channel(ChannelId(3)).unwrap().links.iter().map(|c| c.0).collect();
        assert_eq!(links3, [1, 2]);
    }

    #[test]
    fn a_link_to_a_known_channel_is_kept() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(1, Some(0)));
        apply_channel(&mut state, channel_msg(2, Some(0)));
        let changes = apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(1),
                links_add: vec![2],
                ..ChannelState::default()
            },
        );
        assert!(matches!(
            changes.as_slice(),
            [Change::ChannelUpdated { .. }, Change::ChannelUpdated { .. }]
        ));
        assert!(state.channel(ChannelId(1)).unwrap().links.contains(&ChannelId(2)));
    }

    #[test]
    fn user_state_without_session_is_ignored() {
        let mut state = connected();
        let changes = apply_user(&mut state, UserState::default());
        assert!(changes.is_empty());
        assert_eq!(state.snapshot(0).users().count(), 0);
    }

    #[test]
    fn partial_user_state_merges_present_fields_only() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(2, None));
        apply_user(
            &mut state,
            UserState {
                name: Some("alice".into()),
                channel_id: Some(2),
                mute: Some(true),
                ..user_msg(10)
            },
        );
        let changes = apply_user(
            &mut state,
            UserState {
                actor: Some(7),
                deaf: Some(true),
                ..user_msg(10)
            },
        );
        let [
            Change::UserUpdated {
                user,
                previous,
                changes,
                actor,
            },
        ] = changes.as_slice()
        else {
            panic!("expected one UserUpdated");
        };
        assert_eq!(*actor, Some(SessionId(7)));
        assert_eq!(changes.iter().collect::<Vec<_>>(), [UserField::Deaf]);
        assert!(user.deaf && user.mute);
        assert_eq!(user.name, "alice");
        assert_eq!(user.channel, ChannelId(2));
        assert!(!previous.deaf);
    }

    #[test]
    fn no_change_emits_no_event() {
        let mut state = connected();
        apply_user(
            &mut state,
            UserState {
                name: Some("alice".into()),
                mute: Some(true),
                ..user_msg(10)
            },
        );
        let before = Arc::clone(state.user(SessionId(10)).unwrap());
        let changes = apply_user(
            &mut state,
            UserState {
                name: Some("alice".into()),
                mute: Some(true),
                ..user_msg(10)
            },
        );
        assert!(changes.is_empty());
        assert!(Arc::ptr_eq(&before, state.user(SessionId(10)).unwrap()));
    }

    #[test]
    fn user_remove_reports_actor_reason_and_ban() {
        let mut state = connected();
        apply_user(&mut state, user_msg(10));
        let changes = state
            .apply(&Message::UserRemove(UserRemove {
                session: 10,
                actor: Some(7),
                reason: Some("bye".into()),
                ban: Some(true),
                ..UserRemove::default()
            }))
            .unwrap();
        let [
            Change::UserLeft {
                user,
                actor,
                reason,
                ban,
            },
        ] = changes.as_slice()
        else {
            panic!("expected one UserLeft");
        };
        assert_eq!(user.session, SessionId(10));
        assert_eq!(*actor, Some(SessionId(7)));
        assert_eq!(reason.as_deref(), Some("bye"));
        assert!(*ban);
        assert!(state.user(SessionId(10)).is_none());
        assert!(state.take_kicked().is_none());
    }

    #[test]
    fn user_remove_unknown_is_ignored() {
        let mut state = connected();
        apply_user(&mut state, user_msg(10));
        let remove = Message::UserRemove(UserRemove {
            session: 10,
            ..UserRemove::default()
        });
        assert_eq!(state.apply(&remove).unwrap().len(), 1);
        assert!(state.apply(&remove).unwrap().is_empty());
    }

    #[test]
    fn user_remove_of_own_session_is_remembered_as_a_kick() {
        let mut state = connected();
        apply_user(&mut state, user_msg(7));
        state
            .apply(&Message::UserRemove(UserRemove {
                session: 7,
                actor: Some(3),
                reason: Some("no".into()),
                ban: None,
                ..UserRemove::default()
            }))
            .unwrap();
        assert_eq!(
            state.take_kicked(),
            Some(Kicked {
                actor: Some(SessionId(3)),
                reason: Some("no".into()),
                ban: false
            })
        );
        assert!(state.take_kicked().is_none());
    }

    #[test]
    fn short_comment_is_inline() {
        let mut state = connected();
        apply_user(
            &mut state,
            UserState {
                comment: Some("hi".into()),
                texture: Some(vec![1, 2, 3]),
                ..user_msg(10)
            },
        );
        let user = state.user(SessionId(10)).unwrap();
        assert_eq!(user.comment.as_str(), Some("hi"));
        assert_eq!(user.texture.as_bytes(), Some(&[1, 2, 3][..]));
    }

    #[test]
    fn empty_comment_clears_the_field() {
        let mut state = connected();
        apply_user(
            &mut state,
            UserState {
                comment: Some("hi".into()),
                ..user_msg(10)
            },
        );
        let changes = apply_user(
            &mut state,
            UserState {
                actor: Some(10),
                comment: Some(String::new()),
                ..user_msg(10)
            },
        );
        assert!(matches!(changes.as_slice(), [Change::UserUpdated { .. }]));
        assert!(state.user(SessionId(10)).unwrap().comment.is_empty());
    }

    #[test]
    fn comment_hash_replaces_inline() {
        let mut state = connected();
        apply_user(
            &mut state,
            UserState {
                comment: Some("short".into()),
                ..user_msg(10)
            },
        );
        let changes = apply_user(
            &mut state,
            UserState {
                actor: Some(10),
                comment_hash: Some(vec![9; 20]),
                ..user_msg(10)
            },
        );
        let [Change::UserUpdated { user, changes, .. }] = changes.as_slice() else {
            panic!("expected one UserUpdated");
        };
        assert!(changes.contains(UserField::Comment));
        assert_eq!(user.comment.hash(), Some(&BlobHash::new(&[9; 20])));
        assert_eq!(user.comment.as_str(), None);
    }

    #[test]
    fn blob_reply_fills_cache_without_event() {
        let mut state = connected();
        apply_user(
            &mut state,
            UserState {
                comment_hash: Some(vec![9; 20]),
                texture_hash: Some(vec![8; 20]),
                ..user_msg(10)
            },
        );
        let before = Arc::clone(state.user(SessionId(10)).unwrap());
        let text = long_text();
        let changes = apply_user(
            &mut state,
            UserState {
                comment: Some(text.clone()),
                texture: Some(vec![5; 300]),
                ..user_msg(10)
            },
        );
        assert_eq!(
            changes,
            vec![
                Change::BlobReply {
                    hash: BlobHash::new(&[9; 20]),
                    content: Arc::from(text.as_bytes())
                },
                Change::BlobReply {
                    hash: BlobHash::new(&[8; 20]),
                    content: Arc::from(vec![5u8; 300])
                },
            ]
        );
        let user = state.user(SessionId(10)).unwrap();
        assert!(Arc::ptr_eq(&before, user), "the user is untouched");
        assert!(user.comment.hash().is_some());
    }

    #[test]
    fn long_content_with_an_actor_is_not_a_blob_reply() {
        let mut state = connected();
        apply_user(
            &mut state,
            UserState {
                comment_hash: Some(vec![9; 20]),
                ..user_msg(10)
            },
        );
        let changes = apply_user(
            &mut state,
            UserState {
                actor: Some(10),
                comment: Some(long_text()),
                ..user_msg(10)
            },
        );
        assert!(matches!(changes.as_slice(), [Change::UserUpdated { .. }]));
        assert!(state.user(SessionId(10)).unwrap().comment.as_str().is_some());
    }

    #[test]
    fn short_content_for_a_hashed_field_replaces_it() {
        let mut state = connected();
        apply_user(
            &mut state,
            UserState {
                comment_hash: Some(vec![9; 20]),
                ..user_msg(10)
            },
        );
        let changes = apply_user(
            &mut state,
            UserState {
                comment: Some("short".into()),
                ..user_msg(10)
            },
        );
        assert!(matches!(changes.as_slice(), [Change::UserUpdated { .. }]));
        assert_eq!(state.user(SessionId(10)).unwrap().comment.as_str(), Some("short"));
    }

    #[test]
    fn comment_length_is_counted_in_utf16_units() {
        // 100 characters outside the BMP are 200 units but 400 bytes: both exceed the limit; 60 are 120 units, which
        // is inline although 240 bytes are longer than the limit.
        let mut state = connected();
        apply_user(
            &mut state,
            UserState {
                comment_hash: Some(vec![9; 20]),
                ..user_msg(10)
            },
        );
        let changes = apply_user(
            &mut state,
            UserState {
                comment: Some("\u{1F600}".repeat(60)),
                ..user_msg(10)
            },
        );
        assert!(matches!(changes.as_slice(), [Change::UserUpdated { .. }]));
    }

    #[test]
    fn channel_state_creates_and_merges() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        let changes = apply_channel(
            &mut state,
            ChannelState {
                temporary: Some(true),
                position: Some(-2),
                max_users: Some(5),
                is_enter_restricted: Some(true),
                can_enter: Some(false),
                ..channel_msg(1, Some(0))
            },
        );
        let [Change::ChannelCreated { channel }] = changes.as_slice() else {
            panic!("expected one ChannelCreated");
        };
        assert_eq!(channel.parent, Some(ROOT));
        assert!(channel.temporary && channel.is_enter_restricted && !channel.can_enter);
        assert_eq!((channel.position, channel.max_users), (-2, 5));
        let changes = apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(1),
                name: Some("renamed".into()),
                ..ChannelState::default()
            },
        );
        let [
            Change::ChannelUpdated {
                channel,
                previous,
                changes,
            },
        ] = changes.as_slice()
        else {
            panic!("expected one ChannelUpdated");
        };
        assert_eq!(changes.iter().collect::<Vec<_>>(), [ChannelField::Name]);
        assert_eq!((channel.name.as_str(), previous.name.as_str()), ("renamed", "c1"));
        assert!(channel.temporary);
    }

    #[test]
    fn channel_state_without_id_is_ignored() {
        let mut state = connected();
        assert!(apply_channel(&mut state, ChannelState::default()).is_empty());
    }

    #[test]
    fn a_link_has_two_ends() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(1, Some(0)));
        apply_channel(&mut state, channel_msg(2, Some(0)));
        let linked = |state: &StateMut, id: u32, other: u32| {
            let channel = state.channel(ChannelId(id)).unwrap();
            channel.links.contains(&ChannelId(other))
        };
        // Murmur names one end only, and not always the same one.
        let changes = apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(1),
                links_add: vec![2],
                ..ChannelState::default()
            },
        );
        assert_eq!(changes.len(), 2, "both channels changed");
        assert!(linked(&state, 1, 2) && linked(&state, 2, 1));
        let changes = apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(2),
                links_remove: vec![1],
                ..ChannelState::default()
            },
        );
        assert_eq!(changes.len(), 2, "both channels changed");
        assert!(!linked(&state, 1, 2) && !linked(&state, 2, 1));
    }

    #[test]
    fn channel_links_replace_add_and_remove() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        for id in 2..=4 {
            apply_channel(&mut state, channel_msg(id, Some(0)));
        }
        apply_channel(
            &mut state,
            ChannelState {
                links: vec![2, 3],
                ..channel_msg(1, Some(0))
            },
        );
        let links = |state: &StateMut| {
            state
                .channel(ChannelId(1))
                .unwrap()
                .links
                .iter()
                .map(|c| c.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(links(&state), [2, 3]);
        let changes = apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(1),
                links_add: vec![4],
                links_remove: vec![2],
                ..ChannelState::default()
            },
        );
        assert_eq!(changes.len(), 3, "the channel and the other end of each link");
        assert_eq!(links(&state), [3, 4]);
        let changes = apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(1),
                links: vec![4, 3],
                ..ChannelState::default()
            },
        );
        assert!(changes.is_empty(), "the same set in another order is no change");
    }

    #[test]
    fn channel_description_follows_the_blob_rules() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(
            &mut state,
            ChannelState {
                description_hash: Some(vec![4; 20]),
                ..channel_msg(1, Some(0))
            },
        );
        let text = long_text();
        let changes = apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(1),
                description: Some(text.clone()),
                ..ChannelState::default()
            },
        );
        assert_eq!(
            changes,
            vec![Change::BlobReply {
                hash: BlobHash::new(&[4; 20]),
                content: Arc::from(text.as_bytes())
            }]
        );
    }

    #[test]
    fn channel_parent_cycle_is_rejected() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(1, Some(0)));
        apply_channel(&mut state, channel_msg(2, Some(1)));
        apply_channel(&mut state, channel_msg(3, Some(2)));
        // 1 below its own grandchild, and 2 below itself.
        for (id, parent) in [(1, 3), (2, 2)] {
            let changes = apply_channel(
                &mut state,
                ChannelState {
                    channel_id: Some(id),
                    parent: Some(parent),
                    position: Some(9),
                    ..ChannelState::default()
                },
            );
            let [Change::ChannelUpdated { changes, .. }] = changes.as_slice() else {
                panic!("the other fields are still merged");
            };
            assert_eq!(changes.iter().collect::<Vec<_>>(), [ChannelField::Position]);
        }
        assert_eq!(state.channel(ChannelId(1)).unwrap().parent, Some(ROOT));
        assert_eq!(state.channel(ChannelId(2)).unwrap().parent, Some(ChannelId(1)));
    }

    #[test]
    fn valid_reparenting_is_applied() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(1, Some(0)));
        apply_channel(&mut state, channel_msg(2, Some(0)));
        let changes = apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(2),
                parent: Some(1),
                ..ChannelState::default()
            },
        );
        let [Change::ChannelUpdated { changes, .. }] = changes.as_slice() else {
            panic!("expected one ChannelUpdated");
        };
        assert!(changes.contains(ChannelField::Parent));
        assert_eq!(state.snapshot(0).children(ChannelId(1)).count(), 1);
    }

    #[test]
    fn unknown_or_root_parent_changes_are_rejected() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(1, Some(0)));
        for (id, parent) in [(1, 99), (0, 1)] {
            let changes = apply_channel(
                &mut state,
                ChannelState {
                    channel_id: Some(id),
                    parent: Some(parent),
                    ..ChannelState::default()
                },
            );
            assert!(changes.is_empty());
        }
        assert_eq!(state.channel(ChannelId(0)).unwrap().parent, None);
    }

    #[test]
    fn channel_under_an_unknown_parent_is_attached_to_the_root() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(5, Some(77)));
        assert_eq!(state.channel(ChannelId(5)).unwrap().parent, Some(ROOT));
        apply_channel(&mut state, channel_msg(6, Some(6)));
        assert_eq!(state.channel(ChannelId(6)).unwrap().parent, Some(ROOT));
    }

    #[test]
    fn deep_channel_chain_walk_is_capped() {
        let mut state = StateMut::from_handshake(
            &HandshakeOutcome::default(),
            ConnectionSeq::new(1),
            StateLimits {
                max_users: 1,
                max_channels: 5000,
            },
        )
        .unwrap();
        apply_channel(&mut state, channel_msg(0, None));
        let depth = u32::try_from(MAX_DEPTH).unwrap() + 50;
        for id in 1..=depth {
            apply_channel(&mut state, channel_msg(id, Some(id - 1)));
        }
        // A channel outside the chain: moving it below the bottom of the chain walks more than the cap.
        apply_channel(&mut state, channel_msg(depth + 1, Some(0)));
        let changes = apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(depth + 1),
                parent: Some(depth),
                ..ChannelState::default()
            },
        );
        assert!(changes.is_empty(), "the walk gave up instead of following the chain");
        assert_eq!(state.channel(ChannelId(depth + 1)).unwrap().parent, Some(ROOT));
    }

    #[test]
    fn channel_remove_reports_and_forgets() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(1, Some(0)));
        let remove = Message::ChannelRemove(ChannelRemove { channel_id: 1 });
        let changes = state.apply(&remove).unwrap();
        let [Change::ChannelRemoved { channel }] = changes.as_slice() else {
            panic!("expected one ChannelRemoved");
        };
        assert_eq!(channel.id, ChannelId(1));
        assert!(state.channel(ChannelId(1)).is_none());
        assert!(state.apply(&remove).unwrap().is_empty());
    }

    #[test]
    fn channel_remove_reparents_orphans() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        apply_channel(&mut state, channel_msg(1, Some(0)));
        apply_channel(&mut state, channel_msg(2, Some(1)));
        apply_channel(&mut state, channel_msg(3, Some(1)));
        apply_user(
            &mut state,
            UserState {
                channel_id: Some(1),
                ..user_msg(10)
            },
        );
        apply_channel(
            &mut state,
            ChannelState {
                channel_id: Some(3),
                links: vec![1],
                ..ChannelState::default()
            },
        );
        let changes = state
            .apply(&Message::ChannelRemove(ChannelRemove { channel_id: 1 }))
            .unwrap();
        // Orphans, then the user, then links, then the removal itself.
        let kinds: Vec<&str> = changes
            .iter()
            .map(|change| match change {
                Change::ChannelUpdated { .. } => "channel",
                Change::UserUpdated { .. } => "user",
                Change::ChannelRemoved { .. } => "removed",
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(kinds, ["channel", "channel", "user", "channel", "removed"]);
        assert_eq!(state.channel(ChannelId(2)).unwrap().parent, Some(ROOT));
        assert_eq!(state.channel(ChannelId(3)).unwrap().parent, Some(ROOT));
        assert!(state.channel(ChannelId(3)).unwrap().links.is_empty());
        assert_eq!(state.user(SessionId(10)).unwrap().channel, ROOT);
        // No id points at the removed channel any more.
        let snapshot = state.snapshot(0);
        assert!(
            snapshot
                .channels()
                .all(|c| c.parent != Some(ChannelId(1)) && !c.links.contains(&ChannelId(1)))
        );
        assert!(snapshot.users().all(|u| u.channel != ChannelId(1)));
    }

    #[test]
    fn root_channel_cannot_be_removed() {
        let mut state = connected();
        apply_channel(&mut state, channel_msg(0, None));
        let changes = state
            .apply(&Message::ChannelRemove(ChannelRemove { channel_id: 0 }))
            .unwrap();
        assert!(changes.is_empty());
        assert!(state.channel(ROOT).is_some());
    }

    #[test]
    fn user_cap_exceeded_is_protocol_error() {
        let outcome = HandshakeOutcome::default();
        let mut state = StateMut::from_handshake(
            &outcome,
            ConnectionSeq::new(1),
            StateLimits {
                max_users: 2,
                max_channels: 1,
            },
        )
        .unwrap();
        apply_user(&mut state, user_msg(1));
        apply_user(&mut state, user_msg(2));
        // A known user still updates at the cap.
        let update = UserState {
            mute: Some(true),
            ..user_msg(2)
        };
        assert_eq!(apply_user(&mut state, update).len(), 1);
        assert_eq!(
            state.apply(&Message::UserState(user_msg(3))),
            Err(StateError::TooManyUsers { limit: 2 })
        );
        apply_channel(&mut state, channel_msg(0, None));
        assert_eq!(
            state.apply(&Message::ChannelState(channel_msg(1, Some(0)))),
            Err(StateError::TooManyChannels { limit: 1 })
        );
        assert!(state.user(SessionId(3)).is_none());
    }

    #[test]
    fn server_config_updates_limits_and_bandwidth() {
        let mut state = connected();
        let config = ServerConfig {
            max_bandwidth: Some(50_000),
            allow_html: Some(false),
            message_length: Some(500),
            image_message_length: Some(0),
            max_users: Some(30),
            recording_allowed: Some(true),
            ..ServerConfig::default()
        };
        let changes = state.apply(&Message::ServerConfig(config.clone())).unwrap();
        let [Change::InfoChanged { info }] = changes.as_slice() else {
            panic!("expected one InfoChanged");
        };
        assert_eq!(info.max_bandwidth, Some(50_000));
        assert_eq!(info.max_users, Some(30));
        assert_eq!(info.recording_allowed, Some(true));
        assert!(!info.text_limits.allow_html());
        assert_eq!(info.text_limits.message_length().map(u32::from), Some(500));
        assert_eq!(info.text_limits.image_message_length(), None);
        assert_eq!(info.welcome_text.as_deref(), Some("hello"), "absent fields are kept");
        assert!(state.apply(&Message::ServerConfig(config)).unwrap().is_empty());
        let live = state.apply(&Message::ServerConfig(ServerConfig {
            max_bandwidth: Some(40_000),
            ..ServerConfig::default()
        }));
        let live = live.unwrap();
        let [Change::InfoChanged { info }] = live.as_slice() else {
            panic!("a partial update is a change");
        };
        assert_eq!((info.max_bandwidth, info.max_users), (Some(40_000), Some(30)));
        assert_eq!(state.snapshot(0).connection().unwrap().max_bandwidth, Some(40_000));
    }

    #[test]
    fn server_config_without_a_connection_is_ignored() {
        let mut state = StateMut::disconnected(limits());
        let changes = state
            .apply(&Message::ServerConfig(ServerConfig {
                max_bandwidth: Some(1),
                ..ServerConfig::default()
            }))
            .unwrap();
        assert!(changes.is_empty());
    }

    #[test]
    fn text_message_becomes_a_change() {
        let mut state = connected();
        let changes = state
            .apply(&Message::TextMessage(TextMessage {
                actor: Some(10),
                session: vec![7],
                channel_id: vec![1, 2],
                tree_id: vec![0],
                message: "<b>hi</b>".into(),
            }))
            .unwrap();
        assert_eq!(
            changes,
            vec![Change::Text(IncomingText {
                actor: Some(SessionId(10)),
                sessions: vec![SessionId(7)],
                channels: vec![ChannelId(1), ChannelId(2)],
                trees: vec![ChannelId(0)],
                html: "<b>hi</b>".into(),
            })]
        );
    }

    #[test]
    fn other_message_types_are_ignored() {
        let mut state = connected();
        let ping = Message::Ping(mumble_client::mumble_proto::tcp::Ping::default());
        let tunnel = Message::UdpTunnel(bytes::Bytes::from_static(&[1, 2]));
        assert!(state.apply(&ping).unwrap().is_empty());
        assert!(state.apply(&tunnel).unwrap().is_empty());
    }

    #[test]
    fn initial_state_from_handshake_emits_no_events() {
        let mut outcome = HandshakeOutcome::default();
        outcome.session = 7;
        outcome.max_bandwidth = Some(72_000);
        outcome.welcome_text = Some("welcome".into());
        outcome.permissions = Some(0x1f);
        outcome.server_version = Some(Version {
            version_v2: Some(mumble_client::handshake::pack_version_v2(1, 5, 735)),
            release: Some("Mumble".into()),
            ..Version::default()
        });
        outcome.channel_states = vec![channel_msg(0, None), channel_msg(1, Some(0))];
        outcome.user_states = vec![
            UserState {
                name: Some("bot".into()),
                channel_id: Some(1),
                ..user_msg(7)
            },
            user_msg(8),
        ];
        let state = StateMut::from_handshake(&outcome, ConnectionSeq::new(3), limits()).unwrap();
        let snapshot = state.snapshot(42);
        assert_eq!(snapshot.seq(), 42);
        assert_eq!(snapshot.users().count(), 2);
        assert_eq!(snapshot.channels().count(), 2);
        assert_eq!(snapshot.own_user().unwrap().name, "bot");
        assert_eq!(snapshot.users_in(ChannelId(1)).count(), 1);
        assert_eq!(snapshot.children(ROOT).count(), 1);
        let info = snapshot.connection().unwrap();
        assert_eq!(info.connection, ConnectionSeq::new(3));
        assert_eq!(info.own_session, SessionId(7));
        assert_eq!(info.welcome_text.as_deref(), Some("welcome"));
        assert_eq!(info.root_permissions, Some(Permissions::from_bits(0x1f)));
        assert_eq!(info.text_limits, TextLimits::CLIENT_DEFAULT);
        let version = info.server_version.as_ref().unwrap();
        assert_eq!((version.major, version.minor, version.patch), (1, 5, 735));
        assert_eq!(version.release.as_deref(), Some("Mumble"));
    }

    #[test]
    fn handshake_beyond_the_user_cap_fails() {
        let mut outcome = HandshakeOutcome::default();
        outcome.user_states = vec![user_msg(1), user_msg(2), user_msg(3)];
        let result = StateMut::from_handshake(
            &outcome,
            ConnectionSeq::new(1),
            StateLimits {
                max_users: 2,
                max_channels: 2,
            },
        );
        assert_eq!(result.unwrap_err(), StateError::TooManyUsers { limit: 2 });
    }

    #[test]
    fn snapshots_share_entries_and_are_not_changed_by_later_messages() {
        let mut state = connected();
        apply_user(&mut state, user_msg(10));
        let snapshot = state.snapshot(1);
        apply_user(
            &mut state,
            UserState {
                mute: Some(true),
                ..user_msg(10)
            },
        );
        assert!(!snapshot.user(SessionId(10)).unwrap().mute);
        assert!(state.snapshot(2).user(SessionId(10)).unwrap().mute);
        let a = state.snapshot(2);
        let b = state.snapshot(3);
        assert!(Arc::ptr_eq(
            a.user(SessionId(10)).unwrap(),
            b.user(SessionId(10)).unwrap()
        ));
    }

    #[test]
    fn clear_forgets_everything() {
        let mut state = connected();
        apply_user(&mut state, user_msg(10));
        state.clear();
        let snapshot = state.snapshot(5);
        assert!(snapshot.connection().is_none() && snapshot.own_user().is_none());
        assert_eq!(snapshot.users().count(), 0);
    }
}
