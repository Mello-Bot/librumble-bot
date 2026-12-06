//! Deadlines on the tokio clock.
//!
//! Every deadline computed from a configured duration goes through [`deadline`]: adding a duration to a
//! [`tokio::time::Instant`] with `+` panics when the sum cannot be represented, and the bot's durations are set by
//! its users. A new place that adds a configured duration to an instant uses this module, never `+`.

use std::time::Duration;

use tokio::time::Instant;

/// The longest wait the bot schedules: about 30 years. A longer duration means "never", as it does for every tokio
/// timer (`safe_delay` in `tokio::time`) and every librumble timer (`MAX_WINDOW` in `mumble_client::connect`), whose
/// constants are private.
pub(crate) const MAX_WAIT: Duration = Duration::from_hours(24 * 365 * 30);

/// The instant `wait` after `start`, with `wait` limited to [`MAX_WAIT`].
pub(crate) fn deadline(start: Instant, wait: Duration) -> Instant {
    // Cannot overflow: 30 years after any instant of the monotonic clock is representable on every supported
    // target, which tokio relies on for every sleep (`Instant::now() + safe_delay(..)`).
    start + wait.min(MAX_WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_wait_saturates() {
        // Thirty years of 365 days, in seconds.
        assert_eq!(MAX_WAIT.as_secs(), 946_080_000);
        let now = Instant::now();
        assert_eq!(deadline(now, Duration::from_secs(5)), now + Duration::from_secs(5));
        assert_eq!(deadline(now, Duration::ZERO), now);
        assert_eq!(deadline(now, MAX_WAIT), now + MAX_WAIT);
        assert_eq!(deadline(now, Duration::MAX), now + MAX_WAIT);
        assert_eq!(deadline(now, MAX_WAIT + Duration::from_secs(1)), now + MAX_WAIT);
    }
}
