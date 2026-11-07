//! The permission oracle.
//!
//! Murmur decides every permission through `ChanACL::hasPermission` over the ACLs of the channel tree. The fake
//! replaces the ACLs by a [`PermissionPolicy`]: a closure that answers, for one subject, one channel and one
//! permission bit, whether it is granted. The oracle adds the two rules that do not depend on ACLs:
//!
//! - `SuperUser` (registered id 0) has every permission (`Messages.cpp:581-583` reports `ChanACL::All` in its
//!   `ServerSync`, and `Server::sendClientPermission`, `Server.cpp:2204-2208`, skips it);
//! - asking for several bits at once is satisfied by any one of them, as the call `hasPermission(uSource, root,
//!   Ban | Kick)` of `msgUserRemove` (`Messages.cpp:1266-1267`) requires: a user with only `Ban` can kick.
//!
//! `ChanACL.cpp` is not among the fetched sources; the any-of reading is taken from that call site. The values of
//! `PermissionQuery` and `ServerSync` carry the `Cached` marker bit ([`perm::CACHED`]), as the transcripts recorded
//! from Murmur show (`ChanACL::effectivePermissions` stores `granted | Cached`).
//!
//! The default policy is Murmur's default root ACL, see [`PermissionPolicy::default`].

use std::fmt;
use std::sync::Arc;

use crate::model::Owner;
use crate::world::State;

/// The permission bits of `ChanACL::Perm` (the values of `PermissionDenied.permission` and
/// `PermissionQuery.permissions`).
pub mod perm {
    /// Edit the channel and its ACL.
    pub const WRITE: u32 = 0x1;
    /// Reach the channel through the tree.
    pub const TRAVERSE: u32 = 0x2;
    /// Enter the channel.
    pub const ENTER: u32 = 0x4;
    /// Speak in the channel.
    pub const SPEAK: u32 = 0x8;
    /// Mute and deafen other users.
    pub const MUTE_DEAFEN: u32 = 0x10;
    /// Move other users.
    pub const MOVE: u32 = 0x20;
    /// Create sub-channels.
    pub const MAKE_CHANNEL: u32 = 0x40;
    /// Link channels.
    pub const LINK_CHANNEL: u32 = 0x80;
    /// Whisper to the channel.
    pub const WHISPER: u32 = 0x100;
    /// Send text messages to the channel and its users.
    pub const TEXT_MESSAGE: u32 = 0x200;
    /// Create temporary sub-channels.
    pub const MAKE_TEMP_CHANNEL: u32 = 0x400;
    /// Listen to the channel without joining it.
    pub const LISTEN: u32 = 0x800;
    /// Kick users (root channel only).
    pub const KICK: u32 = 0x1_0000;
    /// Ban users (root channel only).
    pub const BAN: u32 = 0x2_0000;
    /// Register other users (root channel only).
    pub const REGISTER: u32 = 0x4_0000;
    /// Register oneself (root channel only).
    pub const SELF_REGISTER: u32 = 0x8_0000;
    /// Reset the comment or texture of other users (root channel only).
    pub const RESET_USER_CONTENT: u32 = 0x10_0000;

    /// The marker Murmur adds to a permission value once it is stored in its cache (`ChanACL::Cached`). Every
    /// value of `PermissionQuery` and every `ServerSync.permissions` of a user other than `SuperUser` carries it.
    pub(crate) const CACHED: u32 = 0x800_0000;

    /// The bits that exist at the root channel only: `ChanACL::effectivePermissions` grants them for `ch->iId == 0`.
    pub(crate) const ROOT_ONLY: u32 = KICK | BAN | REGISTER | SELF_REGISTER | RESET_USER_CONTENT;

    /// Every bit above.
    pub const ALL: u32 = WRITE
        | TRAVERSE
        | ENTER
        | SPEAK
        | MUTE_DEAFEN
        | MOVE
        | MAKE_CHANNEL
        | LINK_CHANNEL
        | WHISPER
        | TEXT_MESSAGE
        | MAKE_TEMP_CHANNEL
        | LISTEN
        | KICK
        | BAN
        | REGISTER
        | SELF_REGISTER
        | RESET_USER_CONTENT;

    /// What Murmur's default root ACL grants everybody (`ACL.cpp`, `ChanACL::defaultPermissions`).
    pub const DEFAULT_GRANT: u32 = TRAVERSE | ENTER | SPEAK | WHISPER | TEXT_MESSAGE | LISTEN;

    /// What `SuperUser` holds in every channel (`ACL.cpp`, `effectivePermissions`: `All & ~(Speak | Whisper)`).
    ///
    /// `ServerSync.permissions` is the exception: `Messages.cpp:582` reports [`ALL`] for `SuperUser`.
    pub const SUPERUSER: u32 = ALL & !(SPEAK | WHISPER);
}

/// Who a permission is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    /// The session of the user.
    pub session: u32,
    /// The user name as the server stores it.
    pub name: String,
    /// The registered id, `None` for an unregistered user.
    pub user_id: Option<u32>,
    /// The certificate hash the user presented.
    pub certificate: Option<String>,
}

type PolicyFn = dyn Fn(&Subject, u32, u32) -> bool + Send + Sync;

/// Answers whether a subject holds one permission bit in one channel; see the module documentation.
#[derive(Clone)]
pub struct PermissionPolicy(Arc<PolicyFn>);

impl PermissionPolicy {
    /// A policy from a closure `Fn(subject, channel id, permission bit) -> granted`. The closure is asked about one
    /// bit of [`perm`] at a time.
    pub fn new(policy: impl Fn(&Subject, u32, u32) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(policy))
    }

    /// Whether `subject` holds `permission` (one bit) in `channel`, by the closure alone (without the rules of
    /// `SuperUser`).
    #[must_use]
    pub fn allows(&self, subject: &Subject, channel: u32, permission: u32) -> bool {
        (self.0)(subject, channel, permission)
    }
}

impl Default for PermissionPolicy {
    /// Murmur's default root ACL: [`perm::DEFAULT_GRANT`] for everybody in every channel, `SelfRegister` for
    /// everybody at the root (the `all` rule that applies there only) and `MakeTempChannel` for registered users
    /// (the `auth` rule). The `admin` group, empty by default, holds `Write`. The rules are read from the ACL a
    /// fresh Murmur v1.5.939-0 answers for its root channel.
    fn default() -> Self {
        Self::new(|subject, channel, permission| {
            perm::DEFAULT_GRANT & permission != 0
                || (permission == perm::SELF_REGISTER && channel == 0)
                || (permission == perm::MAKE_TEMP_CHANNEL && subject.user_id.is_some())
        })
    }
}

impl fmt::Debug for PermissionPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PermissionPolicy(..)")
    }
}

/// The single bits of a flag set, lowest first.
fn bits(flags: u32) -> impl Iterator<Item = u32> {
    (0..u32::BITS)
        .map(|shift| 1u32 << shift)
        .filter(move |bit| flags & bit != 0)
}

impl State {
    /// The subject of a session, `None` when the session is not in the world.
    pub(crate) fn subject(&self, session: u32) -> Option<Subject> {
        self.users.get(&session).map(|user| Subject {
            session,
            name: user.name.clone(),
            user_id: user.user_id,
            certificate: user.certificate.clone(),
        })
    }

    /// `Server::hasPermission`: whether the user holds any bit of `flags` in `channel`.
    pub(crate) fn has_permission(&self, session: u32, channel: u32, flags: u32) -> bool {
        let Some(subject) = self.subject(session) else {
            return false;
        };
        self.subject_has_permission(&subject, channel, flags)
    }

    /// [`State::has_permission`] for a subject that is not (yet) in the world, as during authentication.
    pub(crate) fn subject_has_permission(&self, subject: &Subject, channel: u32, flags: u32) -> bool {
        if subject.user_id == Some(0) {
            return flags & perm::SUPERUSER != 0;
        }
        bits(flags).any(|bit| self.allows(subject, channel, bit))
    }

    /// One bit for one subject: the policy, or the ACL the creator of the channel got on it. The bits that only
    /// exist at the root ([`perm::ROOT_ONLY`]) are never held in another channel.
    ///
    /// `msgChannelState` gives the creator of a channel the `admin` group of the channel (a registered user) or an
    /// ACL naming its certificate (an unregistered one), applying to that channel only, and for the second form
    /// allowing `Write | Traverse` (`Messages.cpp:1394-1413`). The group form is granted the same two bits: the
    /// default root ACL's `admin` rules are in `ChanACL.cpp` and `ServerDB`, which are not among the fetched
    /// sources, so this is the lower bound.
    fn allows(&self, subject: &Subject, channel: u32, bit: u32) -> bool {
        if channel != 0 && bit & perm::ROOT_ONLY != 0 {
            return false;
        }
        let owner_grant = bit & (perm::WRITE | perm::TRAVERSE) != 0
            && self
                .channels
                .get(&channel)
                .and_then(|record| record.owner.as_ref())
                .is_some_and(|owner| match owner {
                    Owner::Registered(id) => subject.user_id == Some(*id),
                    Owner::Certificate(hash) => subject.certificate.as_ref() == Some(hash),
                });
        owner_grant || self.policy.allows(subject, channel, bit)
    }

    /// The bits the user holds in `channel`, as `ServerSync` and `PermissionQuery` carry them: with [`perm::CACHED`]
    /// set, except for `SuperUser`.
    pub(crate) fn effective_permissions(&self, subject: &Subject, channel: u32) -> u32 {
        if subject.user_id == Some(0) {
            return perm::SUPERUSER;
        }
        let granted = bits(perm::ALL)
            .filter(|bit| self.allows(subject, channel, *bit))
            .fold(0, |granted, bit| granted | bit);
        granted | perm::CACHED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_is_the_union_of_every_bit() {
        assert_eq!(perm::ALL, 0x1f_0fff);
        assert_eq!(
            perm::DEFAULT_GRANT,
            0xb0e,
            "the default sync permissions of the builder"
        );
    }

    #[test]
    fn superuser_holds_everything_but_speak_and_whisper() {
        assert_eq!(perm::SUPERUSER, perm::ALL & !0x108);
        assert_eq!(perm::SUPERUSER & (perm::SPEAK | perm::WHISPER), 0);
        assert_eq!(perm::DEFAULT_GRANT & perm::LISTEN, perm::LISTEN);
    }

    #[test]
    fn cached_is_the_marker_bit_outside_every_permission() {
        assert_eq!(perm::CACHED, 0x800_0000);
        assert_eq!(perm::CACHED & perm::ALL, 0);
    }

    #[test]
    fn bits_lists_single_bits_lowest_first() {
        assert_eq!(
            bits(perm::BAN | perm::KICK | perm::MOVE).collect::<Vec<_>>(),
            [0x20, 0x1_0000, 0x2_0000]
        );
        assert_eq!(bits(0).count(), 0);
    }

    #[test]
    fn default_policy_grants_the_default_root_acl() {
        let policy = PermissionPolicy::default();
        let alice = Subject {
            session: 1,
            name: "alice".into(),
            user_id: None,
            certificate: None,
        };
        assert!(policy.allows(&alice, 0, perm::ENTER));
        assert!(policy.allows(&alice, 7, perm::TEXT_MESSAGE));
        assert!(!policy.allows(&alice, 0, perm::MOVE));
        assert!(!policy.allows(&alice, 0, perm::KICK));
        assert!(!policy.allows(&alice, 0, perm::MUTE_DEAFEN));
    }

    #[test]
    fn default_policy_has_the_self_registration_and_temp_channel_rules_of_the_root_acl() {
        let policy = PermissionPolicy::default();
        let guest = Subject {
            session: 1,
            name: "guest".into(),
            user_id: None,
            certificate: None,
        };
        let member = Subject {
            user_id: Some(4),
            ..guest.clone()
        };
        assert!(
            policy.allows(&guest, 0, perm::SELF_REGISTER),
            "the `all` rule applies at the root"
        );
        assert!(!policy.allows(&guest, 3, perm::SELF_REGISTER), "and only there");
        assert!(!policy.allows(&guest, 0, perm::MAKE_TEMP_CHANNEL));
        assert!(policy.allows(&member, 0, perm::MAKE_TEMP_CHANNEL), "the `auth` rule");
        assert!(policy.allows(&member, 3, perm::MAKE_TEMP_CHANNEL));
        assert!(!policy.allows(&member, 0, perm::MAKE_CHANNEL));
    }
}
