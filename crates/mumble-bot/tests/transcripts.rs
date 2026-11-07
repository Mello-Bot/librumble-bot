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

/// The placement of messages relative to a command's barrier is part of the text.
mod barrier_markers {
    use std::time::Duration;

    use super::*;
    use scenarios::Role;
    use scenarios::record::{BARRIER, comparable, without_barriers};

    fn section<'a>(text: &'a str, label: &str) -> Vec<&'a str> {
        text.lines()
            .skip_while(|line| *line != format!("## {label}"))
            .skip(1)
            .take_while(|line| !line.starts_with("## "))
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_marker_follows_the_echo_of_each_command_and_keepalives_have_none() {
        let backend = FakeBackend::new();
        let admin = backend.bot(Role::Privileged).await;
        // Several keepalive pings go out and come back before the command.
        tokio::time::sleep(Duration::from_secs(17)).await;
        let _ = admin.bot.set_self_mute(true).await.unwrap();
        tokio::time::sleep(Duration::from_secs(17)).await;
        let _ = admin.bot.set_self_mute(false).await.unwrap();
        let text = backend.transcript(false).await;
        let lines = section(&text, "admin1");
        assert_eq!(
            lines,
            [
                "UserState session=admin1 actor=admin1 self_mute=true",
                BARRIER,
                "UserState session=admin1 actor=admin1 self_mute=false self_deaf=false",
                BARRIER
            ],
            "{text}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_actor_less_second_removal_of_a_kick_follows_the_barrier() {
        // Murmur handles the socket close after the frames it already read, so the second `UserRemove` falls behind
        // the barrier of the kick (as the transcript of `kick_applied` recorded from Murmur shows).
        let backend = FakeBackend::new();
        user::kick_applied(&backend).await;
        let text = backend.transcript(false).await;
        let admin = section(&text, "admin1");
        let barrier = admin.iter().position(|line| *line == BARRIER).expect("a barrier");
        let removals: Vec<usize> = admin
            .iter()
            .enumerate()
            .filter(|(_, line)| line.starts_with("UserRemove"))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(removals.len(), 2, "{text}");
        assert!(
            removals[0] < barrier,
            "the kick's own echo is inside its window: {text}"
        );
        assert!(
            barrier < removals[1],
            "the socket close is handled after the barrier: {text}"
        );
    }

    #[test]
    fn a_transcript_without_markers_is_compared_without_the_markers_of_the_run() {
        let run = format!("## a\nx\n{BARRIER}\ny\n{BARRIER}\n");
        assert_eq!(comparable("## a\nx\ny\n", &run), "## a\nx\ny\n");
        assert_eq!(without_barriers(&run), "## a\nx\ny\n");
    }

    #[test]
    fn a_transcript_with_markers_is_compared_with_them() {
        let committed = format!("## a\nx\n{BARRIER}\ny\n");
        let same = format!("## a\nx\n{BARRIER}\ny\n");
        assert_eq!(comparable(&committed, &same), committed);
        // The message `y` moved in front of the barrier: no longer equal.
        let moved = format!("## a\nx\ny\n{BARRIER}\n");
        assert_ne!(comparable(&committed, &moved), committed);
    }
}
