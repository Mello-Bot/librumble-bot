//! Scenarios of the blob commands (comments): each runs on any [`Backend`].

use mumble_bot::command::{NoEffectReason, Outcome};

use super::{Backend, Role};
use crate::support::settle;

/// A short comment is inline in the state, a long one is a hash that `user_comment` resolves through the server,
/// and a reset comment is empty.
pub(crate) async fn user_comment_is_read_inline_fetched_and_empty<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;

    let empty = admin.bot.user_comment(target.session).await.unwrap();
    assert_eq!(
        empty,
        Outcome::NoEffect(NoEffectReason::Empty),
        "a user without a comment"
    );

    target
        .bot
        .set_own_comment("<b>short</b>".to_owned())
        .await
        .unwrap()
        .applied()
        .unwrap();
    settle().await;
    let text = admin.bot.user_comment(target.session).await.unwrap().applied().unwrap();
    assert_eq!(&*text, "<b>short</b>");

    let long = format!("<p>{}</p>", "z".repeat(300));
    target
        .bot
        .set_own_comment(long.clone())
        .await
        .unwrap()
        .applied()
        .unwrap();
    settle().await;
    assert!(
        admin.user(target.session).unwrap().comment.hash().is_some(),
        "the observer holds only the hash"
    );
    let text = admin.bot.user_comment(target.session).await.unwrap().applied().unwrap();
    assert_eq!(&*text, long);
    // The second read of the same content is the same answer, whether it comes from the cache or the server.
    let again = admin.bot.user_comment(target.session).await.unwrap().applied().unwrap();
    assert_eq!(&*again, long);

    target
        .bot
        .set_own_comment(String::new())
        .await
        .unwrap()
        .applied()
        .unwrap();
    settle().await;
    let cleared = admin.bot.user_comment(target.session).await.unwrap();
    assert_eq!(cleared, Outcome::NoEffect(NoEffectReason::Empty));
}
