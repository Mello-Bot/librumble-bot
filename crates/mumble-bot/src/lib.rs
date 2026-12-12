//! Deterministic Mumble bot layer over [librumble](https://github.com/Mello-Bot/librumble).
//!
//! Every command a bot sends returns a definite, typed outcome, and many bots share one tokio runtime.
//! A bot needs a tokio runtime with its time and I/O drivers enabled (`#[tokio::main]` and `Builder::enable_all()`
//! both do); without them its timers and sockets panic.
//!
//! The design is recorded in the plan `WP-B01-librumble-bot.md` of the near repository, and the repository's README
//! gives an overview with examples.
//!
//! - [`bot`]: the cloneable [`Bot`](bot::Bot) handle, its commands and [`ConnectionStatus`](bot::ConnectionStatus);
//! - [`config`]: [`BotConfig`](config::BotConfig) and the policies it holds (voice, reconnect, rate limit, timeouts,
//!   limits); [`secret`] and [`identity`] hold passwords and the TLS client identity;
//! - [`command`]: [`Outcome`](command::Outcome), [`TextOutcome`](command::TextOutcome), denials and
//!   [`CommandError`](command::CommandError);
//! - [`state`] and [`event`]: immutable state snapshots and the broadcast event stream;
//! - [`voice`]: playback, the raw voice receive queue and the voice errors;
//! - [`budget`] and [`connect`]: the process-wide connection-attempt budget and the transport seam;
//! - [`ids`], [`stats`] and [`error`]: typed ids and permissions, the counters, and re-exports of every error enum.

pub mod bot;
pub mod budget;
pub mod command;
pub mod config;
pub mod connect;
pub mod error;
pub mod event;
pub mod identity;
pub mod ids;
pub mod secret;
pub mod state;
pub mod stats;
pub mod trust;
pub mod voice;

mod actor;
mod backoff;
mod blob;
mod blob_store;
mod clock;
mod correlate;
mod io;
mod ratelimit;
mod redact;
mod task;
#[cfg(test)]
mod test_alloc;
#[cfg(test)]
mod test_dir;

/// Compiles the code snippets of the repository's README as doc tests.
#[cfg(doctest)]
#[allow(dead_code, reason = "carries the README's doc tests only")]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;
