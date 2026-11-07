//! Re-exports of the error enums, each of which lives in the module it belongs to.

pub use crate::command::{CommandError, InvalidArgument, NotApplied};
pub use crate::config::ConfigError;
pub use crate::identity::IdentityError;
pub use crate::voice::{PlayError, VoiceUnavailable};
