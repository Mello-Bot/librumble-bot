#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! User commands against the fake server: every scenario of `scenarios::user` on the fake, plus what only the
//! fake can show (nothing sent for an absent target, the rate-limiter groups, interleavings).

mod scenarios;
mod support;

use scenarios::{FakeBackend, user};
use std::future::Future;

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

// ---- what only the fake can show ----------------------------------------------------------------------------

use std::time::Duration;

use mumble_bot::command::{CommandError, NoEffectReason, Outcome};
use mumble_bot::event::Event;
use mumble_bot::ids::{ChannelId, SessionId};
use mumble_bot_fake::{ConnId, FakeServer, Script};
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp::{UserRemove, UserState};
use scenarios::{ADMIN_PREFIX, Backend, Role};
use support::settle;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};

/// Starts `count` tasks, one command each, in order; each returns the time it finished with its result.
fn spawn_each<T, F, Fut>(count: usize, make: F) -> Vec<JoinHandle<(Instant, T)>>
where
    T: Send + 'static,
    F: Fn(usize) -> Fut,
    Fut: Future<Output = T> + Send + 'static,
{
    (0..count)
        .map(|index| {
            let future = make(index);
            tokio::spawn(async move {
                let result = future.await;
                (Instant::now(), result)
            })
        })
        .collect()
}

async fn join_all<T>(tasks: Vec<JoinHandle<(Instant, T)>>) -> Vec<(Instant, T)> {
    let mut out = Vec::new();
    for task in tasks {
        out.push(task.await.unwrap());
    }
    out
}

fn self_mutes(server: &FakeServer, conn: ConnId) -> usize {
    server
        .received_messages(conn)
        .iter()
        .filter(|message| matches!(message, Message::UserState(state) if state.self_mute.is_some()))
        .count()
}

/// A fake with seeded users 10..=21 for commands that need many independent targets.
fn crowded() -> FakeBackend {
    FakeBackend::with(|mut builder| {
        for session in 10..22 {
            builder = builder.user(session, format!("seed{session}"), 1);
        }
        builder
    })
}

#[tokio::test(start_paused = true)]
async fn handshake_version_counts_one_token() {
    let backend = FakeBackend::new();
    let bot = backend.bot(Role::Target).await;
    let start = Instant::now();
    let tasks = spawn_each(6, |index| {
        let bot = bot.bot.clone();
        async move { bot.set_self_mute(index % 2 == 0).await }
    });
    let done = join_all(tasks).await;
    for (_, result) in &done {
        assert!(result.as_ref().unwrap().is_applied());
    }
    // Burst 5 minus the token the handshake's `Version` spent: four at once, then one per second.
    let offsets: Vec<u64> = done.iter().map(|(at, _)| (*at - start).as_secs()).collect();
    assert_eq!(offsets, [0, 0, 0, 0, 1, 2], "{offsets:?}");
}

#[tokio::test(start_paused = true)]
async fn burst_after_idle_sends_burst_at_once() {
    let backend = FakeBackend::new();
    let bot = backend.bot(Role::Target).await;
    sleep(Duration::from_secs(6)).await;
    let start = Instant::now();
    let tasks = spawn_each(6, |index| {
        let bot = bot.bot.clone();
        async move { bot.set_self_mute(index % 2 == 0).await }
    });
    let done = join_all(tasks).await;
    let offsets: Vec<u64> = done.iter().map(|(at, _)| (*at - start).as_secs()).collect();
    assert_eq!(
        offsets,
        [0, 0, 0, 0, 0, 1],
        "a full bucket of five goes at once: {offsets:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn burst_of_commands_is_delayed_not_dropped() {
    let backend = FakeBackend::new();
    let bot = backend.bot(Role::Target).await;
    let start = Instant::now();
    let tasks = spawn_each(20, |index| {
        let bot = bot.bot.clone();
        async move { bot.set_self_mute(index % 2 == 0).await }
    });
    let done = join_all(tasks).await;
    for (_, result) in &done {
        assert!(result.as_ref().unwrap().is_applied(), "{result:?}");
    }
    let total = done.last().unwrap().0 - start;
    assert!(total >= Duration::from_secs(16), "{total:?}");
    assert!(total < Duration::from_secs(20), "{total:?}");
    assert_eq!(
        self_mutes(&backend.server, bot.conn.unwrap()),
        20,
        "every command reached the server"
    );
    let stats = bot.bot.stats();
    assert_eq!(stats.commands.applied, 20);
    assert!(stats.limiter_waits >= 1);
}

#[tokio::test(start_paused = true)]
async fn without_the_limiter_the_server_drops_and_the_bot_says_unexplained() {
    let backend = FakeBackend::new();
    let bot = backend
        .bot_with("target", |mut config| {
            let mut limiter = config.rate_limit.clone();
            limiter.enabled = false;
            config = config.with_rate_limit(limiter);
            config
        })
        .await;
    let tasks = spawn_each(10, |index| {
        let bot = bot.bot.clone();
        async move { bot.set_self_mute(index % 2 == 0).await }
    });
    let done = join_all(tasks).await;
    let applied = done
        .iter()
        .filter(|(_, result)| result.as_ref().unwrap().is_applied())
        .count();
    assert_eq!(applied, 4, "burst 5 minus the handshake token");
    for (_, result) in &done[4..] {
        assert_eq!(
            *result.as_ref().unwrap(),
            Outcome::NoEffect(NoEffectReason::Unexplained)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn w2_rate_limited_drop_is_unexplained() {
    // The server's bucket is smaller than the bot's configuration: the limiter cannot help.
    let backend = FakeBackend::with(|builder| builder.message_limit(1, 2));
    let bot = backend.bot(Role::Target).await;
    let tasks = spawn_each(4, |index| {
        let bot = bot.bot.clone();
        async move { bot.set_self_mute(index % 2 == 0).await }
    });
    let done = join_all(tasks).await;
    assert!(done[0].1.as_ref().unwrap().is_applied());
    assert_eq!(
        *done[3].1.as_ref().unwrap(),
        Outcome::NoEffect(NoEffectReason::Unexplained),
        "the drops are silent, so the bot can only say it does not know why"
    );
}

#[tokio::test(start_paused = true)]
async fn limited_group_waits_for_its_pongs() {
    let backend = FakeBackend::new();
    let bot = backend.bot(Role::Target).await;
    sleep(Duration::from_secs(10)).await;
    // The server is held for ten seconds: the tokens are long drained when the pongs finally arrive.
    backend
        .server
        .script(bot.conn.unwrap(), Script::new().sleep(Duration::from_secs(10)))
        .unwrap();
    settle().await;
    let start = Instant::now();
    let tasks = spawn_each(6, |index| {
        let bot = bot.bot.clone();
        async move { bot.set_self_mute(index % 2 == 0).await }
    });
    let done = join_all(tasks).await;
    let offsets: Vec<u64> = done.iter().map(|(at, _)| (*at - start).as_secs()).collect();
    // Five go out in the first group and are answered when the hold ends; the sixth was waiting for those pongs,
    // although the bucket had room long before, and needs one more second of draining after them.
    assert_eq!(offsets, [9, 9, 9, 9, 9, 10], "{offsets:?}");
}

#[tokio::test(start_paused = true)]
async fn unlimited_lane_not_blocked_by_limited_lane() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let start = Instant::now();
    let limited = spawn_each(10, |index| {
        let bot = admin.bot.clone();
        async move { bot.set_self_mute(index % 2 == 0).await }
    });
    let session = target.session;
    let unlimited = spawn_each(1, |_| {
        let bot = admin.bot.clone();
        async move { bot.set_mute(session, true).await }
    });
    let unlimited = join_all(unlimited).await;
    assert!(unlimited[0].1.as_ref().unwrap().is_applied());
    assert!(
        unlimited[0].0 - start < Duration::from_millis(50),
        "not queued behind the limiter"
    );
    let limited = join_all(limited).await;
    assert!(limited.last().unwrap().0 - start >= Duration::from_secs(5));
}

#[tokio::test(start_paused = true)]
async fn self_move_is_limited_other_move_is_not() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let start = Instant::now();
    let session = target.session;
    // Twelve moves of the other user alternate between two channels: none waits for the limiter.
    let others = spawn_each(12, |index| {
        let bot = admin.bot.clone();
        let channel = if index % 2 == 0 { ChannelId(1) } else { ChannelId(2) };
        async move { bot.move_user(session, channel).await }
    });
    for (at, result) in join_all(others).await {
        assert!(result.unwrap().is_applied());
        assert!(at - start < Duration::from_millis(50));
    }
    // Twelve moves of the bot itself do.
    let own = spawn_each(12, |index| {
        let bot = admin.bot.clone();
        let channel = if index % 2 == 0 { ChannelId(1) } else { ChannelId(2) };
        async move { bot.join_channel(channel).await }
    });
    let done = join_all(own).await;
    for (_, result) in &done {
        assert!(result.as_ref().unwrap().is_applied());
    }
    assert!(done.last().unwrap().0 - start >= Duration::from_secs(8));
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_for_an_absent_target() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let conn = admin.conn.unwrap();
    let before = backend.server.received(conn).len();
    assert_eq!(
        admin.bot.kick(SessionId(4242), None).await.unwrap_err(),
        CommandError::UserNotPresent(SessionId(4242))
    );
    assert_eq!(
        admin.bot.move_user(admin.session, ChannelId(77)).await.unwrap_err(),
        CommandError::ChannelNotPresent(ChannelId(77))
    );
    settle().await;
    assert_eq!(backend.server.received(conn).len(), before);
}

#[tokio::test(start_paused = true)]
async fn w10_noop_detected_after_barrier_not_before() {
    let backend = FakeBackend::with(|builder| builder.user(7, "bob", 1));
    let admin = backend.bot(Role::Privileged).await;
    let conn = admin.conn.unwrap();
    assert_eq!(admin.user(SessionId(7)).unwrap().channel, ChannelId(1));
    // The user leaves channel 1 on the server just before the command arrives; the bot's cache still shows it
    // there, and the command must not be judged against the cache.
    let index = backend.server.received(conn).len();
    backend.server.before_frame(conn, index, |server| {
        server
            .act_as(
                7,
                Message::UserState(UserState {
                    session: Some(7),
                    channel_id: Some(2),
                    ..UserState::default()
                }),
            )
            .unwrap();
    });
    let outcome = admin.bot.move_user(SessionId(7), ChannelId(1)).await.unwrap();
    let user = outcome.applied().expect("the server applied the move");
    assert_eq!(user.channel, ChannelId(1));
}

#[tokio::test(start_paused = true)]
async fn w2_target_leaving_in_window_is_target_gone() {
    let backend = FakeBackend::with(|builder| builder.user(7, "bob", 1).user(8, format!("{ADMIN_PREFIX}-mod"), 1));
    let admin = backend.bot(Role::Privileged).await;
    let conn = admin.conn.unwrap();
    let index = backend.server.received(conn).len();
    backend.server.before_frame(conn, index, |server| {
        server
            .act_as(
                8,
                Message::UserRemove(UserRemove {
                    session: 7,
                    ..UserRemove::default()
                }),
            )
            .unwrap();
    });
    let outcome = admin.bot.set_mute(SessionId(7), true).await.unwrap();
    assert_eq!(outcome, Outcome::NoEffect(NoEffectReason::TargetGone));
}

#[tokio::test(start_paused = true)]
async fn read_only_server_gives_unexplained() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    backend.server.set_read_only(true);
    let outcome = admin.bot.move_user(target.session, ChannelId(2)).await.unwrap();
    assert_eq!(outcome, Outcome::NoEffect(NoEffectReason::Unexplained));
    let outcome = admin.bot.kick(target.session, None).await.unwrap();
    assert_eq!(outcome, Outcome::NoEffect(NoEffectReason::Unexplained));
}

#[tokio::test(start_paused = true)]
async fn pipelined_commands_resolve_in_order_and_read_their_own_window() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let session = target.session;
    let (first, second, third, fourth) = tokio::join!(
        admin.bot.move_user(session, ChannelId(2)),
        admin.bot.move_user(session, ChannelId(1)),
        admin.bot.set_mute(session, true),
        admin.bot.set_deaf(session, true),
    );
    // Each answer reads the state after its own window, not after the later commands.
    let first = first.unwrap().applied().unwrap();
    assert_eq!(first.channel, ChannelId(2));
    assert!(!first.mute);
    let second = second.unwrap().applied().unwrap();
    assert_eq!(second.channel, ChannelId(1));
    assert!(!second.mute);
    let third = third.unwrap().applied().unwrap();
    assert!(third.mute && !third.deaf);
    let fourth = fourth.unwrap().applied().unwrap();
    assert!(fourth.deaf);
    assert!(admin.bot.stats().in_flight_high_water >= 4);
}

#[tokio::test(start_paused = true)]
async fn w3_command_cancelled_before_it_is_written_sends_nothing() {
    let backend = FakeBackend::new();
    let bot = backend.bot(Role::Target).await;
    let conn = bot.conn.unwrap();
    let mut tasks = spawn_each(6, |index| {
        let bot = bot.bot.clone();
        async move { bot.set_self_mute(index % 2 == 0).await }
    });
    settle().await;
    // Four are written, two wait for the limiter: the last one is cancelled.
    tasks.pop().unwrap().abort();
    let done = join_all(tasks).await;
    for (_, result) in &done {
        assert!(result.as_ref().unwrap().is_applied());
    }
    sleep(Duration::from_secs(10)).await;
    assert_eq!(self_mutes(&backend.server, conn), 5);
    // The last one that ran said "mute"; the cancelled one would have said "unmute".
    assert!(bot.own().self_mute);
}

#[tokio::test(start_paused = true)]
async fn w3_command_cancelled_after_it_is_written_does_not_shift_later_results() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    backend
        .server
        .script(admin.conn.unwrap(), Script::new().sleep(Duration::from_secs(2)))
        .unwrap();
    let session = target.session;
    let first = tokio::spawn({
        let bot = admin.bot.clone();
        async move { bot.set_mute(session, true).await }
    });
    settle().await;
    first.abort();
    let second = tokio::spawn({
        let bot = admin.bot.clone();
        async move { bot.set_deaf(session, true).await }
    });
    let user = second.await.unwrap().unwrap().applied().unwrap();
    assert!(user.deaf);
    // The cancelled command was written, so the server carried it out.
    assert!(admin.user(session).unwrap().mute);
}

#[tokio::test(start_paused = true)]
async fn async_second_user_remove_after_kick_is_idempotent() {
    let backend = FakeBackend::with(|builder| builder.async_effects(true));
    let admin = backend.bot(Role::Privileged).await;
    let mut watcher = backend.bot(Role::Unprivileged).await;
    let target = backend.bot(Role::Target).await;
    let outcome = admin.bot.kick(target.session, None).await.unwrap();
    assert_eq!(outcome, Outcome::Applied(()));
    backend.server.flush_effects();
    sleep(Duration::from_secs(1)).await;
    let mut left = 0;
    while let Ok(Ok(envelope)) = tokio::time::timeout(Duration::from_millis(10), watcher.events.recv()).await {
        if matches!(&envelope.event, Event::UserLeft { user, .. } if user.session == target.session) {
            left += 1;
        }
    }
    assert_eq!(left, 1, "the socket-close removal changes nothing");
    assert!(admin.user(target.session).is_none());
    assert_eq!(admin.bot.stats().commands.applied, 1);
}

#[tokio::test(start_paused = true)]
async fn echo_before_teardown_is_reported() {
    let backend = FakeBackend::with(|builder| builder.user(7, "bob", 1));
    let admin = backend.bot(Role::Privileged).await;
    let own = admin.session.0;
    // The server confirms the kick and closes the connection right after, as Murmur does for a kick of the bot.
    backend
        .server
        .script(
            admin.conn.unwrap(),
            Script::new()
                .reply_to(mumble_client::tcp::MessageType::UserRemove, move |_| {
                    vec![mumble_bot_fake::Out::message(Message::UserRemove(UserRemove {
                        session: 7,
                        actor: Some(own),
                        ..UserRemove::default()
                    }))]
                })
                .close(),
        )
        .unwrap();
    let outcome = admin.bot.kick(SessionId(7), None).await.unwrap();
    assert_eq!(
        outcome,
        Outcome::Applied(()),
        "the echo that preceded the close is the answer"
    );
}

#[tokio::test(start_paused = true)]
async fn unattributed_denial_is_an_event() {
    let backend = FakeBackend::new();
    let mut bot = backend.bot(Role::Target).await;
    backend
        .server
        .push(
            bot.conn.unwrap(),
            Message::PermissionDenied(mumble_client::mumble_proto::tcp::PermissionDenied {
                reason: Some("because".to_owned()),
                ..Default::default()
            }),
        )
        .unwrap();
    let envelope = support::event_where(&mut bot.events, |event| matches!(event, Event::UnattributedDenial(_))).await;
    assert!(
        matches!(&envelope.event, Event::UnattributedDenial(denial) if denial.reason.as_deref() == Some("because"))
    );
}

#[tokio::test(start_paused = true)]
async fn many_independent_targets_can_be_muted_in_one_pipeline() {
    let backend = crowded();
    let admin = backend.bot(Role::Privileged).await;
    // One command per turn of the actor, so that the lanes fill one after the other behind the blocked writer.
    let mut tasks = Vec::new();
    for index in 0..12_u32 {
        let bot = admin.bot.clone();
        tasks.push(tokio::spawn(async move {
            let result = bot.set_mute(SessionId(10 + index), true).await;
            (Instant::now(), result)
        }));
        settle().await;
    }
    for (_, result) in join_all(tasks).await {
        assert!(result.unwrap().is_applied());
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_drain_waits_for_commands_still_queued_for_the_limiter() {
    let backend = FakeBackend::new();
    let bot = backend
        .bot_with("target", |config| {
            let mut timeouts = config.timeouts.clone();
            timeouts.shutdown_drain = Duration::from_secs(5);
            config.with_timeouts(timeouts)
        })
        .await;
    let tasks = spawn_each(6, |index| {
        let bot = bot.bot.clone();
        async move { bot.set_self_mute(index % 2 == 0).await }
    });
    settle().await;
    let start = Instant::now();
    bot.bot.shutdown().await;
    // Four went out at once; the fifth and sixth had to wait for tokens, and the drain waited for them.
    for (_, result) in join_all(tasks).await {
        assert!(result.unwrap().is_applied());
    }
    assert!(start.elapsed() >= Duration::from_millis(1900), "{:?}", start.elapsed());
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test(start_paused = true)]
async fn an_own_comment_above_the_server_limit_is_rejected_locally() {
    let backend = FakeBackend::with(|builder| builder.text_limits(true, 50, 0));
    let bot = backend.bot(Role::Target).await;
    let conn = bot.conn.unwrap();
    let frames = backend.server.received(conn).len();
    let error = bot.bot.set_own_comment("x".repeat(200)).await.unwrap_err();
    assert!(matches!(error, CommandError::Rejected(_)), "{error:?}");
    settle().await;
    // Refused when accepted: neither the command nor a barrier ping was written (the writer's own refusal would
    // still have sent the barrier).
    assert_eq!(backend.server.received(conn).len(), frames);
    assert!(
        !backend
            .server
            .received_messages(conn)
            .iter()
            .any(|message| matches!(message, Message::UserState(state) if state.comment.is_some())),
        "nothing was sent"
    );
    let short = bot.bot.set_own_comment("fine".to_owned()).await.unwrap();
    assert!(short.is_applied());
}
