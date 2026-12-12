//! Process-wide budget of connection attempts per server address.
//!
//! Murmur bans an address that opens more than 10 TCP connections within 120 seconds, successful ones included.
//! Every bot reserves an attempt here before it connects, so that neither a reconnect storm of many bots nor a
//! misconfigured bot can trigger the ban.
//!
//! # When an attempt is dated
//!
//! Murmur counts an attempt when it accepts the TCP connection, which can be long after the bot decided to connect:
//! a lost SYN is retransmitted after about 1, 3, 7 and 15 seconds. A slot is therefore dated when the TCP connect
//! completes ([`ConnectMark::connected`]), not when it was reserved. That is the earliest moment the client knows the
//! server has seen the connection; Murmur's own count follows a moment later (the final ACK reaches it, then its
//! queued `newClient` runs), so the budget's date can be slightly earlier than Murmur's, and the 10 s margin of the
//! window covers that lag. A connect that failed or was abandoned is never counted by the server after it ended, so
//! dating it at its end is safe. Until then the slot is pending: it counts against the limit and has no date.
//!
//! # What an attempt is keyed by
//!
//! Murmur counts per source address and for the whole server process: `Meta::banCheck` keeps its attempt table on the
//! `Meta` singleton, shared by every virtual server on any port. The connector therefore reserves per resolved IP
//! address, the port left out ([`ConnectionBudget::reserve_address`]), so that two names of one server and bots that
//! connect to several ports of one host share a budget. A connector without addresses keys by the host name
//! ([`ConnectionBudget::reserve`]).

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until};

use crate::clock;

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

/// What a budget counts attempts for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    /// A resolved server IP address, IPv4-mapped IPv6 addresses folded onto IPv4; the port is not part of the key.
    Address(IpAddr),
    /// A host name, lower-cased, for connectors without resolved addresses.
    Host(String),
}

/// The attempts of one key.
#[derive(Debug, Default)]
struct Attempts {
    /// The dates of the attempts inside the window, oldest first.
    dated: VecDeque<Instant>,
    /// Reserved slots whose TCP connect has not completed: they count, but have no date yet.
    pending: usize,
}

/// Limits how many connection attempts start per server address within a sliding window.
///
/// Share one budget between all bots that may talk to the same server by cloning the `Arc`. Restoring `N` bots on
/// one server after a restart takes up to `ceil(N / max_attempts)` windows. See the module documentation for when an
/// attempt is dated and what it is keyed by.
#[derive(Debug)]
pub struct ConnectionBudget {
    /// `None` means no limit.
    max_attempts: Option<usize>,
    window: Duration,
    attempts: Mutex<HashMap<Key, Attempts>>,
    /// Woken when a slot is dated or released, for waiters that have no date to wait for.
    changed: Notify,
}

impl ConnectionBudget {
    /// A budget of `max_attempts` attempts per `window` and address. A `max_attempts` of 0 is treated as 1, so that
    /// a reservation can always be granted eventually. A window of 30 years or more, `Duration::MAX` included, means
    /// "no limit on the wait": it is limited to about 30 years, after which a slot frees.
    pub fn new(max_attempts: u32, window: Duration) -> Arc<Self> {
        Arc::new(Self {
            max_attempts: Some(usize::try_from(max_attempts.max(1)).unwrap_or(usize::MAX)),
            // The pruning and the wake-up instant use the same window, so a slot frees when the waiter wakes.
            window: window.min(clock::MAX_WAIT),
            attempts: Mutex::new(HashMap::new()),
            changed: Notify::new(),
        })
    }

    /// The budget shared by the whole process: 8 attempts per 130 seconds and address (see `DEFAULT_WINDOW` for the
    /// margin over Murmur's 120 s).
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
            changed: Notify::new(),
        })
    }

    /// Waits for a free slot for the server at the IP address of `address` and returns it, pending. The port does
    /// not matter: Murmur counts attempts per source address for all its virtual servers.
    ///
    /// Call [`ConnectMark::connected`] on the slot's [`Slot::mark`] when the TCP connect completes; dropping the slot
    /// dates it at that moment, or now when the connect never completed. Cancel-safe: a dropped future records
    /// nothing. Waiters are not served in order of arrival.
    pub async fn reserve_address(&self, address: SocketAddr) -> Slot<'_> {
        self.reserve_key(Key::Address(address.ip().to_canonical())).await
    }

    /// Like [`ConnectionBudget::reserve_address`], keyed by the host name (compared ignoring ASCII case), for a
    /// connector that has no resolved address.
    pub async fn reserve(&self, host: &str) -> Slot<'_> {
        self.reserve_key(Key::Host(host.to_ascii_lowercase())).await
    }

    async fn reserve_key(&self, key: Key) -> Slot<'_> {
        let slot = |key| Slot {
            budget: self,
            key: Some(key),
            mark: ConnectMark::default(),
        };
        let Some(max) = self.max_attempts else {
            return Slot {
                budget: self,
                key: None,
                mark: ConnectMark::default(),
            };
        };
        loop {
            // Registered before the check, so that a change between the check and the wait is not missed.
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            match self.try_reserve(&key, max, Instant::now()) {
                Ok(()) => return slot(key),
                Err(Some(free_at)) => {
                    tokio::select! {
                        () = sleep_until(free_at) => {}
                        () = changed => {}
                    }
                }
                Err(None) => changed.await,
            }
        }
    }

    /// Takes a pending slot at `now`, or returns when the oldest dated attempt leaves the window (`None`: every
    /// attempt is still pending).
    ///
    /// The keys whose attempts have all left the window and that have no pending slot are removed in the same
    /// critical section, so the map holds only the addresses with an attempt in the last window or a pending one. A
    /// key with a pending slot is never removed: [`ConnectionBudget::date`] would find no entry and the count would
    /// be wrong.
    fn try_reserve(&self, key: &Key, max: usize, now: Instant) -> Result<(), Option<Instant>> {
        // The critical section only touches the map, so a poisoned lock holds consistent data.
        let mut keys = self.attempts.lock().unwrap_or_else(PoisonError::into_inner);
        let attempts = keys.entry(key.clone()).or_default();
        while attempts
            .dated
            .front()
            .is_some_and(|&start| now.saturating_duration_since(start) >= self.window)
        {
            attempts.dated.pop_front();
        }
        let result = if attempts.dated.len() + attempts.pending < max {
            attempts.pending += 1;
            Ok(())
        } else {
            Err(attempts
                .dated
                .front()
                .map(|&oldest| clock::deadline(oldest, self.window)))
        };
        // `dated` is sorted, so the last date is the newest.
        keys.retain(|other, attempts| {
            other == key
                || attempts.pending > 0
                || attempts
                    .dated
                    .back()
                    .is_some_and(|&last| now.saturating_duration_since(last) < self.window)
        });
        result
    }

    /// The number of addresses the budget holds attempts for.
    #[cfg(test)]
    fn key_count(&self) -> usize {
        self.attempts.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// Turns a pending slot into an attempt dated `at`.
    fn date(&self, key: &Key, at: Instant) {
        let mut keys = self.attempts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(attempts) = keys.get_mut(key) {
            attempts.pending = attempts.pending.saturating_sub(1);
            // Keep the dates sorted: a connect can complete before an earlier one is dated.
            let position = attempts.dated.partition_point(|&date| date <= at);
            attempts.dated.insert(position, at);
        }
        drop(keys);
        self.changed.notify_waiters();
    }
}

/// A slot of a [`ConnectionBudget`]: one connection attempt, pending until its TCP connect completes.
///
/// Dropping the slot dates the attempt at the moment [`ConnectMark::connected`] was called, or now if it never was
/// (a connect that timed out, failed or was abandoned).
#[derive(Debug)]
#[must_use = "a dropped slot is dated now; keep it until the TCP connect has completed"]
pub struct Slot<'a> {
    budget: &'a ConnectionBudget,
    /// `None` for an unlimited budget.
    key: Option<Key>,
    mark: ConnectMark,
}

impl Slot<'_> {
    /// The handle that records when the TCP connect completes; clone it into the future that connects.
    pub fn mark(&self) -> ConnectMark {
        self.mark.clone()
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if let Some(key) = &self.key {
            let at = self.mark.0.get().copied().unwrap_or_else(Instant::now);
            self.budget.date(key, at);
        }
    }
}

/// Records the moment the TCP connect of a [`Slot`] completed.
#[derive(Debug, Clone, Default)]
pub struct ConnectMark(Arc<OnceLock<Instant>>);

impl ConnectMark {
    /// Records the present instant as the moment the TCP connect completed; Murmur counts the attempt a moment later
    /// (see the module docs). Only the first call counts.
    pub fn connected(&self) {
        let _ = self.0.set(Instant::now());
    }

    /// The recorded moment, if the connect completed.
    #[cfg(test)]
    pub(crate) fn connected_at(&self) -> Option<Instant> {
        self.0.get().copied()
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
            drop(budget.reserve("mumble.example.org").await);
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn expired_keys_are_pruned() {
        let budget = ConnectionBudget::new(3, WINDOW);
        for host in ["a.example.org", "b.example.org", "c.example.org"] {
            drop(budget.reserve(host).await);
        }
        assert_eq!(budget.key_count(), 3);
        tokio::time::advance(WINDOW + Duration::from_secs(1)).await;
        drop(budget.reserve("d.example.org").await);
        assert_eq!(budget.key_count(), 1, "only the key of the attempt just made is left");
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_inside_the_window_is_kept() {
        let budget = ConnectionBudget::new(3, WINDOW);
        drop(budget.reserve("a.example.org").await);
        tokio::time::advance(WINDOW - Duration::from_secs(1)).await;
        drop(budget.reserve("b.example.org").await);
        assert_eq!(budget.key_count(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_with_a_pending_slot_is_kept() {
        let budget = ConnectionBudget::new(3, WINDOW);
        let pending = budget.reserve("a.example.org").await;
        tokio::time::advance(WINDOW * 2).await;
        drop(budget.reserve("b.example.org").await);
        assert_eq!(budget.key_count(), 2, "the pending slot of `a` keeps its key");
        drop(pending);
        // The slot is dated now, so a later attempt of the same host sees it and counts it.
        let mut again = Vec::new();
        for _ in 0..2 {
            again.push(budget.reserve("a.example.org").await);
        }
        let start = Instant::now();
        let third = tokio::time::timeout(Duration::from_secs(1), budget.reserve("a.example.org")).await;
        assert!(third.is_err(), "three attempts in the window fill the budget of three");
        assert_eq!(start.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn pruning_keeps_the_count_of_other_keys() {
        let budget = ConnectionBudget::new(2, WINDOW);
        drop(budget.reserve("a.example.org").await);
        drop(budget.reserve("a.example.org").await);
        drop(budget.reserve("b.example.org").await);
        // `a` is full: a third attempt waits for the window although `b`'s reservations pruned nothing of `a`.
        let third = tokio::time::timeout(Duration::from_secs(1), budget.reserve("a.example.org")).await;
        assert!(third.is_err());
        assert_eq!(budget.key_count(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn the_attempt_over_the_budget_waits_for_the_window_to_slide() {
        let budget = ConnectionBudget::new(2, WINDOW);
        let start = Instant::now();
        drop(budget.reserve("h").await);
        tokio::time::advance(Duration::from_secs(30)).await;
        drop(budget.reserve("h").await);
        drop(budget.reserve("h").await);
        // The third waits until the first (made at 0 s) leaves the window.
        assert_eq!(start.elapsed(), WINDOW);
        drop(budget.reserve("h").await);
        // The fourth waits for the second (made at 30 s).
        assert_eq!(start.elapsed(), WINDOW + Duration::from_secs(30));
    }

    #[tokio::test(start_paused = true)]
    async fn a_burst_never_exceeds_the_budget_inside_any_window() {
        let budget = ConnectionBudget::new(8, WINDOW);
        let start = Instant::now();
        let mut at = Vec::new();
        for _ in 0..40 {
            drop(budget.reserve("mumble.example.org").await);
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
    async fn a_budget_window_beyond_the_clock_does_not_panic() {
        let budget = ConnectionBudget::new(1, Duration::MAX);
        drop(budget.reserve("h").await);
        // The window never ends: the second attempt waits, and computing when it could go does not panic.
        let waited = tokio::time::timeout(Duration::from_hours(1), budget.reserve("h")).await;
        assert!(waited.is_err(), "the full budget keeps the second attempt waiting");
    }

    #[test]
    fn a_window_of_thirty_years_or_more_ends_after_thirty_years() {
        // Run on a thread of its own with a real-time watchdog: a budget that spins instead of waiting never returns.
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .start_paused(true)
                .build()
                .unwrap();
            let granted = runtime.block_on(async {
                let budget = ConnectionBudget::new(1, Duration::MAX);
                drop(budget.reserve("h").await);
                tokio::time::timeout(Duration::from_hours(24 * 365 * 31), budget.reserve("h"))
                    .await
                    .is_ok()
            });
            let _ = done.send(granted);
        });
        let granted = result
            .recv_timeout(Duration::from_secs(10))
            .expect("the budget spun instead of waiting");
        assert!(
            granted,
            "a window of 'never' is limited to 30 years, after which the slot frees"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn hosts_have_separate_budgets_and_ignore_case() {
        let budget = ConnectionBudget::new(1, WINDOW);
        let start = Instant::now();
        drop(budget.reserve("Mumble.Example.org").await);
        drop(budget.reserve("other.example.org").await);
        assert_eq!(start.elapsed(), Duration::ZERO);
        drop(budget.reserve("mumble.example.ORG").await);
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
            drop(budget.reserve("h").await);
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn zero_attempts_is_treated_as_one() {
        let budget = ConnectionBudget::new(0, WINDOW);
        let start = Instant::now();
        drop(budget.reserve("h").await);
        assert_eq!(start.elapsed(), Duration::ZERO);
        drop(budget.reserve("h").await);
        assert_eq!(start.elapsed(), WINDOW);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_reservation_records_nothing() {
        let budget = ConnectionBudget::new(1, WINDOW);
        drop(budget.reserve("h").await);
        let start = Instant::now();
        let waiting = tokio::time::timeout(Duration::from_secs(10), budget.reserve("h")).await;
        assert!(waiting.is_err());
        tokio::time::advance(WINDOW.saturating_sub(Duration::from_secs(10))).await;
        drop(budget.reserve("h").await);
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
                drop(budget.reserve("h").await);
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
            drop(budget.reserve("mumble.example.org").await);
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
        // Negative control: the proof above is only meaningful if a window of exactly 120 s fails it.
        let budget = ConnectionBudget::new(DEFAULT_MAX_ATTEMPTS, Duration::from_mins(2));
        let start = Instant::now();
        let mut at = Vec::new();
        for _ in 0..(DEFAULT_MAX_ATTEMPTS * 2) {
            drop(budget.reserve("h").await);
            at.push(start.elapsed());
        }
        assert!(max_in_murmur_window(&at) > 10);
    }

    fn addr(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_slot_is_dated_when_the_connect_completes_not_when_it_was_reserved() {
        let budget = ConnectionBudget::new(2, WINDOW);
        let start = Instant::now();
        let first = budget.reserve_address(addr("192.0.2.1:64738")).await;
        let second = budget.reserve_address(addr("192.0.2.1:64738")).await;
        // The SYNs were retransmitted: the server accepts both 25 s after the reservation.
        tokio::time::advance(Duration::from_secs(25)).await;
        first.mark().connected();
        second.mark().connected();
        drop((first, second));
        let _ = budget.reserve_address(addr("192.0.2.1:64738")).await;
        assert_eq!(
            start.elapsed(),
            Duration::from_secs(25) + WINDOW,
            "the window starts at the accept, not at the reservation"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_server_window_holds_two_batches_with_different_connect_delays() {
        // Batch one is accepted late (25 s), batch two promptly: the accepts must still be a window apart.
        let budget = ConnectionBudget::new(8, DEFAULT_WINDOW);
        let start = Instant::now();
        let mut accepts = Vec::new();
        for batch in 0..3 {
            let mut slots = Vec::new();
            for _ in 0..8 {
                slots.push(budget.reserve_address(addr("192.0.2.1:64738")).await);
            }
            if batch == 0 {
                tokio::time::advance(Duration::from_secs(25)).await;
            }
            for slot in slots {
                slot.mark().connected();
                accepts.push(start.elapsed());
            }
        }
        let worst = max_in_murmur_window(&accepts);
        assert!(worst <= 10, "{worst} accepts inside an inclusive 120 s window");
    }

    #[tokio::test(start_paused = true)]
    async fn a_pending_slot_counts_and_a_waiter_wakes_when_it_is_dated() {
        let budget = ConnectionBudget::new(1, WINDOW);
        let start = Instant::now();
        let pending = budget.reserve("h").await;
        let waiter = {
            let budget = Arc::clone(&budget);
            tokio::spawn(async move {
                let _slot = budget.reserve("h").await;
                start.elapsed()
            })
        };
        // A pending slot has no date, so the waiter stays blocked however long the connect takes.
        tokio::time::advance(WINDOW * 3).await;
        assert!(!waiter.is_finished());
        drop(pending);
        assert_eq!(waiter.await.unwrap(), WINDOW * 3 + WINDOW, "dated at the drop: now");
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_mark_counts_and_an_unmarked_slot_is_dated_at_the_drop() {
        let budget = ConnectionBudget::new(2, WINDOW);
        let start = Instant::now();
        let marked = budget.reserve("h").await;
        let mark = marked.mark();
        tokio::time::advance(Duration::from_secs(10)).await;
        mark.connected();
        tokio::time::advance(Duration::from_secs(10)).await;
        mark.connected();
        drop(marked);
        let unmarked = budget.reserve("h").await;
        tokio::time::advance(Duration::from_secs(30)).await;
        drop(unmarked);
        let _ = budget.reserve("h").await;
        assert_eq!(start.elapsed(), Duration::from_secs(10) + WINDOW);
        let _ = budget.reserve("h").await;
        assert_eq!(start.elapsed(), Duration::from_secs(50) + WINDOW);
    }

    #[tokio::test(start_paused = true)]
    async fn addresses_are_keyed_by_ip_without_the_port_and_fold_mapped_ipv6() {
        let budget = ConnectionBudget::new(1, WINDOW);
        let start = Instant::now();
        drop(budget.reserve_address(addr("192.0.2.1:64738")).await);
        for other in ["192.0.2.2:64738", "[2001:db8::1]:64738"] {
            drop(budget.reserve_address(addr(other)).await);
        }
        drop(budget.reserve("192.0.2.1").await);
        assert_eq!(
            start.elapsed(),
            Duration::ZERO,
            "another ip, family or a host name has its own budget"
        );
        drop(budget.reserve_address(addr("[::ffff:192.0.2.1]:64738")).await);
        assert_eq!(
            start.elapsed(),
            WINDOW,
            "an IPv4-mapped IPv6 address is the same server"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn ports_of_one_host_share_a_budget() {
        // Murmur's autoban table is process-wide, so virtual servers on other ports count against the same address.
        let budget = ConnectionBudget::new(2, WINDOW);
        let start = Instant::now();
        drop(budget.reserve_address(addr("192.0.2.1:64738")).await);
        drop(budget.reserve_address(addr("192.0.2.1:64739")).await);
        assert_eq!(start.elapsed(), Duration::ZERO);
        drop(budget.reserve_address(addr("192.0.2.1:64740")).await);
        assert_eq!(
            start.elapsed(),
            WINDOW,
            "the third attempt on any port waits for the shared window"
        );
    }

    #[test]
    fn process_default_is_one_shared_budget() {
        assert!(Arc::ptr_eq(
            &ConnectionBudget::process_default(),
            &ConnectionBudget::process_default()
        ));
    }
}
