#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! Channel commands against the fake server: every scenario of `scenarios::channel` on the fake, plus what only
//! the fake can show (the server's own tree, nothing sent for an absent channel, concurrent creations, a
//! read-only database, the limiter).

mod scenarios;
mod support;

use std::time::Duration;

use mumble_bot::command::{ChannelLifetime, CommandError, DenialKind, NoEffectReason, Outcome};
use mumble_bot::ids::ChannelId;
use mumble_client::message::Message;
use scenarios::{Backend, FakeBackend, Role, channel, unique};
use support::settle;
use tokio::time::Instant;

macro_rules! on_the_fake {
    ($($name:ident),* $(,)?) => {
        $(
            #[tokio::test(start_paused = true)]
            async fn $name() {
                channel::$name(&FakeBackend::new()).await;
            }
        )*
    };
}

on_the_fake!(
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

// ---- what only the fake can show ----------------------------------------------------------------------------

fn channel_messages(backend: &FakeBackend, bot: &scenarios::TestBot) -> usize {
    backend
        .server
        .received_messages(bot.conn.unwrap())
        .iter()
        .filter(|message| matches!(message, Message::ChannelState(_) | Message::ChannelRemove(_)))
        .count()
}

#[tokio::test(start_paused = true)]
async fn the_servers_tree_follows_every_channel_command() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let a = admin
        .bot
        .create_channel(backend.lobby(), "A".to_owned(), ChannelLifetime::Permanent)
        .await
        .unwrap()
        .applied()
        .unwrap()
        .id;
    let b = admin
        .bot
        .create_channel(ChannelId(0), "B".to_owned(), ChannelLifetime::Permanent)
        .await
        .unwrap()
        .applied()
        .unwrap()
        .id;
    admin
        .bot
        .rename_channel(a, "A2".to_owned())
        .await
        .unwrap()
        .applied()
        .unwrap();
    admin
        .bot
        .set_channel_description(a, "<i>d</i>".to_owned())
        .await
        .unwrap()
        .applied()
        .unwrap();
    admin.bot.set_channel_max_users(a, 7).await.unwrap().applied().unwrap();
    admin.bot.move_channel(a, b).await.unwrap().applied().unwrap();
    let tree = backend.server.channels();
    let server_a = tree.iter().find(|channel| channel.id == a.0).expect("A on the server");
    assert_eq!(
        (
            server_a.name.as_str(),
            server_a.parent,
            server_a.max_users,
            server_a.description.as_str()
        ),
        ("A2", Some(b.0), 7, "<i>d</i>")
    );
    admin.bot.remove_channel(b).await.unwrap().applied().unwrap();
    let ids: Vec<u32> = backend.server.channels().iter().map(|channel| channel.id).collect();
    assert!(
        !ids.contains(&a.0) && !ids.contains(&b.0),
        "removing B took A with it: {ids:?}"
    );
    settle().await;
    assert!(admin.bot.state().channel(a).is_none());
}

#[tokio::test(start_paused = true)]
async fn commands_for_an_absent_channel_send_nothing() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let before = channel_messages(&backend, &admin);
    let missing = ChannelId(99);
    assert_eq!(
        admin.bot.rename_channel(missing, "x".to_owned()).await.unwrap_err(),
        CommandError::ChannelNotPresent(missing)
    );
    assert_eq!(
        admin.bot.remove_channel(missing).await.unwrap_err(),
        CommandError::ChannelNotPresent(missing)
    );
    assert_eq!(
        admin
            .bot
            .create_channel(missing, "x".to_owned(), ChannelLifetime::Permanent)
            .await
            .unwrap_err(),
        CommandError::ChannelNotPresent(missing)
    );
    assert_eq!(
        admin.bot.move_channel(backend.lobby(), missing).await.unwrap_err(),
        CommandError::ChannelNotPresent(missing)
    );
    assert_eq!(channel_messages(&backend, &admin), before);
    assert_eq!(admin.bot.stats().commands.failed, 4, "local refusals are counted");
}

#[tokio::test(start_paused = true)]
async fn w7_concurrent_create_same_name_denies_the_second() {
    for swapped in [false, true] {
        let backend = FakeBackend::new();
        let first = backend.bot(Role::Privileged).await;
        let second = backend.bot(Role::Privileged).await;
        let name = unique("race");
        // The command polled first is written first, so its bot is the one the server processes first.
        let (early, late) = if swapped { (&second, &first) } else { (&first, &second) };
        let (winner, loser) = tokio::join!(
            early
                .bot
                .create_channel(backend.lobby(), name.clone(), ChannelLifetime::Permanent),
            late.bot
                .create_channel(backend.lobby(), name.clone(), ChannelLifetime::Permanent),
        );
        let (winner, loser) = (winner.unwrap(), loser.unwrap());
        assert!(winner.is_applied(), "swapped={swapped}: {winner:?}");
        let Outcome::Denied(denial) = loser else {
            panic!("swapped={swapped}: expected a denial, got {loser:?}");
        };
        assert!(matches!(denial.kind, DenialKind::ChannelName { .. }), "{denial:?}");
        assert_eq!(
            backend
                .server
                .channels()
                .iter()
                .filter(|channel| channel.name == name)
                .count(),
            1
        );
    }
}

#[tokio::test(start_paused = true)]
async fn read_only_server_gives_unexplained_for_channel_commands() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    backend.server.set_read_only(true);
    let outcome = admin
        .bot
        .create_channel(backend.lobby(), unique("ro"), ChannelLifetime::Permanent)
        .await
        .unwrap();
    assert!(
        matches!(outcome, Outcome::NoEffect(NoEffectReason::Unexplained)),
        "{outcome:?}"
    );
    assert_eq!(
        admin.bot.rename_channel(backend.lobby(), unique("ro")).await.unwrap(),
        Outcome::NoEffect(NoEffectReason::Unexplained)
    );
    assert_eq!(
        admin.bot.remove_channel(backend.music()).await.unwrap(),
        Outcome::NoEffect(NoEffectReason::Unexplained)
    );
    assert_eq!(
        admin.bot.set_channel_max_users(backend.music(), 2).await.unwrap(),
        Outcome::NoEffect(NoEffectReason::Unexplained)
    );
}

#[tokio::test(start_paused = true)]
async fn creation_is_rate_limited_and_edits_are_not() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let start = Instant::now();
    let creations: Vec<_> = (0..7)
        .map(|index| {
            let bot = admin.bot.clone();
            let lobby = backend.lobby();
            tokio::spawn(async move {
                let outcome = bot
                    .create_channel(lobby, unique(&format!("burst{index}")), ChannelLifetime::Permanent)
                    .await;
                (Instant::now(), outcome)
            })
        })
        .collect();
    // An edit sent meanwhile is on the unlimited lane and is not held back by the creations waiting for tokens.
    let edit = admin.bot.set_channel_max_users(backend.lobby(), 9).await.unwrap();
    assert!(edit.is_applied());
    assert!(start.elapsed() < Duration::from_secs(1), "the edit did not wait");
    let mut finished = Vec::new();
    for creation in creations {
        let (at, outcome) = creation.await.unwrap();
        assert!(outcome.unwrap().is_applied(), "no creation was dropped");
        finished.push((at - start).as_secs());
    }
    assert_eq!(
        finished,
        [0, 0, 0, 0, 1, 2, 3],
        "burst 5 minus the handshake token, then one per second"
    );
}

#[tokio::test(start_paused = true)]
async fn an_over_limit_description_is_rejected_locally() {
    let backend = FakeBackend::with(|builder| builder.text_limits(true, 50, 0));
    let admin = backend.bot(Role::Privileged).await;
    let before = channel_messages(&backend, &admin);
    let error = admin
        .bot
        .set_channel_description(backend.lobby(), "d".repeat(60))
        .await
        .unwrap_err();
    assert!(matches!(error, CommandError::Rejected(_)), "{error:?}");
    assert_eq!(channel_messages(&backend, &admin), before, "nothing was sent");
}
