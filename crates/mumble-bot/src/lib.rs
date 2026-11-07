//! Deterministic Mumble bot layer over [librumble](https://github.com/Mello-Bot/librumble).
//!
//! Every command a bot sends returns a definite, typed outcome, and many bots share one tokio runtime.
//! The design is recorded in the plan `WP-B01-librumble-bot.md` of the near repository.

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
pub mod voice;

mod actor;
mod backoff;
mod blob;
mod blob_store;
mod correlate;
mod io;
mod ratelimit;
mod redact;
#[cfg(test)]
mod test_dir;
