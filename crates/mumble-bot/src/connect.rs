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

use mumble_client::connect::{self as link};
use mumble_client::connection::{ClientType, Connection, ConnectionOptions, EstablishError, Event};
use mumble_client::handshake::{
    ClientInfo, Credentials, HandshakeError, HandshakeLimit, HandshakeLimits, HandshakeOutcome,
};
use mumble_client::message::{Message, MessageError};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, timeout_at};
use tracing::{debug, warn};
use zeroize::Zeroizing;

use crate::budget::ConnectionBudget;
use crate::clock;
use crate::config::{BotConfig, ConfigError, ServerAddress};
use crate::error::ProtocolError;
use crate::identity::Identity;
use crate::io::{adaptive_frame_limit, weight};
use crate::trust::{
    Attempt, CertificateOutcome, CertificatePin, PinAlgorithm, Policy, ServerCertificate, ServerTrust, TrustBasis,
    TrustError, UntrustedReason, Verdict,
};

#[cfg(test)]
use mumble_client::tcp::FrameLimit;

/// Messages kept while waiting for the `ServerConfig`; a server that sends more before it is not waited for.
const MAX_EARLY_MESSAGES: usize = 1024;

/// A bidirectional byte stream a connection runs over: a TLS stream, or an in-memory pipe in tests.
pub trait AsyncStream: AsyncRead + AsyncWrite + Send + Unpin + 'static {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> AsyncStream for T {}

/// An owned, type-erased [`AsyncStream`].
pub type BoxStream = Box<dyn AsyncStream>;

/// A connected stream, the address UDP voice goes to and what the connector learnt about the server's certificate.
///
/// Build one with [`Transport::new`] and the `with_*` methods; the struct can grow without a breaking change.
#[derive(Debug)]
#[non_exhaustive]
pub struct Transport {
    /// The stream, TLS already established.
    pub stream: BoxStream,
    /// The server's address as connected, or `None` when there is none (an in-memory transport), in which
    /// case there is no UDP path.
    pub udp_peer: Option<SocketAddr>,
    /// The certificate the server presented and why it was accepted; `None` when the connector reports none (an
    /// in-memory connector, such as the fake server's).
    pub certificate: Option<ServerCertificate>,
}

impl Transport {
    /// A transport over `stream` with no UDP path and no certificate report.
    pub fn new(stream: BoxStream) -> Self {
        Self {
            stream,
            udp_peer: None,
            certificate: None,
        }
    }

    /// Sets the address UDP voice goes to.
    #[must_use]
    pub fn with_udp_peer(mut self, peer: SocketAddr) -> Self {
        self.udp_peer = Some(peer);
        self
    }

    /// Adds the certificate report.
    #[must_use]
    pub fn with_certificate(mut self, certificate: ServerCertificate) -> Self {
        self.certificate = Some(certificate);
        self
    }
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

impl From<mumble_client::handshake::RejectKind> for RejectKind {
    fn from(kind: mumble_client::handshake::RejectKind) -> Self {
        use mumble_client::handshake::RejectKind as L;
        match kind {
            L::None => Self::None,
            L::WrongVersion => Self::WrongVersion,
            L::InvalidUsername => Self::InvalidUsername,
            L::WrongUserPassword => Self::WrongUserPassword,
            L::WrongServerPassword => Self::WrongServerPassword,
            L::UsernameInUse => Self::UsernameInUse,
            L::ServerFull => Self::ServerFull,
            L::NoCertificate => Self::NoCertificate,
            L::AuthenticatorFail => Self::AuthenticatorFail,
            L::NoNewConnections => Self::NoNewConnections,
            L::Unknown(raw) => Self::Unknown(raw),
            // `#[non_exhaustive]`: only a kind librumble adds later lands here.
            _ => Self::Unknown(-1),
        }
    }
}

impl RejectKind {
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
    /// The server presented a certificate the trust configuration refuses. The TLS handshake ended before anything of
    /// the Mumble protocol was sent, so no password and no client certificate left the bot. Reconnecting cannot
    /// help: the bot stops, and a person decides about the certificate.
    #[error("the server certificate {presented} is not trusted: {reason}")]
    UntrustedCertificate {
        /// The pin of the certificate the server presented, to show to a person or to store.
        presented: CertificatePin,
        /// Why it is refused.
        reason: UntrustedReason,
        /// The TLS error.
        #[source]
        source: Arc<io::Error>,
    },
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
    /// The Mumble handshake failed on the server's traffic: a frame over the limit, a message that does not decode, a
    /// state over a cap, or a connection that ended before the configuration.
    #[error("the Mumble handshake failed: {0}")]
    Handshake(ProtocolError),
    /// The transport failed during the Mumble handshake.
    #[error("the connection failed during the Mumble handshake: {0}")]
    Io(Arc<io::Error>),
    /// The connection attempt failed inside the bot (a panicked or cancelled task), not on the server's traffic.
    #[error("the connection attempt failed inside the bot")]
    Internal,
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
    ///
    /// The [`Transport`] carries the certificate report, so a connector that wraps another and forwards this method
    /// forwards the report with it.
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>>;
}

/// Connects over TCP and TLS with the bot's identity.
///
/// The addresses of the host are tried in the order the resolver gives them, by librumble's `connect_host_with`. Each
/// attempt reserves a slot in the connection budget and then gets one timeout for TCP connect plus TLS handshake,
/// restarted for the next address. The next address is tried after a TCP error or a timeout, not after a TLS error:
/// the server answered, and another address of the same host would cost a second budget slot for the same refusal.
///
/// Without a [`ServerTrust`] every certificate is accepted and reported as [`TrustBasis::NotChecked`]. With one
/// ([`TcpTlsConnector::with_trust`], or `BotConfig::trust` through [`TcpTlsConnector::from_config`]) the connector
/// enforces it and remembers, in memory, the pin of each server it accepted; see [`crate::trust`]. Clones share that
/// memory.
#[derive(Clone)]
pub struct TcpTlsConnector {
    tls: Arc<rustls::ClientConfig>,
    timeout: Duration,
    /// The trust policy, or the reason it cannot be built (kept, so that a connector never falls back to accepting
    /// every certificate).
    policy: Option<Result<Arc<Policy>, TrustError>>,
}

impl TcpTlsConnector {
    /// A connector presenting `identity` as TLS client certificate (none: anonymous), with `timeout` per address, that
    /// accepts every certificate.
    pub fn new(identity: Option<&Identity>, timeout: Duration) -> Self {
        let tls = identity.map_or_else(
            || Arc::new(mumble_client::tls::client_config()),
            |identity| Arc::clone(identity.tls_config()),
        );
        Self {
            tls,
            timeout,
            policy: None,
        }
    }

    /// A connector for the identity, the connect timeout and the trust of `config`.
    ///
    /// A trust that cannot be used (which [`BotConfig::validate`] reports) makes every connection fail with
    /// [`ConfigError::Trust`] instead of accepting every certificate.
    pub fn from_config(config: &BotConfig) -> Self {
        let connector = Self::new(config.identity.as_ref(), config.timeouts.connect);
        match &config.trust {
            Some(trust) => connector.with_policy(trust.clone()),
            None => connector,
        }
    }

    /// The same connector, enforcing `trust` and starting with an empty memory.
    ///
    /// # Errors
    ///
    /// [`ConfigError::Trust`] when the PKIX verifier cannot be built from the roots.
    pub fn with_trust(self, trust: ServerTrust) -> Result<Self, ConfigError> {
        let connector = self.with_policy(trust);
        match connector.policy {
            Some(Err(error)) => Err(ConfigError::Trust(error)),
            _ => Ok(connector),
        }
    }

    fn with_policy(mut self, trust: ServerTrust) -> Self {
        self.policy = Some(Policy::new(trust, Arc::clone(&self.tls)).map(Arc::new));
        self
    }

    async fn connect_host(&self, server: &ServerAddress, budget: &ConnectionBudget) -> Result<Transport, ConnectError> {
        let (policy, attempt) = match &self.policy {
            None => (None, None),
            Some(Err(error)) => return Err(ConnectError::Config(ConfigError::Trust(error.clone()))),
            Some(Ok(policy)) => (Some(policy), Some(policy.begin(server))),
        };
        let tls = attempt
            .as_ref()
            .map_or_else(|| Arc::clone(&self.tls), |attempt| Arc::clone(&attempt.config));
        let timeouts = link::Timeouts::default().with_connect(self.timeout);
        let (stream, address) = link::connect_host_with(&server.host, server.port, tls, &timeouts, |address| {
            // Called synchronously by the library for each address it is about to try: the slot is awaited by the
            // attempt, and Murmur counts per source address.
            let reserved = budget.reserve_address(address);
            async move {
                let slot = reserved.await;
                // Runs once, when the TCP connect completes: dates the slot then (see `budget` for how that
                // relates to Murmur's count). Dropped unrun (a timeout, a cancellation), the slot's own `Drop`
                // dates it at that moment.
                move || {
                    slot.mark().connected();
                    drop(slot);
                }
            }
        })
        .await
        .map_err(|error| {
            let algorithm = policy.map_or(PinAlgorithm::default(), |policy| policy.pin_algorithm());
            let pin_known = attempt.as_ref().is_some_and(Attempt::pin_known);
            let error = ConnectError::from_link(
                error,
                algorithm,
                pin_known,
                attempt.as_ref().and_then(Attempt::classified),
            );
            match &error {
                ConnectError::UntrustedCertificate { presented, reason, .. } => {
                    Policy::log_refusal(presented, *reason);
                }
                // The library names the stage that failed, the bot's error does not.
                other => debug!(error = %other, "TCP and TLS step failed"),
            }
            error
        })?;
        let certificates = mumble_client::tls::peer_certificates(&stream).unwrap_or_default();
        let certificate = match (policy, &attempt) {
            (Some(policy), Some(attempt)) => policy
                .accepted(server, attempt, certificates)
                .map_err(|error| ConnectError::Config(ConfigError::Trust(error)))?,
            _ => certificates.first().map(|leaf| {
                ServerCertificate::new(
                    CertificatePin::of(leaf, PinAlgorithm::default()),
                    TrustBasis::NotChecked,
                )
            }),
        };
        let mut transport = Transport::new(Box::new(stream)).with_udp_peer(address);
        transport.certificate = certificate;
        Ok(transport)
    }
}

impl fmt::Debug for TcpTlsConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TcpTlsConnector")
            .field("timeout", &self.timeout)
            .field("trust", &self.policy)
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

impl ConnectError {
    /// The bot's error for an error of `Connection::establish`.
    fn from_establish(error: EstablishError) -> Self {
        match error {
            EstablishError::TimedOut { .. } => Self::Timeout,
            EstablishError::Handshake(HandshakeError::Rejected(reject)) => Self::Rejected {
                kind: RejectKind::from(reject.kind),
                reason: reject.reason,
            },
            EstablishError::Handshake(HandshakeError::Message(error)) => Self::from_message(error),
            EstablishError::Handshake(HandshakeError::LimitExceeded(limit)) => Self::Handshake(match limit {
                HandshakeLimit::Users { limit } => ProtocolError::TooManyUsers { limit },
                HandshakeLimit::Channels { limit } => ProtocolError::TooManyChannels { limit },
                HandshakeLimit::StateBytes { limit } => ProtocolError::TooMuchState { limit },
                // `#[non_exhaustive]`: a bound librumble adds later, kept with the library's whole text.
                other => ProtocolError::Decode {
                    source: Arc::new(HandshakeError::LimitExceeded(other)),
                },
            }),
            EstablishError::Handshake(HandshakeError::MissingSession) => Self::Handshake(ProtocolError::MissingSession),
            // `#[non_exhaustive]`: only a variant librumble adds later lands here, kept as the source of a decode
            // failure with the library's whole text.
            other => Self::Handshake(ProtocolError::Decode {
                source: Arc::new(other),
            }),
        }
    }

    /// The bot's error for an error of the library while it read a message of the handshake: a transport failure is
    /// [`ConnectError::Io`], anything else a fault of the server's traffic.
    fn from_message(error: MessageError) -> Self {
        match ProtocolError::from_message(error) {
            Ok(protocol) => Self::Handshake(protocol),
            Err(error) => Self::Io(Arc::new(error)),
        }
    }

    /// The bot's error for an error of `connect_host_with`.
    ///
    /// A pinned configuration that refused the server becomes [`ConnectError::UntrustedCertificate`], with the pin
    /// of the presented certificate in `algorithm`; `pin_known` tells whether a pin was known for the attempt.
    fn from_link(
        error: link::ConnectError,
        algorithm: PinAlgorithm,
        pin_known: bool,
        classified: Option<&CertificatePin>,
    ) -> Self {
        if let Some(mismatch) = error.pin_mismatch() {
            let presented = CertificatePin::from_link(mismatch.presented_pin(algorithm.to_link()));
            let reason = if classified == Some(&presented) {
                UntrustedReason::NoLongerValid
            } else if pin_known {
                UntrustedReason::Changed
            } else {
                UntrustedReason::NotValid
            };
            if let link::ConnectError::Tls(source) = error {
                return Self::UntrustedCertificate {
                    presented,
                    reason,
                    source: Arc::new(source),
                };
            }
            // `pin_mismatch` is `Some` for a TLS error only.
            return Self::Tcp(Arc::new(io::Error::other(error)));
        }
        match error {
            // Every stage, the budget included (the bot sets no overall deadline, so that stage cannot end it).
            link::ConnectError::TimedOut { .. } => Self::Timeout,
            link::ConnectError::Resolve(error) => Self::Resolve(Arc::new(error)),
            link::ConnectError::NoAddress => Self::NoAddress,
            link::ConnectError::Tcp(error) => Self::Tcp(Arc::new(error)),
            link::ConnectError::Tls(error) => Self::Tls(Arc::new(error)),
            error @ link::ConnectError::InvalidServerName(_) => {
                Self::Tls(Arc::new(io::Error::new(io::ErrorKind::InvalidInput, error)))
            }
            // The Mumble handshake does not run in this call (`link::connect` stops before it), so the arm cannot be
            // reached; a wrong mapping would blame the server for a defect of the bot.
            link::ConnectError::Handshake(_) => Self::Internal,
            // `#[non_exhaustive]`: only a variant librumble adds later lands here, with the library's whole text.
            other => Self::Tcp(Arc::new(io::Error::other(other))),
        }
    }
}

/// The credentials of one connection attempt. librumble's `Credentials` wipes its secrets when dropped, and the
/// attempt drops it as soon as the handshake ends, so they do not live through the wait for the `ServerConfig`.
fn credentials(config: &BotConfig) -> Credentials {
    let mut credentials = Credentials::new(config.username.clone());
    if let Some(secret) = config.password.as_ref() {
        credentials = credentials.with_password(Zeroizing::new(secret.expose().to_owned()));
    }
    for token in &config.access_tokens {
        credentials = credentials.with_token(Zeroizing::new(token.expose().to_owned()));
    }
    credentials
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
    /// The certificate the server presented, when the connector reports it.
    pub(crate) certificate: Option<ServerCertificate>,
}

/// Connects through `connector`, runs the Mumble handshake as a bot and waits for the first `ServerConfig`.
///
/// The password and tokens live in librumble's self-wiping `Credentials`, dropped right after the handshake (and with
/// the future, when it is aborted). The handshake and the wait share the bound of `Timeouts::handshake_bound` of
/// librumble (`ping_interval × (max_in_flight_pings + 1)`, the time in which the official client would drop the
/// connection for unanswered pings); a server that completed the handshake but sends no `ServerConfig` in time is accepted with a warning.
///
/// # Errors
///
/// The connector's error, [`ConnectError::Rejected`] for a `Reject`, [`ConnectError::Timeout`] when the handshake
/// does not complete in time and [`ConnectError::Handshake`] for framing or decoding errors and for a connection
/// that ends before the `ServerConfig`.
#[cfg(test)]
pub(crate) async fn establish(connector: &dyn Connector, config: &BotConfig) -> Result<Established, ConnectError> {
    establish_with(connector, config, None).await
}

/// Where the outcome of the certificate check of attempt `.0` is written, before the attempt returns.
pub(crate) type OutcomeSink<'a> = (u32, &'a tokio::sync::watch::Sender<Option<CertificateOutcome>>);

/// Writes the outcome of attempt `.0` with the next `seq`: one more than the outcome it replaces, so the numbers
/// are never reset and a consumer can deduplicate by them.
fn publish_outcome((attempt, sender): OutcomeSink<'_>, presented: CertificatePin, verdict: Verdict) {
    sender.send_modify(|current| {
        let seq = current.as_ref().map_or(1, |previous| previous.seq.saturating_add(1));
        *current = Some(CertificateOutcome::new(seq, attempt, presented, verdict));
    });
}

/// [`establish`], writing the outcome of the certificate check to `sink` as soon as it is known: before the result of
/// the attempt can reach the actor, so before any event about it.
pub(crate) async fn establish_reporting(
    connector: &dyn Connector,
    config: &BotConfig,
    sink: OutcomeSink<'_>,
) -> Result<Established, ConnectError> {
    establish_with(connector, config, Some(sink)).await
}

async fn establish_with(
    connector: &dyn Connector,
    config: &BotConfig,
    sink: Option<OutcomeSink<'_>>,
) -> Result<Established, ConnectError> {
    let transport = connector.connect(&config.server, &config.connection_budget).await;
    let Transport {
        stream,
        udp_peer,
        certificate,
        ..
    } = match transport {
        Ok(transport) => transport,
        Err(error) => {
            if let (Some(sink), ConnectError::UntrustedCertificate { presented, reason, .. }) = (sink, &error) {
                publish_outcome(sink, presented.clone(), Verdict::Refused(*reason));
            }
            return Err(error);
        }
    };
    if let (Some(sink), Some(certificate)) = (sink, &certificate) {
        publish_outcome(sink, certificate.pin.clone(), Verdict::Accepted(certificate.trust));
    }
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
        .with_frame_limit(config.limits.frame_limit())
        .with_client_type(ClientType::Bot)
        .with_handshake_limits(
            HandshakeLimits::default()
                .with_max_users(config.limits.max_users)
                .with_max_channels(config.limits.max_channels)
                .with_max_state_bytes(config.limits.inbound_bytes),
        );
    let credentials = credentials(config);
    let established = Connection::establish(stream, &client_info, &credentials, options, &timeouts).await;
    drop(credentials);
    let (mut connection, outcome) = established.map_err(|error| {
        // The library names the stage and whether its own bound ended it, the bot's error does not.
        debug!(%error, "Mumble handshake failed");
        ConnectError::from_establish(error)
    })?;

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
                return Err(ConnectError::Handshake(ProtocolError::ClosedBeforeConfiguration));
            }
            Ok(Err(error)) => return Err(ConnectError::from_message(error)),
        }
    }
    if seen {
        let limit = adaptive_frame_limit(
            config.limits.frame_limit(),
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
        certificate,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use mumble_bot_fake::{ConnId, FakeServer};
    use mumble_client::message::MessageError;
    use mumble_client::mumble_proto::tcp::ServerSync;
    use mumble_client::mumble_proto::tcp::reject::RejectType;

    use super::*;
    use crate::config::FRAME_LIMIT_MIN;
    use crate::secret::Secret;

    /// Connects every bot to one fake server over in-memory pipes.
    struct FakeConnector {
        server: FakeServer,
        last: Mutex<Option<ConnId>>,
        /// Turns the end of the stream into a connection reset, as a transport error.
        reset_at_eof: Arc<AtomicBool>,
    }

    /// A stream whose end, when `reset_at_eof` is set, reads as a connection reset.
    struct ResetAtEof {
        inner: tokio::io::DuplexStream,
        reset_at_eof: Arc<AtomicBool>,
    }

    impl AsyncRead for ResetAtEof {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            let before = buf.filled().len();
            let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
            if matches!(poll, std::task::Poll::Ready(Ok(()))
                if buf.filled().len() == before && self.reset_at_eof.load(Ordering::SeqCst))
            {
                return std::task::Poll::Ready(Err(io::Error::from(io::ErrorKind::ConnectionReset)));
            }
            poll
        }
    }

    impl AsyncWrite for ResetAtEof {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            Pin::new(&mut self.inner).poll_write(cx, buf)
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<io::Result<()>> {
            Pin::new(&mut self.inner).poll_flush(cx)
        }

        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<io::Result<()>> {
            Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    impl FakeConnector {
        fn new(server: FakeServer) -> Self {
            Self {
                server,
                last: Mutex::new(None),
                reset_at_eof: Arc::new(AtomicBool::new(false)),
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
                Ok(Transport::new(Box::new(ResetAtEof {
                    inner: stream,
                    reset_at_eof: Arc::clone(&self.reset_at_eof),
                })))
            })
        }
    }

    fn config() -> BotConfig {
        BotConfig::new("mumble.example.org", 64738, "alice").with_connection_budget(ConnectionBudget::unlimited())
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    /// A `ServerSync` that names a session, as the handshake requires.
    fn synced() -> ServerSync {
        ServerSync {
            session: Some(5),
            ..ServerSync::default()
        }
    }

    fn from_link_plain(error: link::ConnectError) -> ConnectError {
        ConnectError::from_link(error, PinAlgorithm::default(), false, None)
    }

    // ---- library errors --------------------------------------------------------------------------------------

    #[test]
    fn link_errors_map_to_the_bot_errors() {
        let timed_out = link::ConnectError::TimedOut {
            stage: link::ConnectStage::TcpConnect,
            after: Duration::from_secs(30),
            overall: false,
        };
        assert!(matches!(from_link_plain(timed_out), ConnectError::Timeout));

        let refused = io::Error::from(io::ErrorKind::ConnectionRefused);
        let text = refused.to_string();
        match from_link_plain(link::ConnectError::Tcp(refused)) {
            ConnectError::Tcp(error) => {
                assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
                assert_eq!(error.to_string(), text);
            }
            other => panic!("{other:?}"),
        }

        let invalid = io::Error::from(io::ErrorKind::InvalidData);
        match from_link_plain(link::ConnectError::Tls(invalid)) {
            ConnectError::Tls(error) => assert_eq!(error.kind(), io::ErrorKind::InvalidData),
            other => panic!("{other:?}"),
        }

        match from_link_plain(link::ConnectError::InvalidServerName("a b".to_owned())) {
            ConnectError::Tls(error) => assert_eq!(error.kind(), io::ErrorKind::InvalidInput),
            other => panic!("{other:?}"),
        }

        assert!(matches!(
            from_link_plain(link::ConnectError::NoAddress),
            ConnectError::NoAddress
        ));

        let unresolved = io::Error::from(io::ErrorKind::NotFound);
        match from_link_plain(link::ConnectError::Resolve(unresolved)) {
            ConnectError::Resolve(error) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn establish_errors_map_to_the_bot_errors() {
        let timed_out = EstablishError::TimedOut {
            after: Duration::from_secs(25),
            overall: false,
        };
        assert!(matches!(ConnectError::from_establish(timed_out), ConnectError::Timeout));

        let reject = mumble_client::handshake::Reject::new(
            mumble_client::handshake::RejectKind::ServerFull,
            Some("Server is full".to_owned()),
        );
        match ConnectError::from_establish(EstablishError::Handshake(HandshakeError::Rejected(reject))) {
            ConnectError::Rejected { kind, reason } => {
                assert_eq!(kind, RejectKind::ServerFull);
                assert_eq!(reason.as_deref(), Some("Server is full"));
            }
            other => panic!("{other:?}"),
        }

        for (limit, expected) in [
            (
                HandshakeLimit::Users { limit: 3 },
                ProtocolError::TooManyUsers { limit: 3 },
            ),
            (
                HandshakeLimit::Channels { limit: 4 },
                ProtocolError::TooManyChannels { limit: 4 },
            ),
            (
                HandshakeLimit::StateBytes { limit: 5 },
                ProtocolError::TooMuchState { limit: 5 },
            ),
        ] {
            let error = EstablishError::Handshake(HandshakeError::LimitExceeded(limit));
            match ConnectError::from_establish(error) {
                ConnectError::Handshake(mapped) => assert_eq!(format!("{mapped:?}"), format!("{expected:?}")),
                other => panic!("{other:?}"),
            }
        }
        let missing = EstablishError::Handshake(HandshakeError::MissingSession);
        assert!(matches!(
            ConnectError::from_establish(missing),
            ConnectError::Handshake(ProtocolError::MissingSession)
        ));

        let inner = MessageError::from(mumble_client::tcp::FramingError::PayloadTooLarge(70_000));
        match ConnectError::from_establish(EstablishError::Handshake(HandshakeError::Message(inner))) {
            ConnectError::Handshake(ProtocolError::FrameTooLarge { length: 70_000 }) => {}
            other => panic!("{other:?}"),
        }

        let reset = MessageError::from(mumble_client::tcp::FramingError::Io(io::Error::from(
            io::ErrorKind::ConnectionReset,
        )));
        match ConnectError::from_establish(EstablishError::Handshake(HandshakeError::Message(reset))) {
            ConnectError::Io(error) => assert_eq!(error.kind(), io::ErrorKind::ConnectionReset),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_link_handshake_error_is_a_defect_of_the_bot() {
        let error = link::ConnectError::Handshake(HandshakeError::Message(MessageError::from(
            mumble_client::tcp::FramingError::PayloadTooLarge(1),
        )));
        assert!(matches!(from_link_plain(error), ConnectError::Internal));
    }

    #[test]
    fn reject_kinds_are_mapped_and_classified() {
        use mumble_client::handshake::RejectKind as Library;
        let wrong_password = RejectKind::from(Library::WrongServerPassword);
        assert_eq!(wrong_password, RejectKind::WrongServerPassword);
        assert!(wrong_password.is_configuration());
        // One rule for every client: the bot's type is its own, its answer is the library's.
        for kind in [
            Library::None,
            Library::WrongVersion,
            Library::InvalidUsername,
            Library::WrongUserPassword,
            Library::WrongServerPassword,
            Library::UsernameInUse,
            Library::ServerFull,
            Library::NoCertificate,
            Library::AuthenticatorFail,
            Library::NoNewConnections,
            Library::Unknown(99),
        ] {
            assert_eq!(
                RejectKind::from(kind).is_configuration(),
                kind.is_configuration(),
                "{kind:?}"
            );
        }
        assert_eq!(RejectKind::from(Library::None), RejectKind::None);
        assert_eq!(RejectKind::from(Library::Unknown(99)), RejectKind::Unknown(99));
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
        cfg.limits.frame_limit_bytes = FRAME_LIMIT_MIN;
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
            crate::config::ResourceLimits::default().frame_limit()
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
        connector.server.push(id, Message::ServerSync(synced())).unwrap();
        settle().await;
        connector.server.drop_connection(id).unwrap();
        let error = task.await.unwrap().unwrap_err();
        assert!(
            matches!(error, ConnectError::Handshake(ProtocolError::ClosedBeforeConfiguration)),
            "{error:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_reset_before_the_configuration_is_io() {
        let server = FakeServer::new();
        server.hang_next();
        let connector = Arc::new(FakeConnector::new(server));
        connector.reset_at_eof.store(true, Ordering::SeqCst);
        let task = {
            let connector = Arc::clone(&connector);
            tokio::spawn(async move { establish(connector.as_ref(), &config()).await })
        };
        settle().await;
        let id = connector.conn();
        connector.server.push(id, Message::ServerSync(synced())).unwrap();
        settle().await;
        connector.server.drop_connection(id).unwrap();
        let error = task.await.unwrap().unwrap_err();
        match error {
            ConnectError::Io(error) => assert_eq!(error.kind(), io::ErrorKind::ConnectionReset),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_undecodable_message_before_the_configuration_is_a_decode_error() {
        let server = FakeServer::new();
        server.hang_next();
        let connector = Arc::new(FakeConnector::new(server));
        let task = {
            let connector = Arc::clone(&connector);
            tokio::spawn(async move { establish(connector.as_ref(), &config()).await })
        };
        settle().await;
        let id = connector.conn();
        connector.server.push(id, Message::ServerSync(synced())).unwrap();
        // A `Ping` frame (type 3) whose payload is not a valid field key.
        connector.server.push_raw(id, 3, vec![0xff]).unwrap();
        let error = task.await.unwrap().unwrap_err();
        assert!(
            matches!(error, ConnectError::Handshake(ProtocolError::Decode { .. })),
            "{error:?}"
        );
        assert!(error.to_string().contains("could not be decoded"), "{error}");
    }

    /// Starts an attempt against a server that sends nothing by itself; the test pushes the handshake.
    fn silent_attempt(
        cfg: BotConfig,
    ) -> (
        Arc<FakeConnector>,
        tokio::task::JoinHandle<Result<Established, ConnectError>>,
    ) {
        let server = FakeServer::new();
        server.hang_next();
        let connector = Arc::new(FakeConnector::new(server));
        let task = {
            let connector = Arc::clone(&connector);
            tokio::spawn(async move { establish(connector.as_ref(), &cfg).await })
        };
        (connector, task)
    }

    fn user(session: u32, comment: &str) -> Message {
        Message::UserState(mumble_client::mumble_proto::tcp::UserState {
            session: Some(session),
            name: Some(format!("user{session}")),
            comment: Some(comment.to_owned()),
            ..Default::default()
        })
    }

    fn channel(channel_id: u32) -> Message {
        Message::ChannelState(mumble_client::mumble_proto::tcp::ChannelState {
            channel_id: Some(channel_id),
            name: Some(format!("channel{channel_id}")),
            ..Default::default()
        })
    }

    #[tokio::test(start_paused = true)]
    async fn the_handshake_refuses_more_users_than_the_cap_before_the_sync() {
        let mut cfg = config();
        cfg.limits.max_users = 2;
        let (connector, task) = silent_attempt(cfg);
        settle().await;
        let id = connector.conn();
        // One user over the cap, and no `ServerSync`: the stream stays open.
        for session in 1..=3 {
            connector.server.push(id, user(session, "")).unwrap();
        }
        let start = Instant::now();
        let error = task.await.unwrap().unwrap_err();
        assert!(
            matches!(error, ConnectError::Handshake(ProtocolError::TooManyUsers { limit: 2 })),
            "{error:?}"
        );
        assert_eq!(
            start.elapsed(),
            Duration::ZERO,
            "refused at once, not at the handshake bound"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_handshake_refuses_more_state_bytes_than_inbound_bytes() {
        let mut cfg = config();
        cfg.limits.inbound_bytes = 4 * 1024;
        let (connector, task) = silent_attempt(cfg);
        settle().await;
        let id = connector.conn();
        // Few users, far under the user cap, whose comments weigh more than the byte bound together.
        for session in 1..=4 {
            connector.server.push(id, user(session, &"c".repeat(2 * 1024))).unwrap();
        }
        let error = task.await.unwrap().unwrap_err();
        assert!(
            matches!(
                error,
                ConnectError::Handshake(ProtocolError::TooMuchState { limit: 4096 })
            ),
            "{error:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn linked_channels_at_the_exact_cap_connect() {
        // Murmur sends a second `ChannelState` for a linked channel: three distinct channels, four messages.
        let link = Message::ChannelState(mumble_client::mumble_proto::tcp::ChannelState {
            channel_id: Some(1),
            links: vec![2],
            ..Default::default()
        });
        let messages = || vec![channel(0), channel(1), channel(2), link.clone()];

        let mut cfg = config();
        cfg.limits.max_channels = 3;
        let (connector, task) = silent_attempt(cfg);
        settle().await;
        let id = connector.conn();
        for message in messages() {
            connector.server.push(id, message).unwrap();
        }
        connector.server.push(id, Message::ServerSync(synced())).unwrap();
        let established = task.await.unwrap().unwrap();
        assert_eq!(established.outcome.session, 5);

        let mut cfg = config();
        cfg.limits.max_channels = 2;
        let (connector, task) = silent_attempt(cfg);
        settle().await;
        let id = connector.conn();
        for message in messages() {
            connector.server.push(id, message).unwrap();
        }
        let error = task.await.unwrap().unwrap_err();
        assert!(
            matches!(
                error,
                ConnectError::Handshake(ProtocolError::TooManyChannels { limit: 2 })
            ),
            "{error:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_sync_without_a_session_is_refused() {
        let (connector, task) = silent_attempt(config());
        settle().await;
        let id = connector.conn();
        connector
            .server
            .push(id, Message::ServerSync(ServerSync::default()))
            .unwrap();
        let error = task.await.unwrap().unwrap_err();
        assert!(
            matches!(error, ConnectError::Handshake(ProtocolError::MissingSession)),
            "{error:?}"
        );
    }

    // ---- credentials ----------------------------------------------------------------------------------------

    fn secret_config() -> BotConfig {
        config()
            .with_password("hunter2")
            .with_access_tokens(vec![Secret::from("token")])
    }

    #[test]
    fn errors_and_debug_output_never_contain_the_password() {
        let cfg = secret_config();
        assert!(!format!("{cfg:?}").contains("hunter2"));
        let errors = [
            ConnectError::Handshake(ProtocolError::FrameTooLarge { length: 1 }),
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
