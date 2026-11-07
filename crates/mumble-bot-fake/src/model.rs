//! The records of the fake world and the pure rules about them.
//!
//! Channels and users are plain data; the behaviour that changes them lives in [`crate::users`] (and, for channel
//! messages, in the modules of the channel model). What this file holds are the rules that do not depend on a
//! message: how long a text may be, when a comment travels as a hash, which names are valid, how a hash is
//! computed.
//!
//! The hash of a comment or texture is the SHA-1 of its bytes, written as 40 lower-case hex digits (as Murmur's
//! `sha1()` helper does, to the best of the fetched sources: `Server::hashAssign`, `Server.cpp:2481-2495`, assigns
//! its result straight to the `*_hash` fields, and the helper itself is not among the fetched files). It is
//! computed here rather than taken from a crate because the fake adds no dependencies.

use std::collections::BTreeSet;

use crate::world::ConnId;

/// Comments, descriptions and textures with at least this many units travel as a hash
/// (`Server::hashAssign`, `Server.cpp:2481-2495`). Strings count UTF-16 units (`QString::length`), textures bytes.
pub(crate) const BLOB_INLINE_LIMIT: usize = 128;

/// A channel of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChannelRecord {
    pub(crate) parent: Option<u32>,
    pub(crate) name: String,
    pub(crate) temporary: bool,
    pub(crate) position: i32,
    /// `0` is unlimited.
    pub(crate) max_users: u32,
    pub(crate) description: String,
    pub(crate) description_hash: Option<Vec<u8>>,
    pub(crate) links: BTreeSet<u32>,
    /// Who created the channel with a `ChannelState` and so holds an ACL on it (`Messages.cpp:1394-1413`).
    pub(crate) owner: Option<Owner>,
}

/// The creator of a channel, as Murmur's ACL names it: by registered id (the `admin` group of the channel) or,
/// for a client that is not registered, by certificate hash (the `$hash` group).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Owner {
    Registered(u32),
    Certificate(String),
}

impl ChannelRecord {
    pub(crate) fn new(parent: Option<u32>, name: impl Into<String>) -> Self {
        Self {
            parent,
            name: name.into(),
            temporary: false,
            position: 0,
            max_users: 0,
            description: String::new(),
            description_hash: None,
            links: BTreeSet::new(),
            owner: None,
        }
    }

    /// Sets the description and its hash as `Server::hashAssign` does.
    pub(crate) fn set_description(&mut self, text: &str) {
        text.clone_into(&mut self.description);
        self.description_hash = text_hash(text);
    }
}

/// A user of the world: connected, or seeded by the builder.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the flags are Murmur's own independent per-user booleans (`bMute`, `bDeaf`, ...)"
)]
pub(crate) struct UserRecord {
    pub(crate) name: String,
    pub(crate) channel_id: u32,
    pub(crate) conn: Option<ConnId>,
    /// The registered id, `Some(0)` for `SuperUser` (`iId`; `-1` in Murmur is `None` here).
    pub(crate) user_id: Option<u32>,
    /// The certificate hash the client presented (`qsHash`).
    pub(crate) certificate: Option<String>,
    pub(crate) mute: bool,
    pub(crate) deaf: bool,
    pub(crate) suppress: bool,
    pub(crate) priority_speaker: bool,
    pub(crate) self_mute: bool,
    pub(crate) self_deaf: bool,
    pub(crate) recording: bool,
    pub(crate) comment: String,
    pub(crate) comment_hash: Option<Vec<u8>>,
    pub(crate) texture: Vec<u8>,
    pub(crate) texture_hash: Option<Vec<u8>>,
    /// The permission value last sent to the client per channel (`qmPermissionSent`).
    pub(crate) permission_sent: std::collections::BTreeMap<u32, u32>,
    /// The channel the client last asked about (`iLastPermissionCheck`); none until it asks.
    pub(crate) last_permission_check: Option<u32>,
}

impl UserRecord {
    pub(crate) fn new(name: impl Into<String>, channel_id: u32, conn: Option<ConnId>) -> Self {
        Self {
            name: name.into(),
            channel_id,
            conn,
            user_id: None,
            certificate: None,
            mute: false,
            deaf: false,
            suppress: false,
            priority_speaker: false,
            self_mute: false,
            self_deaf: false,
            recording: false,
            comment: String::new(),
            comment_hash: None,
            texture: Vec::new(),
            texture_hash: None,
            permission_sent: std::collections::BTreeMap::new(),
            last_permission_check: None,
        }
    }

    /// Sets the comment and its hash (`Server::setComment` before it stores anything).
    pub(crate) fn set_comment(&mut self, text: &str) {
        text.clone_into(&mut self.comment);
        self.comment_hash = text_hash(text);
    }

    /// Sets the texture and its hash.
    pub(crate) fn set_texture(&mut self, bytes: &[u8]) {
        self.texture = bytes.to_vec();
        self.texture_hash = bytes_hash(bytes);
    }
}

/// A registered user (a row of Murmur's user table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Registered {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) password: Option<String>,
    pub(crate) certificate: Option<String>,
    pub(crate) comment: String,
    pub(crate) texture: Vec<u8>,
}

/// A registered user to seed with [`crate::FakeServerBuilder::register`].
///
/// A user without a password and certificate can never authenticate. `SuperUser` (id 0) is created by the
/// builder; its password is [`crate::FakeServerBuilder::superuser_password`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) password: Option<String>,
    pub(crate) certificate: Option<String>,
}

impl Registration {
    /// A registration of `name` with the given id (ids start at 1; 0 is `SuperUser`).
    #[must_use]
    pub fn new(id: u32, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            password: None,
            certificate: None,
        }
    }

    /// The password the user authenticates with.
    #[must_use]
    pub fn password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(password.into());
        self
    }

    /// The certificate hash (as the client presents it, see [`crate::FakeServer::connect_with_certificate`]) the
    /// user authenticates with when it sends no password.
    #[must_use]
    pub fn certificate(mut self, hash: impl Into<String>) -> Self {
        self.certificate = Some(hash.into().to_ascii_lowercase());
        self
    }
}

/// The length Qt reports for a string (`QString::length`): UTF-16 code units.
pub(crate) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The hash of a text of at least [`BLOB_INLINE_LIMIT`] units, `None` below it (`Server::hashAssign`).
pub(crate) fn text_hash(text: &str) -> Option<Vec<u8>> {
    (utf16_len(text) >= BLOB_INLINE_LIMIT).then(|| hex_sha1(text.as_bytes()))
}

/// The hash of a blob of at least [`BLOB_INLINE_LIMIT`] bytes, `None` below it.
pub(crate) fn bytes_hash(bytes: &[u8]) -> Option<Vec<u8>> {
    (bytes.len() >= BLOB_INLINE_LIMIT).then(|| hex_sha1(bytes))
}

fn hex_sha1(bytes: &[u8]) -> Vec<u8> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = Vec::with_capacity(40);
    for byte in sha1(bytes) {
        out.push(DIGITS[usize::from(byte >> 4)]);
        out.push(DIGITS[usize::from(byte & 0x0f)]);
    }
    out
}

/// SHA-1 (RFC 3174) of `data`.
#[expect(clippy::many_single_char_names, reason = "the variables are named as in RFC 3174")]
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&(u64::try_from(data.len()).unwrap_or(u64::MAX).wrapping_mul(8)).to_be_bytes());
    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (word, bytes) in w.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5a82_7999),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6_u32),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = next;
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut out = [0u8; 20];
    for (chunk, word) in out.chunks_exact_mut(4).zip(state) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Whether `name` passes Murmur's default user-name rule (`Server::validateUserName`, `Server.cpp:2363-2373`):
/// at most 512 characters, no surrounding whitespace, and a match of `[ -=\w\[\]\{\}\(\)\@\|\.]+` of the whole
/// name (`Server.cpp:494-497`, `:628-631` wrap the pattern in `QRegularExpression::anchoredPattern`).
pub(crate) fn valid_user_name(name: &str) -> bool {
    name.chars().count() <= 512
        && name == name.trim()
        && !name.is_empty()
        && name.chars().all(|c| {
            (' '..='=').contains(&c)
                || c.is_alphanumeric()
                || c == '_'
                || matches!(c, '[' | ']' | '{' | '}' | '(' | ')' | '@' | '|' | '.')
        })
}

/// The text limits `isTextAllowed` applies.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextLimits {
    pub(crate) allow_html: bool,
    pub(crate) message_length: u32,
    pub(crate) image_message_length: u32,
}

/// `Server::isTextAllowed` (`Server.cpp:2497-2557`): whether `text` fits the limits.
///
/// With HTML disallowed Murmur runs `HTMLFilter::filter`, which is not among the fetched sources: the fake only
/// checks the plain length then and never reports a change. With HTML allowed it follows the source: a text over
/// the image limit never passes, a text within the plain limit always does, and a text in between passes when,
/// after removing the `src` attribute of every `<img>`, it is within the plain limit; a text without markup in
/// between fails. The XML parse of the source is approximated by a scanner that treats an unterminated tag as
/// invalid.
pub(crate) fn is_text_allowed(limits: TextLimits, text: &str) -> bool {
    let length = utf16_len(text);
    let plain = usize::try_from(limits.message_length).unwrap_or(usize::MAX);
    let image = usize::try_from(limits.image_message_length).unwrap_or(usize::MAX);
    if !limits.allow_html {
        return plain == 0 || length <= plain;
    }
    if plain == 0 && image == 0 {
        return true;
    }
    if image != 0 && length > image {
        return false;
    }
    if plain == 0 || length <= plain {
        return true;
    }
    if !text.contains('<') {
        return false;
    }
    strip_image_sources(text).is_some_and(|stripped| utf16_len(&stripped) <= plain)
}

/// `text` without the `src` attribute of its `<img>` elements; `None` when a tag is not terminated.
fn strip_image_sources(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let tag_and_after = &rest[open..];
        let close = tag_and_after.find('>')?;
        let tag = &tag_and_after[..=close];
        let is_img = tag.get(1..4).is_some_and(|name| name.eq_ignore_ascii_case("img"))
            && tag[4..].starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>');
        if is_img {
            out.push_str(&remove_attribute(tag, "src"));
        } else {
            out.push_str(tag);
        }
        rest = &tag_and_after[close + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// `tag` without the attribute `name` (`name="value"` or `name='value'`).
fn remove_attribute(tag: &str, name: &str) -> String {
    let lowered = tag.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(found) = lowered[search_from..].find(name) {
        let start = search_from + found;
        let before_ok = start > 0 && lowered[..start].ends_with(|c: char| c.is_whitespace());
        let after = &lowered[start + name.len()..];
        let after_trimmed = after.trim_start();
        if before_ok && after_trimmed.starts_with('=') {
            let value_start = start + name.len() + (after.len() - after_trimmed.len()) + 1;
            let value = tag[value_start..].trim_start();
            let value_offset = tag.len() - value.len();
            if let Some(quote) = value.chars().next().filter(|q| matches!(q, '"' | '\''))
                && let Some(end) = value[1..].find(quote)
            {
                let mut out = tag[..start].to_owned();
                out.push_str(&tag[value_offset + 1 + end + 1..]);
                return out;
            }
        }
        search_from = start + name.len();
    }
    tag.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: [u8; 20]) -> String {
        use std::fmt::Write as _;
        bytes.iter().fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
    }

    #[test]
    fn sha1_matches_the_rfc_vectors() {
        assert_eq!(hex(sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            hex(sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        // Across the block boundary (56 and 64 bytes of input need extra padding blocks).
        assert_eq!(hex(sha1(&[b'a'; 1_000])), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
    }

    #[test]
    fn hashes_start_at_128_units() {
        assert_eq!(text_hash(&"a".repeat(127)), None);
        let hash = text_hash(&"a".repeat(128)).unwrap();
        assert_eq!(hash.len(), 40, "forty hex digits");
        assert_eq!(bytes_hash(&[0; 127]), None);
        assert!(bytes_hash(&[0; 128]).is_some());
    }

    #[test]
    fn text_length_counts_utf16_units_but_texture_length_counts_bytes() {
        // 64 characters outside the BMP are 128 UTF-16 units and 256 UTF-8 bytes.
        let astral = "\u{1d11e}".repeat(64);
        assert_eq!(utf16_len(&astral), 128);
        assert!(text_hash(&astral).is_some());
        // 127 two-byte characters are 254 bytes but 127 units.
        let two_byte = "\u{e9}".repeat(127);
        assert_eq!(two_byte.len(), 254);
        assert_eq!(text_hash(&two_byte), None);
    }

    #[test]
    fn user_names_follow_the_default_pattern() {
        assert!(valid_user_name("alice"));
        assert!(valid_user_name("a b"));
        assert!(!valid_user_name(""));
        assert!(!valid_user_name(" alice"), "not trimmed");
        assert!(!valid_user_name(&"a".repeat(513)));
        // `anchoredPattern`: every character has to be allowed, one is not enough.
        assert!(!valid_user_name("~a~"));
        assert!(!valid_user_name("a?"));
        assert!(!valid_user_name("~?~"));
        assert!(valid_user_name("[a]{b}(c)@d|e.f_g-h"));
    }

    fn limits(allow_html: bool, plain: u32, image: u32) -> TextLimits {
        TextLimits {
            allow_html,
            message_length: plain,
            image_message_length: image,
        }
    }

    #[test]
    fn text_limits_follow_is_text_allowed() {
        let long = "x".repeat(50);
        assert!(is_text_allowed(limits(true, 0, 0), &long), "no limits");
        assert!(is_text_allowed(limits(true, 50, 0), &long), "at the plain limit");
        assert!(
            !is_text_allowed(limits(true, 49, 0), &long),
            "plain text over the limit, no markup"
        );
        assert!(
            !is_text_allowed(limits(true, 100, 40), &long),
            "over the image limit always fails"
        );
        assert!(!is_text_allowed(limits(false, 49, 0), &long));
        assert!(is_text_allowed(limits(false, 0, 0), &long));
    }

    #[test]
    fn image_sources_do_not_count_towards_the_plain_limit() {
        let image = format!("<img src=\"data:image/png;base64,{}\"/>", "A".repeat(200));
        assert!(
            is_text_allowed(limits(true, 40, 1000), &image),
            "the source is stripped"
        );
        let image_single = format!("<img src='{}' alt=\"x\"/>", "A".repeat(200));
        assert!(is_text_allowed(limits(true, 40, 1000), &image_single));
        let text_in_tag = format!("<b>{}</b>", "t".repeat(100));
        assert!(
            !is_text_allowed(limits(true, 40, 1000), &text_in_tag),
            "plain text stays counted"
        );
        let unterminated = format!("<img src=\"{}", "A".repeat(100));
        assert!(
            !is_text_allowed(limits(true, 40, 1000), &unterminated),
            "invalid markup"
        );
    }
}
