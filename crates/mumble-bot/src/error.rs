//! Re-exports of the error enums, each of which lives in the module it belongs to.

pub use crate::command::{CommandError, InvalidArgument, NotApplied};
pub use crate::config::ConfigError;
pub use crate::connect::{ConnectError, RejectKind};
pub use crate::event::{DisconnectReason, EventsError};
pub use crate::identity::IdentityError;
pub use crate::voice::{PlayError, VoiceUnavailable};

#[cfg(test)]
mod tests {
    #[test]
    fn every_error_enum_is_reachable_from_the_error_module() {
        // Naming the paths is the test: it stops compiling when a re-export goes missing.
        fn named<T>() -> &'static str {
            std::any::type_name::<T>()
        }
        let names = [
            named::<super::CommandError>(),
            named::<super::InvalidArgument>(),
            named::<super::NotApplied>(),
            named::<super::ConfigError>(),
            named::<super::IdentityError>(),
            named::<super::ConnectError>(),
            named::<super::RejectKind>(),
            named::<super::EventsError>(),
            named::<super::DisconnectReason>(),
            named::<super::PlayError>(),
            named::<super::VoiceUnavailable>(),
        ];
        assert!(names.iter().all(|name| name.contains("mumble_bot")));
    }
}
