//! Reconnect delays: exponential backoff with equal jitter.
//!
//! The delay before retry `n` (counting from 0) is drawn from `[d/2, d]` where `d = min(initial × 2ⁿ, max)`. The
//! half that is not random keeps retries from bunching up at zero, the random half spreads bots that lost their
//! connection at the same moment. The source of randomness is a per-bot `RandomState` (no RNG dependency).

use std::hash::{BuildHasher as _, RandomState};
use std::time::Duration;

use crate::config::ReconnectPolicy;

/// The reconnect delay generator of one bot.
#[derive(Debug)]
pub(crate) struct Backoff {
    initial: Duration,
    max: Duration,
    reset_after: Duration,
    failures: u32,
    random: RandomState,
    counter: u64,
}

impl Backoff {
    /// A generator following `policy`, starting at the initial delay.
    pub(crate) fn new(policy: &ReconnectPolicy) -> Self {
        Self {
            initial: policy.initial_delay,
            max: policy.max_delay,
            reset_after: policy.reset_after,
            failures: 0,
            random: RandomState::new(),
            counter: 0,
        }
    }

    /// The delay before the next retry; the following call waits longer, up to the maximum.
    pub(crate) fn next_delay(&mut self) -> Duration {
        let base = self.base_delay();
        self.failures = self.failures.saturating_add(1);
        equal_jitter(base, self.sample())
    }

    /// The maximum delay with jitter, for rejects that retrying sooner cannot fix. The sequence of
    /// [`Backoff::next_delay`] is not advanced.
    pub(crate) fn max_delay(&mut self) -> Duration {
        equal_jitter(self.max, self.sample())
    }

    /// Reports that a connection ended after `uptime`; one that stayed up for the policy's `reset_after` starts the
    /// delays over.
    pub(crate) fn connection_ended(&mut self, uptime: Duration) {
        if uptime >= self.reset_after {
            self.failures = 0;
        }
    }

    /// Starts the delays over.
    #[cfg_attr(not(test), expect(dead_code, reason = "available to the actor"))]
    pub(crate) fn reset(&mut self) {
        self.failures = 0;
    }

    /// Retries scheduled since the last reset.
    #[cfg_attr(not(test), expect(dead_code, reason = "available to the actor"))]
    pub(crate) fn failures(&self) -> u32 {
        self.failures
    }

    /// `min(initial × 2^failures, max)`, without jitter.
    fn base_delay(&self) -> Duration {
        let factor = 1_u32.checked_shl(self.failures).unwrap_or(u32::MAX);
        self.initial.saturating_mul(factor).min(self.max)
    }

    fn sample(&mut self) -> u64 {
        let sample = self.random.hash_one(self.counter);
        self.counter = self.counter.wrapping_add(1);
        sample
    }
}

/// Maps `sample` onto `[base/2, base]`: `base/2` for 0, and up to `base` for large values.
fn equal_jitter(base: Duration, sample: u64) -> Duration {
    let lower = base / 2;
    let span = base.saturating_sub(lower);
    // The modulo bias is below 2⁻³² for any realistic span.
    let offset = span.as_nanos().saturating_add(1);
    let offset = u128::from(sample) % offset;
    lower + Duration::from_nanos(u64::try_from(offset).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn policy() -> ReconnectPolicy {
        ReconnectPolicy::default()
    }

    #[test]
    fn base_delays_double_and_cap_at_the_maximum() {
        let mut backoff = Backoff::new(&policy());
        let mut bases = Vec::new();
        for _ in 0..9 {
            bases.push(backoff.base_delay());
            backoff.next_delay();
        }
        assert_eq!(
            bases,
            [
                secs(1),
                secs(2),
                secs(4),
                secs(8),
                secs(16),
                secs(32),
                secs(60),
                secs(60),
                secs(60)
            ]
        );
    }

    #[test]
    fn delays_stay_within_equal_jitter_bounds() {
        for round in 0..200 {
            let mut backoff = Backoff::new(&policy());
            for attempt in 0..10_u32 {
                let base = secs(1u64 << attempt.min(6)).min(secs(60));
                let delay = backoff.next_delay();
                assert!(
                    base / 2 <= delay && delay <= base,
                    "round {round} attempt {attempt}: {delay:?} outside [{:?}, {base:?}]",
                    base / 2
                );
            }
        }
    }

    #[test]
    fn delays_are_spread_not_constant() {
        let mut backoff = Backoff::new(&policy());
        let delays: Vec<Duration> = (0..200).map(|_| backoff.max_delay()).collect();
        let (min, max) = (delays.iter().min().unwrap(), delays.iter().max().unwrap());
        assert!(max > min, "all 200 draws were equal");
        assert!(*min >= secs(30) && *max <= secs(60));
        let distinct: std::collections::HashSet<_> = delays.iter().collect();
        assert!(
            distinct.len() > 150,
            "only {} distinct delays in 200 draws",
            distinct.len()
        );
    }

    #[test]
    fn equal_jitter_covers_the_whole_range() {
        assert_eq!(equal_jitter(secs(10), 0), secs(5));
        let top = equal_jitter(secs(10), u64::MAX);
        assert!(secs(5) <= top && top <= secs(10));
        // A sample that is a multiple of span + 1 maps to the lower end, the one just before it to the upper end.
        let span_plus_one = 5_000_000_001_u64;
        assert_eq!(equal_jitter(secs(10), span_plus_one), secs(5));
        assert_eq!(equal_jitter(secs(10), span_plus_one - 1), secs(10));
        assert_eq!(equal_jitter(Duration::ZERO, 12345), Duration::ZERO);
    }

    #[test]
    fn max_delay_does_not_advance_the_sequence() {
        let mut backoff = Backoff::new(&policy());
        let delay = backoff.max_delay();
        assert!(secs(30) <= delay && delay <= secs(60));
        assert_eq!(backoff.failures(), 0);
        assert_eq!(backoff.base_delay(), secs(1));
    }

    #[test]
    fn backoff_resets_after_stable_connection() {
        let mut backoff = Backoff::new(&policy());
        for _ in 0..5 {
            backoff.next_delay();
        }
        assert_eq!(backoff.base_delay(), secs(32));
        backoff.connection_ended(secs(59));
        assert_eq!(
            backoff.base_delay(),
            secs(32),
            "a connection shorter than reset_after keeps the delay"
        );
        backoff.connection_ended(secs(60));
        assert_eq!(backoff.failures(), 0);
        assert_eq!(backoff.base_delay(), secs(1));
    }

    #[test]
    fn explicit_reset_starts_over() {
        let mut backoff = Backoff::new(&policy());
        backoff.next_delay();
        backoff.next_delay();
        backoff.reset();
        assert_eq!(backoff.base_delay(), secs(1));
    }

    #[test]
    fn a_huge_failure_count_saturates_at_the_maximum() {
        let mut backoff = Backoff::new(&policy());
        backoff.failures = u32::MAX;
        assert_eq!(backoff.base_delay(), secs(60));
        let delay = backoff.next_delay();
        assert!(secs(30) <= delay && delay <= secs(60));
        assert_eq!(backoff.failures(), u32::MAX);
    }

    #[test]
    fn custom_policy_is_followed() {
        let mut custom = policy();
        custom.initial_delay = Duration::from_millis(100);
        custom.max_delay = Duration::from_millis(350);
        let mut backoff = Backoff::new(&custom);
        let bases: Vec<Duration> = (0..4)
            .map(|_| {
                let base = backoff.base_delay();
                backoff.next_delay();
                base
            })
            .collect();
        assert_eq!(
            bases,
            [
                Duration::from_millis(100),
                Duration::from_millis(200),
                Duration::from_millis(350),
                Duration::from_millis(350)
            ]
        );
    }
}
