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

use crate::model::{ChannelRecord, Registered, Registration, UserRecord};
use crate::perms::PermissionPolicy;
use crate::ratelimit::LeakyBucket;
use crate::script::{Out, Script};
use crate::transcript::{Entry, Transcript};
use crate::users::{Ctx, Posted, ServerBan};
use crate::voice::BandwidthRecord;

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
#[expect(clippy::struct_excessive_bools, reason = "a snapshot of the server's per-user flags")]
pub struct UserInfo {
    /// The session id.
    pub session: u32,
    /// The name as the server stores it (trimmed).
    pub name: String,
    /// The channel the user is in.
    pub channel_id: u32,
    /// The connection serving the user, `None` for a user seeded by the builder.
    pub conn: Option<ConnId>,
    /// The registered id (`Some(0)` for `SuperUser`).
    pub user_id: Option<u32>,
    /// The certificate hash the user presented.
    pub certificate: Option<String>,
    /// Muted by an administrator.
    pub mute: bool,
    /// Deafened by an administrator.
    pub deaf: bool,
    /// Suppressed (not allowed to speak in its channel).
    pub suppress: bool,
    /// Muted by itself.
    pub self_mute: bool,
    /// Deafened by itself.
    pub self_deaf: bool,
    /// A priority speaker.
    pub priority_speaker: bool,
    /// Recording.
    pub recording: bool,
    /// The full comment the server stores.
    pub comment: String,
    /// The full texture the server stores.
    pub texture: Vec<u8>,
}

/// One channel of the world, as a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelInfo {
    /// The channel id (0 is the root).
    pub id: u32,
    /// The parent, `None` for the root.
    pub parent: Option<u32>,
    /// The name.
    pub name: String,
    /// Removed when it empties.
    pub temporary: bool,
    /// The position weight.
    pub position: i32,
    /// The user limit, `0` for none.
    pub max_users: u32,
    /// The full description the server stores.
    pub description: String,
    /// The linked channels, in id order.
    pub links: Vec<u32>,
}

/// A registered user, as a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredInfo {
    /// The registered id.
    pub id: u32,
    /// The name as registered.
    pub name: String,
    /// The certificate hash the registration is bound to.
    pub certificate: Option<String>,
    /// The stored comment.
    pub comment: String,
    /// The stored texture.
    pub texture: Vec<u8>,
}

/// `act_as` was given something the model cannot do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActError {
    /// No user has the session.
    NoSuchUser(u32),
    /// The message type is not one the model processes on behalf of a user (`UserState` and `UserRemove` are).
    Unsupported,
}

impl fmt::Display for ActError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchUser(session) => write!(f, "no user has session {session}"),
            Self::Unsupported => f.write_str("the model does not process this message type for a user"),
        }
    }
}

impl Error for ActError {}

/// How the next handshake is spoiled; see [`FakeServer::reject_next`] and [`FakeServer::hang_next`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Fault {
    Reject(proto::Reject),
    Hang,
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
    pub(crate) certificate: Option<String>,
    pub(crate) bucket: LeakyBucket,
    pub(crate) bandwidth: BandwidthRecord,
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
#[expect(clippy::struct_excessive_bools, reason = "independent on/off settings of a server")]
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
    pub(crate) sync_permissions: Option<u64>,
    pub(crate) certificate_required: bool,
    pub(crate) allow_recording: bool,
    pub(crate) message_limit: u32,
    pub(crate) message_burst: u32,
    pub(crate) autoban_attempts: u32,
    pub(crate) autoban_timeframe: Duration,
    pub(crate) autoban_time: Duration,
    pub(crate) autoban_successful: bool,
    pub(crate) stream_capacity: usize,
    /// The frames read from a client that wait for the connection task; `None` is unbounded.
    pub(crate) inbound_frames: Option<usize>,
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
    pub(crate) registered: BTreeMap<u32, Registered>,
    pub(crate) policy: PermissionPolicy,
    /// `assumedDBState == ReadOnly`: the database filter of `Server::message` is on.
    pub(crate) read_only: bool,
    /// Posted effects wait for the next pong of the connection whose frame posted them.
    pub(crate) async_effects: bool,
    pub(crate) posted: VecDeque<Posted>,
    pub(crate) hooks: Vec<Hook>,
    pub(crate) server_bans: Vec<ServerBan>,
}

/// An action to run before a connection processes a given frame.
pub(crate) struct Hook {
    pub(crate) conn: ConnId,
    pub(crate) index: usize,
    pub(crate) action: Box<dyn FnOnce(&FakeServer) + Send>,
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
    registered: BTreeMap<u32, Registered>,
    policy: PermissionPolicy,
    read_only: bool,
    async_effects: bool,
}

impl Default for FakeServerBuilder {
    fn default() -> Self {
        let mut channels = BTreeMap::new();
        channels.insert(0, ChannelRecord::new(None, "Root"));
        Self {
            config: Config {
                version: (1, 5, 735),
                release: "fake-murmur".to_owned(),
                welcome_text: String::new(),
                max_bandwidth: 558_000,
                max_users: 100,
                allow_html: true,
                message_length: 5000,
                image_message_length: 131_072,
                server_password: None,
                sync_permissions: None,
                certificate_required: false,
                allow_recording: true,
                message_limit: 1,
                message_burst: 5,
                autoban_attempts: 10,
                autoban_timeframe: Duration::from_mins(2),
                autoban_time: Duration::from_mins(5),
                autoban_successful: true,
                stream_capacity: 1 << 20,
                inbound_frames: None,
            },
            channels,
            users: BTreeMap::new(),
            // `SuperUser` is a row of the user table from the start, without a password until the builder sets
            // one (`Server::authenticate` then never lets it in).
            registered: BTreeMap::from([(
                0,
                Registered {
                    id: 0,
                    name: "SuperUser".to_owned(),
                    password: None,
                    certificate: None,
                    comment: String::new(),
                    texture: Vec::new(),
                },
            )]),
            policy: PermissionPolicy::default(),
            read_only: false,
            async_effects: true,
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

    /// `ServerSync.max_bandwidth` in bits per second (default 558 000, Murmur's own).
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

    /// The permission bits `ServerSync` reports to a regular user. By default they are what the permission
    /// policy grants in the root channel (with the default policy: Traverse, Enter, Speak, Whisper and
    /// `TextMessage`); `SuperUser` always gets every bit.
    #[must_use]
    pub fn sync_permissions(mut self, permissions: u64) -> Self {
        self.config.sync_permissions = Some(permissions);
        self
    }

    /// The permission policy (default: Murmur's default root ACL for everybody); see [`PermissionPolicy`].
    #[must_use]
    pub fn permission_policy(mut self, policy: PermissionPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// The password `SuperUser` authenticates with. Without one `SuperUser` cannot log in: Murmur refuses a
    /// registered user without a password hash that sends a password, and forces `SuperUser` to use one
    /// (`Server::authenticate`, `Server.cpp:2776-2784`).
    #[must_use]
    pub fn superuser_password(mut self, password: impl Into<String>) -> Self {
        if let Some(row) = self.registered.get_mut(&0) {
            row.password = Some(password.into());
        }
        self
    }

    /// Registers a user (a row of Murmur's user table). Id 0 is `SuperUser`'s and is ignored here.
    #[must_use]
    pub fn register(mut self, registration: Registration) -> Self {
        if registration.id != 0 {
            self.registered.insert(
                registration.id,
                Registered {
                    id: registration.id,
                    name: registration.name,
                    password: registration.password,
                    certificate: registration.certificate,
                    comment: String::new(),
                    texture: Vec::new(),
                },
            );
        }
        self
    }

    /// Whether a connection without a certificate is rejected with `NoCertificate` (Murmur's `certrequired`,
    /// default false; `SuperUser` is exempt, `Messages.cpp:283-287`).
    #[must_use]
    pub fn certificate_required(mut self, required: bool) -> Self {
        self.config.certificate_required = required;
        self
    }

    /// Whether recording is allowed (`ServerConfig.recording_allowed`, default true). A client that starts
    /// recording on a server that forbids it is removed (`Messages.cpp:1085-1093`).
    #[must_use]
    pub fn allow_recording(mut self, allowed: bool) -> Self {
        self.config.allow_recording = allowed;
        self
    }

    /// The message limiter of each connection: `rate` tokens per second and a `burst` (Murmur's `messagelimit` and
    /// `messageburst`, defaults 1 and 5, `Meta.cpp:148-149`; not announced to clients).
    #[must_use]
    pub fn message_limit(mut self, rate: u32, burst: u32) -> Self {
        self.config.message_limit = rate;
        self.config.message_burst = burst;
        self
    }

    /// Starts with the database read-only: it drops everything but `Ping`, `TextMessage`, `RequestBlob` and a few
    /// other messages, and rejects every `Authenticate` with `NoNewConnections` (`Server.cpp:1817-1857`), so a
    /// bot cannot connect to such a server. Use [`FakeServer::set_read_only`] to flip the flag while it is
    /// connected.
    #[must_use]
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Whether effects Murmur posts to its event loop arrive after the next pong of the connection whose frame
    /// posted them (the default, as on the server) instead of right after the frame; see
    /// [`FakeServer::async_effects`].
    #[must_use]
    pub fn async_effects(mut self, asynchronous: bool) -> Self {
        self.async_effects = asynchronous;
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

    /// Bounds to `frames` (at least 1) the frames read from a client that wait for the connection task, which does not
    /// read while a script sleeps. The default is unbounded, so that the fake never pushes back on a client. With a
    /// bound, a sleeping script lets the queue and then the duplex stream (see
    /// [`FakeServerBuilder::stream_capacity`]) fill, and the client's writes block, as on a socket whose peer does
    /// not read.
    #[must_use]
    pub fn inbound_frames(mut self, frames: usize) -> Self {
        self.config.inbound_frames = Some(frames);
        self
    }

    /// Adds a channel below `parent`, which has to be channel 0 (the root, which exists) or another channel of
    /// the builder; a channel whose parent is missing is never announced. An existing id is replaced; id 0 is the
    /// root and the call is ignored.
    #[must_use]
    pub fn channel(mut self, id: u32, parent: u32, name: impl Into<String>) -> Self {
        if id != 0 {
            self.channels.insert(id, ChannelRecord::new(Some(parent), name));
        }
        self
    }

    /// Marks a channel of the builder as temporary (removed when it empties).
    #[must_use]
    pub fn temporary(mut self, id: u32) -> Self {
        if let Some(channel) = self.channels.get_mut(&id) {
            channel.temporary = true;
        }
        self
    }

    /// Names a channel of the builder with bytes that need not be valid UTF-8. The handshake burst carries them
    /// verbatim, as a server that forwards an unchecked name would; the model keeps the repaired text (invalid
    /// sequences become U+FFFD, as librumble's decoding reads them).
    #[must_use]
    pub fn channel_name_bytes(mut self, id: u32, name: &[u8]) -> Self {
        if let Some(channel) = self.channels.get_mut(&id) {
            channel.name = String::from_utf8_lossy(name).into_owned();
            channel.raw_name = Some(name.to_vec());
        }
        self
    }

    /// Limits the users of a channel of the builder (`0` is unlimited).
    #[must_use]
    pub fn channel_max_users(mut self, id: u32, max_users: u32) -> Self {
        if let Some(channel) = self.channels.get_mut(&id) {
            channel.max_users = max_users;
        }
        self
    }

    /// Sets the description of a channel of the builder; one of 128 units or more is announced as a hash.
    #[must_use]
    pub fn channel_description(mut self, id: u32, description: &str) -> Self {
        if let Some(channel) = self.channels.get_mut(&id) {
            channel.set_description(description);
        }
        self
    }

    /// Adds a user that has no connection (a client the scenario does not drive). Sessions of connections start
    /// above the highest seeded session.
    #[must_use]
    pub fn user(mut self, session: u32, name: impl Into<String>, channel_id: u32) -> Self {
        self.users.insert(session, UserRecord::new(name, channel_id, None));
        self
    }

    /// Gives a user of the builder a comment (one of 128 units or more is announced as a hash).
    #[must_use]
    pub fn user_comment(mut self, session: u32, comment: &str) -> Self {
        if let Some(user) = self.users.get_mut(&session) {
            user.set_comment(comment);
        }
        self
    }

    /// Gives a user of the builder a texture (one of 128 bytes or more is announced as a hash).
    #[must_use]
    pub fn user_texture(mut self, session: u32, texture: &[u8]) -> Self {
        if let Some(user) = self.users.get_mut(&session) {
            user.set_texture(texture);
        }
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
            registered: self.registered,
            policy: self.policy,
            read_only: self.read_only,
            async_effects: self.async_effects,
            posted: VecDeque::new(),
            hooks: Vec::new(),
            server_bans: Vec::new(),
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

    /// Accepts a connection from [`DEFAULT_ADDRESS`] whose client presents the certificate with this hash (an
    /// opaque lower-case string, Murmur's SHA-1 hex digest of the certificate); see
    /// [`FakeServer::connect_from`].
    pub fn connect_with_certificate(&self, certificate: &str) -> (ConnId, DuplexStream) {
        self.accept(DEFAULT_ADDRESS, Some(certificate))
    }

    /// [`FakeServer::connect_from`] with a certificate; see [`FakeServer::connect_with_certificate`].
    pub fn connect_from_with_certificate(&self, address: &str, certificate: &str) -> (ConnId, DuplexStream) {
        self.accept(address, Some(certificate))
    }

    /// Accepts a connection from `address` (an opaque host label: it keys the autoban and the same-address rule
    /// for a user name in use) and returns its id and the client end of the stream.
    ///
    /// The server end is served by a spawned task, so this has to run inside a tokio runtime. A host under an
    /// autoban gets a stream that ends at once.
    pub fn connect_from(&self, address: &str) -> (ConnId, DuplexStream) {
        self.accept(address, None)
    }

    fn accept(&self, address: &str, certificate: Option<&str>) -> (ConnId, DuplexStream) {
        let address = address.to_ascii_lowercase();
        let mut state = self.shared.lock();
        let id = ConnId(state.next_conn);
        state.next_conn += 1;
        let (client, server) = tokio::io::duplex(state.config.stream_capacity);
        // Unbounded on purpose: the model is mutated under a synchronous lock and must never wait for a connection, and a
        // `try_send` that fails would silently drop a message the model owes the client (Murmur queues its writes to a
        // client without a bound of its own, in the socket buffer). A test bounds what it sends.
        let (control, inbox) = mpsc::unbounded_channel();
        let now = Instant::now();
        // The autoban counts the attempt first (`Server::newClient`, `Server.cpp:1432-1439`), then the server's
        // bans of an address are checked (`:1454-1462`).
        let banned = state.refuse_for_ban(&address, now)
            || state
                .server_bans
                .iter()
                .any(|ban| ban.address.as_deref() == Some(address.as_str()));
        let bucket = LeakyBucket::new(state.config.message_limit, state.config.message_burst, now);
        state.conns.insert(
            id,
            ConnEntry {
                address,
                certificate: certificate.map(str::to_ascii_lowercase),
                bucket,
                bandwidth: BandwidthRecord::new(now),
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
                user_id: user.user_id,
                certificate: user.certificate.clone(),
                mute: user.mute,
                deaf: user.deaf,
                suppress: user.suppress,
                self_mute: user.self_mute,
                self_deaf: user.self_deaf,
                priority_speaker: user.priority_speaker,
                recording: user.recording,
                comment: user.comment.clone(),
                texture: user.texture.clone(),
            })
            .collect()
    }

    /// The channels of the world, ordered by id.
    #[must_use]
    pub fn channels(&self) -> Vec<ChannelInfo> {
        self.shared
            .lock()
            .channels
            .iter()
            .map(|(id, channel)| ChannelInfo {
                id: *id,
                parent: channel.parent,
                name: channel.name.clone(),
                temporary: channel.temporary,
                position: channel.position,
                max_users: channel.max_users,
                description: channel.description.clone(),
                links: channel.links.iter().copied().collect(),
            })
            .collect()
    }

    /// The registered users, `SuperUser` (id 0) first, ordered by id.
    #[must_use]
    pub fn registered_users(&self) -> Vec<RegisteredInfo> {
        self.shared
            .lock()
            .registered
            .values()
            .map(|row| RegisteredInfo {
                id: row.id,
                name: row.name.clone(),
                certificate: row.certificate.clone(),
                comment: row.comment.clone(),
                texture: row.texture.clone(),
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

impl FakeServer {
    /// Whether effects Murmur posts to its event loop (the socket close after a kick, which removes the user and
    /// broadcasts the actor-less `UserRemove`; the removal of an emptied temporary channel) arrive after the next
    /// pong of the connection whose frame posted them, as when the command and its barrier reach Murmur in one
    /// read, which is what the server does (the recorded transcripts have them after the command's barrier). With
    /// `false` they run right after the frame, inside the window of the command.
    ///
    /// An effect caused by a connection that closes runs at once. [`FakeServer::flush_effects`] runs what is
    /// queued when no pong is coming.
    pub fn async_effects(&self, asynchronous: bool) {
        self.shared.lock().async_effects = asynchronous;
    }

    /// Runs every queued effect now (see [`FakeServer::async_effects`]).
    pub fn flush_effects(&self) {
        crate::users::run_posted(&mut self.shared.lock(), None);
    }

    /// Changes the text limits the server enforces (see [`FakeServerBuilder::text_limits`]) without telling the
    /// clients: a client that learned the old limits from its `ServerConfig` keeps applying them, so this is how a
    /// test gets a message over the server's limit onto the wire.
    pub fn set_text_limits(&self, allow_html: bool, message_length: u32, image_message_length: u32) {
        let mut state = self.shared.lock();
        state.config.allow_html = allow_html;
        state.config.message_length = message_length;
        state.config.image_message_length = image_message_length;
    }

    /// Switches the database filter of `Server::message` (`Server.cpp:1817-1857`) on or off while connections are
    /// open: with it on, a user's `UserState`, `UserRemove`, `ChannelState` and `ChannelRemove` are dropped
    /// without an answer, while `Ping`, `TextMessage`, `RequestBlob`, `Version` and the other messages that cannot
    /// write pass.
    pub fn set_read_only(&self, read_only: bool) {
        self.shared.lock().read_only = read_only;
    }

    /// Runs `action` just before connection `conn` processes the frame at `index` in [`FakeServer::received`]
    /// (counting from 0 at the first frame the server reads, the `Version` of the handshake), and writes what it
    /// caused to `conn` first. Use it to put another client's action between two frames of the bot: an
    /// `act_as` call inside `action` is processed after the frame before and before the frame at `index`.
    pub fn before_frame(&self, conn: ConnId, index: usize, action: impl FnOnce(&FakeServer) + Send + 'static) {
        self.shared.lock().hooks.push(Hook {
            conn,
            index,
            action: Box::new(action),
        });
    }

    /// Processes `message` as if the user with `session` had sent it, right now: the model runs, the replies go
    /// to the connections they belong to. It works for a user without a connection (one seeded by the builder) as
    /// the other client of a scenario. `UserState` and `UserRemove` are modelled for users; the rate limiter does
    /// not apply to a user without a connection.
    pub fn act_as(&self, session: u32, message: Message) -> Result<(), ActError> {
        let mut state = self.shared.lock();
        let Some(owner) = state.users.get(&session).map(|user| user.conn) else {
            return Err(ActError::NoSuchUser(session));
        };
        let mut ctx = Ctx::default();
        match message {
            Message::UserState(msg) => {
                crate::users::handle_user_state(&mut state, &mut ctx, session, msg, Instant::now());
            }
            Message::UserRemove(msg) => crate::users::handle_user_remove(&mut state, &mut ctx, session, msg),
            _ => return Err(ActError::Unsupported),
        }
        crate::users::finish(&mut state, ctx, owner);
        Ok(())
    }

    pub(crate) fn from_shared(shared: Arc<Shared>) -> Self {
        Self { shared }
    }
}

impl Default for FakeServer {
    fn default() -> Self {
        Self::new()
    }
}
