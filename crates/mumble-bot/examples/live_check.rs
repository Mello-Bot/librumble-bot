//! A manual, read-only check of `mumble-bot` against a live Mumble server.
//!
//! The check connects one bot, reads its snapshot, sends a text to its own session, reads its own comment, plays one
//! second of generated tone into the channel it is in and shuts down. Nothing on the server is created, changed or
//! removed. The run follows `librumble/porting/COMPAT_TESTING.md`: it is the owner's call to run it, never part of a
//! test suite.
//!
//! ```text
//! MUMBLE_TEST_HOST=mumble.example.org MUMBLE_TEST_PASSWORD=... \
//!     cargo run -p mumble-bot --example live_check
//! ```
//!
//! The environment:
//!
//! - `MUMBLE_TEST_HOST`: the server's host name (required);
//! - `MUMBLE_TEST_PORT`: the port (default 64738);
//! - `MUMBLE_TEST_USERNAME`: the bot's user name (default `mumble-bot-check`); `SuperUser` is refused by the
//!   configuration validation, because Murmur neither relays nor loops back the audio of that account;
//! - `MUMBLE_TEST_PASSWORD`: the server or user password (optional). It is never printed.
//!
//! The connection goes through the process-wide connection budget, so repeated runs cannot trigger Murmur's autoban on
//! their own. The process exits with 0 when every step succeeded and with 1 and a message on the standard error
//! stream when one failed.
#![allow(clippy::print_stdout, reason = "an operator tool reports on its standard streams")]
#![allow(clippy::print_stderr, reason = "an operator tool reports on its standard streams")]

use std::fmt::Display;
use std::future::Future;
use std::io::Cursor;
use std::process::ExitCode;
use std::time::Duration;

use mumble_bot::bot::{Bot, ConnectionStatus};
use mumble_bot::command::{Outcome, TextOutcome, TextTarget};
use mumble_bot::config::BotConfig;
use mumble_bot::voice::{Gain, PlaybackEnd};
use tokio::time::timeout;

/// The port Murmur listens on unless told otherwise.
const DEFAULT_PORT: u16 = 64738;

/// The user name used when `MUMBLE_TEST_USERNAME` is not set.
const DEFAULT_USERNAME: &str = "mumble-bot-check";

/// The time any single step may take before the check gives up on it.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);

/// The length of the generated tone.
const TONE_SECONDS: usize = 1;

/// Samples per second and channel the bot plays.
const SAMPLE_RATE: usize = 48_000;

/// Interleaved channels of the default voice configuration.
const CHANNELS: usize = 2;

/// Half a period of the tone in samples: a square wave of about 436 Hz.
const HALF_PERIOD: usize = 55;

/// The tone's amplitude, far below full scale.
const AMPLITUDE: i16 = 3_000;

/// Why the check failed; carries a message without any credential.
struct Failure(String);

impl Failure {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => {
            println!("live check passed");
            ExitCode::SUCCESS
        }
        Err(Failure(message)) => {
            eprintln!("live check failed: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Reads an optional variable; an empty value counts as unset.
fn optional(name: &str) -> Result<Option<String>, Failure> {
    match std::env::var(name) {
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(Failure::new(format!("{name} is not valid UTF-8"))),
    }
}

/// The configuration from the environment.
fn configuration() -> Result<BotConfig, Failure> {
    let host = optional("MUMBLE_TEST_HOST")?.ok_or_else(|| Failure::new("MUMBLE_TEST_HOST must be set"))?;
    let port = match optional("MUMBLE_TEST_PORT")? {
        Some(text) => text
            .parse::<u16>()
            .map_err(|_| Failure::new("MUMBLE_TEST_PORT is not a port number"))?,
        None => DEFAULT_PORT,
    };
    let username = optional("MUMBLE_TEST_USERNAME")?.unwrap_or_else(|| DEFAULT_USERNAME.to_owned());
    let mut config = BotConfig::new(host, port, username).with_label("live-check");
    if let Some(password) = optional("MUMBLE_TEST_PASSWORD")? {
        config = config.with_password(password);
    }
    Ok(config)
}

/// Bounds `future` by [`STEP_TIMEOUT`] and names the step in the failure.
async fn step<T, E: Display>(name: &str, future: impl Future<Output = Result<T, E>>) -> Result<T, Failure> {
    match timeout(STEP_TIMEOUT, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(Failure::new(format!("{name}: {error}"))),
        Err(_) => Err(Failure::new(format!("{name}: no answer within {STEP_TIMEOUT:?}"))),
    }
}

/// One second of a square wave as signed 16-bit little-endian PCM at 48 kHz, interleaved over the channels.
fn tone() -> Vec<u8> {
    let frames = SAMPLE_RATE * TONE_SECONDS;
    let mut pcm = Vec::with_capacity(frames * CHANNELS * 2);
    for frame in 0..frames {
        let sample = if (frame / HALF_PERIOD).is_multiple_of(2) {
            AMPLITUDE
        } else {
            -AMPLITUDE
        };
        for _ in 0..CHANNELS {
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
    }
    pcm
}

async fn run() -> Result<(), Failure> {
    let config = configuration()?;
    println!("connecting to {}:{}", config.server.host, config.server.port);
    // `Bot::connect` validates the configuration (it refuses `SuperUser`) and charges the attempt to the budget.
    let (bot, _events) = step("connect", Bot::connect(config)).await?;
    let result = checks(&bot).await;
    bot.shutdown().await;
    println!("shut down, status {:?}", bot.status());
    result
}

async fn checks(bot: &Bot) -> Result<(), Failure> {
    let own = match bot.status() {
        ConnectionStatus::Connected { own, .. } => own,
        other => return Err(Failure::new(format!("not connected after connect: {other:?}"))),
    };

    let state = bot.state();
    let channel = state
        .own_user()
        .map(|user| user.channel)
        .ok_or_else(|| Failure::new("the snapshot has no entry for the bot itself"))?;
    println!(
        "snapshot: {} users, {} channels, the bot is session {} in channel {}",
        state.users().count(),
        state.channels().count(),
        own.0,
        channel.0
    );

    let text = step(
        "send_text",
        bot.send_text(TextTarget::User(own), "mumble-bot live check".to_owned()),
    )
    .await?;
    match text {
        TextOutcome::NotRefused => println!("text to the bot's own session: not refused"),
        other => return Err(Failure::new(format!("text to the bot's own session: {other:?}"))),
    }

    match step("user_comment", bot.user_comment(own)).await? {
        Outcome::Applied(comment) => println!("own comment: {} bytes", comment.len()),
        Outcome::NoEffect(reason) => println!("own comment: none ({reason:?})"),
        Outcome::Denied(denial) => return Err(Failure::new(format!("own comment denied: {denial}"))),
    }

    let mut playback = step("play", bot.play(Cursor::new(tone()), Gain::UNITY)).await?;
    let end = step("playback", async {
        Ok::<_, std::convert::Infallible>(playback.finished().await)
    })
    .await?;
    match end {
        PlaybackEnd::SourceEnded => println!("played {} ms of tone", playback.position().as_millis()),
        other => return Err(Failure::new(format!("the playback ended early: {other:?}"))),
    }
    println!("statistics: {:?}", bot.stats());
    Ok(())
}
