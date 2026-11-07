//! Process-wide budget of connection attempts per server host.
//!
//! Murmur bans an address that opens more than 10 TCP connections within 120 seconds, successful ones included.
//! Every bot reserves an attempt here before it connects, so that neither a reconnect storm of many bots nor a
//! misconfigured bot can trigger the ban.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use tokio::time::{Instant, sleep_until};

/// Attempts per window of [`ConnectionBudget::process_default`], below Murmur's ban threshold of 10.
const DEFAULT_MAX_ATTEMPTS: u32 = 8;

/// The window of [`ConnectionBudget::process_default`]: Murmur's autoban timeframe (120 s) plus a margin of 10 s.
///
/// Murmur drops an attempt from its count only when it is older than the timeframe (`elapsed() > timeframe`,
/// `Meta.cpp:1001-1020`; defaults `autobanAttempts` 10 and `autobanTimeframe` 120 at `Meta.cpp:131-134`), so an attempt
/// exactly one timeframe old still counts. A budget window of exactly 120 s frees a slot at that boundary, and two
/// bursts of 8 that follow each other after one window could put 16 attempts inside the server's count (network
/// jitter shifts the arrival times the same way). The margin keeps a freed slot outside the server's count.
const DEFAULT_WINDOW: Duration = Duration::from_secs(130);

/// Limits how many connection attempts start per host within a sliding window.
///
/// Share one budget between all bots that may talk to the same server by cloning the `Arc`. Restoring `N` bots on
/// one server after a restart takes up to `ceil(N / max_attempts)` windows.
#[derive(Debug)]
pub struct ConnectionBudget {
    /// `None` means no limit.
    max_attempts: Option<usize>,
    window: Duration,
    /// The start times of the attempts inside the window, per lower-cased host, oldest first.
    attempts: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl ConnectionBudget {
    /// A budget of `max_attempts` attempts per `window` and host. A `max_attempts` of 0 is treated as 1, so that a
    /// reservation can always be granted eventually.
    pub fn new(max_attempts: u32, window: Duration) -> Arc<Self> {
        Arc::new(Self {
            max_attempts: Some(usize::try_from(max_attempts.max(1)).unwrap_or(usize::MAX)),
            window,
            attempts: Mutex::new(HashMap::new()),
        })
    }

    /// The budget shared by the whole process: 8 attempts per 130 seconds and host (see `DEFAULT_WINDOW` for the margin over Murmur's 120 s).
    pub fn process_default() -> Arc<Self> {
        static DEFAULT: OnceLock<Arc<ConnectionBudget>> = OnceLock::new();
        Arc::clone(DEFAULT.get_or_init(|| Self::new(DEFAULT_MAX_ATTEMPTS, DEFAULT_WINDOW)))
    }

    /// A budget that never waits, for servers with autoban disabled.
    pub fn unlimited() -> Arc<Self> {
        Arc::new(Self {
            max_attempts: None,
            window: Duration::ZERO,
            attempts: Mutex::new(HashMap::new()),
        })
    }

    /// Waits for a free slot for `host` (compared ignoring ASCII case) and records the attempt.
    ///
    /// Cancel-safe: a dropped future records nothing. Waiters are not served in order of arrival.
    pub async fn reserve(&self, host: &str) {
        let Some(max) = self.max_attempts else {
            return;
        };
        let key = host.to_ascii_lowercase();
        loop {
            let now = Instant::now();
            match self.try_reserve(&key, max, now) {
                Ok(()) => return,
                Err(free_at) => sleep_until(free_at).await,
            }
        }
    }

    /// Records an attempt at `now`, or returns when the oldest attempt in the window expires.
    fn try_reserve(&self, key: &str, max: usize, now: Instant) -> Result<(), Instant> {
        // The critical section only touches the map, so a poisoned lock holds consistent data.
        let mut hosts = self.attempts.lock().unwrap_or_else(PoisonError::into_inner);
        let times = hosts.entry(key.to_owned()).or_default();
        while times
            .front()
            .is_some_and(|&start| now.saturating_duration_since(start) >= self.window)
        {
            times.pop_front();
        }
        if times.len() < max {
            times.push_back(now);
            return Ok(());
        }
        // `times` holds `max >= 1` entries here, so the front exists; `now` is only a fallback.
        Err(times.front().map_or(now, |&oldest| oldest + self.window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Duration = Duration::from_mins(2);

    #[tokio::test(start_paused = true)]
    async fn attempts_within_the_budget_do_not_wait() {
        let budget = ConnectionBudget::new(3, WINDOW);
        let start = Instant::now();
        for _ in 0..3 {
            budget.reserve("mumble.example.org").await;
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn the_attempt_over_the_budget_waits_for_the_window_to_slide() {
        let budget = ConnectionBudget::new(2, WINDOW);
        let start = Instant::now();
        budget.reserve("h").await;
        tokio::time::advance(Duration::from_secs(30)).await;
        budget.reserve("h").await;
        budget.reserve("h").await;
        // The third waits until the first (made at 0 s) leaves the window.
        assert_eq!(start.elapsed(), WINDOW);
        budget.reserve("h").await;
        // The fourth waits for the second (made at 30 s).
        assert_eq!(start.elapsed(), WINDOW + Duration::from_secs(30));
    }

    #[tokio::test(start_paused = true)]
    async fn a_burst_never_exceeds_the_budget_inside_any_window() {
        let budget = ConnectionBudget::new(8, WINDOW);
        let start = Instant::now();
        let mut at = Vec::new();
        for _ in 0..40 {
            budget.reserve("mumble.example.org").await;
            at.push(start.elapsed());
        }
        for (i, first) in at.iter().enumerate() {
            let in_window = at[i..].iter().take_while(|t| t.saturating_sub(*first) < WINDOW).count();
            assert!(in_window <= 8, "{in_window} attempts within {WINDOW:?} of attempt {i}");
        }
        assert_eq!(at[7], Duration::ZERO);
        assert_eq!(at[8], WINDOW);
    }

    #[tokio::test(start_paused = true)]
    async fn hosts_have_separate_budgets_and_ignore_case() {
        let budget = ConnectionBudget::new(1, WINDOW);
        let start = Instant::now();
        budget.reserve("Mumble.Example.org").await;
        budget.reserve("other.example.org").await;
        assert_eq!(start.elapsed(), Duration::ZERO);
        budget.reserve("mumble.example.ORG").await;
        assert_eq!(
            start.elapsed(),
            WINDOW,
            "the same host in another case shares the budget"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn unlimited_never_waits() {
        let budget = ConnectionBudget::unlimited();
        let start = Instant::now();
        for _ in 0..1000 {
            budget.reserve("h").await;
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn zero_attempts_is_treated_as_one() {
        let budget = ConnectionBudget::new(0, WINDOW);
        let start = Instant::now();
        budget.reserve("h").await;
        assert_eq!(start.elapsed(), Duration::ZERO);
        budget.reserve("h").await;
        assert_eq!(start.elapsed(), WINDOW);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_reservation_records_nothing() {
        let budget = ConnectionBudget::new(1, WINDOW);
        budget.reserve("h").await;
        let start = Instant::now();
        let waiting = tokio::time::timeout(Duration::from_secs(10), budget.reserve("h")).await;
        assert!(waiting.is_err());
        tokio::time::advance(WINDOW.saturating_sub(Duration::from_secs(10))).await;
        budget.reserve("h").await;
        assert_eq!(start.elapsed(), WINDOW, "only the first attempt was recorded");
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_waiters_all_get_a_slot_within_the_budget() {
        let budget = ConnectionBudget::new(2, WINDOW);
        let start = Instant::now();
        let mut tasks = Vec::new();
        for _ in 0..5 {
            let budget = Arc::clone(&budget);
            tasks.push(tokio::spawn(async move {
                budget.reserve("h").await;
                start.elapsed()
            }));
        }
        let mut times = Vec::new();
        for task in tasks {
            times.push(task.await.unwrap());
        }
        times.sort();
        assert_eq!(times, [Duration::ZERO, Duration::ZERO, WINDOW, WINDOW, WINDOW * 2]);
    }

    /// Counts attempts in the inclusive window `[start, start + 120 s]`, as Murmur's autoban does.
    fn max_in_murmur_window(at: &[Duration]) -> usize {
        at.iter()
            .map(|&first| {
                at.iter()
                    .filter(|&&t| t >= first && t <= first + Duration::from_mins(2))
                    .count()
            })
            .max()
            .unwrap_or(0)
    }

    #[tokio::test(start_paused = true)]
    async fn back_to_back_bursts_of_the_default_stay_under_murmurs_ban_threshold() {
        let budget = ConnectionBudget::new(DEFAULT_MAX_ATTEMPTS, DEFAULT_WINDOW);
        let start = Instant::now();
        let mut at = Vec::new();
        for _ in 0..(DEFAULT_MAX_ATTEMPTS * 4) {
            budget.reserve("mumble.example.org").await;
            at.push(start.elapsed());
        }
        assert_eq!(
            at[usize::try_from(DEFAULT_MAX_ATTEMPTS).unwrap()],
            DEFAULT_WINDOW,
            "bursts follow at one window"
        );
        let worst = max_in_murmur_window(&at);
        assert!(
            worst <= 10,
            "{worst} attempts inside an inclusive 120 s window; Murmur bans above 10"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_window_of_exactly_the_autoban_timeframe_would_exceed_the_threshold() {
        // Negative control: the proof above is only meaningful if the old window fails it.
        let budget = ConnectionBudget::new(DEFAULT_MAX_ATTEMPTS, Duration::from_mins(2));
        let start = Instant::now();
        let mut at = Vec::new();
        for _ in 0..(DEFAULT_MAX_ATTEMPTS * 2) {
            budget.reserve("h").await;
            at.push(start.elapsed());
        }
        assert!(max_in_murmur_window(&at) > 10);
    }

    #[test]
    fn process_default_is_one_shared_budget() {
        assert!(Arc::ptr_eq(
            &ConnectionBudget::process_default(),
            &ConnectionBudget::process_default()
        ));
    }
}
