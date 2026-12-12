//! Debug helpers for user content.
//!
//! Message text, comments, descriptions, names given to channels and kick or ban reasons are user content. The
//! types that carry them print their lengths and never the content, so that a `debug!(?value)` in the bot or in a
//! consumer cannot write the content to a log.

use std::fmt;

/// Prints the length of a text instead of the text.
pub(crate) struct Len(pub(crate) usize);

impl fmt::Debug for Len {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0)
    }
}

/// Prints the length of an optional text, or `None`.
pub(crate) fn opt_len(text: Option<&String>) -> Option<Len> {
    text.map(|text| Len(text.len()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bytes::Bytes;
    use mumble_client::mumble_proto::tcp::{ChannelState, TextMessage};

    use crate::blob_store::BlobRead;
    use crate::command::{CommandKind, Payload, Recipient, Wire};
    use crate::event::{DisconnectReason, Event, IncomingText};
    use crate::ids::{BlobHash, ChannelId, ConnectionSeq, SessionId};
    use crate::state::{BlobField, Change, ConnectionInfo, Kicked, ServerTextLimits, User};

    const SECRET: &str = "the-secret-user-content";

    fn assert_redacted(value: &dyn std::fmt::Debug, what: &str) {
        for text in [format!("{value:?}"), format!("{value:#?}")] {
            assert!(!text.contains(SECRET), "{what} leaks its content: {text}");
        }
    }

    #[test]
    fn debug_of_every_command_kind_prints_lengths_only() {
        let user = SessionId(7);
        let channel = ChannelId(3);
        let secret = || SECRET.to_owned();
        let kinds = [
            CommandKind::SetOwnComment(secret()),
            CommandKind::RemoveUser {
                user,
                reason: Some(secret()),
                ban: true,
            },
            CommandKind::CreateChannel {
                parent: channel,
                name: secret(),
                temporary: false,
            },
            CommandKind::RenameChannel {
                channel,
                name: secret(),
            },
            CommandKind::SetChannelDescription {
                channel,
                description: secret(),
            },
            CommandKind::Text {
                to: Recipient::User(user),
                message: secret(),
            },
        ];
        for kind in &kinds {
            assert_redacted(kind, "a command");
        }
        // The shape stays useful: variant, ids and lengths.
        let text = format!(
            "{:?}",
            CommandKind::Text {
                to: Recipient::Channel(channel),
                message: secret()
            }
        );
        assert!(
            text.contains("Text") && text.contains("Channel") && text.contains(&SECRET.len().to_string()),
            "{text}"
        );
        let text = format!(
            "{:?}",
            CommandKind::RemoveUser {
                user,
                reason: None,
                ban: false
            }
        );
        assert!(text.contains("reason_len: None"), "{text}");
    }

    #[test]
    fn debug_of_wire_messages_prints_no_content() {
        let text = Wire::TextMessage(TextMessage {
            message: secret_string(),
            ..TextMessage::default()
        });
        assert_redacted(&text, "a text message");
        let state = Wire::ChannelState(ChannelState {
            name: Some(secret_string()),
            description: Some(secret_string()),
            ..ChannelState::default()
        });
        assert_redacted(&state, "a channel state");
    }

    fn secret_string() -> String {
        SECRET.to_owned()
    }

    fn incoming() -> IncomingText {
        IncomingText {
            actor: Some(SessionId(2)),
            sessions: vec![],
            channels: vec![ChannelId(0)],
            trees: vec![],
            html: secret_string(),
        }
    }

    #[test]
    fn debug_of_payloads_fields_and_texts_prints_no_content() {
        assert_redacted(&Payload::Text(Arc::from(SECRET)), "a text payload");
        assert_redacted(
            &Payload::Bytes(Bytes::from_static(SECRET.as_bytes())),
            "a texture payload",
        );
        let inline = BlobField::Inline(Arc::from(SECRET.as_bytes()));
        assert_redacted(&inline, "an inline blob");
        let mut user = User::new(SessionId(1));
        user.comment = inline.clone();
        user.texture = inline;
        assert_redacted(&user, "a user");
        let incoming = incoming();
        assert_redacted(&incoming, "an incoming text");
        let read = BlobRead {
            id: 1,
            content: Some(Arc::from(SECRET.as_bytes())),
        };
        assert_redacted(&read, "a blob read");
        assert!(format!("{:?}", BlobField::Hash(BlobHash::new(&[1, 2]))).contains("0102"));
    }

    #[test]
    fn debug_of_events_and_changes_prints_no_kick_reason_or_welcome_text() {
        let user = Arc::new(User::new(SessionId(1)));
        let events = [
            Event::UserLeft {
                user: Arc::clone(&user),
                actor: None,
                reason: Some(secret_string()),
                ban: true,
            },
            Event::Disconnected {
                connection: ConnectionSeq::new(1),
                reason: DisconnectReason::Kicked {
                    actor: None,
                    reason: Some(secret_string()),
                    ban: false,
                },
            },
            Event::TextMessage(Arc::new(incoming())),
        ];
        for event in &events {
            assert_redacted(event, "an event");
        }
        let changes = [
            Change::UserLeft {
                user,
                actor: None,
                reason: Some(secret_string()),
                ban: false,
            },
            Change::Text(incoming()),
            Change::BlobReply {
                hash: BlobHash::new(&[1]),
                content: Arc::from(SECRET.as_bytes()),
            },
        ];
        for change in &changes {
            assert_redacted(change, "a change");
        }
        let kicked = Kicked {
            actor: None,
            reason: Some(secret_string()),
            ban: true,
        };
        assert_redacted(&kicked, "a kick");
        let info = ConnectionInfo {
            connection: ConnectionSeq::new(1),
            own_session: SessionId(1),
            welcome_text: Some(secret_string()),
            max_bandwidth: None,
            root_permissions: None,
            server_version: None,
            text_limits: ServerTextLimits::CLIENT_DEFAULT,
            max_users: None,
            recording_allowed: None,
            server_certificate: None,
        };
        assert_redacted(&info, "the connection info");
    }
}
