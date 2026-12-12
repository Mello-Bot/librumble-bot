#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! Trust in the server certificate: a bot over real TLS on a loopback socket, in front of the fake Mumble server.
//!
//! The front accepts TCP and TLS with a certificate the test can swap, and relays the decrypted bytes to the fake
//! server, so the bot runs its whole Mumble handshake. Everything runs in real time on the loopback interface.

mod support;

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mumble_bot::bot::{Bot, ConnectionStatus};
use mumble_bot::budget::ConnectionBudget;
use mumble_bot::config::{BotConfig, ConfigError, ServerAddress};
use mumble_bot::connect::{ConnectError, Connector, TcpTlsConnector, Transport};
use mumble_bot::event::{Event, Events, EventsError};
use mumble_bot::trust::{
    CertificateOutcome, CertificatePin, FirstUse, ServerCertificate, ServerTrust, TrustBasis, TrustError,
    UntrustedReason, Verdict,
};
use mumble_bot_fake::{ConnId, FakeServer};
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::TcpListener;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

const CA: &[u8] = include_bytes!("fixtures/ca_cert.der");
const LEAF: &[u8] = include_bytes!("fixtures/server_leaf_cert.der");
const LEAF_KEY: &[u8] = include_bytes!("fixtures/server_leaf_key.der");
const RENEWED: &[u8] = include_bytes!("fixtures/server_renewed_cert.der");
const RENEWED_KEY: &[u8] = include_bytes!("fixtures/server_renewed_key.der");
const INTERMEDIATE: &[u8] = include_bytes!("fixtures/intermediate_cert.der");
const CHAINED: &[u8] = include_bytes!("fixtures/chained_leaf_cert.der");
const CHAINED_KEY: &[u8] = include_bytes!("fixtures/chained_leaf_key.der");
const SELF_SIGNED: &[u8] = include_bytes!("fixtures/selfsigned_cert.der");
const SELF_SIGNED_KEY: &[u8] = include_bytes!("fixtures/selfsigned_key.der");

/// How long a test waits for an event.
const WAIT: Duration = Duration::from_secs(20);

/// The pin of a DER certificate, in the bot's own type.
fn pin_of(der: &[u8]) -> CertificatePin {
    mumble_client::tls::CertificatePin::of(
        &CertificateDer::from(der.to_vec()),
        mumble_client::tls::PinAlgorithm::Sha256,
    )
    .to_string()
    .parse()
    .unwrap()
}

fn roots() -> Arc<RootCertStore> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(CA.to_vec())).unwrap();
    Arc::new(roots)
}

fn server_config(certificate: &[u8], key: &[u8]) -> Arc<rustls::ServerConfig> {
    server_config_with_chain(&[certificate], key)
}

fn server_config_with_chain(chain: &[&[u8]], key: &[u8]) -> Arc<rustls::ServerConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            chain.iter().map(|der| CertificateDer::from(der.to_vec())).collect(),
            PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.to_vec())),
        )
        .unwrap();
    Arc::new(config)
}

/// A TLS front for a fake Mumble server, with a certificate that can be swapped.
struct Front {
    address: ServerAddress,
    server: FakeServer,
    certificate: Arc<Mutex<Arc<rustls::ServerConfig>>>,
    tcp_accepts: Arc<AtomicUsize>,
    tls_sessions: Arc<AtomicUsize>,
    conns: Arc<Mutex<Vec<ConnId>>>,
}

impl Front {
    async fn start(certificate: &[u8], key: &[u8]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = ServerAddress::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = FakeServer::new();
        let current = Arc::new(Mutex::new(server_config(certificate, key)));
        let front = Self {
            address,
            server: server.clone(),
            certificate: Arc::clone(&current),
            tcp_accepts: Arc::new(AtomicUsize::new(0)),
            tls_sessions: Arc::new(AtomicUsize::new(0)),
            conns: Arc::new(Mutex::new(Vec::new())),
        };
        let (accepts, sessions, conns) = (
            Arc::clone(&front.tcp_accepts),
            Arc::clone(&front.tls_sessions),
            Arc::clone(&front.conns),
        );
        tokio::spawn(async move {
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                accepts.fetch_add(1, Ordering::SeqCst);
                let config = Arc::clone(&current.lock().unwrap_or_else(PoisonError::into_inner));
                let (server, sessions, conns) = (server.clone(), Arc::clone(&sessions), Arc::clone(&conns));
                tokio::spawn(async move {
                    let Ok(mut tls) = TlsAcceptor::from(config).accept(tcp).await else {
                        return;
                    };
                    sessions.fetch_add(1, Ordering::SeqCst);
                    let (id, mut fake) = server.connect();
                    conns.lock().unwrap_or_else(PoisonError::into_inner).push(id);
                    let _ = tokio::io::copy_bidirectional(&mut tls, &mut fake).await;
                });
            }
        });
        front
    }

    /// The certificate the next connections are served with.
    fn serve(&self, certificate: &[u8], key: &[u8]) {
        *self.certificate.lock().unwrap_or_else(PoisonError::into_inner) = server_config(certificate, key);
    }

    /// The chain the next connections are served with, leaf first.
    fn serve_chain(&self, chain: &[&[u8]], key: &[u8]) {
        *self.certificate.lock().unwrap_or_else(PoisonError::into_inner) = server_config_with_chain(chain, key);
    }

    fn config(&self) -> BotConfig {
        let mut config = BotConfig::new(self.address.host.clone(), self.address.port, "alice")
            .with_connection_budget(ConnectionBudget::unlimited());
        config.reconnect.initial_delay = Duration::from_millis(20);
        config
    }

    fn tcp_accepts(&self) -> usize {
        self.tcp_accepts.load(Ordering::SeqCst)
    }

    fn tls_sessions(&self) -> usize {
        self.tls_sessions.load(Ordering::SeqCst)
    }

    fn last_conn(&self) -> ConnId {
        *self
            .conns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last()
            .expect("a connection was made")
    }
}

/// The certificate report of the connected bot.
fn reported(bot: &Bot) -> Option<ServerCertificate> {
    bot.state()
        .connection()
        .and_then(|info| info.server_certificate.clone())
}

/// The report the bot is expected to carry.
fn report(pin: &[u8], trust: TrustBasis) -> ServerCertificate {
    ServerCertificate::new(pin_of(pin), trust)
}

async fn next(events: &mut Events) -> Event {
    let envelope = timeout(WAIT, events.recv())
        .await
        .expect("no event in time")
        .expect("the event stream ended");
    envelope.event.clone()
}

/// Skips events up to the next failed attempt and returns its error and retry delay.
async fn connect_failed(events: &mut Events) -> (ConnectError, Option<Duration>) {
    loop {
        if let Event::ConnectFailed { error, retry_in, .. } = next(events).await {
            return ((*error).clone(), retry_in);
        }
    }
}

async fn connected(events: &mut Events) -> Event {
    loop {
        let event = next(events).await;
        if matches!(event, Event::Connected { .. }) {
            return event;
        }
    }
}

async fn disconnected(events: &mut Events) {
    loop {
        if matches!(next(events).await, Event::Disconnected { .. }) {
            return;
        }
    }
}

fn untrusted(error: &ConnectError) -> (&CertificatePin, UntrustedReason) {
    match error {
        ConnectError::UntrustedCertificate { presented, reason, .. } => (presented, *reason),
        other => panic!("expected a refused certificate, got {other:?}"),
    }
}

#[tokio::test]
async fn without_trust_every_certificate_is_accepted_and_reported_not_checked() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let (bot, _events) = Bot::connect(front.config()).await.unwrap();
    assert_eq!(reported(&bot), Some(report(SELF_SIGNED, TrustBasis::NotChecked)));
    bot.shutdown().await;
}

#[tokio::test]
async fn first_use_accept_reports_first_use_with_the_presented_pin() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let config = front.config().with_trust(ServerTrust::new());
    let (bot, mut events) = Bot::connect(config).await.unwrap();
    assert_eq!(reported(&bot), Some(report(SELF_SIGNED, TrustBasis::FirstUse)));
    // The event's snapshot carries the same report.
    let Event::Connected { state, .. } = connected(&mut events).await else {
        panic!("not connected");
    };
    assert_eq!(
        state.connection().and_then(|info| info.server_certificate.clone()),
        Some(report(SELF_SIGNED, TrustBasis::FirstUse))
    );
    bot.shutdown().await;
}

#[tokio::test]
async fn a_reconnect_after_first_use_refuses_another_certificate() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let (bot, mut events) = Bot::connect(front.config().with_trust(ServerTrust::new()))
        .await
        .unwrap();
    assert_eq!(reported(&bot), Some(report(SELF_SIGNED, TrustBasis::FirstUse)));

    // The server's certificate is swapped (without a valid chain: no roots) and the connection is lost.
    front.serve(LEAF, LEAF_KEY);
    front.server.drop_connection(front.last_conn()).unwrap();
    disconnected(&mut events).await;

    let (error, retry_in) = connect_failed(&mut events).await;
    let (presented, reason) = untrusted(&error);
    assert_eq!(*presented, pin_of(LEAF));
    assert_eq!(reason, UntrustedReason::Changed);
    assert_eq!(retry_in, None);
    assert!(error.to_string().contains(&pin_of(LEAF).to_string()), "{error}");
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    // Nothing of the Mumble protocol reached the server of the second attempt.
    assert_eq!(front.tls_sessions(), 1);
}

#[tokio::test]
async fn a_configured_pin_is_reported_pinned() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let trust = ServerTrust::new()
        .with_pins(vec![pin_of(SELF_SIGNED)])
        .with_first_use(FirstUse::Refuse);
    let (bot, _events) = Bot::connect(front.config().with_trust(trust)).await.unwrap();
    assert_eq!(reported(&bot), Some(report(SELF_SIGNED, TrustBasis::Pinned)));
    bot.shutdown().await;
}

#[tokio::test]
async fn a_wrong_pin_refuses_before_any_mumble_byte() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let trust = ServerTrust::new().with_pins(vec![pin_of(LEAF)]);
    let Err(error) = Bot::connect(front.config().with_trust(trust)).await else {
        panic!("the connection must be refused");
    };
    let (presented, reason) = untrusted(&error);
    assert_eq!(*presented, pin_of(SELF_SIGNED));
    assert_eq!(reason, UntrustedReason::Changed);
    // The handshake ended inside TLS: the server completed no session, so no Mumble frame was read or written.
    assert_eq!(front.tcp_accepts(), 1);
    assert_eq!(front.tls_sessions(), 0);
}

#[tokio::test]
async fn first_use_refuse_refuses_and_reports_without_pins_or_roots() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let trust = ServerTrust::new().with_first_use(FirstUse::Refuse);
    let Err(error) = Bot::connect(front.config().with_trust(trust)).await else {
        panic!("the connection must be refused");
    };
    let (presented, reason) = untrusted(&error);
    assert_eq!(*presented, pin_of(SELF_SIGNED));
    assert_eq!(reason, UntrustedReason::NotValid);
    assert_eq!(front.tls_sessions(), 0);

    // The fetched fingerprint, once accepted, lets the next connection in.
    let trust = ServerTrust::new()
        .with_first_use(FirstUse::Refuse)
        .with_pins(vec![presented.clone()]);
    let (bot, _events) = Bot::connect(front.config().with_trust(trust)).await.unwrap();
    assert_eq!(reported(&bot), Some(report(SELF_SIGNED, TrustBasis::Pinned)));
    bot.shutdown().await;
}

#[tokio::test]
async fn a_valid_chain_is_pkix_without_pins() {
    let front = Front::start(LEAF, LEAF_KEY).await;
    let trust = ServerTrust::new().with_roots(roots()).with_first_use(FirstUse::Refuse);
    let (bot, _events) = Bot::connect(front.config().with_trust(trust)).await.unwrap();
    assert_eq!(reported(&bot), Some(report(LEAF, TrustBasis::Pkix)));
    bot.shutdown().await;
}

#[tokio::test]
async fn a_valid_chain_that_is_also_pinned_reports_pkix() {
    let front = Front::start(LEAF, LEAF_KEY).await;
    let trust = ServerTrust::new().with_roots(roots()).with_pins(vec![pin_of(LEAF)]);
    let (bot, _events) = Bot::connect(front.config().with_trust(trust)).await.unwrap();
    assert_eq!(reported(&bot), Some(report(LEAF, TrustBasis::Pkix)));
    bot.shutdown().await;
}

#[tokio::test]
async fn a_valid_chain_wins_over_a_wrong_pin() {
    let front = Front::start(LEAF, LEAF_KEY).await;
    let trust = ServerTrust::new()
        .with_roots(roots())
        .with_pins(vec![pin_of(SELF_SIGNED)])
        .with_first_use(FirstUse::Refuse);
    let (bot, _events) = Bot::connect(front.config().with_trust(trust)).await.unwrap();
    assert_eq!(reported(&bot), Some(report(LEAF, TrustBasis::Pkix)));
    bot.shutdown().await;
}

#[tokio::test]
async fn roots_that_do_not_cover_the_chain_fall_back_to_first_use() {
    // A self-signed certificate under roots that do not know it: the chain is not valid, nothing is pinned.
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let trust = ServerTrust::new().with_roots(roots());
    let (bot, _events) = Bot::connect(front.config().with_trust(trust)).await.unwrap();
    assert_eq!(reported(&bot), Some(report(SELF_SIGNED, TrustBasis::FirstUse)));
    bot.shutdown().await;
}

#[tokio::test]
async fn a_pkix_latch_refuses_another_invalid_leaf_as_changed() {
    let front = Front::start(LEAF, LEAF_KEY).await;
    let trust = ServerTrust::new().with_roots(roots());
    let (bot, mut events) = Bot::connect(front.config().with_trust(trust)).await.unwrap();
    assert_eq!(reported(&bot), Some(report(LEAF, TrustBasis::Pkix)));

    // The server now shows a self-signed certificate: with `FirstUse::Accept` and no configured pin, an unlatched
    // connector would accept it. The pin remembered from the valid chain refuses it.
    front.serve(SELF_SIGNED, SELF_SIGNED_KEY);
    front.server.drop_connection(front.last_conn()).unwrap();
    disconnected(&mut events).await;
    let (error, retry_in) = connect_failed(&mut events).await;
    let (presented, reason) = untrusted(&error);
    assert_eq!(*presented, pin_of(SELF_SIGNED));
    assert_eq!(reason, UntrustedReason::Changed);
    assert_eq!(retry_in, None);
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
}

#[tokio::test]
async fn a_renewed_valid_chain_replaces_the_remembered_pin() {
    let front = Front::start(LEAF, LEAF_KEY).await;
    let trust = ServerTrust::new().with_roots(roots());
    let (bot, mut events) = Bot::connect(front.config().with_trust(trust)).await.unwrap();
    assert_eq!(reported(&bot), Some(report(LEAF, TrustBasis::Pkix)));

    // A renewal: another certificate (another pin) with a valid chain is accepted and reported, so the consumer
    // stores the new pin.
    front.serve(RENEWED, RENEWED_KEY);
    front.server.drop_connection(front.last_conn()).unwrap();
    disconnected(&mut events).await;
    connected(&mut events).await;
    assert_eq!(reported(&bot), Some(report(RENEWED, TrustBasis::Pkix)));
    assert_ne!(pin_of(LEAF), pin_of(RENEWED));
    bot.shutdown().await;
}

#[tokio::test]
async fn a_refused_certificate_makes_exactly_one_attempt() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let trust = ServerTrust::new().with_first_use(FirstUse::Refuse);
    // The default reconnect policy retries every failure; a refusal stops the bot all the same.
    let (bot, mut events) = Bot::spawn(front.config().with_trust(trust)).unwrap();
    let (error, retry_in) = connect_failed(&mut events).await;
    assert_eq!(untrusted(&error).1, UntrustedReason::NotValid);
    assert_eq!(retry_in, None);
    // Longer than several retry delays (20 ms, doubling).
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(front.tcp_accepts(), 1);
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    while let Ok(Ok(envelope)) = timeout(Duration::from_millis(50), events.recv()).await {
        assert!(
            !matches!(envelope.event, Event::Connecting { .. }),
            "a second attempt started: {:?}",
            envelope.event
        );
    }
}

#[tokio::test]
async fn the_error_of_a_refusal_has_the_tls_error_as_its_source() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let trust = ServerTrust::new().with_first_use(FirstUse::Refuse);
    let Err(error) = Bot::connect(front.config().with_trust(trust)).await else {
        panic!("the connection must be refused");
    };
    let source = std::error::Error::source(&error).expect("the TLS error is the source");
    assert!(!source.to_string().is_empty());
    assert!(
        error.to_string().starts_with("the server certificate sha256:"),
        "{error}"
    );
}

#[tokio::test]
async fn an_unusable_trust_fails_closed_instead_of_accepting_everything() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let empty = ServerTrust::new().with_roots(Arc::new(RootCertStore::empty()));
    assert!(matches!(
        TcpTlsConnector::new(None, Duration::from_secs(5)).with_trust(empty.clone()),
        Err(ConfigError::Trust(TrustError::EmptyRoots))
    ));
    // `from_config` has no error to return: the connector keeps the problem and refuses to connect.
    let connector = TcpTlsConnector::from_config(&front.config().with_trust(empty));
    let error = connector
        .connect(&front.address, &ConnectionBudget::unlimited())
        .await
        .unwrap_err();
    assert!(
        matches!(error, ConnectError::Config(ConfigError::Trust(TrustError::EmptyRoots))),
        "{error:?}"
    );
    assert_eq!(front.tcp_accepts(), 0);
}

#[tokio::test]
async fn connect_runs_the_trust_checks_reports_the_certificate_and_remembers_the_pin() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let connector = TcpTlsConnector::new(None, Duration::from_secs(5))
        .with_trust(ServerTrust::new())
        .unwrap();
    let budget = ConnectionBudget::unlimited();
    // First use remembers the pin and reports it ...
    let first = connector.connect(&front.address, &budget).await.unwrap();
    assert_eq!(first.certificate, Some(report(SELF_SIGNED, TrustBasis::FirstUse)));
    // ... so another certificate is refused.
    front.serve(LEAF, LEAF_KEY);
    let error = connector.connect(&front.address, &budget).await.unwrap_err();
    assert_eq!(untrusted(&error).1, UntrustedReason::Changed);
    // A clone shares the memory.
    let error = connector.clone().connect(&front.address, &budget).await.unwrap_err();
    assert_eq!(untrusted(&error).1, UntrustedReason::Changed);
    // A connector of its own starts empty.
    let other = TcpTlsConnector::new(None, Duration::from_secs(5))
        .with_trust(ServerTrust::new())
        .unwrap();
    let accepted = other.connect(&front.address, &budget).await.unwrap();
    assert_eq!(accepted.certificate, Some(report(LEAF, TrustBasis::FirstUse)));
}

/// A connector outside the crate, over the fake server, that reports a certificate as `near` would wrap one.
struct Reporting {
    inner: Arc<support::FakeConnector>,
    certificate: ServerCertificate,
}

impl Connector for Reporting {
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
        Box::pin(async move {
            let transport = self.inner.connect(server, budget).await?;
            Ok(transport.with_certificate(self.certificate.clone()))
        })
    }
}

/// A connector that wraps the production one and implements `connect` only, as a wrapper written against the API can.
struct Wrapping(TcpTlsConnector);

impl Connector for Wrapping {
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
        self.0.connect(server, budget)
    }
}

#[tokio::test]
async fn a_wrapping_connector_forwards_the_certificate() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let inner = TcpTlsConnector::new(None, Duration::from_secs(5))
        .with_trust(ServerTrust::new())
        .unwrap();
    let (bot, _events) = Bot::connect_with(front.config(), Arc::new(Wrapping(inner)))
        .await
        .unwrap();
    // The report of the inner connector reaches the bot through the wrapper, which knows nothing about it.
    assert_eq!(reported(&bot), Some(report(SELF_SIGNED, TrustBasis::FirstUse)));
    assert_eq!(
        outcome(&bot).map(|outcome| outcome.verdict),
        Some(Verdict::Accepted(TrustBasis::FirstUse))
    );
    bot.shutdown().await;
}

#[tokio::test]
async fn a_wrapping_connector_forwards_the_refusal_and_the_remembered_pin() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let inner = TcpTlsConnector::new(None, Duration::from_secs(5))
        .with_trust(ServerTrust::new())
        .unwrap();
    let wrapper = Wrapping(inner);
    let budget = ConnectionBudget::unlimited();
    wrapper.connect(&front.address, &budget).await.unwrap();
    front.serve(LEAF, LEAF_KEY);
    let error = wrapper.connect(&front.address, &budget).await.unwrap_err();
    assert_eq!(untrusted(&error).1, UntrustedReason::Changed);
}

#[tokio::test]
async fn a_custom_connector_reports_its_certificate() {
    let connector = Arc::new(Reporting {
        inner: support::FakeConnector::new(FakeServer::new()),
        certificate: ServerCertificate::new(pin_of(LEAF), TrustBasis::Pinned),
    });
    let (bot, _events) = Bot::connect_with(support::config(), connector).await.unwrap();
    assert_eq!(reported(&bot), Some(report(LEAF, TrustBasis::Pinned)));
    bot.shutdown().await;
}

#[tokio::test]
async fn the_fake_reports_no_certificate() {
    let connector = support::FakeConnector::new(FakeServer::new());
    let (bot, _events) = Bot::connect_with(support::config(), connector).await.unwrap();
    assert!(bot.state().connection().is_some());
    assert_eq!(reported(&bot), None);
    bot.shutdown().await;
}

fn outcome(bot: &Bot) -> Option<CertificateOutcome> {
    bot.watch_certificate().borrow().clone()
}

#[tokio::test]
async fn a_lagging_subscriber_still_reads_the_refusal() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let mut config = front
        .config()
        .with_trust(ServerTrust::new().with_first_use(FirstUse::Refuse));
    config.limits.event_capacity = 1;
    let (bot, mut events) = Bot::spawn(config).unwrap();
    bot.wait_connected().await.unwrap_err();
    // `Connecting` and `ConnectFailed` overflowed the queue of one event: the stream lost the refusal ...
    assert!(matches!(events.recv().await, Err(EventsError::Lagged(_))));
    // ... the watch still holds it, after the bot stopped.
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    let outcome = outcome(&bot).expect("an outcome");
    assert_eq!(outcome.presented, pin_of(SELF_SIGNED));
    assert_eq!(outcome.verdict, Verdict::Refused(UntrustedReason::NotValid));
}

#[tokio::test]
async fn the_outcome_is_readable_after_the_bot_stopped() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let (bot, _events) = Bot::connect(front.config().with_trust(ServerTrust::new()))
        .await
        .unwrap();
    let receiver = bot.watch_certificate();
    bot.shutdown().await;
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    let outcome = receiver.borrow().clone().expect("an outcome");
    assert_eq!(outcome.presented, pin_of(SELF_SIGNED));
    assert_eq!(outcome.verdict, Verdict::Accepted(TrustBasis::FirstUse));
    assert_eq!(outcome.seq, 1);
    assert_eq!(outcome.attempt, 1);
}

#[tokio::test]
async fn the_outcome_precedes_connect_failed() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let config = front
        .config()
        .with_trust(ServerTrust::new().with_first_use(FirstUse::Refuse));
    let (bot, mut events) = Bot::spawn(config).unwrap();
    let receiver = bot.watch_certificate();
    // The moment the event is received, the outcome is there.
    let (error, _) = connect_failed(&mut events).await;
    let outcome = receiver.borrow().clone().expect("the outcome precedes the event");
    assert_eq!(outcome.verdict, Verdict::Refused(UntrustedReason::NotValid));
    assert_eq!(outcome.presented, *untrusted(&error).0);
    assert_eq!(outcome.attempt, 1);
}

#[tokio::test]
async fn the_outcome_precedes_connected() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let (bot, mut events) = Bot::spawn(front.config().with_trust(ServerTrust::new())).unwrap();
    connected(&mut events).await;
    let outcome = outcome(&bot).expect("the outcome precedes the event");
    assert_eq!(outcome.verdict, Verdict::Accepted(TrustBasis::FirstUse));
    bot.shutdown().await;
}

#[tokio::test]
async fn a_refusal_after_a_stable_connection_has_a_greater_seq_with_the_same_attempt() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let mut config = front.config().with_trust(ServerTrust::new());
    config.reconnect.reset_after = Duration::from_millis(10);
    let (bot, mut events) = Bot::connect(config).await.unwrap();
    let first = outcome(&bot).expect("the first outcome");
    // A connection that stays up for `reset_after` is stable: the attempts count from 1 again.
    tokio::time::sleep(Duration::from_millis(100)).await;
    front.serve(LEAF, LEAF_KEY);
    front.server.drop_connection(front.last_conn()).unwrap();
    disconnected(&mut events).await;
    connect_failed(&mut events).await;
    let second = outcome(&bot).expect("the refusal");
    assert_eq!(second.verdict, Verdict::Refused(UntrustedReason::Changed));
    assert_eq!(
        second.attempt, first.attempt,
        "the attempt counter starts again after a connection"
    );
    assert!(second.seq > first.seq, "{} > {}", second.seq, first.seq);
}

#[tokio::test]
async fn an_outcome_written_before_the_receiver_was_taken_is_seen_by_changed() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let (bot, _events) = Bot::connect(front.config().with_trust(ServerTrust::new()))
        .await
        .unwrap();
    // The outcome was written while nobody held a receiver.
    let mut receiver = bot.watch_certificate();
    timeout(Duration::from_secs(5), receiver.changed())
        .await
        .expect("changed() fires for the outcome written earlier")
        .unwrap();
    assert!(receiver.borrow().is_some());
    // Seen once: nothing more is pending.
    assert!(timeout(Duration::from_millis(100), receiver.changed()).await.is_err());
    bot.shutdown().await;
}

#[tokio::test]
async fn the_fake_writes_no_outcome() {
    let connector = support::FakeConnector::new(FakeServer::new());
    let (bot, _events) = Bot::connect_with(support::config(), connector).await.unwrap();
    assert_eq!(outcome(&bot), None);
    let mut receiver = bot.watch_certificate();
    assert!(timeout(Duration::from_millis(100), receiver.changed()).await.is_err());
    bot.shutdown().await;
}

#[tokio::test]
async fn a_pkix_latched_leaf_whose_chain_stops_validating_is_refused_no_longer_valid() {
    let front = Front::start(CHAINED, CHAINED_KEY).await;
    front.serve_chain(&[CHAINED, INTERMEDIATE], CHAINED_KEY);
    let trust = ServerTrust::new().with_roots(roots());
    let (bot, mut events) = Bot::connect(front.config().with_trust(trust)).await.unwrap();
    assert_eq!(reported(&bot), Some(report(CHAINED, TrustBasis::Pkix)));

    // The same leaf, now without its intermediate: the chain does not validate. A pinned leaf would be accepted
    // without a chain; a pin remembered from a valid chain is not that.
    front.serve_chain(&[CHAINED], CHAINED_KEY);
    front.server.drop_connection(front.last_conn()).unwrap();
    disconnected(&mut events).await;
    let (error, retry_in) = connect_failed(&mut events).await;
    let (presented, reason) = untrusted(&error);
    assert_eq!(*presented, pin_of(CHAINED));
    assert_eq!(reason, UntrustedReason::NoLongerValid);
    assert_eq!(retry_in, None);
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    assert_eq!(
        outcome(&bot).unwrap().verdict,
        Verdict::Refused(UntrustedReason::NoLongerValid)
    );
    assert_eq!(front.tls_sessions(), 1);
}

#[tokio::test]
async fn a_pkix_latched_leaf_is_accepted_again_when_its_chain_validates() {
    let front = Front::start(CHAINED, CHAINED_KEY).await;
    front.serve_chain(&[CHAINED, INTERMEDIATE], CHAINED_KEY);
    let (bot, mut events) = Bot::connect(front.config().with_trust(ServerTrust::new().with_roots(roots())))
        .await
        .unwrap();
    front.server.drop_connection(front.last_conn()).unwrap();
    disconnected(&mut events).await;
    connected(&mut events).await;
    assert_eq!(reported(&bot), Some(report(CHAINED, TrustBasis::Pkix)));
    bot.shutdown().await;
}

#[tokio::test]
async fn a_first_use_latch_still_accepts_its_leaf() {
    let front = Front::start(SELF_SIGNED, SELF_SIGNED_KEY).await;
    let (bot, mut events) = Bot::connect(front.config().with_trust(ServerTrust::new()))
        .await
        .unwrap();
    assert_eq!(reported(&bot), Some(report(SELF_SIGNED, TrustBasis::FirstUse)));
    front.server.drop_connection(front.last_conn()).unwrap();
    disconnected(&mut events).await;
    connected(&mut events).await;
    // The leaf of a first use is an acceptance pin: accepted without a chain, as pinned.
    assert_eq!(reported(&bot), Some(report(SELF_SIGNED, TrustBasis::Pinned)));
    bot.shutdown().await;
}
