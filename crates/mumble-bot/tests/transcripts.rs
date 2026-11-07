#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! The fake server against the transcripts recorded from Murmur (`tests/transcripts/*.txt`): every scenario runs on
//! the fake and the text of what its bots read must equal the recorded one.
//!
//! The transcripts come from `tests/conformance.rs` run with `MUMBLE_BOT_RECORD=1` against the pinned Murmur image.

mod scenarios;
mod support;

use scenarios::record;
use scenarios::{Backend, FakeBackend, blob, channel, session, text, user};

macro_rules! matches_murmur {
    ($module:ident: $($name:ident),* $(,)?) => {
        $(
            #[tokio::test(start_paused = true)]
            async fn $name() {
                let backend = FakeBackend::new();
                $module::$name(&backend).await;
                record::check(stringify!($name), &backend.transcript(false).await);
            }
        )*
    };
}

mod transcript_matches_murmur {
    use super::*;

    matches_murmur!(user:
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

    matches_murmur!(channel:
        create_channel_applied,
        create_channel_denied_without_permission,
        create_channel_with_a_taken_name_is_denied,
        temporary_channel_create_moves_the_creator_in,
        channel_ids_follow_the_highest_stored_id,
        rename_channel_applied,
        rename_to_same_name_is_denied_channel_name,
        channel_edits_denied_without_permission,
        channel_description_applied,
        move_channel_applied,
        channel_max_users_applied,
        remove_channel_cascades_and_moves_users,
    );

    matches_murmur!(text:
        text_to_a_user_is_received,
        text_to_channels_reaches_their_users,
        text_burst_of_20_all_delivered,
        texts_refused_locally,
    );

    matches_murmur!(blob: user_comment_is_read_inline_fetched_and_empty);

    #[tokio::test(start_paused = true)]
    async fn handshake_burst() {
        let backend = FakeBackend::new();
        session::handshake_burst(&backend).await;
        record::check("handshake_burst", &backend.transcript(true).await);
    }
}
