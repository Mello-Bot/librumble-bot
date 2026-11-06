//! Opus bitrate from the bandwidth the server allows (upstream client formula, `AudioInput.cpp:745-752`).
//!
//! The server charges every voice packet `20 + 8 + 4 + payload` bytes against the user's bandwidth, so the encoder's
//! bitrate is the allowed bandwidth minus the per-packet overhead, which depends on the transport and the frame size.

#![allow(dead_code, reason = "wired into the actor and the voice task by later tasks")]

use mumble_client::voice::MAX_OPUS_PAYLOAD;

/// The lowest Opus bitrate the bot asks for, in bits per second.
const MIN_OPUS_BITRATE: u32 = 8_000;

/// How voice reaches the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VoiceTransport {
    /// UDP datagrams.
    Udp,
    /// The TCP tunnel, whose frames carry 12 more bytes of header per packet.
    Tunnel,
}

/// The server cannot carry the lowest Opus bitrate over this transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BandwidthTooLow {
    /// The bandwidth available, in bits per second.
    pub(crate) available: u32,
    /// The bandwidth the lowest bitrate plus the per-packet overhead needs.
    pub(crate) needed: u32,
}

/// The bandwidth the per-packet overhead takes, in bits per second, for frames of `frame_10ms` units of 10 ms.
///
/// 14 800 b/s over UDP and 19 600 b/s through the tunnel at the bot's 20 ms frames.
pub(crate) fn overhead(transport: VoiceTransport, frame_10ms: u32) -> u32 {
    let frame_10ms = frame_10ms.max(1);
    // IP, UDP and Mumble headers, the voice header with its frame number, and the length prefix per frame.
    let per_packet = 20
        + 8
        + 4
        + 1
        + 2
        + match transport {
            VoiceTransport::Udp => 0,
            VoiceTransport::Tunnel => 12,
        }
        + frame_10ms;
    per_packet.saturating_mul(800) / frame_10ms
}

/// The bandwidth below which no Opus bitrate fits: the overhead plus the lowest bitrate.
pub(crate) fn needed_bandwidth(transport: VoiceTransport, frame_10ms: u32) -> u32 {
    overhead(transport, frame_10ms).saturating_add(MIN_OPUS_BITRATE)
}

/// The Opus bitrate for the lower of the requested and the server's bandwidth, clamped to what the encoder may emit.
///
/// `server_max` is `None` until the server announced one. The result is at least 8 000 b/s and at most
/// `MAX_OPUS_PAYLOAD × 8 / frame duration` (384 kb/s at 20 ms), so the encoder is never asked for more than a
/// packet may carry. Use [`plan_bitrate`] to refuse a bandwidth that cannot carry even the lowest bitrate.
pub(crate) fn opus_bitrate(
    requested_total: u32,
    server_max: Option<u32>,
    transport: VoiceTransport,
    frame_10ms: u32,
) -> i32 {
    let available = available_bandwidth(requested_total, server_max);
    let frame_ms = frame_10ms.max(1).saturating_mul(10);
    let ceiling = u32::try_from(MAX_OPUS_PAYLOAD * 8 * 1000)
        .unwrap_or(u32::MAX)
        .checked_div(frame_ms)
        .unwrap_or(u32::MAX);
    let bitrate = available
        .saturating_sub(overhead(transport, frame_10ms))
        .clamp(MIN_OPUS_BITRATE, ceiling);
    // The ceiling is far below `i32::MAX`.
    i32::try_from(bitrate).unwrap_or(i32::MAX)
}

/// Like [`opus_bitrate`], but fails when the available bandwidth is below the overhead plus 8 kb/s.
pub(crate) fn plan_bitrate(
    requested_total: u32,
    server_max: Option<u32>,
    transport: VoiceTransport,
    frame_10ms: u32,
) -> Result<i32, BandwidthTooLow> {
    let available = available_bandwidth(requested_total, server_max);
    let needed = needed_bandwidth(transport, frame_10ms);
    if available < needed {
        return Err(BandwidthTooLow { available, needed });
    }
    Ok(opus_bitrate(requested_total, server_max, transport, frame_10ms))
}

fn available_bandwidth(requested_total: u32, server_max: Option<u32>) -> u32 {
    server_max.map_or(requested_total, |max| requested_total.min(max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use VoiceTransport::{Tunnel, Udp};

    #[test]
    fn overhead_matches_the_upstream_figures_at_20_ms() {
        assert_eq!(overhead(Udp, 2), 14_800);
        assert_eq!(overhead(Tunnel, 2), 19_600);
    }

    #[test]
    fn overhead_shrinks_with_longer_frames() {
        // Per packet: 35 bytes of headers + 1 per 10 ms frame; one 10 ms frame per packet costs the most.
        assert_eq!(overhead(Udp, 1), 36 * 800);
        assert_eq!(overhead(Udp, 4), 39 * 200);
        assert!(overhead(Udp, 4) < overhead(Udp, 2) && overhead(Udp, 2) < overhead(Udp, 1));
        assert_eq!(
            overhead(Udp, 0),
            overhead(Udp, 1),
            "a zero frame size is read as one unit"
        );
    }

    #[test]
    fn bitrate_follows_server_max_and_transport() {
        // Default 72 kb/s: 57.2 kb/s of Opus over UDP, 52.4 kb/s through the tunnel.
        assert_eq!(opus_bitrate(72_000, None, Udp, 2), 57_200);
        assert_eq!(opus_bitrate(72_000, None, Tunnel, 2), 52_400);
        // A lower server maximum wins, a higher one does not raise the request.
        assert_eq!(opus_bitrate(72_000, Some(50_000), Udp, 2), 35_200);
        assert_eq!(opus_bitrate(72_000, Some(500_000), Udp, 2), 57_200);
        assert_eq!(opus_bitrate(40_000, Some(72_000), Udp, 2), 25_200);
    }

    #[test]
    fn bitrate_is_clamped_to_the_floor_and_the_payload_ceiling() {
        assert_eq!(opus_bitrate(10_000, None, Udp, 2), 8_000);
        assert_eq!(opus_bitrate(0, None, Udp, 2), 8_000);
        // 960 bytes × 8 / 20 ms = 384 kb/s.
        assert_eq!(opus_bitrate(u32::MAX, None, Udp, 2), 384_000);
        assert_eq!(opus_bitrate(1_000_000, None, Tunnel, 2), 384_000);
        // At 10 ms frames the same payload bytes mean twice the bitrate.
        assert_eq!(opus_bitrate(u32::MAX, None, Udp, 1), 768_000);
    }

    #[test]
    fn bandwidth_too_low_threshold_is_overhead_plus_8_kbps() {
        assert_eq!(needed_bandwidth(Udp, 2), 22_800);
        assert_eq!(needed_bandwidth(Tunnel, 2), 27_600);
        assert_eq!(plan_bitrate(22_800, None, Udp, 2), Ok(8_000));
        assert_eq!(
            plan_bitrate(22_799, None, Udp, 2),
            Err(BandwidthTooLow {
                available: 22_799,
                needed: 22_800
            })
        );
        assert_eq!(plan_bitrate(27_600, None, Tunnel, 2), Ok(8_000));
        assert_eq!(
            plan_bitrate(27_599, None, Tunnel, 2),
            Err(BandwidthTooLow {
                available: 27_599,
                needed: 27_600
            })
        );
    }

    #[test]
    fn the_same_bandwidth_can_suit_udp_but_not_the_tunnel() {
        assert!(plan_bitrate(25_000, None, Udp, 2).is_ok());
        assert!(plan_bitrate(25_000, None, Tunnel, 2).is_err());
    }

    #[test]
    fn the_server_maximum_counts_towards_the_threshold() {
        let err = plan_bitrate(72_000, Some(20_000), Udp, 2).unwrap_err();
        assert_eq!((err.available, err.needed), (20_000, 22_800));
        assert_eq!(plan_bitrate(72_000, Some(72_000), Udp, 2), Ok(57_200));
    }

    #[test]
    fn plan_agrees_with_opus_bitrate_when_it_succeeds() {
        for requested in (22_800..120_000).step_by(997) {
            for transport in [Udp, Tunnel] {
                if let Ok(rate) = plan_bitrate(requested, None, transport, 2) {
                    assert_eq!(rate, opus_bitrate(requested, None, transport, 2));
                    assert!(rate >= 8_000);
                }
            }
        }
    }
}
