//! Trust in the certificate of a Mumble server: pins, roots and the rule for a first contact.
//!
//! Murmur creates a self-signed certificate on first start, so most servers cannot be checked by chain alone. The
//! bot follows the official client's combination and the usual practice for unattended clients:
//!
//! 1. a certificate whose chain is valid for the host under the configured [`ServerTrust::roots`] is accepted
//!    (PKIX, RFC 5280 path validation and RFC 6125 name check, done by rustls);
//! 2. otherwise a certificate whose pin is known is accepted (certificate pinning, the pin being the digest of the
//!    DER of the leaf, as RFC 6698 DANE-EE "3 0 1" and RFC 7469 name a pin);
//! 3. otherwise [`ServerTrust::first_use`] decides (trust on first use, as SSH host keys, RFC 4251 section 4.1).
//!
//! A [`ServerTrust`] set in `BotConfig::trust` switches the check on; without it a bot accepts every certificate
//! and reports it as [`TrustBasis::NotChecked`]. A refusal ends the TLS handshake before anything of the Mumble
//! protocol is written, so the password and the client certificate never reach the server.
//!
//! # What the bot remembers
//!
//! A [`TcpTlsConnector`](crate::connect::TcpTlsConnector) with a [`ServerTrust`] remembers, in memory and for its
//! own lifetime, the pin of the certificate it accepted for a server on first use or by PKIX. A later connection to
//! the same server must show a valid chain or a known pin; another certificate is refused as
//! [`UntrustedReason::Changed`]. A valid chain with another pin is accepted (a renewal) and replaces the remembered
//! pin. The memory is lost when the connector is dropped: after a restart the protection rests on
//! [`ServerTrust::pins`] alone, so the consumer stores every pin reported as [`TrustBasis::FirstUse`] or
//! [`TrustBasis::Pkix`] and passes it again.
//!
//! # Logs
//!
//! Every log record that contains a presented fingerprint or a certificate refusal is emitted with the target
//! `mumble_bot::trust`, so that a consumer can filter them as one group (for example to keep them out of an error
//! reporting service). A pin is the digest of a public certificate, not a secret.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use mumble_client::tls as link;
use rustls::RootCertStore;
use rustls::client::VerifierBuilderError;
use thiserror::Error;

/// The hash a [`CertificatePin`] is computed with.
///
/// A closed set chosen by the configuration; the server has no say in it (RFC 7696).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum PinAlgorithm {
    /// SHA-256 (FIPS 180-4); text prefix `sha256`.
    #[default]
    Sha256,
}

impl PinAlgorithm {
    /// The bot's algorithm for a library algorithm, `None` for one this crate does not map.
    fn from_link(algorithm: link::PinAlgorithm) -> Option<Self> {
        match algorithm {
            link::PinAlgorithm::Sha256 => Some(Self::Sha256),
            // `#[non_exhaustive]` upstream: an algorithm added there has no bot variant until one is added here, and
            // `CertificatePin::from_str` refuses such a pin, so no wrapped pin reaches this arm.
            _ => None,
        }
    }

    /// The name used in the text form of a pin.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
        }
    }
}

impl fmt::Display for PinAlgorithm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A pin of a server certificate: the digest of the DER of the leaf certificate, with its algorithm.
///
/// The text form (`Display`, [`FromStr`]) is `sha256:` and the lower-case hex digest. Parsing also accepts upper case
/// and `:` between the bytes after the prefix (the form a certificate viewer shows), and ignores surrounding white
/// space; a digest without the prefix is refused, because a pin that does not say what it hashes is not a pin. A
/// pin identifies a certificate, not a key: a renewed certificate has another pin.
///
/// Not secret: `Debug` prints the text form.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct CertificatePin(link::CertificatePin);

impl CertificatePin {
    /// The algorithm that made the digest.
    pub fn algorithm(&self) -> PinAlgorithm {
        // Every wrapped pin has an algorithm the bot maps (see `from_link`); the default is never returned.
        PinAlgorithm::from_link(self.0.algorithm()).unwrap_or_default()
    }

    /// The digest bytes.
    pub fn digest(&self) -> &[u8] {
        self.0.digest()
    }
}

impl fmt::Display for CertificatePin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for CertificatePin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl FromStr for CertificatePin {
    type Err = PinParseError;

    /// Reads `<algorithm>:<hex digest>`; see the type's documentation for the accepted forms.
    ///
    /// # Errors
    ///
    /// [`PinParseError`]; an unknown algorithm is an error, never "no pin".
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let pin = link::CertificatePin::from_str(text).map_err(PinParseError::from_link)?;
        if PinAlgorithm::from_link(pin.algorithm()).is_none() {
            return Err(PinParseError::UnknownAlgorithm(pin.algorithm().to_string()));
        }
        Ok(Self(pin))
    }
}

/// Why a pin could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PinParseError {
    /// No `<algorithm>:` prefix, including a bare digest.
    #[error("the pin has no algorithm prefix such as `sha256:`")]
    MissingAlgorithm,
    /// A prefix that names no [`PinAlgorithm`].
    #[error("unknown pin algorithm {0:?}")]
    UnknownAlgorithm(String),
    /// The digest is not hexadecimal.
    #[error("the pin digest is not hexadecimal")]
    InvalidHex,
    /// The digest has the wrong length for its algorithm.
    #[error("a {algorithm} digest is {expected} bytes long, not {found}")]
    WrongLength {
        /// The algorithm the pin names.
        algorithm: PinAlgorithm,
        /// The digest length it needs, in bytes.
        expected: usize,
        /// The length that was given, in bytes.
        found: usize,
    },
}

impl PinParseError {
    fn from_link(error: link::PinParseError) -> Self {
        match error {
            link::PinParseError::MissingAlgorithm => Self::MissingAlgorithm,
            link::PinParseError::UnknownAlgorithm(name) => Self::UnknownAlgorithm(name),
            link::PinParseError::WrongLength {
                algorithm,
                expected,
                found,
            } => match PinAlgorithm::from_link(algorithm) {
                Some(algorithm) => Self::WrongLength {
                    algorithm,
                    expected,
                    found,
                },
                None => Self::UnknownAlgorithm(algorithm.to_string()),
            },
            // `InvalidHex`, and `#[non_exhaustive]` upstream: a reason added there is reported as an unreadable digest.
            _ => Self::InvalidHex,
        }
    }
}

/// What a bot does with a server for which it knows no pin and whose chain is not valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum FirstUse {
    /// Accept, report it as [`TrustBasis::FirstUse`] and remember the pin in memory. The password goes to a server
    /// that was not verified: see [`ServerTrust`].
    #[default]
    Accept,
    /// Refuse it with [`UntrustedReason::NotValid`]; the presented pin is in the error and the bot stops.
    Refuse,
}

/// How a bot trusts the server certificate. Set in `BotConfig::trust`; `None` there means "no check".
///
/// The pins a connector accepts are remembered in memory for its lifetime only: after a restart the protection
/// rests on [`pins`](Self::pins) alone.
///
/// # Trust on first use
///
/// With [`FirstUse::Accept`], on the first connection of a connector (no pin known) an attacker in the network
/// path can present a self-signed certificate. It is accepted and reported as [`TrustBasis::FirstUse`], and the
/// password and the access tokens go to the attacker, even when roots are configured (a public server is then
/// reduced to first use). That is inherent to trust on first use. [`FirstUse::Refuse`] has no such window: with it a
/// consumer fetches the fingerprint through the refusal and lets a person accept it.
///
/// `Debug` prints the pins and the number of roots.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct ServerTrust {
    /// Pins of certificates accepted without a valid chain (several allow a planned change).
    pub pins: Vec<CertificatePin>,
    /// Trust anchors for PKIX validation; `None`: no PKIX path.
    pub roots: Option<Arc<RootCertStore>>,
    /// The rule for a server with no known pin and no valid chain.
    pub first_use: FirstUse,
    /// The algorithm of the presented pin the bot reports and remembers (SHA-256 by default).
    pub pin_algorithm: PinAlgorithm,
}

impl ServerTrust {
    /// A trust with no pin and no roots, [`FirstUse::Accept`] and SHA-256.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the pins.
    #[must_use]
    pub fn with_pins(mut self, pins: Vec<CertificatePin>) -> Self {
        self.pins = pins;
        self
    }

    /// Sets the trust anchors for PKIX validation.
    #[must_use]
    pub fn with_roots(mut self, roots: Arc<RootCertStore>) -> Self {
        self.roots = Some(roots);
        self
    }

    /// Sets the rule for a server with no known pin and no valid chain.
    #[must_use]
    pub fn with_first_use(mut self, first_use: FirstUse) -> Self {
        self.first_use = first_use;
        self
    }

    /// Sets the algorithm of the presented pin.
    #[must_use]
    pub fn with_pin_algorithm(mut self, algorithm: PinAlgorithm) -> Self {
        self.pin_algorithm = algorithm;
        self
    }

    /// Checks that the PKIX verifier can be built from the roots.
    ///
    /// # Errors
    ///
    /// [`TrustError`].
    pub(crate) fn validate(&self) -> Result<(), TrustError> {
        if let Some(roots) = &self.roots {
            let mut scratch = mumble_client::tls::client_config();
            link::pin_or_pkix_server_certificate(&mut scratch, Vec::new(), Arc::clone(roots))
                .map_err(TrustError::from_verifier)?;
        }
        Ok(())
    }
}

impl fmt::Debug for ServerTrust {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerTrust")
            .field("pins", &self.pins)
            .field("roots", &self.roots.as_ref().map(|roots| roots.roots.len()))
            .field("first_use", &self.first_use)
            .field("pin_algorithm", &self.pin_algorithm)
            .finish()
    }
}

/// Why the certificate of a connected server was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TrustBasis {
    /// No [`ServerTrust`] is configured: every certificate is accepted.
    NotChecked,
    /// The chain is valid for the host under the configured roots (reported first, even when a pin also matches).
    Pkix,
    /// The leaf matches a configured or remembered pin, and the chain is not valid (or no roots are configured).
    Pinned,
    /// No known pin, no valid chain: accepted by [`FirstUse::Accept`]. The consumer stores the pin.
    FirstUse,
}

/// The certificate a connected server presented.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerCertificate {
    /// The pin of the presented leaf, with [`ServerTrust::pin_algorithm`] (SHA-256 without a [`ServerTrust`]).
    pub pin: CertificatePin,
    /// Why it was accepted.
    pub trust: TrustBasis,
}

impl ServerCertificate {
    /// A report, for connectors and tests outside this crate.
    pub fn new(pin: CertificatePin, trust: TrustBasis) -> Self {
        Self { pin, trust }
    }
}

/// Why a server certificate was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UntrustedReason {
    /// A pin is known (configured or remembered), the leaf matches none, and the chain is not valid.
    Changed,
    /// No pin is known, the chain is not valid, and [`FirstUse::Refuse`] is set.
    NotValid,
}

impl fmt::Display for UntrustedReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed => f.write_str("it differs from the known certificate and its chain is not valid"),
            Self::NotValid => f.write_str("it is not known and its chain is not valid"),
        }
    }
}

/// Why a [`ServerTrust`] cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum TrustError {
    /// `roots` holds no trust anchor.
    #[error("the trust roots hold no certificate")]
    EmptyRoots,
    /// rustls refused to build the PKIX verifier for another reason; its text.
    #[error("the PKIX verifier cannot be built: {0}")]
    Verifier(String),
}

impl TrustError {
    fn from_verifier(error: VerifierBuilderError) -> Self {
        match error {
            VerifierBuilderError::NoRootAnchors => Self::EmptyRoots,
            other => Self::Verifier(other.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn pin() -> CertificatePin {
        format!("sha256:{DIGEST}").parse().unwrap()
    }

    #[test]
    fn pin_text_round_trips() {
        let pin = pin();
        assert_eq!(pin.to_string(), format!("sha256:{DIGEST}"));
        assert_eq!(pin.to_string().parse::<CertificatePin>().unwrap(), pin);
        assert_eq!(pin.algorithm(), PinAlgorithm::Sha256);
        assert_eq!(pin.digest().len(), 32);
        assert_eq!(pin.digest()[1], 0x11);
        assert_eq!(format!("{pin:?}"), format!("CertificatePin(sha256:{DIGEST})"));
    }

    #[test]
    fn pin_parsing_accepts_the_forms_of_a_certificate_viewer() {
        let upper = format!("sha256:{}", DIGEST.to_uppercase());
        assert_eq!(upper.parse::<CertificatePin>().unwrap(), pin());
        let separated: Vec<String> = DIGEST
            .as_bytes()
            .chunks(2)
            .map(|pair| String::from_utf8(pair.to_vec()).unwrap())
            .collect();
        let colons = format!("SHA256:{}", separated.join(":").to_uppercase());
        assert_eq!(colons.parse::<CertificatePin>().unwrap(), pin());
        assert_eq!(format!("  sha256:{DIGEST}\n").parse::<CertificatePin>().unwrap(), pin());
    }

    #[test]
    fn pin_parse_errors() {
        assert_eq!(DIGEST.parse::<CertificatePin>(), Err(PinParseError::MissingAlgorithm));
        assert_eq!("".parse::<CertificatePin>(), Err(PinParseError::MissingAlgorithm));
        assert_eq!(
            format!("md5:{DIGEST}").parse::<CertificatePin>(),
            Err(PinParseError::UnknownAlgorithm("md5".to_owned()))
        );
        assert_eq!(
            format!("sha256:{}zz", &DIGEST[..62]).parse::<CertificatePin>(),
            Err(PinParseError::InvalidHex)
        );
        assert_eq!("sha256:abc".parse::<CertificatePin>(), Err(PinParseError::InvalidHex));
        assert_eq!(
            "sha256:00ff".parse::<CertificatePin>(),
            Err(PinParseError::WrongLength {
                algorithm: PinAlgorithm::Sha256,
                expected: 32,
                found: 2,
            })
        );
        // A stray `:` that is not between bytes.
        assert_eq!(
            format!("sha256:{DIGEST}:").parse::<CertificatePin>(),
            Err(PinParseError::InvalidHex)
        );
        assert_eq!(
            format!("sha256:0:{}", &DIGEST[2..]).parse::<CertificatePin>(),
            Err(PinParseError::InvalidHex)
        );
        for error in [
            PinParseError::MissingAlgorithm,
            PinParseError::UnknownAlgorithm("md5".to_owned()),
            PinParseError::InvalidHex,
        ] {
            assert!(!error.to_string().is_empty());
        }
    }

    #[test]
    fn a_pin_of_an_unmapped_algorithm_is_never_wrapped() {
        // The library has one algorithm and the bot maps it, so no unmapped pin can be built here. The guarantee is
        // structural: `from_str` refuses what `PinAlgorithm::from_link` does not map. This test pins the mapping of
        // the algorithm the library has.
        assert_eq!(
            PinAlgorithm::from_link(link::PinAlgorithm::Sha256),
            Some(PinAlgorithm::Sha256)
        );
        assert_eq!(PinAlgorithm::default(), PinAlgorithm::Sha256);
        assert_eq!(PinAlgorithm::Sha256.to_string(), "sha256");
    }

    #[test]
    fn server_trust_builders_set_their_field() {
        let roots = Arc::new(RootCertStore::empty());
        let trust = ServerTrust::new()
            .with_pins(vec![pin()])
            .with_roots(Arc::clone(&roots))
            .with_first_use(FirstUse::Refuse)
            .with_pin_algorithm(PinAlgorithm::Sha256);
        assert_eq!(trust.pins, [pin()]);
        assert!(trust.roots.is_some());
        assert_eq!(trust.first_use, FirstUse::Refuse);
        let default = ServerTrust::default();
        assert!(default.pins.is_empty() && default.roots.is_none());
        assert_eq!(default.first_use, FirstUse::Accept);
    }

    #[test]
    fn server_trust_debug_shows_no_root_content() {
        let trust = ServerTrust::new()
            .with_pins(vec![pin()])
            .with_roots(Arc::new(RootCertStore::empty()));
        let text = format!("{trust:?}");
        assert!(text.contains(&format!("sha256:{DIGEST}")), "{text}");
        assert!(text.contains("roots: Some(0)"), "{text}");
        assert!(!text.contains("TrustAnchor"), "{text}");
    }

    #[test]
    fn validate_refuses_empty_roots() {
        let trust = ServerTrust::new().with_roots(Arc::new(RootCertStore::empty()));
        assert_eq!(trust.validate(), Err(TrustError::EmptyRoots));
    }

    #[test]
    fn validate_accepts_refuse_without_pins_or_roots() {
        // The "fetch the fingerprint" flow: nothing is trusted, everything is refused with its pin.
        assert_eq!(ServerTrust::new().with_first_use(FirstUse::Refuse).validate(), Ok(()));
        assert_eq!(ServerTrust::new().validate(), Ok(()));
    }

    #[test]
    fn untrusted_reasons_have_distinct_texts() {
        assert_ne!(
            UntrustedReason::Changed.to_string(),
            UntrustedReason::NotValid.to_string()
        );
    }
}
