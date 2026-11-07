//! Scenarios of the text messages: each runs on any [`Backend`].

use std::time::Duration;

use mumble_bot::command::{CommandError, TextOutcome, TextTarget};
use mumble_bot::event::Event;
use mumble_bot::ids::SessionId;
use tokio::time::timeout;

use super::{Backend, Role, TestBot};
use crate::support::{event_where, settle};

/// Waits for the next text the bot receives and returns its sender and HTML.
async fn next_text(bot: &mut TestBot) -> (Option<SessionId>, String) {
    let envelope = event_where(&mut bot.events, |event| matches!(event, Event::TextMessage(_))).await;
    let Event::TextMessage(text) = &envelope.event else {
        panic!("{envelope:?}");
    };
    (text.actor, text.html.clone())
}

/// A text to one user reaches that user, with the sender's session, and nobody else.
pub(crate) async fn text_to_a_user_is_received<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let mut target = backend.bot(Role::Target).await;
    let mut bystander = backend.bot(Role::Target).await;
    let outcome = admin
        .bot
        .send_text(TextTarget::User(target.session), "<b>hello</b>".to_owned())
        .await
        .unwrap();
    assert_eq!(outcome, TextOutcome::NotRefused);
    assert_eq!(
        next_text(&mut target).await,
        (Some(admin.session), "<b>hello</b>".to_owned())
    );
    settle().await;
    let quiet = timeout(
        Duration::from_millis(200),
        event_where(&mut bystander.events, |event| matches!(event, Event::TextMessage(_))),
    )
    .await;
    assert!(quiet.is_err(), "a bystander receives nothing");
}

/// A text to a channel reaches the users in it; `CurrentChannel` is the channel the sender is in.
pub(crate) async fn text_to_channels_reaches_their_users<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let mut inside = backend.bot(Role::Target).await;
    let mut outside = backend.bot(Role::Target).await;
    admin
        .bot
        .join_channel(backend.lobby())
        .await
        .unwrap()
        .applied()
        .unwrap();
    inside
        .bot
        .join_channel(backend.lobby())
        .await
        .unwrap()
        .applied()
        .unwrap();
    outside
        .bot
        .join_channel(backend.music())
        .await
        .unwrap()
        .applied()
        .unwrap();
    settle().await;

    let outcome = admin
        .bot
        .send_text(TextTarget::CurrentChannel, "to the lobby".to_owned())
        .await
        .unwrap();
    assert_eq!(outcome, TextOutcome::NotRefused);
    assert_eq!(next_text(&mut inside).await.1, "to the lobby");

    let outcome = admin
        .bot
        .send_text(TextTarget::Channel(backend.music()), "to the music".to_owned())
        .await
        .unwrap();
    assert_eq!(outcome, TextOutcome::NotRefused);
    assert_eq!(
        next_text(&mut outside).await.1,
        "to the music",
        "the channel text is the only one the music channel got"
    );
}

/// 20 texts sent at once are all delivered: the limiter delays them instead of letting the server drop them.
pub(crate) async fn text_burst_of_20_all_delivered<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let mut target = backend.bot(Role::Target).await;
    let mut sends = Vec::new();
    for number in 0..20 {
        let bot = admin.bot.clone();
        let session = target.session;
        sends.push(tokio::spawn(async move {
            bot.send_text(TextTarget::User(session), format!("burst {number}"))
                .await
        }));
    }
    for send in sends {
        assert_eq!(send.await.unwrap().unwrap(), TextOutcome::NotRefused);
    }
    let mut seen = Vec::new();
    while seen.len() < 20 {
        seen.push(next_text(&mut target).await.1);
    }
    seen.sort();
    let mut expected: Vec<String> = (0..20).map(|number| format!("burst {number}")).collect();
    expected.sort();
    assert_eq!(seen, expected, "every text arrived once");
}

/// Texts the bot refuses before sending: an empty text, and a user that is not on the server.
pub(crate) async fn texts_refused_locally<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let error = admin
        .bot
        .send_text(TextTarget::CurrentChannel, String::new())
        .await
        .unwrap_err();
    assert!(matches!(error, CommandError::InvalidArgument(_)), "{error:?}");
    let error = admin
        .bot
        .send_text(TextTarget::User(SessionId(u32::MAX)), "hello".to_owned())
        .await
        .unwrap_err();
    assert_eq!(error, CommandError::UserNotPresent(SessionId(u32::MAX)));
}

/// A text with invalid UTF-8 reaches the bot repaired (U+FFFD) and does not end its connection, as Murmur forwards
/// such a text unchanged to every recipient.
pub(crate) async fn invalid_utf8_text_does_not_disconnect<B: Backend>(backend: &B) {
    let mut target = backend.bot(Role::Target).await;
    let friend = backend.bot(Role::Target).await;
    assert_eq!(target.bot.stats().repaired_decodes, 0);
    backend.raw_text(target.session, &[b'h', 0xff, 0xfe]).await;
    assert_eq!(next_text(&mut target).await.1, "h\u{fffd}\u{fffd}");
    assert_eq!(target.bot.stats().repaired_decodes, 1);

    let outcome = friend
        .bot
        .send_text(TextTarget::User(target.session), "still here".to_owned())
        .await
        .unwrap();
    assert_eq!(outcome, TextOutcome::NotRefused);
    assert_eq!(next_text(&mut target).await.1, "still here");
    assert_eq!(target.bot.stats().reconnects, 0, "the bot never lost its connection");
    assert!(matches!(
        target.bot.status(),
        mumble_bot::bot::ConnectionStatus::Connected { .. }
    ));
}
