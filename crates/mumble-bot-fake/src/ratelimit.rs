//! The server's message rate limiter.
//!
//! A copy of Murmur's `LeakyBucket::ratelimit` (`ServerUser.cpp:166-228`), driven by tokio's clock so that tests
//! under paused time move it. Every connection owns one; it starts when the connection is accepted
//! (`ServerUser` constructs it, `ServerUser.cpp:21`) and is touched only by the messages Murmur rate-limits:
//! `Version` (`Messages.cpp:2212`), a `UserState` addressed to the sender (`:816-818`), channel creation (`:1329`),
//! `TextMessage` (`:1646`) and `ACL` (`:1873`). The defaults are a rate of 1 per second and a burst of 5
//! (`Meta.cpp:148-149`).

use tokio::time::Instant;

/// Murmur's leaky bucket.
#[derive(Debug, Clone)]
pub(crate) struct LeakyBucket {
    tokens_per_second: u32,
    max_tokens: u32,
    current: u32,
    timer: Instant,
}

impl LeakyBucket {
    /// A bucket whose timer starts at `now`.
    pub(crate) fn new(tokens_per_second: u32, max_tokens: u32, now: Instant) -> Self {
        Self {
            tokens_per_second,
            max_tokens,
            current: 0,
            timer: now,
        }
    }

    /// Whether the message at `now` is dropped. The tokens that leaked since the timer started are removed first;
    /// the timer restarts only when at least one token drained (the remainder is lost, as in the source).
    pub(crate) fn ratelimit(&mut self, now: Instant) -> bool {
        let elapsed_ms = now.saturating_duration_since(self.timer).as_millis();
        let drained = elapsed_ms.saturating_mul(u128::from(self.tokens_per_second)) / 1000;
        if drained > 0 {
            self.timer = now;
        }
        self.current = u32::try_from(u128::from(self.current).saturating_sub(drained)).unwrap_or(0);
        // `current > max - 1` over signed arithmetic (a burst of 0 limits everything).
        let limit = i64::from(self.current) > i64::from(self.max_tokens) - 1;
        if !limit {
            self.current += 1;
        }
        limit
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_burst_passes_and_the_next_message_is_dropped() {
        let start = Instant::now();
        let mut bucket = LeakyBucket::new(1, 5, start);
        for n in 0..5 {
            assert!(!bucket.ratelimit(start), "message {n} of the burst");
        }
        assert!(bucket.ratelimit(start), "the sixth is over the burst");
    }

    #[test]
    fn one_token_leaks_per_second() {
        let start = Instant::now();
        let mut bucket = LeakyBucket::new(1, 5, start);
        for _ in 0..5 {
            assert!(!bucket.ratelimit(start));
        }
        assert!(bucket.ratelimit(at(start, 999)), "no token has leaked yet");
        assert!(!bucket.ratelimit(at(start, 1000)), "one has leaked");
        assert!(bucket.ratelimit(at(start, 1000)), "and it is used");
    }

    #[test]
    fn the_remainder_of_a_partial_interval_is_lost_once_a_token_drained() {
        let start = Instant::now();
        let mut bucket = LeakyBucket::new(1, 1, start);
        assert!(!bucket.ratelimit(start));
        // 1500 ms drain one token and restart the timer there, forgetting the 500 ms.
        assert!(!bucket.ratelimit(at(start, 1500)));
        assert!(
            bucket.ratelimit(at(start, 2400)),
            "900 ms after the restart: nothing drained"
        );
        assert!(!bucket.ratelimit(at(start, 2500)));
    }

    #[test]
    fn a_timer_that_never_restarts_keeps_counting() {
        // Without a drained token the timer is not restarted, so two calls 600 ms apart add up.
        let start = Instant::now();
        let mut bucket = LeakyBucket::new(1, 1, start);
        assert!(!bucket.ratelimit(start));
        assert!(bucket.ratelimit(at(start, 600)));
        assert!(!bucket.ratelimit(at(start, 1200)), "1200 ms since the timer started");
    }

    #[test]
    fn rates_above_one_drain_proportionally() {
        let start = Instant::now();
        let mut bucket = LeakyBucket::new(4, 1, start);
        assert!(!bucket.ratelimit(start));
        assert!(bucket.ratelimit(at(start, 249)));
        assert!(!bucket.ratelimit(at(start, 250)));
    }

    #[test]
    fn a_burst_of_zero_limits_everything() {
        let start = Instant::now();
        let mut bucket = LeakyBucket::new(1, 0, start);
        assert!(bucket.ratelimit(start));
        assert!(bucket.ratelimit(at(start, 60_000)));
    }
}
