//! The transport policy of voice (UDP or the TCP tunnel) and the rule that asks the server to resynchronise the
//! crypt state.
//!
//! # Transport
//!
//! A connection starts on UDP, as the official client does, unless UDP was found broken at the end of an earlier
//! connection of the bot. Loss and recovery are decided on recent UDP pongs, after pymumble-typed, instead of the
//! official client's cumulative counters:
//!
//! - every ping tick sends one UDP ping, whichever transport voice is on;
//! - a pong whose timestamp is outstanding is good: it refreshes `last_good_pong` and counts towards recovery;
//! - a pong that is not outstanding, and a ping tick that finds the previous ping unanswered, reset that count;
//! - on UDP, a tick that finds no good pong for more than [`LOSS_AFTER`] switches voice to the tunnel;
//! - on the tunnel, [`RECOVERY_PONGS`] consecutive good pongs switch voice back to UDP.
//!
//! The loss rule is checked at the ticks only, so a path that breaks right after a good pong falls back at the first
//! tick more than [`LOSS_AFTER`] later: with 5 s ticks, up to 20 s after the break. A path whose round trip exceeds
//! the tick interval never recovers, because a ping still unanswered at the next tick resets the consecutive count.
//!
//! The second pong that recovery needs keeps a lossy path from flapping between the transports. The policy is pure:
//! it reads the clock only through its arguments and keeps nothing across connections; the voice task keeps the
//! "UDP was found broken" flag in memory for the bot's runtime.
//!
//! # Crypt resync
//!
//! When a datagram does not decrypt, the official client asks the server for its nonce by sending an empty
//! `CryptSetup`, at most every [`RESYNC_AFTER`], and only when no datagram decrypted for that long
//! (`ServerHandler.cpp:270-279`). [`ResyncRule`] is that rule.

use std::time::Duration;

use tokio::time::Instant;

use super::bitrate::VoiceTransport;

/// How long on UDP without a good pong before voice falls back to the tunnel (pymumble-typed, `ping.py:129`).
pub(super) const LOSS_AFTER: Duration = Duration::from_secs(15);

/// Consecutive good pongs on the tunnel after which voice returns to UDP.
pub(super) const RECOVERY_PONGS: u32 = 2;

/// Pings that wait for their pong at the same time.
const OUTSTANDING: usize = 4;

/// The silence after which a failed decryption asks the server to resynchronise, and the spacing of the requests.
pub(super) const RESYNC_AFTER: Duration = Duration::from_secs(5);

/// The result of a ping tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PingPlan {
    /// The timestamp of the UDP ping to send.
    pub(super) timestamp: u64,
    /// The transport voice moves to because of this tick.
    pub(super) switch: Option<VoiceTransport>,
}

/// The result of a good or unknown pong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PongOutcome {
    /// The round trip of the ping the pong answers, when it was outstanding.
    pub(super) rtt: Option<Duration>,
    /// The transport voice moves to because of this pong.
    pub(super) switch: Option<VoiceTransport>,
}

/// Decides, from the UDP pings and pongs of one connection, which transport voice uses.
#[derive(Debug)]
pub(super) struct UdpPolicy {
    connected: Instant,
    transport: VoiceTransport,
    last_good_pong: Instant,
    consecutive_good: u32,
    outstanding: [Option<(u64, Instant)>; OUTSTANDING],
    next_slot: usize,
    /// The timestamp of the ping sent last, while it is unanswered.
    latest: Option<u64>,
    last_timestamp: Option<u64>,
}

impl UdpPolicy {
    /// A policy for a connection made at `now`. With `known_broken` the connection starts on the tunnel.
    ///
    /// `last_good_pong` is the start of the connection, which gives UDP its [`LOSS_AFTER`] of grace.
    pub(super) fn new(now: Instant, known_broken: bool) -> Self {
        Self {
            connected: now,
            transport: if known_broken {
                VoiceTransport::Tunnel
            } else {
                VoiceTransport::Udp
            },
            last_good_pong: now,
            consecutive_good: 0,
            outstanding: [None; OUTSTANDING],
            next_slot: 0,
            latest: None,
            last_timestamp: None,
        }
    }

    /// The transport voice uses.
    pub(super) fn transport(&self) -> VoiceTransport {
        self.transport
    }

    /// One ping tick at `now`: notes a ping that stayed unanswered, applies the loss rule, and numbers the next UDP
    /// ping. The timestamps are milliseconds since the connection and strictly increase.
    pub(super) fn tick(&mut self, now: Instant) -> PingPlan {
        if let Some(latest) = self.latest.take() {
            // The previous ping is still waiting: a missed pong, which breaks the run of good ones.
            if self
                .outstanding
                .iter()
                .flatten()
                .any(|&(timestamp, _)| timestamp == latest)
            {
                self.consecutive_good = 0;
            }
        }
        let mut switch = None;
        if self.transport == VoiceTransport::Udp && now.saturating_duration_since(self.last_good_pong) > LOSS_AFTER {
            self.transport = VoiceTransport::Tunnel;
            self.consecutive_good = 0;
            switch = Some(VoiceTransport::Tunnel);
        }
        let elapsed = u64::try_from(now.saturating_duration_since(self.connected).as_millis()).unwrap_or(u64::MAX);
        let timestamp = self
            .last_timestamp
            .map_or(elapsed, |last| elapsed.max(last.saturating_add(1)));
        self.last_timestamp = Some(timestamp);
        self.outstanding[self.next_slot] = Some((timestamp, now));
        self.next_slot = (self.next_slot + 1) % OUTSTANDING;
        self.latest = Some(timestamp);
        PingPlan { timestamp, switch }
    }

    /// A UDP pong with `timestamp` arrived at `now`.
    pub(super) fn on_pong(&mut self, timestamp: u64, now: Instant) -> PongOutcome {
        let slot = self
            .outstanding
            .iter_mut()
            .find(|slot| slot.is_some_and(|(sent, _)| sent == timestamp));
        let Some(slot) = slot else {
            self.consecutive_good = 0;
            return PongOutcome {
                rtt: None,
                switch: None,
            };
        };
        let sent_at = slot.take().map_or(now, |(_, sent_at)| sent_at);
        if self.latest == Some(timestamp) {
            self.latest = None;
        }
        self.last_good_pong = now;
        self.consecutive_good = self.consecutive_good.saturating_add(1);
        let mut switch = None;
        if self.transport == VoiceTransport::Tunnel && self.consecutive_good >= RECOVERY_PONGS {
            self.transport = VoiceTransport::Udp;
            switch = Some(VoiceTransport::Udp);
        }
        PongOutcome {
            rtt: Some(now.saturating_duration_since(sent_at)),
            switch,
        }
    }
}

/// When a datagram that does not decrypt asks the server to resynchronise (upstream's rule).
#[derive(Debug)]
pub(super) struct ResyncRule {
    last_good: Instant,
    last_request: Option<Instant>,
}

impl ResyncRule {
    /// A rule for a connection made at `now`: the start counts as the last good datagram.
    pub(super) fn new(now: Instant) -> Self {
        Self {
            last_good: now,
            last_request: None,
        }
    }

    /// A datagram decrypted at `now`.
    pub(super) fn on_good(&mut self, now: Instant) {
        self.last_good = now;
    }

    /// A datagram failed to decrypt at `now`. Returns whether to send a resync request, and counts it as sent.
    pub(super) fn on_failure(&mut self, now: Instant) -> bool {
        let quiet = now.saturating_duration_since(self.last_good) > RESYNC_AFTER;
        let spaced = self
            .last_request
            .is_none_or(|at| now.saturating_duration_since(at) > RESYNC_AFTER);
        if quiet && spaced {
            self.last_request = Some(now);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_secs(5);

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn starts_on_udp_unless_known_broken() {
        let now = Instant::now();
        assert_eq!(UdpPolicy::new(now, false).transport(), VoiceTransport::Udp);
        assert_eq!(UdpPolicy::new(now, true).transport(), VoiceTransport::Tunnel);
    }

    #[test]
    fn udp_has_fifteen_seconds_of_grace_and_falls_back_at_the_first_tick_after() {
        let start = Instant::now();
        let mut policy = UdpPolicy::new(start, false);
        for n in 0..=3 {
            let plan = policy.tick(start + TICK * n);
            assert_eq!(plan.switch, None, "tick {n} at {} s", 5 * n);
        }
        // 15 s exactly is not more than 15 s.
        assert_eq!(policy.transport(), VoiceTransport::Udp);
        let plan = policy.tick(start + secs(20));
        assert_eq!(plan.switch, Some(VoiceTransport::Tunnel));
        assert_eq!(policy.transport(), VoiceTransport::Tunnel);
        assert_eq!(
            policy.tick(start + secs(25)).switch,
            None,
            "the switch is reported once"
        );
    }

    #[test]
    fn a_good_pong_renews_the_grace() {
        let start = Instant::now();
        let mut policy = UdpPolicy::new(start, false);
        let first = policy.tick(start);
        assert!(policy.on_pong(first.timestamp, start + secs(14)).rtt.is_some());
        // 15 s after the pong is still not more than 15 s.
        assert_eq!(policy.tick(start + secs(29)).switch, None);
        assert_eq!(policy.tick(start + secs(30)).switch, Some(VoiceTransport::Tunnel));
    }

    #[test]
    fn timestamps_are_milliseconds_since_the_connection_and_strictly_increase() {
        let start = Instant::now();
        let mut policy = UdpPolicy::new(start, false);
        let stamps: Vec<u64> = [0, 0, 5_000, 5_000, 10_000]
            .iter()
            .map(|&ms| policy.tick(start + Duration::from_millis(ms)).timestamp)
            .collect();
        assert_eq!(stamps, [0, 1, 5_000, 5_001, 10_000]);
    }

    #[test]
    fn the_rtt_is_measured_from_the_matching_ping() {
        let start = Instant::now();
        let mut policy = UdpPolicy::new(start, false);
        let plan = policy.tick(start);
        let outcome = policy.on_pong(plan.timestamp, start + Duration::from_millis(37));
        assert_eq!(outcome.rtt, Some(Duration::from_millis(37)));
        // The same pong again is no longer outstanding.
        assert_eq!(policy.on_pong(plan.timestamp, start + secs(1)).rtt, None);
    }

    #[test]
    fn recovery_needs_two_consecutive_good_pongs() {
        let start = Instant::now();
        let mut policy = UdpPolicy::new(start, true);
        let first = policy.tick(start);
        let outcome = policy.on_pong(first.timestamp, start + Duration::from_millis(20));
        assert_eq!(outcome.switch, None, "one pong is not enough");
        assert_eq!(policy.transport(), VoiceTransport::Tunnel);
        let second = policy.tick(start + TICK);
        let outcome = policy.on_pong(second.timestamp, start + TICK + Duration::from_millis(20));
        assert_eq!(outcome.switch, Some(VoiceTransport::Udp));
        assert_eq!(policy.transport(), VoiceTransport::Udp);
    }

    #[test]
    fn an_unanswered_ping_resets_the_run_of_good_pongs() {
        let start = Instant::now();
        let mut policy = UdpPolicy::new(start, true);
        let first = policy.tick(start);
        policy.on_pong(first.timestamp, start + Duration::from_millis(20));
        // The second ping gets no pong; the third tick finds it unanswered.
        policy.tick(start + TICK);
        let third = policy.tick(start + TICK * 2);
        let outcome = policy.on_pong(third.timestamp, start + TICK * 2 + Duration::from_millis(20));
        assert_eq!(outcome.switch, None, "the run started again at this pong");
        let fourth = policy.tick(start + TICK * 3);
        let outcome = policy.on_pong(fourth.timestamp, start + TICK * 3 + Duration::from_millis(20));
        assert_eq!(outcome.switch, Some(VoiceTransport::Udp));
    }

    #[test]
    fn a_pong_that_is_not_outstanding_resets_the_run() {
        let start = Instant::now();
        let mut policy = UdpPolicy::new(start, true);
        let first = policy.tick(start);
        policy.on_pong(first.timestamp, start + Duration::from_millis(20));
        let outcome = policy.on_pong(9_999, start + Duration::from_millis(30));
        assert_eq!((outcome.rtt, outcome.switch), (None, None));
        let second = policy.tick(start + TICK);
        let outcome = policy.on_pong(second.timestamp, start + TICK + Duration::from_millis(20));
        assert_eq!(outcome.switch, None, "the stray pong broke the run");
    }

    #[test]
    fn a_lossy_path_does_not_flap() {
        // Every other ping is answered: never two in a row, so the tunnel stays.
        let start = Instant::now();
        let mut policy = UdpPolicy::new(start, true);
        for n in 0..20_u32 {
            let now = start + TICK * n;
            let plan = policy.tick(now);
            if n % 2 == 0 {
                let outcome = policy.on_pong(plan.timestamp, now + Duration::from_millis(20));
                assert_eq!(outcome.switch, None, "tick {n}");
            }
        }
        assert_eq!(policy.transport(), VoiceTransport::Tunnel);
    }

    #[test]
    fn only_the_last_four_pings_stay_outstanding() {
        let start = Instant::now();
        let mut policy = UdpPolicy::new(start, false);
        let plans: Vec<PingPlan> = (0..6).map(|n| policy.tick(start + TICK * n)).collect();
        let late = start + TICK * 6;
        assert_eq!(policy.on_pong(plans[0].timestamp, late).rtt, None, "evicted");
        assert!(
            policy.on_pong(plans[2].timestamp, late).rtt.is_some(),
            "still outstanding"
        );
    }

    #[test]
    fn resync_waits_for_five_quiet_seconds() {
        let start = Instant::now();
        let mut rule = ResyncRule::new(start);
        assert!(
            !rule.on_failure(start + secs(1)),
            "a good datagram was seen at the start"
        );
        assert!(!rule.on_failure(start + secs(5)), "exactly 5 s is not older than 5 s");
        assert!(rule.on_failure(start + secs(6)));
    }

    #[test]
    fn resync_requests_are_five_seconds_apart() {
        let start = Instant::now();
        let mut rule = ResyncRule::new(start);
        assert!(rule.on_failure(start + secs(10)));
        assert!(!rule.on_failure(start + secs(12)));
        assert!(!rule.on_failure(start + secs(15)));
        assert!(rule.on_failure(start + secs(16)));
    }

    #[test]
    fn a_good_datagram_postpones_the_resync() {
        let start = Instant::now();
        let mut rule = ResyncRule::new(start);
        rule.on_good(start + secs(9));
        assert!(!rule.on_failure(start + secs(10)));
        assert!(!rule.on_failure(start + secs(14)));
        assert!(rule.on_failure(start + secs(15)));
    }
}
