//! In-process fake Mumble server for the tests of `mumble-bot` and of crates that use it.
//!
//! The fake models the server behaviour the bot relies on (in-order processing of each connection, echoes,
//! denials, the message rate limiter) and offers test controls. It does not depend on `mumble-bot`.

mod blobs;
mod channels;
mod conn;
mod handshake;
mod model;
mod perms;
mod ratelimit;
mod script;
mod text;
mod transcript;
mod users;
mod voice;
mod wire;
mod world;

#[cfg(test)]
mod selftest;

pub use script::{Out, Script};
pub use transcript::{Entry, Names, Transcript, render_frame, render_message};
pub use world::{
    ClientHello, ConnId, DEFAULT_ADDRESS, FakeServer, FakeServerBuilder, NotConnected, Received, UserInfo,
};
