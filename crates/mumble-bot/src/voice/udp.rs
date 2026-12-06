//! The numbering of the UDP pings and the round trips of their pongs.
//!
//! Which transport voice uses, and when a datagram that does not decrypt asks for a crypt resync, are the official
//! client's rules and live in librumble (`mumble_client::transport::TransportPolicy`,
//! `mumble_client::voice::ResyncRule`; ADR-0052). The bot keeps only what the library leaves to its caller: the
//! timestamps of its UDP pings and the matching of pongs to them for the `udp_rtt` statistics. A pong decides nothing:
//! the transport rule reads the counters the server reports in its TCP pongs.

use std::time::Duration;

use tokio::time::Instant;

/// Pings that wait for their pong at the same time.
const OUTSTANDING: usize = 4;

/// Numbers the UDP pings of one connection and measures the round trips of their pongs.
#[derive(Debug)]
pub(super) struct PingClock {
    connected: Instant,
    outstanding: [Option<(u64, Instant)>; OUTSTANDING],
    next_slot: usize,
    last_timestamp: Option<u64>,
}

impl PingClock {
    /// A clock for a connection made at `now`.
    pub(super) fn new(now: Instant) -> Self {
        Self {
            connected: now,
            outstanding: [None; OUTSTANDING],
            next_slot: 0,
            last_timestamp: None,
        }
    }

    /// The timestamp of a UDP ping sent at `now`, which then waits for its pong. The timestamps are milliseconds
    /// since the connection and strictly increase.
    pub(super) fn next(&mut self, now: Instant) -> u64 {
        let elapsed = u64::try_from(now.saturating_duration_since(self.connected).as_millis()).unwrap_or(u64::MAX);
        let timestamp = self
            .last_timestamp
            .map_or(elapsed, |last| elapsed.max(last.saturating_add(1)));
        self.last_timestamp = Some(timestamp);
        self.outstanding[self.next_slot] = Some((timestamp, now));
        self.next_slot = (self.next_slot + 1) % OUTSTANDING;
        timestamp
    }

    /// A UDP pong with `timestamp` arrived at `now`: the round trip of the ping it answers, if that ping was
    /// outstanding. A pong that answers no outstanding ping, and a second pong for the same ping, give `None`.
    pub(super) fn pong(&mut self, timestamp: u64, now: Instant) -> Option<Duration> {
        let slot = self
            .outstanding
            .iter_mut()
            .find(|slot| slot.is_some_and(|(sent, _)| sent == timestamp))?;
        let sent_at = slot.take().map_or(now, |(_, sent_at)| sent_at);
        Some(now.saturating_duration_since(sent_at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_secs(5);

    #[test]
    fn timestamps_are_milliseconds_since_the_connection_and_strictly_increase() {
        let start = Instant::now();
        let mut clock = PingClock::new(start);
        let stamps: Vec<u64> = [0, 0, 5_000, 5_000, 10_000]
            .iter()
            .map(|&ms| clock.next(start + Duration::from_millis(ms)))
            .collect();
        assert_eq!(stamps, [0, 1, 5_000, 5_001, 10_000]);
    }

    #[test]
    fn the_rtt_is_measured_from_the_matching_ping() {
        let start = Instant::now();
        let mut clock = PingClock::new(start);
        let timestamp = clock.next(start);
        assert_eq!(
            clock.pong(timestamp, start + Duration::from_millis(37)),
            Some(Duration::from_millis(37))
        );
        // The same pong again is no longer outstanding, and a stray one never was.
        assert_eq!(clock.pong(timestamp, start + TICK), None);
        assert_eq!(clock.pong(777_777, start + TICK), None);
    }

    #[test]
    fn only_the_last_four_pings_stay_outstanding() {
        let start = Instant::now();
        let mut clock = PingClock::new(start);
        let stamps: Vec<u64> = (0..6).map(|n| clock.next(start + TICK * n)).collect();
        let late = start + TICK * 6;
        assert_eq!(clock.pong(stamps[0], late), None, "evicted");
        assert!(clock.pong(stamps[2], late).is_some(), "still outstanding");
    }
}
