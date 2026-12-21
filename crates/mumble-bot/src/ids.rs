//! Identifiers and small value types shared across the API.

use std::fmt;
use std::ops::{BitOr, BitOrAssign};
use std::sync::Arc;

use mumble_client::permissions::Permissions as WirePermissions;

/// A Mumble session number, as near, Mello and the plugins service use it to name a user.
///
/// Other users keep their session numbers across a reconnect of the bot, so the number alone identifies a user
/// for as long as that user stays on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u32);

/// The id of a Mumble channel. The root channel is `ChannelId(0)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelId(pub u32);

/// A diagnostic counter of the connections a bot has established.
///
/// It is never part of an identifier: it only tells two connections of the same bot apart in logs and events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnectionSeq(u32);

impl ConnectionSeq {
    /// A counter value.
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// The counter value.
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The counter of the next connection (saturating).
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// The hash Mumble announces for a comment, description or texture that is not sent inline (SHA-1, 20 bytes).
///
/// The bytes are opaque to this crate. Cloning is cheap. `Debug` prints lowercase hex.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct BlobHash(Arc<[u8]>);

impl BlobHash {
    /// Wraps the hash bytes as announced by the server.
    pub fn new(bytes: &[u8]) -> Self {
        Self(Arc::from(bytes))
    }

    /// The hash bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The hash as lowercase hex, the form used for file names and logs.
    pub fn to_hex(&self) -> String {
        use fmt::Write as _;
        self.0
            .iter()
            .fold(String::with_capacity(self.0.len() * 2), |mut out, byte| {
                // Writing to a `String` cannot fail.
                let _ = write!(out, "{byte:02x}");
                out
            })
    }
}

impl fmt::Debug for BlobHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BlobHash({})", self.to_hex())
    }
}

/// A set of Mumble permission bits, as a server reports them in `PermissionQuery` and `PermissionDenied`.
///
/// The values are those of upstream's `ChanACL::Perm`, taken from librumble's list so that they are written once. The
/// type is the bot's own: no librumble type is part of its API (ADR-0014).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Permissions(u32);

impl Permissions {
    /// No permission.
    pub const NONE: Self = Self(WirePermissions::NONE.bits());
    /// Edit the channel and its ACL.
    pub const WRITE: Self = Self(WirePermissions::WRITE.bits());
    /// Reach the channel through the tree.
    pub const TRAVERSE: Self = Self(WirePermissions::TRAVERSE.bits());
    /// Enter the channel.
    pub const ENTER: Self = Self(WirePermissions::ENTER.bits());
    /// Speak in the channel.
    pub const SPEAK: Self = Self(WirePermissions::SPEAK.bits());
    /// Mute and deafen other users.
    pub const MUTE_DEAFEN: Self = Self(WirePermissions::MUTE_DEAFEN.bits());
    /// Move other users.
    pub const MOVE: Self = Self(WirePermissions::MOVE.bits());
    /// Create sub-channels.
    pub const MAKE_CHANNEL: Self = Self(WirePermissions::MAKE_CHANNEL.bits());
    /// Link channels.
    pub const LINK_CHANNEL: Self = Self(WirePermissions::LINK_CHANNEL.bits());
    /// Whisper to the channel.
    pub const WHISPER: Self = Self(WirePermissions::WHISPER.bits());
    /// Send text messages to the channel and its users.
    pub const TEXT_MESSAGE: Self = Self(WirePermissions::TEXT_MESSAGE.bits());
    /// Create temporary sub-channels.
    pub const MAKE_TEMP_CHANNEL: Self = Self(WirePermissions::MAKE_TEMP_CHANNEL.bits());
    /// Listen to the channel without joining it.
    pub const LISTEN: Self = Self(WirePermissions::LISTEN.bits());
    /// Kick users (root channel only).
    pub const KICK: Self = Self(WirePermissions::KICK.bits());
    /// Ban users (root channel only).
    pub const BAN: Self = Self(WirePermissions::BAN.bits());
    /// Register other users (root channel only).
    pub const REGISTER: Self = Self(WirePermissions::REGISTER.bits());
    /// Register oneself (root channel only).
    pub const SELF_REGISTER: Self = Self(WirePermissions::SELF_REGISTER.bits());
    /// Reset the comment or texture of other users (root channel only).
    pub const RESET_USER_CONTENT: Self = Self(WirePermissions::RESET_USER_CONTENT.bits());
    /// Marks a cached permission value on the wire; never part of a grant.
    pub const CACHED: Self = Self(WirePermissions::CACHED.bits());

    /// Every permission bit except [`Permissions::CACHED`].
    pub const ALL: Self = Self(WirePermissions::ALL.bits());

    /// Builds a set from raw wire bits; unknown bits are kept.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// The raw wire bits.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every bit of `other` is set in `self`.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether no bit is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// The names of the permission bits, in bit order, as the Mumble server names them (`ChanACL::permName` in
/// `src/ACL.cpp` of the upstream repository).
const PERMISSION_NAMES: [(Permissions, &str); 17] = [
    (Permissions::WRITE, "Write ACL"),
    (Permissions::TRAVERSE, "Traverse"),
    (Permissions::ENTER, "Enter"),
    (Permissions::SPEAK, "Speak"),
    (Permissions::MUTE_DEAFEN, "Mute/Deafen"),
    (Permissions::MOVE, "Move"),
    (Permissions::MAKE_CHANNEL, "Make channel"),
    (Permissions::LINK_CHANNEL, "Link channel"),
    (Permissions::WHISPER, "Whisper"),
    (Permissions::TEXT_MESSAGE, "Text message"),
    (Permissions::MAKE_TEMP_CHANNEL, "Make temporary"),
    (Permissions::LISTEN, "Listen"),
    (Permissions::KICK, "Kick"),
    (Permissions::BAN, "Ban"),
    (Permissions::REGISTER, "Register User"),
    (Permissions::SELF_REGISTER, "Register Self"),
    (Permissions::RESET_USER_CONTENT, "Reset User Content"),
];

/// The names of the set bits, in bit order and joined with `, `; bits without a name are printed together as
/// `0x{bits:x}` and an empty set as `none`. The text is for people and may change; match on [`Permissions::bits`]
/// or [`Permissions::contains`] instead.
impl fmt::Display for Permissions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return f.write_str("none");
        }
        let mut first = true;
        let mut known = 0;
        for (permission, name) in PERMISSION_NAMES {
            known |= permission.0;
            if self.contains(permission) {
                if !first {
                    f.write_str(", ")?;
                }
                first = false;
                f.write_str(name)?;
            }
        }
        let unknown = self.0 & !known;
        if unknown != 0 {
            if !first {
                f.write_str(", ")?;
            }
            write!(f, "{unknown:#x}")?;
        }
        Ok(())
    }
}

impl BitOr for Permissions {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for Permissions {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn permission_bits_match_upstream_values() {
        let expected = [
            (Permissions::WRITE, 0x1),
            (Permissions::TRAVERSE, 0x2),
            (Permissions::ENTER, 0x4),
            (Permissions::SPEAK, 0x8),
            (Permissions::MUTE_DEAFEN, 0x10),
            (Permissions::MOVE, 0x20),
            (Permissions::MAKE_CHANNEL, 0x40),
            (Permissions::LINK_CHANNEL, 0x80),
            (Permissions::WHISPER, 0x100),
            (Permissions::TEXT_MESSAGE, 0x200),
            (Permissions::MAKE_TEMP_CHANNEL, 0x400),
            (Permissions::LISTEN, 0x800),
            (Permissions::KICK, 0x1_0000),
            (Permissions::BAN, 0x2_0000),
            (Permissions::REGISTER, 0x4_0000),
            (Permissions::SELF_REGISTER, 0x8_0000),
            (Permissions::RESET_USER_CONTENT, 0x10_0000),
            (Permissions::CACHED, 0x800_0000),
        ];
        for (permission, bits) in expected {
            assert_eq!(permission.bits(), bits);
        }
        assert_eq!(Permissions::ALL.bits(), 0x1f_0fff);
        assert!(!Permissions::ALL.contains(Permissions::CACHED));
    }

    #[test]
    fn permissions_contains_requires_every_bit() {
        let set = Permissions::MOVE | Permissions::KICK;
        assert!(set.contains(Permissions::MOVE));
        assert!(set.contains(Permissions::MOVE | Permissions::KICK));
        assert!(!set.contains(Permissions::MOVE | Permissions::BAN));
        assert!(set.contains(Permissions::NONE));
        assert!(!Permissions::NONE.contains(Permissions::MOVE));
        assert!(Permissions::NONE.is_empty());
        assert!(!set.is_empty());
    }

    #[test]
    fn permissions_display_names_the_bits() {
        assert_eq!(Permissions::NONE.to_string(), "none");
        assert_eq!(Permissions::ENTER.to_string(), "Enter");
        assert_eq!(Permissions::MAKE_CHANNEL.to_string(), "Make channel");
        assert_eq!(Permissions::MAKE_TEMP_CHANNEL.to_string(), "Make temporary");
        // Bit order, not the order of the union.
        assert_eq!(
            (Permissions::KICK | Permissions::TRAVERSE | Permissions::SPEAK).to_string(),
            "Traverse, Speak, Kick"
        );
        // Unknown bits come last, together, in hexadecimal.
        assert_eq!(Permissions::from_bits(0x4000_0004).to_string(), "Enter, 0x40000000");
        assert_eq!(Permissions::from_bits(0x4000_0000).to_string(), "0x40000000");
        // Every named bit has a name of its own.
        let names: HashSet<String> = (0..32)
            .map(|bit| Permissions::from_bits(1 << bit))
            .filter(|p| Permissions::ALL.contains(*p))
            .map(|p| p.to_string())
            .collect();
        assert_eq!(names.len(), 17);
        assert!(names.iter().all(|name| !name.starts_with("0x")));
    }

    #[test]
    fn permissions_keep_unknown_bits_and_or_assign() {
        let mut set = Permissions::from_bits(0x4000_0000);
        assert_eq!(set.bits(), 0x4000_0000);
        set |= Permissions::SPEAK;
        assert_eq!(set.bits(), 0x4000_0008);
        assert_eq!(Permissions::default(), Permissions::NONE);
    }

    #[test]
    fn connection_seq_counts_up_and_saturates() {
        let first = ConnectionSeq::new(1);
        assert_eq!(first.next().get(), 2);
        assert!(first < first.next());
        assert_eq!(ConnectionSeq::new(u32::MAX).next().get(), u32::MAX);
    }

    #[test]
    fn session_and_channel_ids_order_and_hash_by_number() {
        assert!(SessionId(3) < SessionId(10));
        assert!(ChannelId(0) < ChannelId(1));
        let set: HashSet<SessionId> = [SessionId(1), SessionId(1), SessionId(2)].into_iter().collect();
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn blob_hash_debug_and_hex_are_lowercase_hex() {
        let hash = BlobHash::new(&[0x00, 0x0a, 0xff, 0x10]);
        assert_eq!(hash.to_hex(), "000aff10");
        assert_eq!(format!("{hash:?}"), "BlobHash(000aff10)");
        assert_eq!(hash.as_bytes(), &[0x00, 0x0a, 0xff, 0x10]);
    }

    #[test]
    fn blob_hash_equality_follows_bytes_and_clone_shares() {
        let a = BlobHash::new(&[1, 2, 3]);
        let b = BlobHash::new(&[1, 2, 3]);
        let c = BlobHash::new(&[1, 2, 4]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        let set: HashSet<BlobHash> = [a.clone(), b, c].into_iter().collect();
        assert_eq!(set.len(), 2);
        assert!(std::ptr::eq(a.as_bytes().as_ptr(), a.clone().as_bytes().as_ptr()));
    }

    #[test]
    fn empty_blob_hash_has_empty_hex() {
        assert_eq!(BlobHash::new(&[]).to_hex(), "");
    }
}
