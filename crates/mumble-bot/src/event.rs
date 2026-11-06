//! Events, change sets and incoming texts.

use crate::ids::{ChannelId, SessionId};

/// A field of a [`User`](crate::state::User) that an update can change.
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
    pub const ALL: [Self; 13] = [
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
        UserField::ALL.into_iter().filter(move |field| self.contains(*field))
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

/// A field of a [`Channel`](crate::state::Channel) that an update can change.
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
    pub const ALL: [Self; 9] = [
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
        ChannelField::ALL.into_iter().filter(move |field| self.contains(*field))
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
#[derive(Debug, Clone, PartialEq, Eq)]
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
