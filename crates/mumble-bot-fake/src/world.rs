//! The fake world: several connections sharing one server state.
//!
//! A [`FakeServer`] is a cloneable handle. Every [`FakeServer::connect`] creates an in-memory duplex stream whose
//! far end is served by a task of its own ([`crate::conn`]); all of them read and write the same users and
//! channels, so a scenario can connect a bot, a second bot and a target exactly as against a real server. The
//! streams are plain (the TLS layer is not modelled): they take the place of the stream a TCP+TLS connector
//! returns.
//!
//! Test controls live here: pushing messages, stalling pings, dropping connections, rejecting or hanging the next
//! handshake, scripting a connection and reading what a connection received and was sent.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::tcp::Frame;
use tokio::io::DuplexStream;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::time::Instant;

use crate::script::{Out, Script};
use crate::transcript::{Entry, Transcript};

/// Identifies one connection of a [`FakeServer`], in the order the connections were made (starting at 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnId(pub(crate) u32);

impl ConnId {
    /// The position of the connection in the order of connects.
    #[must_use]
    pub fn index(self) -> u32 {
        self.0
    }
}

impl fmt::Display for ConnId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "conn#{}", self.0)
    }
}

/// A control addressed a connection that is closed (or that belongs to another server).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotConnected(pub ConnId);

impl fmt::Display for NotConnected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} is not connected", self.0)
    }
}

impl Error for NotConnected {}

/// A message the server received from a client, in order.
///
/// `Debug` prints the frame's type and length, not its payload (an `Authenticate` carries the password); the
/// decoded `message` redacts its own secrets.
#[derive(Clone, PartialEq)]
pub struct Received {
    /// The frame as read from the wire.
    pub frame: Frame,
    /// The decoded message, `None` when the payload does not decode (the server ignores such a frame).
    pub message: Option<Message>,
}

impl fmt::Debug for Received {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Received")
            .field("type_id", &self.frame.type_id)
            .field("len", &self.frame.payload.len())
            .field("message", &self.message)
            .finish()
    }
}

/// What a client announced in its `Version` and `Authenticate` messages (the password and tokens are not kept).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientHello {
    /// `Version.release`.
    pub release: Option<String>,
    /// `Version.version_v2`.
    pub version_v2: Option<u64>,
    /// `Authenticate.username`, as sent.
    pub username: Option<String>,
    /// `Authenticate.client_type` (absent for a regular client, `1` for a bot).
    pub client_type: Option<i32>,
    /// `Authenticate.opus`.
    pub opus: bool,
    /// How many access tokens the client sent.
    pub token_count: usize,
}

/// One user of the world, as a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserInfo {
    /// The session id.
    pub session: u32,
    /// The name as the server stores it (trimmed).
    pub name: String,
    /// The channel the user is in.
    pub channel_id: u32,
    /// The connection serving the user, `None` for a user seeded by the builder.
    pub conn: Option<ConnId>,
}

/// How the next handshake is spoiled; see [`FakeServer::reject_next`] and [`FakeServer::hang_next`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Fault {
    Reject(proto::Reject),
    Hang,
}

/// A channel of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChannelRecord {
    pub(crate) parent: Option<u32>,
    pub(crate) name: String,
}

/// A user of the world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserRecord {
    pub(crate) name: String,
    pub(crate) channel_id: u32,
    pub(crate) conn: Option<ConnId>,
}

/// Something a connection task is asked to do from outside.
#[derive(Debug)]
pub(crate) enum Control {
    Send(Out),
    Script(Script),
    Drop,
}

/// Where a connection stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Open, not authenticated.
    Open,
    /// Authenticated: it holds a session and receives broadcasts.
    Live,
    /// Closed (or refused at accept).
    Closed,
}

/// The shared record of one connection.
pub(crate) struct ConnEntry {
    pub(crate) address: String,
    pub(crate) control: UnboundedSender<Control>,
    pub(crate) phase: Phase,
    pub(crate) session: Option<u32>,
    pub(crate) hello: ClientHello,
    pub(crate) stall_pings: bool,
    pub(crate) received: Vec<Received>,
    pub(crate) sent: Transcript,
}

/// Static settings of a server, fixed by the builder.
#[derive(Debug, Clone)]
pub(crate) struct Config {
    pub(crate) version: (u16, u16, u16),
    pub(crate) release: String,
    pub(crate) welcome_text: String,
    pub(crate) max_bandwidth: u32,
    pub(crate) max_users: u32,
    pub(crate) allow_html: bool,
    pub(crate) message_length: u32,
    pub(crate) image_message_length: u32,
    pub(crate) server_password: Option<String>,
    pub(crate) sync_permissions: u64,
    pub(crate) autoban_attempts: u32,
    pub(crate) autoban_timeframe: Duration,
    pub(crate) autoban_time: Duration,
    pub(crate) autoban_successful: bool,
    pub(crate) stream_capacity: usize,
}

/// The mutable state shared by all connections.
pub(crate) struct State {
    pub(crate) config: Config,
    pub(crate) conns: BTreeMap<ConnId, ConnEntry>,
    pub(crate) users: BTreeMap<u32, UserRecord>,
    pub(crate) channels: BTreeMap<u32, ChannelRecord>,
    next_conn: u32,
    pub(crate) next_session: u32,
    attempts: HashMap<String, Vec<Instant>>,
    bans: HashMap<String, Instant>,
    pub(crate) faults: VecDeque<Fault>,
    pub(crate) scripts: VecDeque<Script>,
}

impl State {
    /// Murmur's `Meta::banCheck` (`Meta.cpp:998-1021`) followed by `successfulConnectionFrom` (`:987-997`): every
    /// connection from a host that is not banned is an attempt; the attempt after `autoban_attempts` within the
    /// timeframe bans the host for `autoban_time`.
    fn refuse_for_ban(&mut self, address: &str, now: Instant) -> bool {
        let config = &self.config;
        if config.autoban_attempts == 0 || config.autoban_timeframe.is_zero() {
            return false;
        }
        if let Some(since) = self.bans.get(address).copied() {
            if now.saturating_duration_since(since) < config.autoban_time {
                return true;
            }
            self.bans.remove(address);
        }
        let attempts = self.attempts.entry(address.to_owned()).or_default();
        attempts.push(now);
        let timeframe = config.autoban_timeframe;
        attempts.retain(|at| now.saturating_duration_since(*at) <= timeframe);
        if attempts.len() > config.autoban_attempts as usize {
            self.bans.insert(address.to_owned(), now);
            return true;
        }
        if !config.autoban_successful {
            attempts.clear();
        }
        false
    }

    /// Sends `message` to every authenticated connection except `except`.
    pub(crate) fn broadcast(&self, message: &Message, except: Option<ConnId>) {
        for (id, entry) in &self.conns {
            if entry.phase == Phase::Live && Some(*id) != except {
                let _ = entry.control.send(Control::Send(Out::message(message.clone())));
            }
        }
    }
}

/// Shared by the handle and every connection task.
pub(crate) struct Shared {
    state: Mutex<State>,
}

impl Shared {
    /// Locks the state; a panic in a test thread must not hide the failure behind a poisoned lock.
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Settings of a [`FakeServer`]. The defaults are Murmur's.
#[derive(Debug, Clone)]
pub struct FakeServerBuilder {
    config: Config,
    channels: BTreeMap<u32, ChannelRecord>,
    users: BTreeMap<u32, UserRecord>,
}

impl Default for FakeServerBuilder {
    fn default() -> Self {
        let mut channels = BTreeMap::new();
        channels.insert(
            0,
            ChannelRecord {
                parent: None,
                name: "Root".to_owned(),
            },
        );
        Self {
            config: Config {
                version: (1, 5, 735),
                release: "fake-murmur".to_owned(),
                welcome_text: String::new(),
                max_bandwidth: 72_000,
                max_users: 100,
                allow_html: true,
                message_length: 5000,
                image_message_length: 131_072,
                server_password: None,
                sync_permissions: 0x30e,
                autoban_attempts: 10,
                autoban_timeframe: Duration::from_mins(2),
                autoban_time: Duration::from_mins(5),
                autoban_successful: true,
                stream_capacity: 1 << 20,
            },
            channels,
            users: BTreeMap::new(),
        }
    }
}

impl FakeServerBuilder {
    /// The version the server reports in its `Version` message (default 1.5.735).
    #[must_use]
    pub fn version(mut self, major: u16, minor: u16, patch: u16) -> Self {
        self.config.version = (major, minor, patch);
        self
    }

    /// The release string of the `Version` message.
    #[must_use]
    pub fn release(mut self, release: impl Into<String>) -> Self {
        self.config.release = release.into();
        self
    }

    /// The welcome text of `ServerSync` (none by default).
    #[must_use]
    pub fn welcome_text(mut self, text: impl Into<String>) -> Self {
        self.config.welcome_text = text.into();
        self
    }

    /// `ServerSync.max_bandwidth` in bits per second (default 72 000).
    #[must_use]
    pub fn max_bandwidth(mut self, bits_per_second: u32) -> Self {
        self.config.max_bandwidth = bits_per_second;
        self
    }

    /// The number of users above which a new connection is rejected with `ServerFull` (default 100).
    #[must_use]
    pub fn max_users(mut self, max_users: u32) -> Self {
        self.config.max_users = max_users;
        self
    }

    /// The text limits of `ServerConfig`: HTML allowed, plain-text length, image-text length (`0` is unlimited).
    #[must_use]
    pub fn text_limits(mut self, allow_html: bool, message_length: u32, image_message_length: u32) -> Self {
        self.config.allow_html = allow_html;
        self.config.message_length = message_length;
        self.config.image_message_length = image_message_length;
        self
    }

    /// The server password a client has to send in `Authenticate` (none by default).
    #[must_use]
    pub fn server_password(mut self, password: impl Into<String>) -> Self {
        self.config.server_password = Some(password.into());
        self
    }

    /// The permission bits `ServerSync` reports to a regular user (default Traverse, Enter, Speak, Whisper and
    /// `TextMessage`).
    #[must_use]
    pub fn sync_permissions(mut self, permissions: u64) -> Self {
        self.config.sync_permissions = permissions;
        self
    }

    /// Murmur's autoban: a host that connects more than `attempts` times within `timeframe` is refused for
    /// `ban_time` (defaults 10, 120 s, 300 s). `attempts` or `timeframe` of zero disables it.
    #[must_use]
    pub fn autoban(mut self, attempts: u32, timeframe: Duration, ban_time: Duration) -> Self {
        self.config.autoban_attempts = attempts;
        self.config.autoban_timeframe = timeframe;
        self.config.autoban_time = ban_time;
        self
    }

    /// Whether successful connections count towards the autoban (Murmur's `autobanSuccessfulConnections`, default
    /// true).
    #[must_use]
    pub fn autoban_successful_connections(mut self, count: bool) -> Self {
        self.config.autoban_successful = count;
        self
    }

    /// The capacity in bytes of each direction of a connection's duplex stream (default 1 MiB).
    #[must_use]
    pub fn stream_capacity(mut self, bytes: usize) -> Self {
        self.config.stream_capacity = bytes;
        self
    }

    /// Adds a channel below `parent`, which has to be channel 0 (the root, which exists) or another channel of
    /// the builder; a channel whose parent is missing is never announced. An existing id is replaced; id 0 is the
    /// root and the call is ignored.
    #[must_use]
    pub fn channel(mut self, id: u32, parent: u32, name: impl Into<String>) -> Self {
        if id != 0 {
            self.channels.insert(
                id,
                ChannelRecord {
                    parent: Some(parent),
                    name: name.into(),
                },
            );
        }
        self
    }

    /// Adds a user that has no connection (a client the scenario does not drive). Sessions of connections start
    /// above the highest seeded session.
    #[must_use]
    pub fn user(mut self, session: u32, name: impl Into<String>, channel_id: u32) -> Self {
        self.users.insert(
            session,
            UserRecord {
                name: name.into(),
                channel_id,
                conn: None,
            },
        );
        self
    }

    /// Builds the server.
    #[must_use]
    pub fn build(self) -> FakeServer {
        let next_session = self
            .users
            .keys()
            .next_back()
            .map_or(1, |highest| highest.saturating_add(1));
        let state = State {
            config: self.config,
            conns: BTreeMap::new(),
            users: self.users,
            channels: self.channels,
            next_conn: 0,
            next_session,
            attempts: HashMap::new(),
            bans: HashMap::new(),
            faults: VecDeque::new(),
            scripts: VecDeque::new(),
        };
        FakeServer {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
            }),
        }
    }
}

/// The address a connection comes from unless [`FakeServer::connect_from`] says otherwise.
pub const DEFAULT_ADDRESS: &str = "127.0.0.1";

/// An in-process fake Mumble server (see the module documentation). Cloning gives another handle to the same
/// world.
#[derive(Clone)]
pub struct FakeServer {
    shared: Arc<Shared>,
}

impl fmt::Debug for FakeServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.shared.lock();
        f.debug_struct("FakeServer")
            .field("connections", &state.conns.len())
            .field("users", &state.users.len())
            .finish_non_exhaustive()
    }
}

impl FakeServer {
    /// A builder with Murmur's defaults.
    #[must_use]
    pub fn builder() -> FakeServerBuilder {
        FakeServerBuilder::default()
    }

    /// A server with the defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::builder().build()
    }

    /// Accepts a connection from [`DEFAULT_ADDRESS`]; see [`FakeServer::connect_from`].
    pub fn connect(&self) -> (ConnId, DuplexStream) {
        self.connect_from(DEFAULT_ADDRESS)
    }

    /// Accepts a connection from `address` (an opaque host label: it keys the autoban and the same-address rule
    /// for a user name in use) and returns its id and the client end of the stream.
    ///
    /// The server end is served by a spawned task, so this has to run inside a tokio runtime. A host under an
    /// autoban gets a stream that ends at once.
    pub fn connect_from(&self, address: &str) -> (ConnId, DuplexStream) {
        let address = address.to_ascii_lowercase();
        let mut state = self.shared.lock();
        let id = ConnId(state.next_conn);
        state.next_conn += 1;
        let (client, server) = tokio::io::duplex(state.config.stream_capacity);
        let (control, inbox) = mpsc::unbounded_channel();
        let banned = state.refuse_for_ban(&address, Instant::now());
        state.conns.insert(
            id,
            ConnEntry {
                address,
                control,
                phase: if banned { Phase::Closed } else { Phase::Open },
                session: None,
                hello: ClientHello::default(),
                stall_pings: false,
                received: Vec::new(),
                sent: Transcript::default(),
            },
        );
        drop(state);
        if !banned {
            crate::conn::spawn(Arc::clone(&self.shared), id, server, inbox);
        }
        (id, client)
    }

    /// Every connection made so far, closed ones included, in order.
    #[must_use]
    pub fn connections(&self) -> Vec<ConnId> {
        self.shared.lock().conns.keys().copied().collect()
    }

    /// Whether the connection has ended (or was refused at accept).
    #[must_use]
    pub fn is_closed(&self, conn: ConnId) -> bool {
        self.shared
            .lock()
            .conns
            .get(&conn)
            .is_none_or(|entry| entry.phase == Phase::Closed)
    }

    /// The session of an authenticated connection.
    #[must_use]
    pub fn session_of(&self, conn: ConnId) -> Option<u32> {
        self.shared.lock().conns.get(&conn).and_then(|entry| entry.session)
    }

    /// What the client of `conn` announced.
    #[must_use]
    pub fn hello(&self, conn: ConnId) -> ClientHello {
        self.shared
            .lock()
            .conns
            .get(&conn)
            .map(|entry| entry.hello.clone())
            .unwrap_or_default()
    }

    /// The users of the world, ordered by session.
    #[must_use]
    pub fn users(&self) -> Vec<UserInfo> {
        let state = self.shared.lock();
        state
            .users
            .iter()
            .map(|(session, user)| UserInfo {
                session: *session,
                name: user.name.clone(),
                channel_id: user.channel_id,
                conn: user.conn,
            })
            .collect()
    }

    /// Everything the server received on `conn`, in order (empty for an unknown id).
    #[must_use]
    pub fn received(&self, conn: ConnId) -> Vec<Received> {
        self.shared
            .lock()
            .conns
            .get(&conn)
            .map(|entry| entry.received.clone())
            .unwrap_or_default()
    }

    /// The received frames that decode, as typed messages.
    #[must_use]
    pub fn received_messages(&self, conn: ConnId) -> Vec<Message> {
        self.received(conn)
            .into_iter()
            .filter_map(|received| received.message)
            .collect()
    }

    /// The record of what the server wrote to `conn`, window markers included.
    #[must_use]
    pub fn transcript(&self, conn: ConnId) -> Transcript {
        self.shared
            .lock()
            .conns
            .get(&conn)
            .map(|entry| entry.sent.clone())
            .unwrap_or_default()
    }

    /// Puts a window marker into the transcript of `conn`, between what was written before and after.
    ///
    /// The marker is placed when the call is made; messages the connection task has queued but not yet written
    /// land after it, so mark after the client has seen the reply that closes the window.
    pub fn mark(&self, conn: ConnId, label: impl Into<String>) {
        if let Some(entry) = self.shared.lock().conns.get_mut(&conn) {
            entry.sent.push(Entry::Window(label.into()));
        }
    }

    fn control(&self, conn: ConnId, control: Control) -> Result<(), NotConnected> {
        let state = self.shared.lock();
        let entry = state
            .conns
            .get(&conn)
            .filter(|entry| entry.phase != Phase::Closed)
            .ok_or(NotConnected(conn))?;
        entry.control.send(control).map_err(|_| NotConnected(conn))
    }

    /// Writes `message` to `conn` as the server would send it. The write happens between the frames the
    /// connection processes, in the order of the controls.
    pub fn push(&self, conn: ConnId, message: Message) -> Result<(), NotConnected> {
        self.control(conn, Control::Send(Out::message(message)))
    }

    /// Writes a frame with the given type and payload (for payloads that are not valid protobuf, for example
    /// invalid UTF-8 in a string field).
    pub fn push_raw(&self, conn: ConnId, type_id: u16, payload: impl Into<Vec<u8>>) -> Result<(), NotConnected> {
        self.control(conn, Control::Send(Out::raw(type_id, payload)))
    }

    /// Writes bytes as they are (see [`Out::Bytes`]).
    pub fn push_bytes(&self, conn: ConnId, bytes: impl Into<Vec<u8>>) -> Result<(), NotConnected> {
        self.control(conn, Control::Send(Out::bytes(bytes)))
    }

    /// Makes `conn` ignore every `Ping` from now on (they are recorded, none is answered) until
    /// [`FakeServer::resume_pings`].
    pub fn stall_pings(&self, conn: ConnId) {
        if let Some(entry) = self.shared.lock().conns.get_mut(&conn) {
            entry.stall_pings = true;
        }
    }

    /// Ends [`FakeServer::stall_pings`].
    pub fn resume_pings(&self, conn: ConnId) {
        if let Some(entry) = self.shared.lock().conns.get_mut(&conn) {
            entry.stall_pings = false;
        }
    }

    /// Closes `conn` without a word, as a server that kicks a client or loses the network does: the client reads
    /// end of stream, and the other connections see a `UserRemove` for it.
    pub fn drop_connection(&self, conn: ConnId) -> Result<(), NotConnected> {
        self.control(conn, Control::Drop)
    }

    /// Answers the next `Authenticate` of any connection with `Reject` and closes that connection.
    pub fn reject_next(&self, reject_type: proto::reject::RejectType, reason: impl Into<String>) {
        let reject = proto::Reject {
            r#type: Some(reject_type as i32),
            reason: Some(reason.into()),
        };
        self.shared.lock().faults.push_back(Fault::Reject(reject));
    }

    /// Lets the next `Authenticate` of any connection hang: the server sends nothing more, ever (the connection
    /// still takes controls).
    pub fn hang_next(&self) {
        self.shared.lock().faults.push_back(Fault::Hang);
    }

    /// Runs `script` on `conn` instead of the model, from the end of the handshake (immediately if the
    /// connection is authenticated), replacing a script that is still running.
    pub fn script(&self, conn: ConnId, script: Script) -> Result<(), NotConnected> {
        self.control(conn, Control::Script(script))
    }

    /// Runs `script` on the next connection that completes its handshake.
    pub fn script_next(&self, script: Script) {
        self.shared.lock().scripts.push_back(script);
    }
}

impl Default for FakeServer {
    fn default() -> Self {
        Self::new()
    }
}
