//! The bot's TLS client identity, loaded from PEM.
//!
//! A registered Mumble user is recognised by the TLS client certificate it presents. Mello keeps the identity of a
//! bot in one PEM file holding a PKCS#1 RSA private key and its certificate; [`Identity::from_pem`] reads that layout
//! and any other order or key encoding rustls accepts (PKCS#8, SEC1).

use std::fmt;
use std::sync::Arc;

use rustls::pki_types::pem::{Error as PemError, PemObject};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use thiserror::Error;

/// Why an [`Identity`] could not be built.
///
/// The messages never contain key material or file contents.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum IdentityError {
    /// The PEM data holds no certificate.
    #[error("the PEM data contains no certificate")]
    NoCertificate,
    /// The PEM data holds no private key.
    #[error("the PEM data contains no private key")]
    NoPrivateKey,
    /// The PEM data is malformed. The inner error is available through `Debug` only; its text may quote a byte
    /// of the input, so it is not part of the message.
    #[error("the PEM data is malformed")]
    Pem(PemError),
    /// The key does not match the certificate or is not usable by the TLS provider.
    #[error("the TLS provider rejected the identity: {0}")]
    Tls(#[from] rustls::Error),
}

/// A TLS client certificate and private key, prepared once and shared by every connection of a bot.
///
/// Cloning is cheap (the prepared TLS configuration is shared). `Debug` prints no key or certificate data.
#[derive(Clone)]
pub struct Identity {
    config: Arc<rustls::ClientConfig>,
}

impl Identity {
    /// Reads a certificate chain and a private key from PEM text, in either order.
    ///
    /// The first private key found is used (PKCS#1, PKCS#8 or SEC1) together with every certificate, the leaf
    /// first as the file lists them.
    ///
    /// # Errors
    ///
    /// [`IdentityError::NoCertificate`] or [`IdentityError::NoPrivateKey`] when the respective item is absent
    /// (the certificate is checked first),
    /// [`IdentityError::Pem`] when the text is malformed, [`IdentityError::Tls`] when the key does not match the
    /// certificate.
    pub fn from_pem(pem: &[u8]) -> Result<Self, IdentityError> {
        let chain = CertificateDer::pem_slice_iter(pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(IdentityError::Pem)?;
        if chain.is_empty() {
            return Err(IdentityError::NoCertificate);
        }
        let key = match PrivateKeyDer::from_pem_slice(pem) {
            Ok(key) => key,
            Err(PemError::NoItemsFound) => return Err(IdentityError::NoPrivateKey),
            Err(error) => return Err(IdentityError::Pem(error)),
        };
        Self::from_der(chain, key)
    }

    /// Builds an identity from DER certificates (leaf first) and a DER private key.
    ///
    /// # Errors
    ///
    /// [`IdentityError::NoCertificate`] for an empty chain, [`IdentityError::Tls`] when the key does not match the
    /// leaf certificate or cannot be parsed.
    pub fn from_der(chain: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>) -> Result<Self, IdentityError> {
        if chain.is_empty() {
            return Err(IdentityError::NoCertificate);
        }
        let config = mumble_client::tls::client_config_with_client_auth(chain, key)?;
        Ok(Self {
            config: Arc::new(config),
        })
    }

    /// The prepared TLS client configuration: the identity as client certificate and Mumble's accept-any-server
    /// certificate verifier (trust is decided above the transport).
    pub fn tls_config(&self) -> &Arc<rustls::ClientConfig> {
        &self.config
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Identity(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MELLO_PEM: &[u8] = include_bytes!("../tests/fixtures/identity_pkcs1.pem");
    const PKCS8_KEY_PEM: &[u8] = include_bytes!("../tests/fixtures/other_key_pkcs8.pem");

    const CERT_BEGIN: &str = "-----BEGIN CERTIFICATE-----";

    fn split_key_and_cert() -> (String, String) {
        let text = std::str::from_utf8(MELLO_PEM).unwrap();
        let at = text.find(CERT_BEGIN).unwrap();
        (text[..at].to_owned(), text[at..].to_owned())
    }

    #[test]
    fn identity_from_mello_pem_layout() {
        assert!(Identity::from_pem(MELLO_PEM).is_ok());
    }

    #[test]
    fn identity_cert_then_key() {
        let (key, cert) = split_key_and_cert();
        let reordered = format!("{cert}{key}");
        assert!(Identity::from_pem(reordered.as_bytes()).is_ok());
    }

    #[test]
    fn identity_tolerates_text_around_sections() {
        let (key, cert) = split_key_and_cert();
        let noisy = format!("Bag Attributes\n    friendlyName: bot\n{key}\n\n{cert}trailing text\n");
        assert!(Identity::from_pem(noisy.as_bytes()).is_ok());
    }

    #[test]
    fn identity_without_key_fails() {
        let (_, cert) = split_key_and_cert();
        let error = Identity::from_pem(cert.as_bytes()).unwrap_err();
        assert!(matches!(error, IdentityError::NoPrivateKey), "{error:?}");
    }

    #[test]
    fn identity_without_certificate_fails() {
        let (key, _) = split_key_and_cert();
        let error = Identity::from_pem(key.as_bytes()).unwrap_err();
        assert!(matches!(error, IdentityError::NoCertificate), "{error:?}");
    }

    #[test]
    fn identity_from_empty_input_fails() {
        assert!(matches!(Identity::from_pem(b""), Err(IdentityError::NoCertificate)));
        assert!(matches!(
            Identity::from_pem(b"not a pem file\n"),
            Err(IdentityError::NoCertificate)
        ));
    }

    #[test]
    fn identity_key_mismatch_fails() {
        let (_, cert) = split_key_and_cert();
        let mismatched = format!("{}{cert}", std::str::from_utf8(PKCS8_KEY_PEM).unwrap());
        let error = Identity::from_pem(mismatched.as_bytes()).unwrap_err();
        assert!(matches!(error, IdentityError::Tls(_)), "{error:?}");
    }

    #[test]
    fn identity_truncated_section_is_a_pem_error() {
        let (key, cert) = split_key_and_cert();
        let truncated = format!("{key}{}", &cert[..cert.len() / 2]);
        let error = Identity::from_pem(truncated.as_bytes()).unwrap_err();
        assert!(matches!(error, IdentityError::Pem(_)), "{error:?}");
    }

    #[test]
    fn identity_from_der_rejects_empty_chain() {
        let key = PrivateKeyDer::from_pem_slice(MELLO_PEM).unwrap();
        assert!(matches!(
            Identity::from_der(Vec::new(), key),
            Err(IdentityError::NoCertificate)
        ));
    }

    #[test]
    fn secret_and_identity_debug_are_redacted() {
        let identity = Identity::from_pem(MELLO_PEM).unwrap();
        assert_eq!(format!("{identity:?}"), "Identity(<redacted>)");
        assert_eq!(format!("{identity:#?}"), "Identity(<redacted>)");
        assert_eq!(format!("{:?}", crate::secret::Secret::from("pw")), "<redacted>");
    }

    #[test]
    fn error_messages_do_not_quote_input() {
        let error =
            Identity::from_pem(b"-----BEGIN CERTIFICATE-----\n!!!secret!!!\n-----END CERTIFICATE-----\n").unwrap_err();
        assert!(!error.to_string().contains("secret"));
        assert!(matches!(error, IdentityError::Pem(_)), "{error:?}");
    }
}
