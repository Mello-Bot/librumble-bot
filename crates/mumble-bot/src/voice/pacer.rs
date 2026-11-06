//! Timing arithmetic of playback: the 20 ms deadlines and the frame numbers (the pure parts of the pacer).
//!
//! The voice task sleeps until [`Pacer::next_deadline`], sends one frame, and calls [`Pacer::complete`]. Deadlines
//! are absolute (`origin + n × 20 ms`), so the time a tick takes to run does not accumulate as drift. A stall of
//! more than 100 ms resynchronises the schedule to the present instead of sending a burst to catch up.

#![allow(dead_code, reason = "wired into the actor and the voice task by later tasks")]

use std::time::Duration;

use tokio::time::Instant;

/// The duration of one frame.
pub(crate) const FRAME: Duration = Duration::from_millis(20);

/// How late a tick may run before the schedule is resynchronised.
pub(crate) const RESYNC_AFTER: Duration = Duration::from_millis(100);

/// Frame numbers advance in units of 10 ms, so one frame advances them by two.
const FRAME_NUMBER_STEP: u64 = 2;

/// The deadlines of one playback.
#[derive(Debug, Clone)]
pub(crate) struct Pacer {
    origin: Instant,
    /// Index of the tick the next deadline belongs to, counted from `origin`.
    next_tick: u64,
    skipped: u64,
}

impl Pacer {
    /// A schedule whose first tick is due at `start`.
    pub(crate) fn new(start: Instant) -> Self {
        Self {
            origin: start,
            next_tick: 0,
            skipped: 0,
        }
    }

    /// When the next tick is due.
    pub(crate) fn next_deadline(&self) -> Instant {
        let offset = FRAME.saturating_mul(u32::try_from(self.next_tick).unwrap_or(u32::MAX));
        self.origin + offset
    }

    /// Marks the current tick as run at `now` and moves to the next one.
    ///
    /// Returns how many whole ticks were missed when `now` is more than [`RESYNC_AFTER`] past the deadline; the
    /// schedule then restarts one frame after `now`. The caller advances its [`FrameCounter`] over the returned
    /// ticks so that receivers see the gap. Returns 0 otherwise.
    pub(crate) fn complete(&mut self, now: Instant) -> u64 {
        let late = now.saturating_duration_since(self.next_deadline());
        if late <= RESYNC_AFTER {
            self.next_tick += 1;
            return 0;
        }
        let missed = u64::try_from(late.as_nanos() / FRAME.as_nanos()).unwrap_or(u64::MAX);
        self.origin = now;
        self.next_tick = 1;
        self.skipped = self.skipped.saturating_add(missed);
        missed
    }

    /// The ticks skipped by resynchronisations so far.
    pub(crate) fn skipped_ticks(&self) -> u64 {
        self.skipped
    }
}

/// The frame number of the voice packets of a connection: monotonic, in units of 10 ms.
#[derive(Debug, Clone, Default)]
pub(crate) struct FrameCounter {
    next: u64,
}

impl FrameCounter {
    /// A counter that starts at 0.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The number of the frame being sent; the next call returns the number after it.
    pub(crate) fn take(&mut self) -> u64 {
        let number = self.next;
        self.next = self.next.saturating_add(FRAME_NUMBER_STEP);
        number
    }

    /// Advances over `ticks` ticks in which no frame was sent (a stall or an underrun).
    pub(crate) fn skip(&mut self, ticks: u64) {
        self.next = self.next.saturating_add(ticks.saturating_mul(FRAME_NUMBER_STEP));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn pacer_keeps_20ms_deadlines() {
        let start = Instant::now();
        let mut pacer = Pacer::new(start);
        assert_eq!(pacer.next_deadline(), start);
        for tick in 0..100_u32 {
            assert_eq!(pacer.next_deadline(), start + ms(20) * tick);
            // Each tick runs a few milliseconds late: no drift builds up.
            assert_eq!(pacer.complete(start + ms(20) * tick + ms(7)), 0);
        }
        assert_eq!(pacer.next_deadline(), start + ms(2000));
        assert_eq!(pacer.skipped_ticks(), 0);
    }

    #[test]
    fn lateness_up_to_the_threshold_does_not_resync() {
        let start = Instant::now();
        let mut pacer = Pacer::new(start);
        assert_eq!(pacer.complete(start + ms(100)), 0);
        assert_eq!(pacer.next_deadline(), start + ms(20));
    }

    #[test]
    fn pacer_resyncs_after_100ms_stall() {
        let start = Instant::now();
        let mut pacer = Pacer::new(start);
        assert_eq!(pacer.complete(start), 0);
        // Tick 1 was due at 20 ms; the task woke at 150 ms, 130 ms late: six whole ticks were missed.
        let woke = start + ms(150);
        assert_eq!(pacer.complete(woke), 6);
        assert_eq!(pacer.next_deadline(), woke + ms(20));
        assert_eq!(pacer.skipped_ticks(), 6);
        // The schedule continues from the new origin without further skips.
        assert_eq!(pacer.complete(woke + ms(20)), 0);
        assert_eq!(pacer.next_deadline(), woke + ms(40));
    }

    #[test]
    fn a_just_over_threshold_stall_skips_five_ticks() {
        let start = Instant::now();
        let mut pacer = Pacer::new(start);
        assert_eq!(pacer.complete(start + ms(101)), 5);
        assert_eq!(pacer.next_deadline(), start + ms(121));
    }

    #[test]
    fn a_tick_that_runs_early_does_not_resync() {
        let start = Instant::now();
        let mut pacer = Pacer::new(start);
        assert_eq!(pacer.complete(start.checked_sub(ms(5)).unwrap_or(start)), 0);
        assert_eq!(pacer.next_deadline(), start + ms(20));
    }

    #[test]
    fn skipped_ticks_accumulate_over_several_stalls() {
        let start = Instant::now();
        let mut pacer = Pacer::new(start);
        assert_eq!(pacer.complete(start + ms(200)), 10);
        let second = start + ms(200) + ms(20) + ms(1000);
        assert_eq!(pacer.complete(second), 50);
        assert_eq!(pacer.skipped_ticks(), 60);
    }

    #[test]
    fn frame_numbers_step_by_two() {
        let mut counter = FrameCounter::new();
        assert_eq!([counter.take(), counter.take(), counter.take()], [0, 2, 4]);
    }

    #[test]
    fn frame_numbers_advance_over_skipped_ticks() {
        let mut counter = FrameCounter::new();
        assert_eq!(counter.take(), 0);
        counter.skip(6);
        assert_eq!(counter.take(), 14, "six missed ticks leave a gap of twelve units");
        counter.skip(0);
        assert_eq!(counter.take(), 16);
    }

    #[test]
    fn frame_numbers_saturate_instead_of_wrapping() {
        let mut counter = FrameCounter { next: u64::MAX - 1 };
        counter.take();
        counter.skip(u64::MAX);
        assert_eq!(counter.take(), u64::MAX);
        assert_eq!(counter.take(), u64::MAX);
    }
}
