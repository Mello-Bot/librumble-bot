//! The error enums: re-exports of those that live in the module they belong to, and [`ProtocolError`].

use std::error::Error;
use std::io;
use std::sync::Arc;

use mumble_client::message::MessageError;
use mumble_client::tcp::FramingError;
use thiserror::Error;

pub use crate::command::{CommandError, InvalidArgument, NotApplied};
pub use crate::config::ConfigError;
pub use crate::connect::{ConnectError, RejectKind};
pub use crate::event::{DisconnectReason, EventsError};
pub use crate::identity::IdentityError;
pub use crate::voice::{PlayError, VoiceUnavailable};

/// Why the server's traffic could not be accepted.
///
/// The server is at fault, or its traffic is unusable under the bot's limits: a frame over the limit, a message that
/// does not decode, a state over a cap. A failure inside the bot is [`DisconnectReason::Internal`] or
/// [`ConnectError::Internal`], never this. The messages never contain user content.
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub enum ProtocolError {
    /// A frame is larger than the frame limit.
    #[error("the server sent a frame of {length} bytes, above the limit")]
    FrameTooLarge {
        /// The payload length the frame announced.
        length: u32,
    },
    /// A message could not be decoded. The source is the library's error, opaque; its text is part of the message.
    #[error("a message of the server could not be decoded: {source}")]
    Decode {
        /// The library's error.
        #[source]
        source: Arc<dyn Error + Send + Sync>,
    },
    /// The server announced more users than the configured cap.
    #[error("the server announced more than {limit} users")]
    TooManyUsers {
        /// The cap.
        limit: usize,
    },
    /// The server announced more channels than the configured cap.
    #[error("the server announced more than {limit} channels")]
    TooManyChannels {
        /// The cap.
        limit: usize,
    },
    /// The server sent more state before its sync than the configured bound.
    #[error("the server sent more than {limit} bytes of state before its sync")]
    TooMuchState {
        /// The bound in bytes.
        limit: usize,
    },
    /// The server's sync named no session.
    #[error("the server's sync named no session")]
    MissingSession,
    /// The server closed the connection before it sent its configuration.
    #[error("the server closed the connection before it sent its configuration")]
    ClosedBeforeConfiguration,
}

impl ProtocolError {
    /// Reads an error of the library while it reads or writes a message: a transport error stays an `io::Error`,
    /// everything else is a fault of the traffic.
    pub(crate) fn from_message(error: MessageError) -> Result<Self, io::Error> {
        match error {
            MessageError::Framing(FramingError::Io(error)) => Err(error),
            MessageError::Framing(FramingError::PayloadTooLarge(length)) => Ok(Self::FrameTooLarge { length }),
            other => Ok(Self::Decode {
                source: Arc::new(other),
            }),
        }
    }

    /// Whether the refusal is deterministic: the same server refuses again until its state or the bot's limits
    /// change, so a retry follows the policy for rejections, not the normal backoff.
    pub(crate) fn is_limit_refusal(&self) -> bool {
        matches!(
            self,
            Self::TooManyUsers { .. } | Self::TooManyChannels { .. } | Self::TooMuchState { .. }
        )
    }
}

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
            named::<super::ProtocolError>(),
            named::<super::PlayError>(),
            named::<super::VoiceUnavailable>(),
        ];
        assert!(names.iter().all(|name| name.contains("mumble_bot")));
    }
}

#[cfg(test)]
mod protocol_tests {
    use super::*;

    #[test]
    fn a_transport_error_is_not_a_protocol_error() {
        let io = io::Error::new(io::ErrorKind::ConnectionReset, "reset");
        let error = ProtocolError::from_message(MessageError::Framing(FramingError::Io(io))).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
    }

    #[test]
    fn an_oversize_frame_keeps_its_length() {
        let error = ProtocolError::from_message(MessageError::Framing(FramingError::PayloadTooLarge(9_000_000)));
        assert!(
            matches!(error, Ok(ProtocolError::FrameTooLarge { length: 9_000_000 })),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_decode_error_carries_its_source_and_its_text() {
        // A `Ping` frame (type 3) whose one-byte payload is not a valid field key.
        let mut frame: &[u8] = &[0, 3, 0, 0, 0, 1, 0xff];
        let failure = mumble_client::message::read_message(&mut frame).await.unwrap_err();
        let text = failure.to_string();
        let error = ProtocolError::from_message(failure).unwrap();
        assert!(matches!(error, ProtocolError::Decode { .. }), "{error:?}");
        assert!(Error::source(&error).is_some());
        assert!(error.to_string().contains(&text), "{error}");
    }

    #[test]
    fn only_the_caps_are_limit_refusals() {
        assert!(ProtocolError::TooManyUsers { limit: 1 }.is_limit_refusal());
        assert!(ProtocolError::TooManyChannels { limit: 1 }.is_limit_refusal());
        assert!(ProtocolError::TooMuchState { limit: 1 }.is_limit_refusal());
        assert!(!ProtocolError::MissingSession.is_limit_refusal());
        assert!(!ProtocolError::ClosedBeforeConfiguration.is_limit_refusal());
        assert!(!ProtocolError::FrameTooLarge { length: 1 }.is_limit_refusal());
    }
}
