#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! The identity presents its certificate to a server that requires client authentication.

use std::sync::Arc;

use mumble_bot::identity::Identity;
use rustls::DigitallySignedStruct;
use rustls::SignatureScheme;
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::{TlsAcceptor, TlsConnector};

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

#[tokio::test]
async fn tls_server_sees_client_certificate() {
    let identity = Identity::from_pem(PEM).unwrap();
    let expected = CertificateDer::pem_slice_iter(PEM).next().unwrap().unwrap();

    let (client_io, server_io) = tokio::io::duplex(16 * 1024);
    let acceptor = TlsAcceptor::from(server_config());
    let server = tokio::spawn(async move {
        let mut stream = acceptor.accept(server_io).await.unwrap();
        let presented = stream.get_ref().1.peer_certificates().unwrap().to_vec();
        let mut byte = [0_u8; 1];
        stream.read_exact(&mut byte).await.unwrap();
        stream.write_all(&byte).await.unwrap();
        stream.flush().await.unwrap();
        presented
    });

    let connector = TlsConnector::from(Arc::clone(identity.tls_config()));
    let mut client = connector
        .connect(ServerName::try_from("example.org").unwrap(), client_io)
        .await
        .unwrap();
    client.write_all(b"x").await.unwrap();
    let mut echo = [0_u8; 1];
    client.read_exact(&mut echo).await.unwrap();
    assert_eq!(&echo, b"x");

    let presented = server.await.unwrap();
    assert_eq!(presented.len(), 1);
    assert_eq!(presented[0], expected);
}

#[tokio::test]
async fn server_requiring_a_certificate_refuses_a_client_without_one() {
    // Control for the test above: the same server rejects a client that presents no identity, so the success
    // there is due to the identity and not to a permissive server.
    let (client_io, server_io) = tokio::io::duplex(16 * 1024);
    let acceptor = TlsAcceptor::from(server_config());
    let server = tokio::spawn(async move { acceptor.accept(server_io).await.is_err() });

    let config = mumble_client::tls::client_config();
    let connector = TlsConnector::from(Arc::new(config));
    let client = connector
        .connect(ServerName::try_from("example.org").unwrap(), client_io)
        .await;
    // TLS 1.3 reports the missing certificate on the first read after the handshake, so drive one read.
    if let Ok(mut stream) = client {
        let mut buffer = [0_u8; 1];
        let _ = stream.read(&mut buffer).await;
    }
    assert!(server.await.unwrap(), "the server must refuse the handshake");
}
