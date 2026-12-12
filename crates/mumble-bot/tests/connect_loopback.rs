#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! `TcpTlsConnector` against a real TLS server on a loopback socket.

use std::time::{Duration, Instant};

use mumble_bot::budget::ConnectionBudget;
use mumble_bot::config::ServerAddress;
use mumble_bot::connect::{ConnectError, Connector, TcpTlsConnector};
use mumble_bot::identity::Identity;
use std::sync::Arc;
use tokio::net::TcpListener;

use rustls::DigitallySignedStruct;
use rustls::SignatureScheme;
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::TlsAcceptor;

const PEM: &[u8] = include_bytes!("fixtures/identity_pkcs1.pem");

/// Accepts any client certificate and insists that one is presented, as a Mumble server does for registered users.
#[derive(Debug)]
struct RequireAnyClientCert(Arc<CryptoProvider>);

impl ClientCertVerifier for RequireAnyClientCert {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn server_config() -> Arc<rustls::ServerConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let chain = CertificateDer::pem_slice_iter(PEM)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(PEM).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(Arc::new(RequireAnyClientCert(provider)))
        .with_single_cert(chain, key)
        .unwrap();
    Arc::new(config)
}

async fn listener() -> (TcpListener, ServerAddress) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, ServerAddress::new("127.0.0.1", port))
}

#[tokio::test]
async fn connector_presents_the_identity_and_reports_the_udp_peer() {
    let (listener, address) = listener().await;
    let expected = CertificateDer::pem_slice_iter(PEM).next().unwrap().unwrap();
    let acceptor = TlsAcceptor::from(server_config());
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut stream = acceptor.accept(tcp).await.unwrap();
        let presented = stream.get_ref().1.peer_certificates().unwrap().to_vec();
        let mut byte = [0_u8; 1];
        stream.read_exact(&mut byte).await.unwrap();
        stream.write_all(&byte).await.unwrap();
        stream.flush().await.unwrap();
        presented
    });

    let identity = Identity::from_pem(PEM).unwrap();
    let connector = TcpTlsConnector::new(Some(&identity), Duration::from_secs(10));
    let budget = ConnectionBudget::unlimited();
    let mut transport = connector.connect(&address, &budget).await.unwrap();
    assert_eq!(transport.udp_peer.map(|peer| peer.port()), Some(address.port));
    transport.stream.write_all(b"x").await.unwrap();
    let mut echo = [0_u8; 1];
    transport.stream.read_exact(&mut echo).await.unwrap();
    assert_eq!(&echo, b"x");

    let presented = server.await.unwrap();
    assert_eq!(presented, [expected]);
}

#[tokio::test]
async fn connection_refused_is_a_tcp_error() {
    let (listener, address) = listener().await;
    drop(listener);
    let connector = TcpTlsConnector::new(None, Duration::from_secs(10));
    let error = connector
        .connect(&address, &ConnectionBudget::unlimited())
        .await
        .unwrap_err();
    assert!(matches!(error, ConnectError::Tcp(_)), "{error:?}");
}

#[tokio::test]
async fn a_peer_that_never_answers_tls_times_out() {
    let (listener, address) = listener().await;
    let accept = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        // Hold the socket open without speaking TLS.
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(tcp);
    });
    let connector = TcpTlsConnector::new(None, Duration::from_millis(200));
    let started = Instant::now();
    let error = connector
        .connect(&address, &ConnectionBudget::unlimited())
        .await
        .unwrap_err();
    assert!(matches!(error, ConnectError::Timeout), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    accept.abort();
}

#[tokio::test]
async fn every_connection_reserves_an_attempt_in_the_budget() {
    let (listener, address) = listener().await;
    let acceptor = TlsAcceptor::from(server_config());
    tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let _ = acceptor.accept(tcp).await;
            });
        }
    });
    let identity = Identity::from_pem(PEM).unwrap();
    let connector = TcpTlsConnector::new(Some(&identity), Duration::from_secs(10));
    let budget = ConnectionBudget::new(1, Duration::from_millis(400));
    connector.connect(&address, &budget).await.unwrap();
    let started = Instant::now();
    connector.connect(&address, &budget).await.unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(300),
        "the second attempt waited for a slot"
    );
}

#[tokio::test]
async fn a_tls_failure_spends_one_slot() {
    let (listener, address) = listener().await;
    tokio::spawn(async move {
        loop {
            let (mut tcp, _) = listener.accept().await.unwrap();
            // Not a TLS record: the handshake fails after the TCP connect completed.
            let _ = tcp.write_all(b"HTTP/1.0 400 Bad Request\r\n\r\n").await;
            let _ = tcp.shutdown().await;
        }
    });
    let connector = TcpTlsConnector::new(None, Duration::from_secs(10));
    let budget = ConnectionBudget::new(1, Duration::from_millis(400));
    let error = connector.connect(&address, &budget).await.unwrap_err();
    assert!(matches!(error, ConnectError::Tls(_)), "{error:?}");
    // The failed attempt is dated at its TCP connect, so the next attempt waits for the window.
    let started = Instant::now();
    let error = connector.connect(&address, &budget).await.unwrap_err();
    assert!(matches!(error, ConnectError::Tls(_)), "{error:?}");
    assert!(
        started.elapsed() >= Duration::from_millis(300),
        "the second attempt waited for a slot: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn the_slot_is_dated_at_the_tcp_connect_not_at_the_end_of_the_attempt() {
    let (listener, address) = listener().await;
    tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            // The TCP connect completes and TLS never starts: the attempt ends by its timeout.
            let (tcp, _) = listener.accept().await.unwrap();
            held.push(tcp);
        }
    });
    let connector = TcpTlsConnector::new(None, Duration::from_millis(300));
    let budget = ConnectionBudget::new(1, Duration::from_millis(900));
    let first = Instant::now();
    let error = connector.connect(&address, &budget).await.unwrap_err();
    assert!(matches!(error, ConnectError::Timeout), "{error:?}");
    assert!(first.elapsed() >= Duration::from_millis(250));
    // The window opened at the TCP connect: about 600 ms are left when the first attempt ends. Dated at the end of the
    // attempt, the wait would be about 900 ms.
    let second = Instant::now();
    let error = connector.connect(&address, &budget).await.unwrap_err();
    assert!(matches!(error, ConnectError::Timeout), "{error:?}");
    let waited = second.elapsed().saturating_sub(Duration::from_millis(300));
    assert!(
        waited >= Duration::from_millis(450) && waited < Duration::from_millis(800),
        "waited {waited:?}"
    );
}
