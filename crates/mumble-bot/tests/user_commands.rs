#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! User commands against the fake server: every scenario of `scenarios::user` on the fake, plus what only the
//! fake can show (nothing sent for an absent target, the rate-limiter groups, interleavings).

mod scenarios;
mod support;

use scenarios::{FakeBackend, user};

macro_rules! on_the_fake {
    ($($name:ident),* $(,)?) => {
        $(
            #[tokio::test(start_paused = true)]
            async fn $name() {
                user::$name(&FakeBackend::new()).await;
            }
        )*
    };
}

on_the_fake!(
    move_user_applied,
    move_user_denied_without_permission,
    move_user_already_there_is_no_effect,
    join_channel_moves_the_bot,
    mute_and_deaf_applied,
    mute_and_deaf_denied_without_permission,
    self_mute_and_deaf_applied,
    own_comment_applied,
    kick_applied,
    ban_applied,
    kick_and_ban_denied_without_permission,
);
