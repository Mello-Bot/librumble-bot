//! Voice sending: playback, pacing, bitrate and transports.

mod bitrate;
mod datagram;
mod gain;
mod pacer;
mod playback;
mod receive;
mod source;
mod udp;

pub use gain::Gain;
