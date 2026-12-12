#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! Write back-pressure: a server that stops reading backs up the bot's writer, and every command still gets an
//! answer. Only the fake with a bounded inbound queue can show it (`FakeServerBuilder::inbound_frames`).

mod scenarios;
mod support;

use std::time::Duration;

use mumble_bot::command::{CommandError, TextOutcome, TextTarget};
use mumble_bot_fake::Script;
use scenarios::FakeBackend;
use tokio::time::{sleep, timeout};

/// Commands sent while the server's script sleeps.
const COMMANDS: usize = 40;

#[tokio::test(start_paused = true)]
async fn a_stalled_server_backs_up_the_writer_and_every_command_still_gets_an_outcome() {
    let backend = FakeBackend::with(|builder| builder.inbound_frames(1).stream_capacity(512));
    let bot = backend
        .bot_with("alice-bot", |config| {
            let mut config = config;
            config.limits.lane_capacity = 8;
            config.rate_limit.enabled = false;
            config
        })
        .await;
    let conn = bot.conn.unwrap();
    let received_before = backend.server.received_messages(conn).len();
    // The server stops reading for ten seconds.
    backend
        .server
        .script(conn, Script::new().sleep(Duration::from_secs(10)))
        .unwrap();
    sleep(Duration::from_millis(10)).await;

    let tasks: Vec<_> = (0..COMMANDS)
        .map(|number| {
            let handle = bot.bot.clone();
            tokio::spawn(async move {
                // Spread over the stall, so that the commands do not arrive as one burst, and big enough that a few
                // of them fill the stream.
                sleep(Duration::from_millis(100 * number as u64)).await;
                handle
                    .send_text(TextTarget::CurrentChannel, format!("{number:>300}"))
                    .await
            })
        })
        .collect();
    sleep(Duration::from_secs(5)).await;

    // During the stall the bot still answers its own state queries, refuses what does not fit and delivers nothing.
    assert!(
        bot.bot.state().user(bot.session).is_some(),
        "the state answers during the stall"
    );
    let finished_during_the_stall = tasks.iter().filter(|task| task.is_finished()).count();
    assert!(
        finished_during_the_stall > 0 && finished_during_the_stall < COMMANDS,
        "some commands are refused at once and the others wait: {finished_during_the_stall} of {COMMANDS}"
    );
    assert_eq!(
        backend.server.received_messages(conn).len(),
        received_before,
        "the sleeping server read nothing"
    );

    // After the sleep every command has an outcome: refused with `QueueFull` or answered.
    let mut refused = 0;
    let mut answered = 0;
    for task in tasks {
        match timeout(Duration::from_mins(15), task).await.unwrap().unwrap() {
            Err(CommandError::QueueFull) => refused += 1,
            Ok(TextOutcome::NotRefused | TextOutcome::Denied(_)) => answered += 1,
            other => panic!("an unexpected outcome: {other:?}"),
        }
    }
    assert_eq!(refused + answered, COMMANDS);
    assert!(refused > 0, "the lane and the stalled stream bound what the bot takes");
    assert!(answered > 0, "what was queued is answered once the server reads again");
}
