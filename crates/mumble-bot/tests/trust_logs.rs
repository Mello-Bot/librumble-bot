#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! The log records of a refused certificate. Alone in its test binary: the interest in a log callsite is cached
//! process-wide, so a capture is only reliable when no other test runs before it.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mumble_bot::bot::Bot;
use mumble_bot::budget::ConnectionBudget;
use mumble_bot::config::BotConfig;
use mumble_bot::event::Event;
use mumble_bot::trust::{CertificatePin, FirstUse, ServerTrust};

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const SELF_SIGNED: &[u8] = include_bytes!("fixtures/selfsigned_cert.der");
const SELF_SIGNED_KEY: &[u8] = include_bytes!("fixtures/selfsigned_key.der");

/// Collects the records of the current thread: (target, text with its fields).
#[derive(Default, Clone)]
struct Captured(Arc<Mutex<Vec<(String, String)>>>);

struct Text(String);

impl tracing::field::Visit for Text {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl tracing::Subscriber for Captured {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut text = Text(String::new());
        event.record(&mut text);
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((event.metadata().target().to_owned(), text.0));
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// A TLS listener that completes no Mumble session: the bot's refusal happens inside the handshake.
async fn listener() -> u16 {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(SELF_SIGNED.to_vec())],
            PrivateKeyDer::from(PrivatePkcs8KeyDer::from(SELF_SIGNED_KEY.to_vec())),
        )
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let _ = acceptor.accept(tcp).await;
            });
        }
    });
    port
}

#[tokio::test]
async fn a_refusal_is_logged_with_the_pin_only_under_the_trust_target() {
    let captured = Captured::default();
    let _guard = tracing::subscriber::set_default(captured.clone());
    let port = listener().await;
    let pin = mumble_client::tls::CertificatePin::of(
        &CertificateDer::from(SELF_SIGNED.to_vec()),
        mumble_client::tls::PinAlgorithm::Sha256,
    )
    .to_string();
    assert!(pin.parse::<CertificatePin>().is_ok());
    let config = BotConfig::new("127.0.0.1", port, "alice")
        .with_connection_budget(ConnectionBudget::unlimited())
        .with_trust(ServerTrust::new().with_first_use(FirstUse::Refuse));
    let (bot, mut events) = Bot::spawn(config).unwrap();
    loop {
        let envelope = tokio::time::timeout(Duration::from_secs(20), events.recv())
            .await
            .expect("no event in time")
            .expect("the event stream ended");
        if matches!(envelope.event, Event::ConnectFailed { .. }) {
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(bot);

    let records = captured.0.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let with_pin: Vec<_> = records.iter().filter(|(_, text)| text.contains(&pin)).collect();
    assert!(!with_pin.is_empty(), "the refusal is logged with its pin: {records:?}");
    for (target, text) in &with_pin {
        assert_eq!(
            target, "mumble_bot::trust",
            "the pin leaked into a record of {target}: {text}"
        );
    }
    // The generic record exists, names the kind and carries no fingerprint.
    assert!(
        records
            .iter()
            .any(|(target, text)| target != "mumble_bot::trust" && text.contains("untrusted certificate")),
        "{records:?}"
    );
}
