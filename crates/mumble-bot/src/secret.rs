//! A zeroizing, redacted holder for passwords and tokens.

use std::fmt;

use zeroize::{ZeroizeOnDrop, Zeroizing};

/// A secret string such as a server password or an access token.
///
/// The text is overwritten with zeros when the last copy is dropped. `Debug` prints `<redacted>`, and there is
/// deliberately no `Display`, `Serialize` or equality, so a secret cannot reach a log line or a comparison by accident.
/// Read the value with [`Secret::expose`] only where it has to go on the wire.
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// Wraps `value`; the allocation holding it is zeroed on drop.
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    /// The secret text. Never log or format the result.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl ZeroizeOnDrop for Secret {}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for Secret {
    fn from(value: &str) -> Self {
        Self::new(value.to_owned())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_zeroize_on_drop<T: ZeroizeOnDrop>() {}

    #[test]
    fn debug_is_redacted_everywhere() {
        let secret = Secret::new("hunter2".to_owned());
        assert_eq!(format!("{secret:?}"), "<redacted>");
        assert_eq!(format!("{secret:#?}"), "<redacted>");
        let wrapped = Some(secret.clone());
        assert!(!format!("{wrapped:?}").contains("hunter2"));
        assert_eq!(format!("{wrapped:?}"), "Some(<redacted>)");
    }

    #[test]
    fn expose_returns_the_value_and_clones_are_independent() {
        let secret = Secret::from("pass");
        let copy = secret.clone();
        drop(secret);
        assert_eq!(copy.expose(), "pass");
        assert_eq!(Secret::from(String::from("x")).expose(), "x");
    }

    #[test]
    fn secret_is_zeroized_on_drop() {
        assert_zeroize_on_drop::<Secret>();
    }
}
