//! Transcript capture of server-to-client messages.
//!
//! Every frame the fake writes to a connection is recorded as an [`Entry`], with optional window markers in
//! between ([`crate::FakeServer::mark`]). [`Transcript::render`] turns the record into text: one line per
//! message with its type and the fields a command matcher reads, ids replaced by scenario-local names through
//! [`Names`], and nothing that varies between runs (ping timestamps, key material). The text of a run against
//! Murmur is committed, and the run against the fake must reproduce it.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::tcp::permission_denied::DenyType;
use mumble_client::mumble_proto::tcp::reject::RejectType;
use mumble_client::tcp::Frame;

use crate::wire;

/// Scenario-local names for session and channel ids.
///
/// An id without a name renders as `#<id>`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    sessions: BTreeMap<u32, String>,
    channels: BTreeMap<u32, String>,
}

impl Names {
    /// An empty name table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Names a session.
    #[must_use]
    pub fn session(mut self, id: u32, name: impl Into<String>) -> Self {
        self.sessions.insert(id, name.into());
        self
    }

    /// Names a channel.
    #[must_use]
    pub fn channel(mut self, id: u32, name: impl Into<String>) -> Self {
        self.channels.insert(id, name.into());
        self
    }

    fn session_name(&self, id: u32) -> String {
        self.sessions.get(&id).cloned().unwrap_or_else(|| format!("#{id}"))
    }

    fn channel_name(&self, id: u32) -> String {
        self.channels.get(&id).cloned().unwrap_or_else(|| format!("#{id}"))
    }
}

/// One item of a [`Transcript`].
///
/// `Debug` prints the type and length of a frame, not its payload (a `CryptSetup` carries key material).
#[derive(Clone, PartialEq)]
pub enum Entry {
    /// A window marker set by the test.
    Window(String),
    /// A frame the server wrote.
    Frame(Frame),
    /// Raw bytes the server wrote that are not a whole frame (scripted faults).
    Bytes(Vec<u8>),
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Window(label) => f.debug_tuple("Window").field(label).finish(),
            Self::Frame(frame) => f
                .debug_struct("Frame")
                .field("type_id", &frame.type_id)
                .field("len", &frame.payload.len())
                .finish(),
            Self::Bytes(bytes) => f.debug_struct("Bytes").field("len", &bytes.len()).finish(),
        }
    }
}

/// The server-to-client record of one connection.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transcript {
    entries: Vec<Entry>,
}

impl Transcript {
    pub(crate) fn push(&mut self, entry: Entry) {
        self.entries.push(entry);
    }

    /// The recorded entries in the order they were written.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The frames that decode to a typed message, in order (window markers and raw bytes are skipped).
    #[must_use]
    pub fn messages(&self) -> Vec<Message> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Frame(frame) => wire::decode_frame(frame).ok(),
                Entry::Window(_) | Entry::Bytes(_) => None,
            })
            .collect()
    }

    /// The entries after the last window marker named `label` (all of them if there is none).
    #[must_use]
    pub fn since_window(&self, label: &str) -> Transcript {
        let start = self
            .entries
            .iter()
            .rposition(|entry| matches!(entry, Entry::Window(l) if l == label));
        Transcript {
            entries: self.entries[start.map_or(0, |index| index + 1)..].to_vec(),
        }
    }

    /// The text form: `# window <label>` for a marker, [`render_frame`] for a frame, `bytes len=<n>` for raw bytes.
    #[must_use]
    pub fn render(&self, names: &Names) -> String {
        let mut out = String::new();
        for entry in &self.entries {
            match entry {
                Entry::Window(label) => {
                    let _ = writeln!(out, "# window {label}");
                }
                Entry::Frame(frame) => {
                    let _ = writeln!(out, "{}", render_frame(frame, names));
                }
                Entry::Bytes(bytes) => {
                    let _ = writeln!(out, "bytes len={}", bytes.len());
                }
            }
        }
        out
    }
}

/// The transcript line of a frame: [`render_message`] if it decodes, `undecodable type=<n> len=<n>` if not.
#[must_use]
pub fn render_frame(frame: &Frame, names: &Names) -> String {
    match wire::decode_frame(frame) {
        Ok(message) => render_message(&message, names),
        Err(_) => format!("undecodable type={} len={}", frame.type_id, frame.payload.len()),
    }
}

/// Collects `key=value` pairs after a type name.
struct Line {
    text: String,
}

impl Line {
    fn new(kind: &str) -> Self {
        Self { text: kind.to_owned() }
    }

    fn put(&mut self, key: &str, value: impl std::fmt::Display) {
        let _ = write!(self.text, " {key}={value}");
    }

    fn opt<T: std::fmt::Display>(&mut self, key: &str, value: Option<T>) {
        if let Some(value) = value {
            self.put(key, value);
        }
    }

    fn text(&mut self, key: &str, value: Option<&String>) {
        if let Some(value) = value {
            self.put(key, format!("{value:?}"));
        }
    }

    fn flag(&mut self, key: &str, value: Option<bool>) {
        if let Some(value) = value {
            self.put(key, value);
        }
    }

    fn blob(&mut self, key: &str, value: Option<&Vec<u8>>) {
        if let Some(value) = value {
            self.put(key, format!("<{} bytes>", value.len()));
        }
    }

    fn list(&mut self, key: &str, values: impl IntoIterator<Item = String>) {
        let values: Vec<String> = values.into_iter().collect();
        if !values.is_empty() {
            self.put(key, format!("[{}]", values.join(",")));
        }
    }
}

/// The transcript line of one message: its type and the fields command matchers read, permission bits in hex.
///
/// Ping timestamps, key material and version blobs are left out because they differ between runs.
#[must_use]
pub fn render_message(message: &Message, names: &Names) -> String {
    let session = |id: u32| names.session_name(id);
    let channel = |id: u32| names.channel_name(id);
    match message {
        Message::Version(_) => "Version".to_owned(),
        Message::UdpTunnel(payload) => format!("UdpTunnel len={}", payload.len()),
        Message::Authenticate(_) => "Authenticate".to_owned(),
        Message::Ping(_) => "Ping".to_owned(),
        Message::Reject(m) => {
            let mut line = Line::new("Reject");
            if let Some(raw) = m.r#type {
                line.put(
                    "type",
                    RejectType::try_from(raw).map_or_else(|_| format!("Unknown({raw})"), |t| format!("{t:?}")),
                );
            }
            line.text("reason", m.reason.as_ref());
            line.text
        }
        Message::ServerSync(m) => {
            let mut line = Line::new("ServerSync");
            line.opt("session", m.session.map(session));
            line.opt("max_bandwidth", m.max_bandwidth);
            line.opt("permissions", m.permissions.map(|bits| format!("{bits:#x}")));
            line.text("welcome_text", m.welcome_text.as_ref());
            line.text
        }
        Message::ChannelRemove(m) => format!("ChannelRemove channel={}", channel(m.channel_id)),
        Message::ChannelState(m) => {
            let mut line = Line::new("ChannelState");
            line.opt("channel", m.channel_id.map(channel));
            line.opt("parent", m.parent.map(channel));
            line.text("name", m.name.as_ref());
            line.flag("temporary", m.temporary);
            line.opt("position", m.position);
            line.text("description", m.description.as_ref());
            line.blob("description_hash", m.description_hash.as_ref());
            line.opt("max_users", m.max_users);
            line.list("links", m.links.iter().map(|id| channel(*id)));
            line.list("links_add", m.links_add.iter().map(|id| channel(*id)));
            line.list("links_remove", m.links_remove.iter().map(|id| channel(*id)));
            line.text
        }
        Message::UserRemove(m) => {
            let mut line = Line::new("UserRemove");
            line.put("session", session(m.session));
            line.opt("actor", m.actor.map(session));
            line.text("reason", m.reason.as_ref());
            line.flag("ban", m.ban);
            line.text
        }
        Message::UserState(m) => render_user_state(m, names),
        Message::TextMessage(m) => {
            let mut line = Line::new("TextMessage");
            line.opt("actor", m.actor.map(session));
            line.list("session", m.session.iter().map(|id| session(*id)));
            line.list("channel", m.channel_id.iter().map(|id| channel(*id)));
            line.list("tree", m.tree_id.iter().map(|id| channel(*id)));
            line.put("message", format!("{:?}", m.message));
            line.text
        }
        Message::PermissionDenied(m) => {
            let mut line = Line::new("PermissionDenied");
            if let Some(raw) = m.r#type {
                line.put(
                    "type",
                    DenyType::try_from(raw).map_or_else(|_| format!("Unknown({raw})"), |t| format!("{t:?}")),
                );
            }
            line.opt("permission", m.permission);
            line.opt("channel", m.channel_id.map(channel));
            line.opt("session", m.session.map(session));
            line.text("name", m.name.as_ref());
            line.text("reason", m.reason.as_ref());
            line.text
        }
        Message::CryptSetup(_) => "CryptSetup".to_owned(),
        Message::CodecVersion(m) => format!("CodecVersion opus={}", m.opus.unwrap_or(false)),
        Message::ServerConfig(m) => {
            let mut line = Line::new("ServerConfig");
            line.opt("message_length", m.message_length);
            line.opt("image_message_length", m.image_message_length);
            line.flag("allow_html", m.allow_html);
            line.opt("max_users", m.max_users);
            line.text
        }
        Message::RequestBlob(_) => "RequestBlob".to_owned(),
        Message::BanList(_) => "BanList".to_owned(),
        Message::Acl(_) => "Acl".to_owned(),
        Message::QueryUsers(_) => "QueryUsers".to_owned(),
        Message::ContextActionModify(_) => "ContextActionModify".to_owned(),
        Message::ContextAction(_) => "ContextAction".to_owned(),
        Message::UserList(_) => "UserList".to_owned(),
        Message::VoiceTarget(_) => "VoiceTarget".to_owned(),
        Message::PermissionQuery(m) => render_permission_query(m, names),
        Message::UserStats(_) => "UserStats".to_owned(),
        Message::SuggestConfig(_) => "SuggestConfig".to_owned(),
        Message::PluginDataTransmission(_) => "PluginDataTransmission".to_owned(),
        Message::Other(frame) => format!("Other type={} len={}", frame.type_id, frame.payload.len()),
    }
}

fn render_permission_query(m: &proto::PermissionQuery, names: &Names) -> String {
    let mut line = Line::new("PermissionQuery");
    line.opt("channel", m.channel_id.map(|id| names.channel_name(id)));
    line.opt("permissions", m.permissions.map(|bits| format!("{bits:#x}")));
    line.flag("flush", m.flush);
    line.text
}

fn render_user_state(m: &proto::UserState, names: &Names) -> String {
    let mut line = Line::new("UserState");
    line.opt("session", m.session.map(|id| names.session_name(id)));
    line.opt("actor", m.actor.map(|id| names.session_name(id)));
    line.text("name", m.name.as_ref());
    line.opt("user_id", m.user_id);
    line.opt("channel", m.channel_id.map(|id| names.channel_name(id)));
    line.flag("mute", m.mute);
    line.flag("deaf", m.deaf);
    line.flag("suppress", m.suppress);
    line.flag("self_mute", m.self_mute);
    line.flag("self_deaf", m.self_deaf);
    line.flag("priority_speaker", m.priority_speaker);
    line.flag("recording", m.recording);
    line.text("comment", m.comment.as_ref());
    line.blob("comment_hash", m.comment_hash.as_ref());
    line.blob("texture", m.texture.as_ref());
    line.blob("texture_hash", m.texture_hash.as_ref());
    line.list(
        "listening_add",
        m.listening_channel_add.iter().map(|id| names.channel_name(*id)),
    );
    line.list(
        "listening_remove",
        m.listening_channel_remove.iter().map(|id| names.channel_name(*id)),
    );
    line.text
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;

    use super::*;

    #[test]
    fn user_state_line_names_ids_and_skips_absent_fields() {
        let message = Message::UserState(proto::UserState {
            session: Some(5),
            actor: Some(7),
            channel_id: Some(2),
            self_mute: Some(true),
            comment: Some("hi \"x\"".into()),
            ..Default::default()
        });
        let names = Names::new()
            .session(5, "target")
            .session(7, "alice")
            .channel(2, "lobby");
        assert_eq!(
            render_message(&message, &names),
            r#"UserState session=target actor=alice channel=lobby self_mute=true comment="hi \"x\"""#
        );
    }

    #[test]
    fn server_sync_renders_bandwidth_and_welcome_text() {
        let sync = Message::ServerSync(proto::ServerSync {
            session: Some(2),
            max_bandwidth: Some(558_000),
            welcome_text: Some("hi".to_owned()),
            permissions: Some(0xb0e),
        });
        assert_eq!(
            render_message(&sync, &Names::new()),
            "ServerSync session=#2 max_bandwidth=558000 permissions=0xb0e welcome_text=\"hi\""
        );
    }

    #[test]
    fn permission_bits_render_in_hex() {
        let sync = Message::ServerSync(proto::ServerSync {
            session: Some(2),
            permissions: Some(0xb0e),
            ..Default::default()
        });
        assert_eq!(
            render_message(&sync, &Names::new()),
            "ServerSync session=#2 permissions=0xb0e"
        );
        let query = Message::PermissionQuery(proto::PermissionQuery {
            channel_id: Some(0),
            permissions: Some(0x800_0b0e),
            flush: Some(true),
        });
        assert_eq!(
            render_message(&query, &Names::new().channel(0, "root")),
            "PermissionQuery channel=root permissions=0x8000b0e flush=true"
        );
    }

    #[test]
    fn unnamed_ids_render_numerically() {
        let message = Message::ChannelRemove(proto::ChannelRemove { channel_id: 9 });
        assert_eq!(render_message(&message, &Names::new()), "ChannelRemove channel=#9");
    }

    #[test]
    fn ping_and_key_material_leave_no_run_specific_value() {
        let ping = Message::Ping(proto::Ping {
            timestamp: Some(123_456),
            good: Some(3),
            ..Default::default()
        });
        assert_eq!(render_message(&ping, &Names::new()), "Ping");
        let crypt = Message::CryptSetup(
            proto::CryptSetup {
                key: Some(vec![9; 16]),
                ..Default::default()
            }
            .into(),
        );
        assert_eq!(render_message(&crypt, &Names::new()), "CryptSetup");
    }

    #[test]
    fn permission_denied_shows_the_deny_type_name() {
        let message = Message::PermissionDenied(proto::PermissionDenied {
            r#type: Some(DenyType::Permission as i32),
            permission: Some(0x4),
            channel_id: Some(0),
            session: Some(3),
            ..Default::default()
        });
        assert_eq!(
            render_message(&message, &Names::new().session(3, "bob")),
            "PermissionDenied type=Permission permission=4 channel=#0 session=bob"
        );
    }

    #[test]
    fn undecodable_and_raw_entries_render_without_failing() {
        let mut transcript = Transcript::default();
        transcript.push(Entry::Window("w1".into()));
        transcript.push(Entry::Frame(Frame {
            type_id: 11,
            payload: Bytes::from_static(&[0xff, 0xff]),
        }));
        transcript.push(Entry::Bytes(vec![1, 2, 3]));
        assert_eq!(
            transcript.render(&Names::new()),
            "# window w1\nundecodable type=11 len=2\nbytes len=3\n"
        );
        assert!(transcript.messages().is_empty());
    }

    #[test]
    fn since_window_cuts_at_the_last_marker() {
        let mut transcript = Transcript::default();
        let ping = |n| {
            Entry::Frame(
                wire::split_frame(
                    &wire::encode_message(&Message::Ping(proto::Ping {
                        timestamp: Some(n),
                        ..Default::default()
                    }))
                    .unwrap(),
                )
                .unwrap(),
            )
        };
        transcript.push(ping(1));
        transcript.push(Entry::Window("a".into()));
        transcript.push(ping(2));
        transcript.push(Entry::Window("a".into()));
        transcript.push(ping(3));
        assert_eq!(transcript.since_window("a").messages().len(), 1);
        assert_eq!(transcript.since_window("missing").messages().len(), 3);
    }
}
