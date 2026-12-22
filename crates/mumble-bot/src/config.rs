//! Bot configuration: [`BotConfig`] and its sub-configurations.
//!
//! Every configuration struct is `#[non_exhaustive]`: build it with `new`/`Default` and the `with_*` methods, or
//! assign to the public fields of a built value. [`BotConfig::validate`] checks the whole configuration and is what
//! `Bot::spawn` runs before it starts anything.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use thiserror::Error;

use mumble_client::backoff::Backoff;
use mumble_client::tcp::FrameLimit;

use crate::budget::ConnectionBudget;
use crate::identity::Identity;
use crate::secret::Secret;
use crate::trust::{ServerTrust, TrustError};

/// The user name of the server's built-in administrator account.
///
/// Murmur neither relays nor loops back the voice of a connection authenticated as this user, so a bot must never
/// connect as it.
const SUPERUSER_NAME: &str = "SuperUser";

/// Why a configuration, or the environment a bot is spawned in, is unusable.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// `Bot::spawn` was called outside a tokio runtime.
    #[error("no tokio runtime is running")]
    NoRuntime,
    /// The host is empty or is neither a DNS name nor an IP address.
    #[error("invalid server host {0:?}")]
    InvalidHost(String),
    /// The server port is zero.
    #[error("the server port must not be zero")]
    InvalidPort,
    /// The user name is empty.
    #[error("the user name must not be empty")]
    EmptyUsername,
    /// The user name is the server's administrator account, which cannot transmit voice.
    #[error("the bot must not connect as `SuperUser`: Murmur does not relay its voice")]
    SuperUserUsername,
    /// A duration is zero or inconsistent; the value names the setting.
    #[error("invalid timeout or delay `{0}`")]
    InvalidTimeout(&'static str),
    /// A limit or capacity is out of range; the value names the setting.
    #[error("invalid limit `{0}`")]
    InvalidLimit(&'static str),
    /// The server trust configuration is unusable.
    #[error("invalid server trust configuration: {0}")]
    Trust(#[from] TrustError),
    /// `limits.frame_limit_bytes` is outside [`FRAME_LIMIT_MIN`]..=[`FRAME_LIMIT_MAX`].
    #[error("limits.frame_limit_bytes must be between {FRAME_LIMIT_MIN} and {FRAME_LIMIT_MAX} bytes, not {bytes}")]
    FrameLimit {
        /// The value that was configured.
        bytes: u32,
    },
}

/// The smallest accepted [`ResourceLimits::frame_limit_bytes`]: the floor of the Mumble client library (64 KiB).
pub const FRAME_LIMIT_MIN: u32 = FrameLimit::MIN.max_payload_len();

/// The largest accepted [`ResourceLimits::frame_limit_bytes`]: the largest payload of the Mumble protocol (0x7fffff
/// bytes), the size at which every frame a server can send fits.
pub const FRAME_LIMIT_MAX: u32 = FrameLimit::PROTOCOL_MAX.max_payload_len();

/// The host and port of a Mumble server.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerAddress {
    /// DNS name or IP address, also used as the TLS server name.
    pub host: String,
    /// TCP (and UDP) port; the Mumble default is 64738.
    pub port: u16,
}

impl ServerAddress {
    /// An address of `host` and `port`; validated by [`BotConfig::validate`].
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
        }
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if ServerName::try_from(self.host.as_str()).is_err() {
            return Err(ConfigError::InvalidHost(self.host.clone()));
        }
        if self.port == 0 {
            return Err(ConfigError::InvalidPort);
        }
        Ok(())
    }
}

/// How many audio channels the bot encodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum AudioChannels {
    /// One channel.
    Mono,
    /// Two interleaved channels (the default, as Mello's clients).
    #[default]
    Stereo,
}

/// Which transport carries voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum UdpMode {
    /// UDP from the start, with a fallback to the TCP tunnel when UDP fails (the default).
    ///
    /// The rule is the official client's, as librumble implements it (`mumble_client::transport::TransportPolicy`,
    /// ADR-0052):
    ///
    /// - A connection starts on UDP, unless the bot's in-memory mark says UDP never worked on an earlier connection
    ///   (never persisted).
    /// - The bot sends a UDP ping with every keep-alive, also while on the tunnel, and reads the counters at the
    ///   keep-alive pongs: the server's count of the bot's datagrams that decrypted, and its own count of the server's.
    /// - Voice falls back to the tunnel when a direction has not risen for more than 20 s, with at least four UDP pings
    ///   attempted since. With the default ping interval (5 s) that is about 20 s into a path that is broken from the
    ///   start, and 15 to 30 s after a path breaks mid-connection; that much voice can be lost.
    /// - It returns to UDP once at least four datagrams got through each way since the fallback, 15 to 25 s after the
    ///   server decrypts the bot's datagrams again. A server may take longer to resume after a break (Murmur 1.5.939
    ///   answered no UDP ping for about 20 s after the heal in two runs, so there the return came about 30 s after the
    ///   heal). A path whose round trip is longer than the ping interval still returns.
    /// - A server is marked only when a direction never worked in a connection. A break after UDP worked both ways
    ///   does not mark it, and a return clears the mark.
    /// - A stall of the bot (a suspended machine, a stopped runtime) is not a loss. The thresholds do not scale with
    ///   `Timeouts::ping_interval`; with no keep-alive tick there is no fallback.
    ///
    /// The bot sends no ping through the tunnel, as the official client does not. With a one-way loss (UDP works from
    /// the bot to the server but not back) Murmur keeps sending voice to the dead UDP path until the bot sends a
    /// tunnelled message: a bot that plays moves its incoming voice to TCP with its first frame, but a bot that only
    /// listens ([`VoiceReceive::Raw`] and no playback) receives nothing until it does.
    ///
    /// A transport without a server address (an in-memory connector) has no UDP path.
    #[default]
    Auto,
    /// Always the TCP tunnel: no UDP socket and no UDP ping.
    TunnelOnly,
}

/// Whether voice from other users is received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum VoiceReceive {
    /// Incoming audio is discarded (the default).
    #[default]
    Off,
    /// Incoming audio from sessions in the state cache is forwarded as raw Opus packets, fetched with
    /// [`Bot::voice_packets`](crate::bot::Bot::voice_packets); nothing is decoded.
    ///
    /// Needs voice on the connection (a usable `CryptSetup` and a server of Mumble 1.5 or later); without it no
    /// packet arrives.
    Raw,
}

/// Voice settings of a bot.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VoiceConfig {
    /// Channels encoded; fixed per connection.
    pub channels: AudioChannels,
    /// Requested total bandwidth in bits per second, capped by the server's maximum (default 72 000).
    pub bandwidth: u32,
    /// Voice transport policy.
    pub udp: UdpMode,
    /// Voice receive mode.
    pub receive: VoiceReceive,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            channels: AudioChannels::default(),
            bandwidth: 72_000,
            udp: UdpMode::default(),
            receive: VoiceReceive::default(),
        }
    }
}

/// What to do when the server rejects the bot's credentials or configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum RejectPolicy {
    /// Retry configuration rejects (wrong password, invalid user name, missing certificate, wrong version) at the
    /// maximum delay straight away; transient rejects use the normal backoff (the default).
    #[default]
    SlowRetry,
    /// Retry every reject with the normal backoff.
    Retry,
    /// End the bot on a configuration reject.
    Stop,
}

/// Reconnection of a bot.
///
/// A retry delay is drawn between half and all of `min(initial_delay × 2ⁿ, max_delay)`. A delay of 30 years or more is
/// waited as about 30 years, so a `max_delay` of `Duration::MAX` means in practice no further attempt until the bot is
/// shut down; a `reset_after` of `Duration::MAX` never resets the delays.
///
/// A server certificate refused by the trust configuration ([`crate::trust`]) ends the bot whatever this policy says:
/// the event is `ConnectFailed` with `retry_in: None` and the status becomes `Stopped`, because another attempt
/// would spend a connection of the budget on the same refusal and a person must look at the certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReconnectPolicy {
    /// Whether the bot reconnects after losing a connection (default `true`).
    pub enabled: bool,
    /// The first retry delay (default 1 s); it doubles up to `max_delay`.
    pub initial_delay: Duration,
    /// The largest retry delay (default 60 s).
    pub max_delay: Duration,
    /// How long a connection must stay up for the delay to reset (default 60 s).
    pub reset_after: Duration,
    /// Handling of rejected connections.
    pub on_reject: RejectPolicy,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            initial_delay: Duration::from_secs(1),
            max_delay: Duration::from_mins(1),
            reset_after: Duration::from_mins(1),
            on_reject: RejectPolicy::default(),
        }
    }
}

/// The client-side limiter for the commands the server rate-limits.
///
/// The defaults are Murmur's (`messagelimit` 1 per second, `messageburst` 5); the server does not announce them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RateLimitConfig {
    /// Whether limited commands are paced (default `true`).
    pub enabled: bool,
    /// Sustained messages per second (default 1).
    pub messages_per_second: u32,
    /// Burst size (default 5).
    pub burst: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            messages_per_second: 1,
            burst: 5,
        }
    }
}

/// Timeouts and intervals of a connection, aligned with the official client.
///
/// A duration of 30 years or more, `Duration::MAX` included, means "no limit" for every setting.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Timeouts {
    /// TCP connect plus TLS handshake, per resolved address (default 30 s).
    pub connect: Duration,
    /// Interval of keep-alive pings (default 5 s). The Mumble handshake is bounded by
    /// `ping_interval × (max_in_flight_pings + 1)`, with 4 in place of `max_in_flight_pings` when the check is
    /// disabled.
    pub ping_interval: Duration,
    /// Unanswered keep-alive pings that end the connection (default 4); 0 disables the check.
    pub max_in_flight_pings: u32,
    /// How long `shutdown` lets in-flight commands finish (default 2 s). The closing steps that follow (the
    /// terminator of a playback in progress, the clean close of the connection) share one more wait of this length,
    /// so a shutdown takes twice this at most.
    pub shutdown_drain: Duration,
}

impl Timeouts {
    /// librumble's time rules for these settings; its overall deadline is left unset.
    pub(crate) fn to_link(&self) -> mumble_client::connect::Timeouts {
        mumble_client::connect::Timeouts::default()
            .with_connect(self.connect)
            .with_ping_interval(self.ping_interval)
            .with_max_in_flight_pings(self.max_in_flight_pings)
    }
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(30),
            ping_interval: Duration::from_secs(5),
            max_in_flight_pings: 4,
            shutdown_drain: Duration::from_secs(2),
        }
    }
}

/// Bounds on memory and queues of one bot.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResourceLimits {
    /// The floor of the incoming frame limit in bytes, used until the server announces its text limits (default
    /// 2 MiB). [`BotConfig::validate`] refuses a value outside [`FRAME_LIMIT_MIN`]..=[`FRAME_LIMIT_MAX`].
    pub frame_limit_bytes: u32,
    /// Users kept in the state cache (default 65 536). The handshake refuses a server that announces more distinct
    /// users before its sync ([`ProtocolError::TooManyUsers`](crate::error::ProtocolError::TooManyUsers)).
    pub max_users: usize,
    /// Channels kept in the state cache (default 65 536). The handshake refuses a server that announces more distinct
    /// channels before its sync ([`ProtocolError::TooManyChannels`](crate::error::ProtocolError::TooManyChannels)); a
    /// second `ChannelState` for a linked channel does not count again.
    pub max_channels: usize,
    /// Bytes of blobs kept in memory (default 8 MiB); 0 disables the in-memory cache.
    pub blob_cache_bytes: usize,
    /// Bytes the on-disk blob cache may take in the directory of this bot's server (default 256 MiB); `None` leaves
    /// it unbounded. When the blob files pass the cap the oldest are removed (the least recently read or written
    /// first) until they take 90 % of it. Server directories next to it (a marker and a name made by the bot) that no
    /// bot has used for 30 days are removed too. The bound is therefore per server directory: the total on disk is the cap times the servers used in the
    /// last 30 days. Has no effect without [`BotConfig::blob_dir`].
    pub blob_disk_bytes: Option<u64>,
    /// Capacity of the event broadcast channel (default 1024).
    pub event_capacity: usize,
    /// Capacity of the request channel from `Bot` handles to the actor (default 256).
    pub request_queue: usize,
    /// Capacity of each writer lane (default 256).
    pub lane_capacity: usize,
    /// Commands in flight at once (default 32). The rate-limited lane is written first, and while it holds commands
    /// the other lane leaves free as many slots as the limited lane can use at once (its commands, at most the
    /// burst and at most all but one slot), so that blob requests cannot delay texts and the bot's own moves for
    /// longer than the answers of one window.
    pub max_in_flight: usize,
    /// Bytes of incoming messages queued for the actor (default 16 MiB). It also bounds the estimated memory of the
    /// state the server sends before its sync ([`ProtocolError::TooMuchState`](crate::error::ProtocolError::TooMuchState)).
    pub inbound_bytes: usize,
    /// Capacity of the queue of raw voice packets, and of the queue that carries tunnelled packets to the voice
    /// task, with [`VoiceReceive::Raw`] (default 256). A packet that finds a queue full is dropped and counted.
    pub voice_packet_queue: usize,
}

/// The largest `event_capacity`, `request_queue` and `lane_capacity` accepted: far above any useful size, and
/// below what makes `tokio`'s channel constructors panic or allocate gigabytes.
pub const MAX_QUEUE_CAPACITY: usize = 1 << 20;

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            // 2 MiB lies inside the accepted range, so the fallback is never taken.
            frame_limit_bytes: 2 * 1024 * 1024,
            max_users: 65_536,
            max_channels: 65_536,
            blob_cache_bytes: 8 * 1024 * 1024,
            blob_disk_bytes: Some(256 * 1024 * 1024),
            event_capacity: 1024,
            request_queue: 256,
            lane_capacity: 256,
            max_in_flight: 32,
            inbound_bytes: 16 * 1024 * 1024,
            voice_packet_queue: 256,
        }
    }
}

/// The configuration of one bot.
///
/// `Debug` never prints the password, the access tokens or the identity.
#[derive(Clone)]
#[non_exhaustive]
pub struct BotConfig {
    /// The server to connect to.
    pub server: ServerAddress,
    /// The user name; must not be `SuperUser`.
    pub username: String,
    /// The server or user password.
    pub password: Option<Secret>,
    /// Access tokens sent in the handshake.
    pub access_tokens: Vec<Secret>,
    /// The TLS client identity that makes the bot a registered user.
    pub identity: Option<Identity>,
    /// The client release string sent in the `Version` message (default `mumble-bot`).
    pub release: String,
    /// A label for logs and spans; defaults to the user name. Never put secrets in it.
    pub label: String,
    /// Voice settings.
    pub voice: VoiceConfig,
    /// Reconnection settings.
    pub reconnect: ReconnectPolicy,
    /// Client-side command rate limiting.
    pub rate_limit: RateLimitConfig,
    /// Timeouts and intervals.
    pub timeouts: Timeouts,
    /// Memory and queue bounds.
    pub limits: ResourceLimits,
    /// The budget every connection attempt of this bot is charged to; the default is the process-wide budget, shared
    /// with every other bot that uses it.
    pub connection_budget: Arc<ConnectionBudget>,
    /// Directory of the on-disk blob cache; `None` keeps blobs in memory only.
    ///
    /// The directory belongs to the bot: it holds one subdirectory per server, and a bot with a disk bound
    /// ([`ResourceLimits::blob_disk_bytes`]) removes the subdirectories of servers that have a `.last-used` marker, a
    /// name made by the bot and no use for 30 days. Anything else in it is left alone, but point it at a directory
    /// of its own, never at a shared one.
    pub blob_dir: Option<PathBuf>,
    /// How the server certificate is checked; `None`: every certificate is accepted and reported as
    /// [`TrustBasis::NotChecked`](crate::trust::TrustBasis::NotChecked).
    ///
    /// Applied only by connectors built with [`TcpTlsConnector::from_config`](crate::connect::TcpTlsConnector::from_config)
    /// (what `Bot::spawn` and `Bot::connect` use). A connector passed to `Bot::spawn_with` or `Bot::connect_with`
    /// applies its own trust, and this field is ignored.
    pub trust: Option<ServerTrust>,
}

impl BotConfig {
    /// A configuration for `username` on `host:port` with every other setting at its default.
    pub fn new(host: impl Into<String>, port: u16, username: impl Into<String>) -> Self {
        let username = username.into();
        Self {
            server: ServerAddress::new(host, port),
            label: username.clone(),
            username,
            password: None,
            access_tokens: Vec::new(),
            identity: None,
            release: "mumble-bot".to_owned(),
            voice: VoiceConfig::default(),
            reconnect: ReconnectPolicy::default(),
            rate_limit: RateLimitConfig::default(),
            timeouts: Timeouts::default(),
            limits: ResourceLimits::default(),
            connection_budget: ConnectionBudget::process_default(),
            blob_dir: None,
            trust: None,
        }
    }

    /// Sets the password.
    #[must_use]
    pub fn with_password(mut self, password: impl Into<Secret>) -> Self {
        self.password = Some(password.into());
        self
    }

    /// Sets the access tokens.
    #[must_use]
    pub fn with_access_tokens(mut self, tokens: Vec<Secret>) -> Self {
        self.access_tokens = tokens;
        self
    }

    /// Sets the TLS client identity.
    #[must_use]
    pub fn with_identity(mut self, identity: Identity) -> Self {
        self.identity = Some(identity);
        self
    }

    /// Sets how the server certificate is checked (see [`crate::trust`]).
    #[must_use]
    pub fn with_trust(mut self, trust: ServerTrust) -> Self {
        self.trust = Some(trust);
        self
    }

    /// Sets the client release string.
    #[must_use]
    pub fn with_release(mut self, release: impl Into<String>) -> Self {
        self.release = release.into();
        self
    }

    /// Sets the log label.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// Sets the voice settings.
    #[must_use]
    pub fn with_voice(mut self, voice: VoiceConfig) -> Self {
        self.voice = voice;
        self
    }

    /// Sets the reconnection policy.
    #[must_use]
    pub fn with_reconnect(mut self, reconnect: ReconnectPolicy) -> Self {
        self.reconnect = reconnect;
        self
    }

    /// Sets the rate limiter settings.
    #[must_use]
    pub fn with_rate_limit(mut self, rate_limit: RateLimitConfig) -> Self {
        self.rate_limit = rate_limit;
        self
    }

    /// Sets the timeouts.
    #[must_use]
    pub fn with_timeouts(mut self, timeouts: Timeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    /// Sets the resource limits.
    #[must_use]
    pub fn with_limits(mut self, limits: ResourceLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Sets the connection-attempt budget.
    #[must_use]
    pub fn with_connection_budget(mut self, budget: Arc<ConnectionBudget>) -> Self {
        self.connection_budget = budget;
        self
    }

    /// Sets the directory of the on-disk blob cache.
    #[must_use]
    pub fn with_blob_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.blob_dir = Some(dir.into());
        self
    }

    /// Checks the whole configuration and reports the first problem.
    ///
    /// # Errors
    ///
    /// [`ConfigError::InvalidHost`] and [`ConfigError::InvalidPort`] for the server address,
    /// [`ConfigError::EmptyUsername`] and [`ConfigError::SuperUserUsername`] for the user name,
    /// [`ConfigError::InvalidTimeout`] for a zero or inconsistent duration and [`ConfigError::InvalidLimit`] for a
    /// zero capacity or rate; the payload names the setting. [`ConfigError::Trust`] when the trust roots hold no
    /// anchor.
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.server.validate()?;
        let username = self.username.trim();
        if username.is_empty() {
            return Err(ConfigError::EmptyUsername);
        }
        if username.eq_ignore_ascii_case(SUPERUSER_NAME) {
            return Err(ConfigError::SuperUserUsername);
        }
        self.timeouts.validate()?;
        self.reconnect.validate()?;
        self.rate_limit.validate()?;
        self.limits.validate()?;
        if self.voice.bandwidth == 0 {
            return Err(ConfigError::InvalidLimit("voice.bandwidth"));
        }
        if let Some(trust) = &self.trust {
            trust.validate()?;
        }
        Ok(())
    }
}

impl fmt::Debug for BotConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BotConfig")
            .field("server", &self.server)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field(
                "access_tokens",
                &format_args!("<{} redacted>", self.access_tokens.len()),
            )
            .field("identity", &self.identity)
            .field("release", &self.release)
            .field("label", &self.label)
            .field("voice", &self.voice)
            .field("reconnect", &self.reconnect)
            .field("rate_limit", &self.rate_limit)
            .field("timeouts", &self.timeouts)
            .field("limits", &self.limits)
            .field("connection_budget", &self.connection_budget)
            .field("blob_dir", &self.blob_dir)
            .field("trust", &self.trust)
            .finish()
    }
}

impl Timeouts {
    fn validate(&self) -> Result<(), ConfigError> {
        if self.connect.is_zero() {
            return Err(ConfigError::InvalidTimeout("timeouts.connect"));
        }
        if self.ping_interval.is_zero() {
            return Err(ConfigError::InvalidTimeout("timeouts.ping_interval"));
        }
        Ok(())
    }
}

impl ReconnectPolicy {
    /// The delays of this policy, starting at the first.
    pub(crate) fn backoff(&self) -> Backoff {
        Backoff::new(self.initial_delay, self.max_delay).with_reset_after(self.reset_after)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.initial_delay.is_zero() {
            return Err(ConfigError::InvalidTimeout("reconnect.initial_delay"));
        }
        if self.max_delay < self.initial_delay {
            return Err(ConfigError::InvalidTimeout("reconnect.max_delay"));
        }
        Ok(())
    }
}

impl RateLimitConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        if !self.enabled {
            return Ok(());
        }
        if self.messages_per_second == 0 {
            return Err(ConfigError::InvalidLimit("rate_limit.messages_per_second"));
        }
        if self.burst == 0 {
            return Err(ConfigError::InvalidLimit("rate_limit.burst"));
        }
        Ok(())
    }
}

impl ResourceLimits {
    /// The floor of the incoming frame limit as the library's type.
    ///
    /// [`BotConfig::validate`] has accepted the value before a bot starts, so the fallback is never taken; it is the
    /// largest limit, which cannot refuse a frame the protocol allows.
    pub(crate) fn frame_limit(&self) -> FrameLimit {
        FrameLimit::new(self.frame_limit_bytes).unwrap_or(FrameLimit::PROTOCOL_MAX)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if !(FRAME_LIMIT_MIN..=FRAME_LIMIT_MAX).contains(&self.frame_limit_bytes) {
            return Err(ConfigError::FrameLimit {
                bytes: self.frame_limit_bytes,
            });
        }
        let positive = [
            ("limits.max_users", self.max_users),
            ("limits.max_channels", self.max_channels),
            ("limits.event_capacity", self.event_capacity),
            ("limits.request_queue", self.request_queue),
            ("limits.lane_capacity", self.lane_capacity),
            ("limits.max_in_flight", self.max_in_flight),
            ("limits.inbound_bytes", self.inbound_bytes),
            ("limits.voice_packet_queue", self.voice_packet_queue),
        ];
        if let Some((name, _)) = positive.into_iter().find(|&(_, value)| value == 0) {
            return Err(ConfigError::InvalidLimit(name));
        }
        if self.blob_disk_bytes == Some(0) {
            return Err(ConfigError::InvalidLimit("limits.blob_disk_bytes"));
        }
        // These size channels that allocate their slots up front or panic above their own maximum.
        let bounded = [
            ("limits.event_capacity", self.event_capacity),
            ("limits.request_queue", self.request_queue),
            ("limits.lane_capacity", self.lane_capacity),
            ("limits.voice_packet_queue", self.voice_packet_queue),
        ];
        match bounded.into_iter().find(|&(_, value)| value > MAX_QUEUE_CAPACITY) {
            Some((name, _)) => Err(ConfigError::InvalidLimit(name)),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> BotConfig {
        BotConfig::new("mumble.example.org", 64738, "alice")
    }

    #[test]
    fn defaults_match_the_plan() {
        let config = valid();
        assert_eq!(config.server, ServerAddress::new("mumble.example.org", 64738));
        assert_eq!(config.username, "alice");
        assert_eq!(config.label, "alice");
        assert_eq!(config.release, "mumble-bot");
        assert!(config.password.is_none() && config.identity.is_none() && config.blob_dir.is_none());
        assert!(config.access_tokens.is_empty());

        assert_eq!(config.voice.channels, AudioChannels::Stereo);
        assert_eq!(config.voice.bandwidth, 72_000);
        assert_eq!(config.voice.udp, UdpMode::Auto);
        assert_eq!(config.voice.receive, VoiceReceive::Off);

        assert!(config.reconnect.enabled);
        assert_eq!(config.reconnect.initial_delay, Duration::from_secs(1));
        assert_eq!(config.reconnect.max_delay, Duration::from_mins(1));
        assert_eq!(config.reconnect.reset_after, Duration::from_mins(1));
        assert_eq!(config.reconnect.on_reject, RejectPolicy::SlowRetry);

        assert!(config.rate_limit.enabled);
        assert_eq!((config.rate_limit.messages_per_second, config.rate_limit.burst), (1, 5));

        assert_eq!(config.timeouts.connect, Duration::from_secs(30));
        assert_eq!(config.timeouts.ping_interval, Duration::from_secs(5));
        assert_eq!(config.timeouts.max_in_flight_pings, 4);
        assert_eq!(config.timeouts.shutdown_drain, Duration::from_secs(2));

        let limits = &config.limits;
        assert_eq!(limits.frame_limit_bytes, 2_097_152);
        assert_eq!((limits.max_users, limits.max_channels), (65_536, 65_536));
        assert_eq!(limits.blob_cache_bytes, 8 * 1024 * 1024);
        assert_eq!(limits.event_capacity, 1024);
        assert_eq!(
            (limits.request_queue, limits.lane_capacity, limits.max_in_flight),
            (256, 256, 32)
        );
        assert_eq!(limits.inbound_bytes, 16 * 1024 * 1024);
    }

    #[test]
    fn connection_budget_defaults_to_the_process_budget_and_can_be_replaced() {
        let config = valid();
        assert!(Arc::ptr_eq(
            &config.connection_budget,
            &ConnectionBudget::process_default()
        ));
        let own = ConnectionBudget::new(2, Duration::from_secs(10));
        let config = config.with_connection_budget(Arc::clone(&own));
        assert!(Arc::ptr_eq(&config.connection_budget, &own));
        assert!(!Arc::ptr_eq(
            &config.clone().connection_budget,
            &ConnectionBudget::process_default()
        ));
    }

    #[test]
    fn default_configuration_is_valid() {
        assert_eq!(valid().validate(), Ok(()));
    }

    #[test]
    fn builders_set_their_fields() {
        let config = valid()
            .with_password("pw")
            .with_access_tokens(vec![Secret::from("t1"), Secret::from("t2")])
            .with_release("near 1.0")
            .with_label("bot-1")
            .with_blob_dir("/path/to/blobs")
            .with_voice(VoiceConfig {
                channels: AudioChannels::Mono,
                ..VoiceConfig::default()
            });
        assert_eq!(config.password.as_ref().map(Secret::expose), Some("pw"));
        assert_eq!(config.access_tokens.len(), 2);
        assert_eq!(config.release, "near 1.0");
        assert_eq!(config.label, "bot-1");
        assert_eq!(config.blob_dir, Some(PathBuf::from("/path/to/blobs")));
        assert_eq!(config.voice.channels, AudioChannels::Mono);
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn invalid_host_is_refused() {
        for host in [
            "",
            " ",
            "exa mple.org",
            "mumble.example.org/path",
            "http://mumble.example.org",
            "mumble@example.org",
            "[::1]",
        ] {
            let config = BotConfig::new(host, 64738, "alice");
            assert_eq!(
                config.validate(),
                Err(ConfigError::InvalidHost(host.to_owned())),
                "host {host:?}"
            );
        }
    }

    #[test]
    fn dns_names_and_ip_literals_are_accepted() {
        for host in ["localhost", "mumble.example.org", "192.0.2.10", "2001:db8::1"] {
            assert_eq!(BotConfig::new(host, 64738, "alice").validate(), Ok(()), "host {host:?}");
        }
    }

    #[test]
    fn zero_port_is_refused() {
        assert_eq!(
            BotConfig::new("example.org", 0, "alice").validate(),
            Err(ConfigError::InvalidPort)
        );
    }

    #[test]
    fn superuser_is_refused_in_any_case_and_with_padding() {
        for name in ["SuperUser", "superuser", "SUPERUSER", " SuperUser ", "sUpErUsEr"] {
            assert_eq!(
                BotConfig::new("example.org", 64738, name).validate(),
                Err(ConfigError::SuperUserUsername),
                "name {name:?}"
            );
        }
    }

    #[test]
    fn names_that_merely_contain_superuser_are_accepted() {
        for name in ["SuperUser2", "the-SuperUser", "Super User"] {
            assert_eq!(
                BotConfig::new("example.org", 64738, name).validate(),
                Ok(()),
                "name {name:?}"
            );
        }
    }

    #[test]
    fn empty_username_is_refused() {
        for name in ["", "   "] {
            assert_eq!(
                BotConfig::new("example.org", 64738, name).validate(),
                Err(ConfigError::EmptyUsername)
            );
        }
    }

    #[test]
    fn zero_timeouts_are_refused() {
        let mut config = valid();
        config.timeouts.connect = Duration::ZERO;
        assert_eq!(config.validate(), Err(ConfigError::InvalidTimeout("timeouts.connect")));

        let mut config = valid();
        config.timeouts.ping_interval = Duration::ZERO;
        assert_eq!(
            config.validate(),
            Err(ConfigError::InvalidTimeout("timeouts.ping_interval"))
        );

        let mut config = valid();
        config.timeouts.max_in_flight_pings = 0;
        config.timeouts.shutdown_drain = Duration::ZERO;
        assert_eq!(
            config.validate(),
            Ok(()),
            "0 pings disables the check and a zero drain is allowed"
        );
    }

    #[test]
    fn inconsistent_reconnect_delays_are_refused() {
        let mut config = valid();
        config.reconnect.initial_delay = Duration::ZERO;
        assert_eq!(
            config.validate(),
            Err(ConfigError::InvalidTimeout("reconnect.initial_delay"))
        );

        let mut config = valid();
        config.reconnect.initial_delay = Duration::from_secs(10);
        config.reconnect.max_delay = Duration::from_secs(5);
        assert_eq!(
            config.validate(),
            Err(ConfigError::InvalidTimeout("reconnect.max_delay"))
        );

        let mut config = valid();
        config.reconnect.initial_delay = Duration::from_secs(5);
        config.reconnect.max_delay = Duration::from_secs(5);
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn zero_limits_are_refused_by_name() {
        type Setter = fn(&mut ResourceLimits);
        let cases: [(&str, Setter); 8] = [
            ("limits.max_users", |l| l.max_users = 0),
            ("limits.max_channels", |l| l.max_channels = 0),
            ("limits.event_capacity", |l| l.event_capacity = 0),
            ("limits.request_queue", |l| l.request_queue = 0),
            ("limits.lane_capacity", |l| l.lane_capacity = 0),
            ("limits.max_in_flight", |l| l.max_in_flight = 0),
            ("limits.inbound_bytes", |l| l.inbound_bytes = 0),
            ("limits.voice_packet_queue", |l| l.voice_packet_queue = 0),
        ];
        for (name, set) in cases {
            let mut config = valid();
            set(&mut config.limits);
            assert_eq!(config.validate(), Err(ConfigError::InvalidLimit(name)));
        }
    }

    #[test]
    fn frame_limit_bytes_outside_the_range_is_a_config_error() {
        for bytes in [0, FRAME_LIMIT_MIN - 1, FRAME_LIMIT_MAX + 1, u32::MAX] {
            let mut config = valid();
            config.limits.frame_limit_bytes = bytes;
            assert_eq!(config.validate(), Err(ConfigError::FrameLimit { bytes }), "{bytes}");
        }
        for bytes in [FRAME_LIMIT_MIN, 2 * 1024 * 1024, FRAME_LIMIT_MAX] {
            let mut config = valid();
            config.limits.frame_limit_bytes = bytes;
            assert_eq!(config.validate(), Ok(()), "{bytes}");
            assert_eq!(config.limits.frame_limit().max_payload_len(), bytes);
        }
    }

    #[test]
    fn the_frame_limit_bounds_follow_the_library() {
        assert_eq!(FRAME_LIMIT_MIN, 64 * 1024);
        assert_eq!(FRAME_LIMIT_MAX, mumble_client::tcp::PROTOCOL_MAX_PAYLOAD_LEN);
    }

    #[test]
    fn queue_capacities_above_the_maximum_are_refused_so_that_spawn_cannot_panic() {
        type Setter = fn(&mut ResourceLimits, usize);
        let cases: [(&str, Setter); 4] = [
            ("limits.event_capacity", |l, v| l.event_capacity = v),
            ("limits.request_queue", |l, v| l.request_queue = v),
            ("limits.lane_capacity", |l, v| l.lane_capacity = v),
            ("limits.voice_packet_queue", |l, v| l.voice_packet_queue = v),
        ];
        for (name, set) in cases {
            for too_big in [MAX_QUEUE_CAPACITY + 1, usize::MAX >> 1, usize::MAX] {
                let mut config = valid();
                set(&mut config.limits, too_big);
                assert_eq!(config.validate(), Err(ConfigError::InvalidLimit(name)), "{too_big}");
            }
            let mut config = valid();
            set(&mut config.limits, MAX_QUEUE_CAPACITY);
            assert_eq!(config.validate(), Ok(()), "the maximum itself is accepted");
        }
    }

    #[tokio::test]
    async fn spawn_with_a_huge_capacity_returns_an_error_instead_of_panicking() {
        let mut config = valid();
        config.limits.event_capacity = usize::MAX;
        assert_eq!(
            crate::bot::Bot::spawn(config).unwrap_err(),
            ConfigError::InvalidLimit("limits.event_capacity")
        );
    }

    #[test]
    fn the_blob_disk_bound_is_256_mib_by_default_and_zero_is_refused() {
        let mut config = valid();
        assert_eq!(config.limits.blob_disk_bytes, Some(256 * 1024 * 1024));
        config.limits.blob_disk_bytes = None;
        assert_eq!(config.validate(), Ok(()), "unbounded stays possible");
        config.limits.blob_disk_bytes = Some(0);
        assert_eq!(
            config.validate(),
            Err(ConfigError::InvalidLimit("limits.blob_disk_bytes"))
        );
    }

    #[test]
    fn zero_blob_cache_is_allowed() {
        let mut config = valid();
        config.limits.blob_cache_bytes = 0;
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn rate_limit_values_are_checked_only_when_enabled() {
        let mut config = valid();
        config.rate_limit.messages_per_second = 0;
        assert_eq!(
            config.validate(),
            Err(ConfigError::InvalidLimit("rate_limit.messages_per_second"))
        );

        let mut config = valid();
        config.rate_limit.burst = 0;
        assert_eq!(config.validate(), Err(ConfigError::InvalidLimit("rate_limit.burst")));

        config.rate_limit.enabled = false;
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn zero_voice_bandwidth_is_refused() {
        let mut config = valid();
        config.voice.bandwidth = 0;
        assert_eq!(config.validate(), Err(ConfigError::InvalidLimit("voice.bandwidth")));
    }

    #[test]
    fn trust_is_off_by_default_and_validated_when_set() {
        use crate::trust::{FirstUse, ServerTrust, TrustError};
        let config = BotConfig::new("mumble.example.org", 64738, "alice");
        assert!(config.trust.is_none());
        let refuse = config
            .clone()
            .with_trust(ServerTrust::new().with_first_use(FirstUse::Refuse));
        assert_eq!(refuse.validate(), Ok(()));
        assert!(format!("{refuse:?}").contains("first_use: Refuse"));
        let empty = config.with_trust(ServerTrust::new().with_roots(Arc::new(rustls::RootCertStore::empty())));
        assert_eq!(empty.validate(), Err(ConfigError::Trust(TrustError::EmptyRoots)));
    }

    #[test]
    fn debug_never_prints_secrets() {
        let config = valid()
            .with_password("hunter2")
            .with_access_tokens(vec![Secret::from("token-abc")]);
        let text = format!("{config:?}");
        assert!(!text.contains("hunter2") && !text.contains("token-abc"), "{text}");
        assert!(text.contains("password: Some(\"<redacted>\")"), "{text}");
        assert!(text.contains("<1 redacted>"), "{text}");
        assert!(text.contains("alice"));
        let pretty = format!("{config:#?}");
        assert!(!pretty.contains("hunter2") && !pretty.contains("token-abc"));
    }

    #[test]
    fn debug_of_identity_is_redacted() {
        let identity = Identity::from_pem(include_bytes!("../tests/fixtures/identity_pkcs1.pem")).unwrap();
        let text = format!("{:?}", valid().with_identity(identity));
        assert!(text.contains("Identity(<redacted>)"), "{text}");
    }

    #[test]
    fn link_timeouts_follow_the_bot_settings() {
        let link = Timeouts {
            connect: Duration::from_secs(7),
            ping_interval: Duration::from_secs(3),
            max_in_flight_pings: 6,
            shutdown_drain: Duration::from_secs(9),
        }
        .to_link();
        assert_eq!(link.connect, Duration::from_secs(7));
        assert_eq!(link.ping_interval, Duration::from_secs(3));
        assert_eq!(link.max_in_flight_pings, 6);
        assert!(link.deadline.is_none());

        // The handshake bound is `ping_interval × (max_in_flight_pings + 1)`, with 4 pings when the check is off.
        assert_eq!(Timeouts::default().to_link().handshake_bound(), Duration::from_secs(25));
        let disabled = Timeouts {
            max_in_flight_pings: 0,
            ..Timeouts::default()
        };
        assert_eq!(disabled.to_link().handshake_bound(), Duration::from_secs(25));
        let custom = Timeouts {
            max_in_flight_pings: 1,
            ping_interval: Duration::from_secs(2),
            ..Timeouts::default()
        };
        assert_eq!(custom.to_link().handshake_bound(), Duration::from_secs(4));
    }

    #[test]
    fn error_messages_name_the_problem_without_secrets() {
        assert_eq!(
            ConfigError::InvalidLimit("limits.max_users").to_string(),
            "invalid limit `limits.max_users`"
        );
        assert!(ConfigError::SuperUserUsername.to_string().contains("SuperUser"));
        assert!(ConfigError::NoRuntime.to_string().contains("runtime"));
    }
}
