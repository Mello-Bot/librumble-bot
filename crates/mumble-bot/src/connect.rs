//! Connection establishment: the `Connector` trait, transports and the TCP+TLS connector.
//!
//! A [`Connector`] turns a server address into a connected byte stream; [`TcpTlsConnector`] is the production one
//! and tests plug in the in-memory fake. `establish` runs the Mumble handshake over the stream and waits for
//! the server's `ServerConfig`, so the text limits of the server apply from the first command.

use std::fmt;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use mumble_client::connect::{self as link, connect_address};
use mumble_client::connection::{ClientType, Connection, ConnectionOptions, EstablishError, Event};
use mumble_client::handshake::{ClientInfo, Credentials, HandshakeError, HandshakeOutcome};
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp::reject::RejectType;
use rustls::pki_types::ServerName;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::lookup_host;
use tokio::time::{Instant, timeout, timeout_at};
use tracing::{debug, warn};
use zeroize::Zeroize;

use crate::budget::{ConnectMark, ConnectionBudget};
use crate::clock;
use crate::config::{BotConfig, ConfigError, ServerAddress};
use crate::identity::Identity;
use crate::io::{adaptive_frame_limit, weight};

#[cfg(test)]
use mumble_client::tcp::FrameLimit;

/// Messages kept while waiting for the `ServerConfig`; a server that sends more before it is not waited for.
const MAX_EARLY_MESSAGES: usize = 1024;

/// A bidirectional byte stream a connection runs over: a TLS stream, or an in-memory pipe in tests.
pub trait AsyncStream: AsyncRead + AsyncWrite + Send + Unpin + 'static {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> AsyncStream for T {}

/// An owned, type-erased [`AsyncStream`].
pub type BoxStream = Box<dyn AsyncStream>;

/// A connected stream and the address UDP voice goes to.
#[derive(Debug)]
pub struct Transport {
    /// The stream, TLS already established.
    pub stream: BoxStream,
    /// The server's address as connected, or `None` when there is none (an in-memory transport), in which
    /// case there is no UDP path.
    pub udp_peer: Option<SocketAddr>,
}

impl fmt::Debug for dyn AsyncStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AsyncStream")
    }
}

/// The type of a `Reject` message of the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RejectKind {
    /// No reason given; see the text.
    None,
    /// The client version is incompatible.
    WrongVersion,
    /// The user name is invalid.
    InvalidUsername,
    /// The password of a registered user is wrong.
    WrongUserPassword,
    /// The server password is wrong.
    WrongServerPassword,
    /// The user name is in use.
    UsernameInUse,
    /// The server is full.
    ServerFull,
    /// The server requires a certificate.
    NoCertificate,
    /// An authenticator refused the user.
    AuthenticatorFail,
    /// The server accepts no new connections.
    NoNewConnections,
    /// A type this crate does not know.
    Unknown(i32),
}

/// A text for people; it may change. Callers that need the kind match on it.
impl fmt::Display for RejectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("no reason given"),
            Self::WrongVersion => f.write_str("incompatible client version"),
            Self::InvalidUsername => f.write_str("invalid user name"),
            Self::WrongUserPassword => f.write_str("wrong certificate or password"),
            Self::WrongServerPassword => f.write_str("wrong server password"),
            Self::UsernameInUse => f.write_str("user name in use"),
            Self::ServerFull => f.write_str("server full"),
            Self::NoCertificate => f.write_str("a certificate is required"),
            Self::AuthenticatorFail => f.write_str("the authenticator refused the user"),
            Self::NoNewConnections => f.write_str("the server accepts no new connections"),
            Self::Unknown(raw) => write!(f, "unknown reject type {raw}"),
        }
    }
}

impl RejectKind {
    fn from_raw(raw: Option<i32>) -> Self {
        let Some(raw) = raw else { return Self::None };
        match RejectType::try_from(raw) {
            Ok(RejectType::None) => Self::None,
            Ok(RejectType::WrongVersion) => Self::WrongVersion,
            Ok(RejectType::InvalidUsername) => Self::InvalidUsername,
            Ok(RejectType::WrongUserPw) => Self::WrongUserPassword,
            Ok(RejectType::WrongServerPw) => Self::WrongServerPassword,
            Ok(RejectType::UsernameInUse) => Self::UsernameInUse,
            Ok(RejectType::ServerFull) => Self::ServerFull,
            Ok(RejectType::NoCertificate) => Self::NoCertificate,
            Ok(RejectType::AuthenticatorFail) => Self::AuthenticatorFail,
            Ok(RejectType::NoNewConnections) => Self::NoNewConnections,
            Err(_) => Self::Unknown(raw),
        }
    }

    /// Whether retrying cannot succeed before the configuration or the server changes: a wrong password, an
    /// invalid user name, a missing certificate, an incompatible version, a refusing authenticator.
    pub fn is_configuration(self) -> bool {
        matches!(
            self,
            Self::WrongServerPassword
                | Self::WrongUserPassword
                | Self::InvalidUsername
                | Self::NoCertificate
                | Self::WrongVersion
                | Self::AuthenticatorFail
        )
    }
}

/// Why a connection could not be established.
///
/// The messages never contain credentials.
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub enum ConnectError {
    /// The host name did not resolve.
    #[error("cannot resolve the server host: {0}")]
    Resolve(Arc<io::Error>),
    /// The host resolved to no address.
    #[error("the server host has no address")]
    NoAddress,
    /// The TCP connection failed.
    #[error("cannot connect to the server: {0}")]
    Tcp(Arc<io::Error>),
    /// The TLS handshake failed.
    #[error("the TLS handshake failed: {0}")]
    Tls(Arc<io::Error>),
    /// An address (or the Mumble handshake) did not answer in time.
    #[error("the server did not answer in time")]
    Timeout,
    /// The server rejected the login.
    #[error("the server rejected the connection ({kind}){}", reason_suffix(reason.as_ref()))]
    Rejected {
        /// The type of the rejection.
        kind: RejectKind,
        /// The server's text.
        reason: Option<String>,
    },
    /// The Mumble handshake failed: a framing or decoding error, or the server ended the connection.
    #[error("the Mumble handshake failed: {0}")]
    Handshake(String),
    /// The bot was shut down while connecting.
    #[error("the bot was shut down")]
    Shutdown,
    /// The configuration is unusable (reported by `Bot::connect`; `Bot::spawn` returns it as `ConfigError`).
    #[error("invalid configuration: {0}")]
    Config(#[from] ConfigError),
}

fn reason_suffix(reason: Option<&String>) -> String {
    reason.map_or_else(String::new, |text| format!(": {text}"))
}

/// Opens connected, TLS-wrapped streams to a Mumble server.
///
/// Implement it to run a bot over another transport; [`TcpTlsConnector`] is the production implementation.
pub trait Connector: Send + Sync + 'static {
    /// Connects to `server`. An implementation that opens TCP connections reserves one attempt per connection in
    /// `budget` first ([`ConnectionBudget::reserve_address`], or [`ConnectionBudget::reserve`] without a resolved
    /// address) and marks the slot when the TCP connect completes ([`Slot::mark`](crate::budget::Slot::mark)).
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>>;
}

/// Connects over TCP and TLS with the bot's identity.
///
/// The addresses of the host are tried in the order the resolver gives them. Each attempt reserves a slot in the
/// connection budget and then gets one timeout for TCP connect plus TLS handshake, restarted for the next address.
#[derive(Clone)]
pub struct TcpTlsConnector {
    tls: Arc<rustls::ClientConfig>,
    timeout: Duration,
}

impl TcpTlsConnector {
    /// A connector presenting `identity` as TLS client certificate (none: anonymous), with `timeout` per address.
    pub fn new(identity: Option<&Identity>, timeout: Duration) -> Self {
        let tls = identity.map_or_else(
            || Arc::new(mumble_client::tls::client_config()),
            |identity| Arc::clone(identity.tls_config()),
        );
        Self { tls, timeout }
    }

    /// A connector for the identity and the connect timeout of `config`.
    pub fn from_config(config: &BotConfig) -> Self {
        Self::new(config.identity.as_ref(), config.timeouts.connect)
    }

    async fn connect_host(&self, server: &ServerAddress, budget: &ConnectionBudget) -> Result<Transport, ConnectError> {
        let name = ServerName::try_from(server.host.clone())
            .map_err(|error| ConnectError::Tls(Arc::new(io::Error::new(io::ErrorKind::InvalidInput, error))))?;
        let addresses: Vec<SocketAddr> = timeout(self.timeout, lookup_host((server.host.as_str(), server.port)))
            .await
            .map_err(|_| ConnectError::Timeout)?
            .map_err(|error| ConnectError::Resolve(Arc::new(error)))?
            .collect();
        let tls = &self.tls;
        let window = self.timeout;
        try_addresses(&addresses, budget, self.timeout, |address, mark| {
            dial(address, name.clone(), Arc::clone(tls), mark, window)
        })
        .await
    }
}

impl fmt::Debug for TcpTlsConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TcpTlsConnector")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl Connector for TcpTlsConnector {
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
        Box::pin(self.connect_host(server, budget))
    }
}

/// One TCP connection and TLS handshake, under one window of `window` (librumble's connect rule).
async fn dial(
    address: SocketAddr,
    name: ServerName<'static>,
    tls: Arc<rustls::ClientConfig>,
    mark: ConnectMark,
    window: Duration,
) -> Result<Transport, ConnectError> {
    let timeouts = link::Timeouts::default().with_connect(window);
    // Dates the budget slot at the end of the TCP step (see `budget` for how that relates to Murmur's count).
    let stream = connect_address(address, name, tls, &timeouts, move || mark.connected())
        .await
        .map_err(|error| {
            // The library names the stage that failed, the bot's error does not.
            debug!(%address, %error, "TCP and TLS step failed");
            ConnectError::from_link(error)
        })?;
    Ok(Transport {
        stream: Box::new(stream),
        udp_peer: Some(address),
    })
}

impl ConnectError {
    /// The bot's error for an error of `Connection::establish`.
    fn from_establish(error: EstablishError) -> Self {
        match error {
            EstablishError::TimedOut { .. } => Self::Timeout,
            EstablishError::Handshake(HandshakeError::Rejected(reject)) => Self::Rejected {
                kind: RejectKind::from_raw(reject.r#type),
                reason: reject.reason,
            },
            // The inner error's own text; `EstablishError`'s `Display` would add a second "Mumble handshake".
            EstablishError::Handshake(HandshakeError::Message(error)) => Self::Handshake(error.to_string()),
            // `#[non_exhaustive]`: only a variant librumble adds later lands here, with the library's whole text.
            other => Self::Handshake(other.to_string()),
        }
    }

    /// The bot's error for an error of `connect_address`, which documents only a timeout, a TCP error and a TLS
    /// error.
    fn from_link(error: link::ConnectError) -> Self {
        match error {
            link::ConnectError::TimedOut { .. } => Self::Timeout,
            link::ConnectError::Tcp(error) => Self::Tcp(Arc::new(error)),
            link::ConnectError::Tls(error) => Self::Tls(Arc::new(error)),
            // `connect_address` takes a parsed name and does not return it; mapped as the bot's own name check in
            // `connect_host` maps it, so both paths agree.
            error @ link::ConnectError::InvalidServerName(_) => {
                Self::Tls(Arc::new(io::Error::new(io::ErrorKind::InvalidInput, error)))
            }
            // `#[non_exhaustive]`; `Resolve`, `NoAddress` and `Handshake` belong to `connect_host` and `establish`.
            // The library's text is kept.
            other => Self::Tcp(Arc::new(io::Error::other(other))),
        }
    }
}

/// Tries `addresses` in order. Every attempt first reserves a slot of `budget` for the address (Murmur counts per
/// source address), then runs `dial` under `per_address`; `dial` marks the slot when its TCP connect completes. The
/// error of the last attempt is returned when none succeeds.
async fn try_addresses<F, Fut>(
    addresses: &[SocketAddr],
    budget: &ConnectionBudget,
    per_address: Duration,
    dial: F,
) -> Result<Transport, ConnectError>
where
    F: Fn(SocketAddr, ConnectMark) -> Fut,
    Fut: Future<Output = Result<Transport, ConnectError>>,
{
    let mut last = ConnectError::NoAddress;
    for &address in addresses {
        let slot = budget.reserve_address(address).await;
        let result = timeout(per_address, dial(address, slot.mark())).await;
        // Dated by the mark when the connect completed, and now when it did not.
        drop(slot);
        match result {
            Ok(Ok(transport)) => return Ok(transport),
            Ok(Err(error)) => {
                debug!(%address, %error, "connection attempt failed");
                last = error;
            }
            Err(_) => {
                debug!(%address, "connection attempt timed out");
                last = ConnectError::Timeout;
            }
        }
    }
    Err(last)
}

/// The credentials of one connection attempt, wiped when dropped: after the handshake, after an error and when
/// the task running the attempt is aborted.
struct CredentialsGuard {
    credentials: Credentials,
    /// Records, at drop time, whether every secret field had been emptied.
    #[cfg(test)]
    wiped: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl CredentialsGuard {
    fn new(config: &BotConfig) -> Self {
        Self {
            credentials: Credentials {
                username: config.username.clone(),
                password: config.password.as_ref().map(|secret| secret.expose().to_owned()),
                tokens: config
                    .access_tokens
                    .iter()
                    .map(|token| token.expose().to_owned())
                    .collect(),
            },
            #[cfg(test)]
            wiped: None,
        }
    }

    fn wipe(&mut self) {
        self.credentials.password.zeroize();
        self.credentials.tokens.zeroize();
        self.credentials.username.zeroize();
    }
}

impl Drop for CredentialsGuard {
    fn drop(&mut self) {
        self.wipe();
        #[cfg(test)]
        if let Some(flag) = &self.wiped {
            let c = &self.credentials;
            let empty = c.password.is_none() && c.tokens.is_empty() && c.username.is_empty();
            flag.store(empty, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// A connection past its handshake and its `ServerConfig`.
#[derive(Debug)]
pub(crate) struct Established {
    /// The live connection; its frame limit already follows the server's announced limits.
    pub(crate) connection: Connection<BoxStream>,
    /// What the handshake up to `ServerSync` produced.
    pub(crate) outcome: HandshakeOutcome,
    /// The messages read after `ServerSync` up to and including the first `ServerConfig`, in order. The actor
    /// applies them to the initial state before it publishes it.
    pub(crate) early: Vec<Message>,
    /// Whether a `ServerConfig` arrived; `false` when the server sent none within the handshake bound.
    pub(crate) server_config_seen: bool,
    /// Where UDP voice goes, when the transport has an address.
    pub(crate) udp_peer: Option<SocketAddr>,
}

/// Connects through `connector`, runs the Mumble handshake as a bot and waits for the first `ServerConfig`.
///
/// The password and tokens are held in a guard that wipes them when this future finishes or is dropped. The
/// handshake and the wait share the bound of `Timeouts::handshake_bound` of librumble (`ping_interval ×
/// (max_in_flight_pings + 1)`, the time in which the official client would drop the connection for unanswered
/// pings); a server that completed the handshake but sends no `ServerConfig` in time is accepted with a warning.
///
/// # Errors
///
/// The connector's error, [`ConnectError::Rejected`] for a `Reject`, [`ConnectError::Timeout`] when the handshake
/// does not complete in time and [`ConnectError::Handshake`] for framing or decoding errors and for a connection
/// that ends before the `ServerConfig`.
pub(crate) async fn establish(connector: &dyn Connector, config: &BotConfig) -> Result<Established, ConnectError> {
    establish_with(connector, config, CredentialsGuard::new(config)).await
}

async fn establish_with(
    connector: &dyn Connector,
    config: &BotConfig,
    guard: CredentialsGuard,
) -> Result<Established, ConnectError> {
    let Transport { stream, udp_peer } = connector.connect(&config.server, &config.connection_budget).await?;
    let timeouts = config.timeouts.to_link();
    // The handshake and the wait for the `ServerConfig` end together: librumble takes the same bound from its own
    // reading of the clock a few microseconds later, so its handshake never ends before this deadline.
    let deadline = clock::deadline(Instant::now(), timeouts.handshake_bound());
    let client_info = ClientInfo {
        release: config.release.clone(),
        hide_os: true,
        ..ClientInfo::default()
    };
    let options = ConnectionOptions::default()
        .with_frame_limit(config.limits.frame_limit)
        .with_client_type(ClientType::Bot);
    let (mut connection, outcome) = Connection::establish(stream, &client_info, &guard.credentials, options, &timeouts)
        .await
        .map_err(|error| {
            // The library names the stage and whether its own bound ended it, the bot's error does not.
            debug!(%error, "Mumble handshake failed");
            ConnectError::from_establish(error)
        })?;
    drop(guard);

    // The messages between `ServerSync` and `ServerConfig` are bounded in count and in bytes (the same budget as
    // the queue of the running connection): a server that sends more is treated like one without a `ServerConfig`.
    let mut early = Vec::new();
    let mut early_bytes = 0_usize;
    let mut seen = false;
    while !seen && early.len() < MAX_EARLY_MESSAGES && early_bytes < config.limits.inbound_bytes {
        match timeout_at(deadline, connection.next_event()).await {
            Err(_) => break,
            Ok(Ok(Event::Message(message))) => {
                seen = matches!(*message, Message::ServerConfig(_));
                early_bytes = early_bytes.saturating_add(weight(&message));
                early.push(*message);
            }
            Ok(Ok(Event::Closed)) => {
                return Err(ConnectError::Handshake(
                    "the server closed the connection before it sent its configuration".to_owned(),
                ));
            }
            Ok(Err(error)) => return Err(ConnectError::Handshake(error.to_string())),
        }
    }
    if seen {
        let limit = adaptive_frame_limit(
            config.limits.frame_limit,
            connection.server_limits().image_message_length(),
        );
        connection.set_frame_limit(limit);
    } else {
        warn!("the server sent no ServerConfig after ServerSync; the client default text limits apply");
    }
    Ok(Established {
        connection,
        outcome,
        early,
        server_config_seen: seen,
        udp_peer,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use mumble_bot_fake::{ConnId, FakeServer};
    use mumble_client::message::MessageError;
    use mumble_client::mumble_proto::tcp::ServerSync;

    use super::*;
    use crate::secret::Secret;

    /// Connects every bot to one fake server over in-memory pipes.
    struct FakeConnector {
        server: FakeServer,
        last: Mutex<Option<ConnId>>,
    }

    impl FakeConnector {
        fn new(server: FakeServer) -> Self {
            Self {
                server,
                last: Mutex::new(None),
            }
        }

        fn conn(&self) -> ConnId {
            self.last.lock().unwrap().unwrap()
        }
    }

    impl Connector for FakeConnector {
        fn connect<'a>(
            &'a self,
            _server: &'a ServerAddress,
            _budget: &'a ConnectionBudget,
        ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
            Box::pin(async move {
                let (id, stream) = self.server.connect();
                *self.last.lock().unwrap() = Some(id);
                Ok(Transport {
                    stream: Box::new(stream),
                    udp_peer: None,
                })
            })
        }
    }

    fn config() -> BotConfig {
        BotConfig::new("mumble.example.org", 64738, "alice").with_connection_budget(ConnectionBudget::unlimited())
    }

    fn address(n: u8) -> SocketAddr {
        SocketAddr::from(([192, 0, 2, n], 64738))
    }

    fn duplex_transport(peer: SocketAddr) -> Transport {
        let (client, _server) = tokio::io::duplex(64);
        Transport {
            stream: Box::new(client),
            udp_peer: Some(peer),
        }
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // ---- address list, timeout and budget -------------------------------------------------------------------

    #[tokio::test(start_paused = true)]
    async fn blackholed_first_address_falls_back_to_next_after_connect_timeout() {
        let budget = ConnectionBudget::unlimited();
        let start = Instant::now();
        let transport = try_addresses(
            &[address(1), address(2)],
            &budget,
            Duration::from_secs(30),
            |a, _| async move {
                if a == address(1) {
                    std::future::pending().await
                } else {
                    Ok(duplex_transport(a))
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(start.elapsed(), Duration::from_secs(30));
        assert_eq!(transport.udp_peer, Some(address(2)));
    }

    #[tokio::test(start_paused = true)]
    async fn addresses_are_tried_in_order_and_the_first_success_wins() {
        let budget = ConnectionBudget::unlimited();
        let tried = Mutex::new(Vec::new());
        let transport = try_addresses(
            &[address(1), address(2), address(3)],
            &budget,
            Duration::from_secs(30),
            |a, _| {
                tried.lock().unwrap().push(a);
                async move {
                    if a == address(1) {
                        Err(ConnectError::Tcp(Arc::new(io::ErrorKind::ConnectionRefused.into())))
                    } else {
                        Ok(duplex_transport(a))
                    }
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(transport.udp_peer, Some(address(2)));
        assert_eq!(*tried.lock().unwrap(), [address(1), address(2)]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_error_of_the_last_address_is_returned() {
        let budget = ConnectionBudget::unlimited();
        let error = try_addresses(
            &[address(1), address(2)],
            &budget,
            Duration::from_secs(30),
            |a, _| async move {
                if a == address(1) {
                    Err(ConnectError::Tcp(Arc::new(io::ErrorKind::ConnectionRefused.into())))
                } else {
                    Err(ConnectError::Tls(Arc::new(io::ErrorKind::InvalidData.into())))
                }
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(error, ConnectError::Tls(_)), "{error:?}");
        let none = try_addresses(&[], &budget, Duration::from_secs(30), |a, _| async move {
            Ok(duplex_transport(a))
        })
        .await
        .unwrap_err();
        assert!(matches!(none, ConnectError::NoAddress), "{none:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn budget_counts_every_address_attempt() {
        let window = Duration::from_mins(2);
        let budget = ConnectionBudget::new(2, window);
        let start = Instant::now();
        let _ = try_addresses(
            &[address(1), address(1), address(1)],
            &budget,
            Duration::from_secs(30),
            |_, _| async { Err::<Transport, _>(ConnectError::Timeout) },
        )
        .await;
        // The third attempt had to wait for the first to leave the window.
        assert_eq!(start.elapsed(), window);
    }

    #[tokio::test(start_paused = true)]
    async fn the_budget_is_per_address_and_the_slot_is_dated_at_the_tcp_connect() {
        let window = Duration::from_mins(2);
        let budget = ConnectionBudget::new(1, window);
        let start = Instant::now();
        // Another address has its own budget.
        for n in [1, 2] {
            let _ = try_addresses(&[address(n)], &budget, Duration::from_mins(1), |_, _| async {
                Err::<Transport, _>(ConnectError::Timeout)
            })
            .await;
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
        // The TCP connect of this attempt completes after 20 s, and the TLS handshake takes 10 s more.
        let _ = try_addresses(&[address(3)], &budget, Duration::from_mins(1), |_, mark| async move {
            tokio::time::sleep(Duration::from_secs(20)).await;
            mark.connected();
            tokio::time::sleep(Duration::from_secs(10)).await;
            Err::<Transport, _>(ConnectError::Timeout)
        })
        .await;
        let _ = try_addresses(&[address(3)], &budget, Duration::from_mins(1), |_, _| async {
            Err::<Transport, _>(ConnectError::Timeout)
        })
        .await;
        assert_eq!(start.elapsed(), Duration::from_secs(20) + window);
    }

    #[tokio::test(start_paused = true)]
    async fn the_attempt_timeout_does_not_include_the_wait_for_the_budget() {
        let window = Duration::from_mins(2);
        let budget = ConnectionBudget::new(1, window);
        drop(budget.reserve_address(address(1)).await);
        let start = Instant::now();
        let transport = try_addresses(&[address(1)], &budget, Duration::from_secs(30), |a, _| async move {
            Ok(duplex_transport(a))
        })
        .await
        .unwrap();
        assert_eq!(start.elapsed(), window);
        assert_eq!(transport.udp_peer, Some(address(1)));
    }

    // ---- dial over librumble's connect_address ---------------------------------------------------------------

    #[test]
    fn link_errors_map_to_the_bot_errors() {
        let timed_out = link::ConnectError::TimedOut {
            stage: link::ConnectStage::TcpConnect,
            after: Duration::from_secs(30),
            overall: false,
        };
        assert!(matches!(ConnectError::from_link(timed_out), ConnectError::Timeout));

        let refused = io::Error::from(io::ErrorKind::ConnectionRefused);
        let text = refused.to_string();
        match ConnectError::from_link(link::ConnectError::Tcp(refused)) {
            ConnectError::Tcp(error) => {
                assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
                assert_eq!(error.to_string(), text);
            }
            other => panic!("{other:?}"),
        }

        let invalid = io::Error::from(io::ErrorKind::InvalidData);
        match ConnectError::from_link(link::ConnectError::Tls(invalid)) {
            ConnectError::Tls(error) => assert_eq!(error.kind(), io::ErrorKind::InvalidData),
            other => panic!("{other:?}"),
        }

        match ConnectError::from_link(link::ConnectError::InvalidServerName("a b".to_owned())) {
            ConnectError::Tls(error) => assert_eq!(error.kind(), io::ErrorKind::InvalidInput),
            other => panic!("{other:?}"),
        }

        // A variant `connect_address` never returns keeps the library's text.
        match ConnectError::from_link(link::ConnectError::NoAddress) {
            ConnectError::Tcp(error) => assert_eq!(error.to_string(), "the host name resolved to no address"),
            other => panic!("{other:?}"),
        }
    }

    fn client_tls() -> Arc<rustls::ClientConfig> {
        Arc::new(mumble_client::tls::client_config())
    }

    fn localhost() -> ServerName<'static> {
        ServerName::try_from("localhost".to_owned()).unwrap()
    }

    #[tokio::test]
    async fn dial_marks_the_slot_when_tcp_completes() {
        // The peer accepts the connection and never speaks TLS: the connect completes, the handshake times out.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let _peer = tokio::spawn(async move {
            let held = listener.accept().await;
            std::future::pending::<()>().await;
            drop(held);
        });
        let budget = ConnectionBudget::unlimited();
        let slot = budget.reserve_address(address).await;
        let mark = slot.mark();
        assert!(mark.connected_at().is_none());
        let result = dial(
            address,
            localhost(),
            client_tls(),
            mark.clone(),
            Duration::from_millis(200),
        )
        .await;
        let returned = Instant::now();
        assert!(matches!(result, Err(ConnectError::Timeout)), "{result:?}");
        let marked = mark
            .connected_at()
            .expect("the hook ran when the TCP connect completed");
        assert!(marked <= returned);
        // The mark is the end of the TCP step, long before the window ended.
        assert!(returned.duration_since(marked) >= Duration::from_millis(100));
        drop(slot);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn dial_does_not_mark_when_the_tcp_connect_never_completes() {
        // A listener with a queue of 0 whose one queued connection is held and never accepted: Linux drops further
        // SYNs (while `tcp_abort_on_overflow` is 0, its default), so the next connect never completes.
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        let listener = socket.listen(0).unwrap();
        let address = listener.local_addr().unwrap();
        let _queued = std::net::TcpStream::connect(address).unwrap();
        let budget = ConnectionBudget::unlimited();
        let slot = budget.reserve_address(address).await;
        let mark = slot.mark();
        let result = dial(
            address,
            localhost(),
            client_tls(),
            mark.clone(),
            Duration::from_millis(300),
        )
        .await;
        assert!(
            matches!(result, Err(ConnectError::Timeout)) && mark.connected_at().is_none(),
            "the second connect to a full listen queue must stay pending (is `tcp_abort_on_overflow` set?): {result:?}"
        );
        drop(slot);
        drop(listener);
    }

    #[test]
    fn establish_errors_map_to_the_bot_errors() {
        let timed_out = EstablishError::TimedOut {
            after: Duration::from_secs(25),
            overall: false,
        };
        assert!(matches!(ConnectError::from_establish(timed_out), ConnectError::Timeout));

        let reject = mumble_client::mumble_proto::tcp::Reject {
            r#type: Some(RejectType::ServerFull as i32),
            reason: Some("Server is full".to_owned()),
        };
        match ConnectError::from_establish(EstablishError::Handshake(HandshakeError::Rejected(reject))) {
            ConnectError::Rejected { kind, reason } => {
                assert_eq!(kind, RejectKind::ServerFull);
                assert_eq!(reason.as_deref(), Some("Server is full"));
            }
            other => panic!("{other:?}"),
        }

        let inner = MessageError::from(mumble_client::tcp::FramingError::PayloadTooLarge(70_000));
        let text = inner.to_string();
        match ConnectError::from_establish(EstablishError::Handshake(HandshakeError::Message(inner))) {
            ConnectError::Handshake(message) => {
                assert_eq!(message, text);
                assert!(!message.contains("Mumble handshake"), "{message}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reject_kinds_are_mapped_and_classified() {
        let wrong_password = RejectKind::from_raw(Some(RejectType::WrongServerPw as i32));
        assert_eq!(wrong_password, RejectKind::WrongServerPassword);
        assert!(wrong_password.is_configuration());
        assert_eq!(RejectKind::from_raw(None), RejectKind::None);
        assert_eq!(RejectKind::from_raw(Some(99)), RejectKind::Unknown(99));
        for transient in [
            RejectKind::UsernameInUse,
            RejectKind::ServerFull,
            RejectKind::NoNewConnections,
            RejectKind::None,
        ] {
            assert!(!transient.is_configuration(), "{transient:?}");
        }
    }

    #[test]
    fn reject_kind_texts() {
        let cases = [
            (RejectKind::None, "no reason given"),
            (RejectKind::WrongVersion, "incompatible client version"),
            (RejectKind::InvalidUsername, "invalid user name"),
            (RejectKind::WrongUserPassword, "wrong certificate or password"),
            (RejectKind::WrongServerPassword, "wrong server password"),
            (RejectKind::UsernameInUse, "user name in use"),
            (RejectKind::ServerFull, "server full"),
            (RejectKind::NoCertificate, "a certificate is required"),
            (RejectKind::AuthenticatorFail, "the authenticator refused the user"),
            (RejectKind::NoNewConnections, "the server accepts no new connections"),
            (RejectKind::Unknown(77), "unknown reject type 77"),
        ];
        for (kind, text) in cases {
            assert_eq!(kind.to_string(), text);
        }
    }

    #[test]
    fn rejection_message_names_kind_and_reason() {
        let error = ConnectError::Rejected {
            kind: RejectKind::ServerFull,
            reason: Some("Server is full".to_owned()),
        };
        assert_eq!(
            error.to_string(),
            "the server rejected the connection (server full): Server is full"
        );
    }

    // ---- establish ------------------------------------------------------------------------------------------

    #[tokio::test(start_paused = true)]
    async fn connected_waits_for_server_config() {
        let server = FakeServer::builder().text_limits(false, 123, 1_048_576).build();
        let connector = FakeConnector::new(server.clone());
        let established = establish(&connector, &config()).await.unwrap();
        assert!(established.server_config_seen);
        assert!(matches!(established.early.last(), Some(Message::ServerConfig(c)) if c.message_length == Some(123)));
        assert_eq!(established.early.len(), 1);
        assert_eq!(
            established
                .connection
                .server_limits()
                .message_length()
                .map(std::num::NonZeroU32::get),
            Some(123)
        );
        assert!(established.udp_peer.is_none());
        assert_eq!(
            established.outcome.session,
            server.session_of(connector.conn()).unwrap()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn frame_limit_is_the_floor_until_the_server_config_then_follows_it() {
        let server = FakeServer::builder().text_limits(true, 5000, 1_048_576).build();
        let connector = FakeConnector::new(server);
        let established = establish(&connector, &config()).await.unwrap();
        assert_eq!(
            established.connection.frame_limit().max_payload_len(),
            3 * 1_048_576 + 64 * 1024
        );

        let unlimited = FakeConnector::new(FakeServer::builder().text_limits(true, 0, 0).build());
        let established = establish(&unlimited, &config()).await.unwrap();
        assert_eq!(established.connection.frame_limit(), FrameLimit::PROTOCOL_MAX);
    }

    #[tokio::test(start_paused = true)]
    async fn the_handshake_runs_under_the_floor_frame_limit() {
        // A floor of 64 KiB is too small for a 100 KiB welcome text.
        let server = FakeServer::builder().welcome_text("w".repeat(100 * 1024)).build();
        let connector = FakeConnector::new(server);
        let mut cfg = config();
        cfg.limits.frame_limit = FrameLimit::MIN;
        let error = establish(&connector, &cfg).await.unwrap_err();
        assert!(matches!(error, ConnectError::Handshake(_)), "{error:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn the_bot_announces_itself_as_a_bot() {
        let connector = FakeConnector::new(FakeServer::new());
        let _established = establish(&connector, &config().with_release("near-test"))
            .await
            .unwrap();
        let hello = connector.server.hello(connector.conn());
        assert_eq!(hello.client_type, Some(1));
        assert_eq!(hello.username.as_deref(), Some("alice"));
        assert_eq!(hello.release.as_deref(), Some("near-test"));
        assert!(hello.opus);
    }

    #[tokio::test(start_paused = true)]
    async fn password_and_tokens_reach_the_server() {
        let server = FakeServer::builder().server_password("hunter2").build();
        let connector = FakeConnector::new(server);
        let wrong = establish(&connector, &config().with_password("nope"))
            .await
            .unwrap_err();
        assert!(
            matches!(
                wrong,
                ConnectError::Rejected {
                    kind: RejectKind::WrongServerPassword,
                    ..
                }
            ),
            "{wrong:?}"
        );
        let cfg = config()
            .with_password("hunter2")
            .with_access_tokens(vec![Secret::from("t1"), Secret::from("t2")]);
        establish(&connector, &cfg).await.unwrap();
        assert_eq!(connector.server.hello(connector.conn()).token_count, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reject_is_returned_with_kind_and_reason() {
        let server = FakeServer::new();
        server.reject_next(RejectType::ServerFull, "no room");
        let connector = FakeConnector::new(server);
        match establish(&connector, &config()).await.unwrap_err() {
            ConnectError::Rejected { kind, reason } => {
                assert_eq!(kind, RejectKind::ServerFull);
                assert_eq!(reason.as_deref(), Some("no room"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_server_hits_the_handshake_bound() {
        let server = FakeServer::new();
        server.hang_next();
        let connector = FakeConnector::new(server);
        let start = Instant::now();
        let error = establish(&connector, &config()).await.unwrap_err();
        assert!(matches!(error, ConnectError::Timeout), "{error:?}");
        assert_eq!(start.elapsed(), Duration::from_secs(25));
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_without_server_config_is_accepted_at_the_bound() {
        let server = FakeServer::new();
        server.hang_next();
        let connector = Arc::new(FakeConnector::new(server));
        let start = Instant::now();
        let task = {
            let connector = Arc::clone(&connector);
            tokio::spawn(async move { establish(connector.as_ref(), &config()).await })
        };
        // The handshake completes 10 s in; the wait for the `ServerConfig` then runs to the shared bound.
        tokio::time::sleep(Duration::from_secs(10)).await;
        let sync = ServerSync {
            session: Some(5),
            ..ServerSync::default()
        };
        connector
            .server
            .push(connector.conn(), Message::ServerSync(sync))
            .unwrap();
        let established = task.await.unwrap().unwrap();
        assert!(!established.server_config_seen);
        assert!(established.early.is_empty());
        assert_eq!(established.outcome.session, 5);
        assert_eq!(start.elapsed(), Duration::from_secs(25));
        assert_eq!(
            established.connection.frame_limit(),
            crate::config::ResourceLimits::default().frame_limit
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_handshake_bound_beyond_the_clock_does_not_panic() {
        let connector = FakeConnector::new(FakeServer::new());
        let mut timeouts = config().timeouts.clone();
        timeouts.ping_interval = Duration::MAX;
        let established = establish(&connector, &config().with_timeouts(timeouts)).await;
        assert!(established.is_ok(), "{:?}", established.err());
    }

    #[tokio::test(start_paused = true)]
    async fn messages_before_the_server_config_are_bounded_in_bytes() {
        use mumble_client::mumble_proto::tcp::TextMessage;
        let server = FakeServer::new();
        server.hang_next();
        let connector = Arc::new(FakeConnector::new(server));
        let mut cfg = config();
        cfg.limits.inbound_bytes = 300 * 1024;
        let task = {
            let connector = Arc::clone(&connector);
            tokio::spawn(async move { establish(connector.as_ref(), &cfg).await })
        };
        settle().await;
        let sync = ServerSync {
            session: Some(5),
            ..ServerSync::default()
        };
        connector
            .server
            .push(connector.conn(), Message::ServerSync(sync))
            .unwrap();
        // 40 messages of 100 KiB, far over the budget, and no ServerConfig.
        for _ in 0..40 {
            let text = TextMessage {
                message: "x".repeat(100 * 1024),
                ..TextMessage::default()
            };
            connector
                .server
                .push(connector.conn(), Message::TextMessage(text))
                .unwrap();
        }
        let start = Instant::now();
        let established = task.await.unwrap().unwrap();
        assert!(!established.server_config_seen);
        assert!(
            (3..=4).contains(&established.early.len()),
            "stopped at the byte budget: {} messages kept",
            established.early.len()
        );
        assert_eq!(
            start.elapsed(),
            Duration::ZERO,
            "it did not wait for the handshake bound"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn closing_before_the_server_config_is_a_handshake_error() {
        let server = FakeServer::new();
        server.hang_next();
        let connector = Arc::new(FakeConnector::new(server));
        let task = {
            let connector = Arc::clone(&connector);
            tokio::spawn(async move { establish(connector.as_ref(), &config()).await })
        };
        settle().await;
        let id = connector.conn();
        connector
            .server
            .push(id, Message::ServerSync(ServerSync::default()))
            .unwrap();
        settle().await;
        connector.server.drop_connection(id).unwrap();
        let error = task.await.unwrap().unwrap_err();
        assert!(matches!(error, ConnectError::Handshake(_)), "{error:?}");
    }

    // ---- credentials ----------------------------------------------------------------------------------------

    fn probed_guard(config: &BotConfig) -> (CredentialsGuard, Arc<AtomicBool>) {
        let flag = Arc::new(AtomicBool::new(false));
        let mut guard = CredentialsGuard::new(config);
        guard.wiped = Some(Arc::clone(&flag));
        (guard, flag)
    }

    fn secret_config() -> BotConfig {
        config()
            .with_password("hunter2")
            .with_access_tokens(vec![Secret::from("token")])
    }

    #[test]
    fn the_guard_holds_the_credentials_and_wipes_them() {
        let mut guard = CredentialsGuard::new(&secret_config());
        assert_eq!(guard.credentials.password.as_deref(), Some("hunter2"));
        assert_eq!(guard.credentials.tokens, ["token"]);
        guard.wipe();
        assert!(guard.credentials.password.is_none());
        assert!(guard.credentials.tokens.is_empty());
        assert!(guard.credentials.username.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn credentials_are_zeroized_after_handshake() {
        let cfg = secret_config();
        let (guard, wiped) = probed_guard(&cfg);
        let server = FakeServer::builder().server_password("hunter2").build();
        let connector = FakeConnector::new(server);
        let established = establish_with(&connector, &cfg, guard).await.unwrap();
        assert!(
            wiped.load(Ordering::SeqCst),
            "wiped before the established connection is returned"
        );
        drop(established);
    }

    #[tokio::test(start_paused = true)]
    async fn credentials_are_zeroized_after_an_error() {
        let cfg = secret_config();
        let (guard, wiped) = probed_guard(&cfg);
        let server = FakeServer::new();
        server.reject_next(RejectType::ServerFull, "full");
        let connector = FakeConnector::new(server);
        assert!(establish_with(&connector, &cfg, guard).await.is_err());
        assert!(wiped.load(Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn credentials_are_zeroized_on_abort() {
        let cfg = secret_config();
        let (guard, wiped) = probed_guard(&cfg);
        let server = FakeServer::new();
        server.hang_next();
        let connector = Arc::new(FakeConnector::new(server));
        let task = {
            let connector = Arc::clone(&connector);
            tokio::spawn(async move { establish_with(connector.as_ref(), &cfg, guard).await })
        };
        settle().await;
        assert!(!wiped.load(Ordering::SeqCst), "the handshake is still running");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(wiped.load(Ordering::SeqCst), "the abort dropped the guard");
    }

    #[tokio::test(start_paused = true)]
    async fn credentials_are_zeroized_when_the_connector_fails() {
        struct Failing;
        impl Connector for Failing {
            fn connect<'a>(
                &'a self,
                _: &'a ServerAddress,
                _: &'a ConnectionBudget,
            ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
                Box::pin(async { Err(ConnectError::NoAddress) })
            }
        }
        let cfg = secret_config();
        let (guard, wiped) = probed_guard(&cfg);
        assert!(matches!(
            establish_with(&Failing, &cfg, guard).await,
            Err(ConnectError::NoAddress)
        ));
        assert!(wiped.load(Ordering::SeqCst));
    }

    #[test]
    fn errors_and_debug_output_never_contain_the_password() {
        let cfg = secret_config();
        assert!(!format!("{cfg:?}").contains("hunter2"));
        let errors = [
            ConnectError::Handshake("framing".to_owned()),
            ConnectError::Rejected {
                kind: RejectKind::WrongServerPassword,
                reason: None,
            },
        ];
        for error in errors {
            assert!(!format!("{error} {error:?}").contains("hunter2"));
        }
    }

    #[test]
    fn the_connector_debug_is_redacted() {
        let connector = TcpTlsConnector::new(None, Duration::from_secs(1));
        let text = format!("{connector:?}");
        assert!(text.starts_with("TcpTlsConnector"), "{text}");
    }

    #[test]
    fn a_connector_builds_from_a_config() {
        let connector = TcpTlsConnector::from_config(&config());
        assert_eq!(connector.timeout, Duration::from_secs(30));
    }
}
