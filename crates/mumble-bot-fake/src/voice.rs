//! Tunnelled voice: the plaintext `UDPTunnel` frames a client sends over TCP and the relay to the other users.
//!
//! Sources, all `mumble@08ac9b7:src/murmur/`: the `UDPTunnel` branch of `Server::message` (`Server.cpp:1780-1812`,
//! which runs before the database filter), `Server::processMsg` (`Server.cpp:1198-1405`), `Server::sendMessage`
//! for a user without UDP (the tunnel frame carries the packet unencrypted, `Server.cpp:1090-1196`),
//! `BandwidthRecord::addFrame` (`ServerUser.cpp:84-108`), and `AudioReceiverBuffer::addReceiver`
//! (`AudioReceiverBuffer.cpp:57-66`). Tunnelled voice is plaintext in both directions (`ServerHandler.cpp:333-345`,
//! `:674-684`; ADR-0015).
//!
//! What the fake does with a payload: it drops one shorter than 2 bytes or longer than
//! [`mumble_client::voice::MAX_UDP_PACKET_SIZE`], anything that is not a protobuf `Audio` with Opus data, and
//! audio from a user who is muted, suppressed or self-muted. The rest is charged to the sender's bandwidth record
//! (`20 + 8 + 4` bytes of header plus the Opus bytes, against `max_bandwidth / 8` per second) and relayed to
//! the users of the sender's channel and of the channels linked to it that the sender may speak in, except the
//! sender and the deafened (`server loopback`, target 31, returns the packet to the sender alone). Receivers get
//! the same `Audio` with the sender's session and the context 0 (normal speech) in place of the target, inside a
//! tunnel frame.
//!
//! Not modelled: the voice targets a client registers with `VoiceTarget` (an unregistered target reaches nobody,
//! as on the server), whisper and shout contexts, listeners, positional-data filtering by plugin context, a
//! volume adjustment, clients older than 1.5 (the legacy packet format) and the forced Opus mode.

use std::collections::BTreeSet;

use mumble_client::message::Message;
use mumble_client::mumble_proto::udp::{Audio, audio::Header};
use mumble_client::udp::{self, UdpMessage};
use mumble_client::voice::MAX_UDP_PACKET_SIZE;
use tokio::time::Instant;

use crate::perms::perm;
use crate::users::Ctx;
use crate::world::State;

/// `ReservedTargetIDs::SERVER_LOOPBACK`.
const SERVER_LOOPBACK: u32 = 31;

/// The context of ordinary speech in a received packet (`AudioContext::NORMAL`).
const CONTEXT_NORMAL: u32 = 0;

/// `N_BANDWIDTH_SLOTS` (`ServerUser.h:40`).
const BANDWIDTH_SLOTS: usize = 360;

/// IP, UDP and crypt overhead the server counts for every packet (`Server.cpp:1213`).
const PACKET_OVERHEAD: usize = 20 + 8 + 4;

/// Murmur's bandwidth record of one user (`BandwidthRecord`): the sizes and times of the last 360 frames.
///
/// The slots start at the time the connection was made, as in Murmur. The fake backdates that start by one second:
/// a real handshake takes longer than a frame interval, and a test that sends voice without letting virtual time
/// move would otherwise meet the zero-elapsed guard of `addFrame`, which drops the frame.
#[derive(Debug, Clone)]
pub(crate) struct BandwidthRecord {
    sizes: Vec<u16>,
    times: Vec<Instant>,
    next: usize,
    sum: i64,
}

impl BandwidthRecord {
    pub(crate) fn new(created: Instant) -> Self {
        let start = created
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or(created);
        Self {
            sizes: vec![0; BANDWIDTH_SLOTS],
            times: vec![start; BANDWIDTH_SLOTS],
            next: 0,
            sum: 0,
        }
    }

    /// `BandwidthRecord::addFrame`: whether a frame of `size` bytes at `now` fits `max_per_second`.
    pub(crate) fn add_frame(&mut self, size: usize, max_per_second: i64, now: Instant) -> bool {
        let elapsed =
            i64::try_from(now.saturating_duration_since(self.times[self.next]).as_micros()).unwrap_or(i64::MAX);
        if elapsed == 0 {
            return false;
        }
        let size = i64::try_from(size).unwrap_or(i64::MAX);
        let sum = self.sum - i64::from(self.sizes[self.next]) + size;
        if sum.saturating_mul(1_000_000) / elapsed > max_per_second {
            return false;
        }
        // The record keeps an `unsigned short`; frames are at most 1024 bytes plus the overhead.
        self.sizes[self.next] = u16::try_from(size).unwrap_or(u16::MAX);
        self.times[self.next] = now;
        self.sum = sum;
        self.next = (self.next + 1) % BANDWIDTH_SLOTS;
        true
    }
}

impl State {
    /// The channels reachable through links, the channel itself excluded (`Channel::allLinks`).
    pub(crate) fn linked_channels(&self, channel: u32) -> BTreeSet<u32> {
        let mut seen = BTreeSet::from([channel]);
        let mut stack = vec![channel];
        while let Some(at) = stack.pop() {
            let Some(record) = self.channels.get(&at) else {
                continue;
            };
            for link in &record.links {
                if seen.insert(*link) {
                    stack.push(*link);
                }
            }
        }
        seen.remove(&channel);
        seen
    }
}

/// The `UDPTunnel` branch of `Server::message` and `Server::processMsg`.
pub(crate) fn handle_tunnel(state: &mut State, ctx: &mut Ctx, src: u32, payload: &[u8], now: Instant) {
    if payload.len() < 2 || payload.len() > MAX_UDP_PACKET_SIZE {
        return;
    }
    // Only audio is processed; the decoder refuses audio without Opus data (`MumbleProtocol.cpp:608-611`).
    let Ok(UdpMessage::Audio(audio)) = udp::decode(payload) else {
        return;
    };
    if audio.opus_data.is_empty() {
        return;
    }

    let Some(user) = state.users.get(&src) else {
        return;
    };
    if user.mute || user.suppress || user.self_mute {
        return;
    }
    let (channel, conn) = (user.channel_id, user.conn);

    // The sender's data rate (`Server.cpp:1209-1218`).
    let max_per_second = i64::from(state.config.max_bandwidth / 8);
    let size = PACKET_OVERHEAD + audio.opus_data.len();
    let admitted = conn
        .and_then(|conn| state.conns.get_mut(&conn))
        .is_none_or(|entry| entry.bandwidth.add_frame(size, max_per_second, now));
    if !admitted {
        return;
    }

    let target = match audio.header {
        Some(Header::Target(target)) => target,
        _ => 0,
    };
    let receivers: Vec<u32> = if target == SERVER_LOOPBACK {
        vec![src]
    } else if target == 0 {
        let mut channels = state.linked_channels(channel);
        channels.retain(|linked| state.has_permission(src, *linked, perm::SPEAK));
        channels.insert(channel);
        let mut sessions: Vec<u32> = channels
            .into_iter()
            .flat_map(|id| state.users_in(id))
            .filter(|session| {
                *session != src
                    && state
                        .users
                        .get(session)
                        .is_some_and(|other| !other.deaf && !other.self_deaf)
            })
            .collect();
        sessions.sort_unstable();
        sessions
    } else {
        Vec::new()
    };
    if receivers.is_empty() {
        return;
    }

    let relayed = Audio {
        header: Some(Header::Context(CONTEXT_NORMAL)),
        sender_session: src,
        frame_number: audio.frame_number,
        opus_data: audio.opus_data,
        positional_data: audio.positional_data,
        volume_adjustment: 0.0,
        is_terminator: audio.is_terminator,
    };
    let packet = udp::encode(&UdpMessage::Audio(relayed));
    for session in receivers {
        ctx.send(session, Message::UdpTunnel(packet.clone()));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_steady_stream_within_the_limit_is_admitted() {
        let start = Instant::now();
        let mut record = BandwidthRecord::new(start);
        // 50 frames per second of 132 bytes is 6 600 bytes per second.
        for frame in 0..1_000u32 {
            let now = start + Duration::from_millis(20) * frame;
            assert!(record.add_frame(132, 9_000, now), "frame {frame}");
        }
    }

    #[test]
    fn a_stream_above_the_limit_is_cut() {
        let start = Instant::now();
        let mut record = BandwidthRecord::new(start);
        // 250 bytes every 20 ms is 12 500 bytes per second, over 9 000. The record only notices once the average
        // since the oldest slot exceeds the limit, so count the frames that got through.
        let admitted = (0..2_000u32)
            .filter(|frame| record.add_frame(250, 9_000, start + Duration::from_millis(20) * *frame))
            .count();
        assert!(admitted < 2_000, "the excess is dropped");
        assert!(admitted > 360, "the first slots are filled before the average is high");
    }

    #[test]
    fn frames_at_the_same_instant_hit_the_zero_elapsed_guard_after_a_wrap() {
        let start = Instant::now();
        let mut record = BandwidthRecord::new(start);
        let mut admitted = 0;
        for _ in 0..400 {
            if record.add_frame(10, 1_000_000, start) {
                admitted += 1;
            }
        }
        // 360 slots, each backdated by a second; the 361st frame finds slot 0 written at this very instant.
        assert_eq!(admitted, 360);
    }
}
