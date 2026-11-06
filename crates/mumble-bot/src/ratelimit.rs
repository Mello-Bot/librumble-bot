//! Client-side limiter that never overflows the server's message bucket.
//!
//! Murmur drops a rate-limited message (own `UserState`, channel creation, text, ACL, and the handshake's `Version`)
//! silently when its leaky bucket of `burst` tokens, draining `rate` tokens per second, is full. The bucket drains by
//! the times messages **arrive**, which a client can only estimate. [`BucketBound`] therefore never estimates the
//! server's level from send times: it keeps an upper bound that is anchored on the pong of a barrier ping that the
//! server could only send after it had processed the previous group, and it sends the next group only when no
//! message is in flight.
//!
//! # The rule
//!
//! With `d(Δ) = ⌊Δ_ms × rate / 1000⌋`, the state is `bound` (an upper bound of the server's level right after it
//! processed the last limited message), `anchor` (when the pong of the barrier that followed that message arrived)
//! and `in_flight` (limited messages sent whose pong has not arrived). At time `t` with `in_flight == 0`, let
//! `U = bound ⊖ d(t − anchor)` (saturating); at most `burst − U` messages are sent back to back, then
//! `bound := U + k` and `in_flight := k`; when the last pong of the group arrives at `p`, `anchor := p`. A fresh
//! connection starts with `bound = 1` (the handshake's `Version`) and `anchor` at the reception of `ServerSync`.
//!
//! # Why no message is dropped
//!
//! Assume the server processes our messages in order and its `(rate, burst)` are at least the configured ones. Let
//! `a₀` be the server's processing time of the previous group's last message and `r ≤ a₀` its last timer restart.
//! A message of the next group is processed at `a > t > anchor > a₀`, since it is sent after the pong the server
//! produced after processing the previous group. The drain at the first message is `d(a − r) ≥ d(t − anchor)`
//! (`d` is monotone and `a − r > t − anchor`), so the level before it is at most `U`, by induction on
//! `level ≤ bound`. The `j`-th message of the group (counting from 0) sees a level of at most `U + j ≤ burst − 1`,
//! so it passes, and afterwards the level is at most `U + k = bound`. The base case holds because the server
//! processed `Version` before it sent `ServerSync`. Messages the server rejects earlier, or that the writer refuses
//! locally, only make `bound` an over-estimate. Elapsed times are taken in whole milliseconds rounded down, which
//! is conservative.
//!
//! The cost is a burst of up to `burst` messages after idleness and, at saturation, one message per
//! `1000 / rate ms + RTT`.

#![allow(dead_code, reason = "wired into the actor's command lanes by a later task")]

use tokio::time::Instant;

use std::time::Duration;

/// The upper bound of the server's bucket level and the group bookkeeping of the proof in the module docs.
#[derive(Debug, Clone)]
pub(crate) struct BucketBound {
    rate: u32,
    burst: u32,
    bound: u32,
    anchor: Instant,
    in_flight: u32,
}

impl BucketBound {
    /// The limiter of a connection whose `ServerSync` arrived at `synced_at`; the handshake's `Version` already
    /// holds one token. A `rate` or `burst` of 0 is read as 1.
    pub(crate) fn new(rate: u32, burst: u32, synced_at: Instant) -> Self {
        Self {
            rate: rate.max(1),
            burst: burst.max(1),
            bound: 1,
            anchor: synced_at,
            in_flight: 0,
        }
    }

    /// Limited messages sent whose pong has not arrived.
    pub(crate) fn in_flight(&self) -> u32 {
        self.in_flight
    }

    /// How many limited messages may be sent back to back at `now`: 0 while a group is in flight.
    pub(crate) fn available(&self, now: Instant) -> u32 {
        if self.in_flight > 0 {
            return 0;
        }
        self.burst.saturating_sub(self.upper(now))
    }

    /// The first instant at or after `now` at which [`BucketBound::available`] is at least 1; `None` while a group
    /// is in flight (the next pong decides).
    pub(crate) fn next_available(&self, now: Instant) -> Option<Instant> {
        if self.in_flight > 0 {
            return None;
        }
        if self.available(now) > 0 {
            return Some(now);
        }
        // Need `d(Δ) ≥ bound − (burst − 1)`, i.e. `Δ_ms × rate ≥ need × 1000`.
        let need = u64::from(self.bound.saturating_sub(self.burst - 1));
        let wait_ms = (need * 1000).div_ceil(u64::from(self.rate));
        Some((self.anchor + Duration::from_millis(wait_ms)).max(now))
    }

    /// Records that `k` limited messages are being sent back to back at `now`.
    ///
    /// Returns `false` and changes nothing when `k` is 0 or exceeds [`BucketBound::available`]; the caller must not
    /// send then.
    pub(crate) fn begin_group(&mut self, now: Instant, k: u32) -> bool {
        if k == 0 || k > self.available(now) {
            return false;
        }
        self.bound = self.upper(now) + k;
        self.in_flight = k;
        true
    }

    /// Records the pong of the barrier that followed one limited message, received at `now`. The last pong of a
    /// group sets the anchor. Pongs without a group in flight are ignored.
    pub(crate) fn on_pong(&mut self, now: Instant) {
        if self.in_flight == 0 {
            return;
        }
        self.in_flight -= 1;
        if self.in_flight == 0 {
            self.anchor = self.anchor.max(now);
        }
    }

    /// Tokens the server has drained since the anchor, at most.
    fn drained(&self, now: Instant) -> u32 {
        let elapsed_ms = now.saturating_duration_since(self.anchor).as_millis();
        u32::try_from(elapsed_ms * u128::from(self.rate) / 1000).unwrap_or(u32::MAX)
    }

    /// The upper bound of the server's level at `now`.
    fn upper(&self, now: Instant) -> u32 {
        self.bound.saturating_sub(self.drained(now))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// A copy of Murmur's `LeakyBucket::ratelimit` (`ServerUser.cpp:166-228`), in milliseconds.
    #[derive(Debug)]
    struct MurmurBucket {
        rate: u64,
        burst: u64,
        tokens: u64,
        timer: u64,
    }

    impl MurmurBucket {
        fn new(rate: u32, burst: u32, now: u64) -> Self {
            Self {
                rate: u64::from(rate),
                burst: u64::from(burst),
                tokens: 0,
                timer: now,
            }
        }

        /// Whether the message arriving at `now` is limited (dropped).
        fn limited(&mut self, now: u64) -> bool {
            let drain = (now - self.timer) * self.rate / 1000;
            if drain > 0 {
                self.timer = now;
            }
            self.tokens = self.tokens.saturating_sub(drain);
            let limit = self.tokens > self.burst.saturating_sub(1);
            if !limit {
                self.tokens += 1;
            }
            limit
        }
    }

    /// A small deterministic generator (xorshift64*), so the property test has no dependency and a fixed seed.
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
        }

        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        /// A value in `lo..=hi`.
        fn range(&mut self, lo: u64, hi: u64) -> u64 {
            lo + self.next() % (hi - lo + 1)
        }

        fn chance_permille(&mut self, permille: u64) -> bool {
            self.next() % 1000 < permille
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Demand {
        Saturating,
        Bursts,
        Adversarial,
    }

    #[derive(Clone, Copy, Debug)]
    struct Network {
        one_way_ms: u64,
        jitter_ms: u64,
        spike_permille: u64,
    }

    #[derive(Debug)]
    struct Run {
        drops: u32,
        sent: u32,
        sync_ms: u64,
        last_send_ms: u64,
    }

    const MESSAGES: u32 = 300;
    const SPIKE_MS: u64 = 400;

    /// Drives a [`BucketBound`] against a copy of Murmur's bucket. Messages arrive at send time plus a random
    /// one-way delay with TCP order kept; each pong is the arrival plus a random return delay.
    fn simulate(seed: u64, rate: u32, burst: u32, demand: Demand, net: Network) -> Run {
        let mut rng = Rng::new(seed);
        let base = Instant::now();
        let at = |ms: u64| base + Duration::from_millis(ms);
        let delay = |rng: &mut Rng| {
            let spike = if rng.chance_permille(net.spike_permille) {
                SPIKE_MS
            } else {
                0
            };
            net.one_way_ms + rng.range(0, net.jitter_ms) + spike
        };

        // The handshake's `Version` arrives at 0 and takes the first token; `ServerSync` reaches us later.
        let mut server = MurmurBucket::new(rate, burst, 0);
        assert!(!server.limited(0));
        let sync_ms = 2 * net.one_way_ms + rng.range(0, net.jitter_ms);
        let mut limiter = BucketBound::new(rate, burst, at(sync_ms));

        let wanted: Vec<u64> = match demand {
            Demand::Saturating => vec![0; MESSAGES as usize],
            Demand::Bursts => {
                let mut times = Vec::new();
                let mut t = sync_ms + rng.range(0, 3000);
                while times.len() < MESSAGES as usize {
                    let size = rng.range(1, 30);
                    times.extend(std::iter::repeat_n(t, usize::try_from(size).unwrap_or(1)));
                    t += rng.range(1000, 20_000);
                }
                times.truncate(MESSAGES as usize);
                times
            }
            Demand::Adversarial => {
                let mut t = sync_ms;
                (0..MESSAGES)
                    .map(|_| {
                        t += [999, 1000, 1001][usize::try_from(rng.range(0, 2)).unwrap_or(0)];
                        t
                    })
                    .collect()
            }
        };

        let (mut t, mut queue, mut next_demand) = (sync_ms, 0_u32, 0_usize);
        let (mut sent, mut drops) = (0_u32, 0_u32);
        let (mut last_arrival, mut last_pong, mut last_send_ms) = (0_u64, 0_u64, sync_ms);
        let mut pongs: VecDeque<u64> = VecDeque::new();
        let mut steps = 0_u64;
        while sent < MESSAGES {
            steps += 1;
            assert!(steps < 5_000_000, "simulation does not advance (seed {seed}, t {t})");
            while next_demand < wanted.len() && wanted[next_demand] <= t {
                queue += 1;
                next_demand += 1;
            }
            while pongs.front().is_some_and(|&p| p <= t) {
                if let Some(p) = pongs.pop_front() {
                    limiter.on_pong(at(p));
                }
            }
            if limiter.in_flight() == 0 && queue > 0 {
                let k = limiter.available(at(t)).min(queue);
                if k > 0 {
                    assert!(limiter.begin_group(at(t), k));
                    for _ in 0..k {
                        let arrival = last_arrival.max(t + delay(&mut rng));
                        last_arrival = arrival;
                        if server.limited(arrival) {
                            drops += 1;
                        }
                        let pong = last_pong.max(arrival + net.one_way_ms + rng.range(0, net.jitter_ms));
                        last_pong = pong;
                        pongs.push_back(pong);
                    }
                    sent += k;
                    queue -= k;
                    last_send_ms = t;
                    continue;
                }
            }
            let mut wake = u64::MAX;
            if let Some(&p) = pongs.front() {
                wake = wake.min(p);
            }
            if let Some(&w) = wanted.get(next_demand) {
                wake = wake.min(w);
            }
            if let Some(when) = limiter.next_available(at(t)).filter(|_| queue > 0) {
                let ms = u64::try_from(when.duration_since(base).as_millis()).unwrap_or(u64::MAX);
                wake = wake.min(ms);
            }
            assert_ne!(wake, u64::MAX, "nothing left to wait for (seed {seed})");
            t = wake.max(t + u64::from(wake <= t));
        }
        Run {
            drops,
            sent,
            sync_ms,
            last_send_ms,
        }
    }

    const PARAMETERS: [(u32, u32); 4] = [(1, 5), (1, 1), (2, 10), (4, 15)];
    const NETWORKS: [Network; 5] = [
        Network {
            one_way_ms: 30,
            jitter_ms: 0,
            spike_permille: 0,
        },
        Network {
            one_way_ms: 30,
            jitter_ms: 5,
            spike_permille: 0,
        },
        Network {
            one_way_ms: 30,
            jitter_ms: 40,
            spike_permille: 0,
        },
        Network {
            one_way_ms: 30,
            jitter_ms: 40,
            spike_permille: 200,
        },
        Network {
            one_way_ms: 30,
            jitter_ms: 200,
            spike_permille: 300,
        },
    ];

    #[test]
    fn limiter_never_overflows_murmur_bucket() {
        for (rate, burst) in PARAMETERS {
            for demand in [Demand::Saturating, Demand::Bursts, Demand::Adversarial] {
                for seed in 0..1000_u64 {
                    let net = NETWORKS[usize::try_from(seed % 5).unwrap_or(0)];
                    let run = simulate(seed, rate, burst, demand, net);
                    assert_eq!(run.sent, MESSAGES);
                    assert_eq!(
                        run.drops, 0,
                        "rate {rate} burst {burst} {demand:?} seed {seed} {net:?}: the server dropped messages"
                    );
                    if matches!(demand, Demand::Saturating) && net.spike_permille == 0 && net.jitter_ms <= 5 {
                        let elapsed_s =
                            f64::from(u32::try_from((run.last_send_ms - run.sync_ms).max(1)).unwrap()) / 1000.0;
                        let throughput = f64::from(MESSAGES) / elapsed_s;
                        // Greedy sending costs one round trip per group, so at saturation the period is
                        // `1/rate + RTT`; the floor is 80 % of the rate, or of that law when the round trip is
                        // longer than a quarter of the token interval.
                        let rtt_s = 2.0 * f64::from(u32::try_from(net.one_way_ms + net.jitter_ms).unwrap()) / 1000.0;
                        let x = f64::from(rate) * rtt_s;
                        let floor = if x <= 0.25 {
                            0.8 * f64::from(rate)
                        } else {
                            0.8 * f64::from(rate) / (1.0 + x)
                        };
                        assert!(
                            throughput >= floor,
                            "rate {rate} burst {burst} seed {seed}: {throughput:.3} msg/s below {floor:.3}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn reference_bucket_behaves_like_murmurs() {
        // Six messages at once: the sixth finds five tokens and is limited.
        let mut bucket = MurmurBucket::new(1, 5, 0);
        let limited: Vec<bool> = (0..6).map(|_| bucket.limited(0)).collect();
        assert_eq!(limited, [false, false, false, false, false, true]);
        // One second later one token has drained, so exactly one more passes.
        assert!(!bucket.limited(1000));
        assert!(bucket.limited(1000));
        // A call that drains nothing does not restart the timer: 600 + 600 ms drain one token in total.
        let mut bucket = MurmurBucket::new(1, 1, 0);
        assert!(!bucket.limited(0));
        assert!(bucket.limited(600));
        assert!(!bucket.limited(1200));
        // A call that drains a token restarts the timer and loses the remainder: 1999 ms drain one token, and the
        // next token needs another full second.
        let mut bucket = MurmurBucket::new(1, 1, 0);
        assert!(!bucket.limited(0));
        assert!(!bucket.limited(1999));
        assert!(bucket.limited(2998));
        assert!(!bucket.limited(2999));
    }

    fn start() -> Instant {
        Instant::now()
    }

    fn ms(base: Instant, n: u64) -> Instant {
        base + Duration::from_millis(n)
    }

    #[test]
    fn handshake_version_counts_one_token() {
        let base = start();
        let limiter = BucketBound::new(1, 5, base);
        assert_eq!(
            limiter.available(base),
            4,
            "the handshake's Version holds one of the five tokens"
        );
        let single = BucketBound::new(1, 1, base);
        assert_eq!(single.available(base), 0);
        assert_eq!(single.available(ms(base, 999)), 0);
        assert_eq!(single.available(ms(base, 1000)), 1);
    }

    #[test]
    fn burst_after_idle_sends_burst_at_once() {
        let base = start();
        let mut limiter = BucketBound::new(1, 5, base);
        assert!(limiter.begin_group(base, 4));
        for _ in 0..4 {
            limiter.on_pong(ms(base, 60));
        }
        // After a long idle period the whole burst is available again.
        assert_eq!(limiter.available(ms(base, 60 + 3_600_000)), 5);
        assert!(limiter.begin_group(ms(base, 60 + 3_600_000), 5));
        assert!(
            !limiter.begin_group(ms(base, 60 + 3_600_000), 1),
            "a group is already in flight"
        );
    }

    #[test]
    fn limited_group_waits_for_its_pongs() {
        let base = start();
        let mut limiter = BucketBound::new(2, 10, base);
        assert!(limiter.begin_group(base, 3));
        assert_eq!(limiter.in_flight(), 3);
        // Nothing may be sent while any pong is outstanding, however much time has passed.
        let late = ms(base, 3_600_000);
        assert_eq!(limiter.available(late), 0);
        assert_eq!(limiter.next_available(late), None);
        limiter.on_pong(ms(base, 100));
        limiter.on_pong(ms(base, 110));
        assert_eq!(limiter.available(late), 0);
        limiter.on_pong(ms(base, 120));
        assert_eq!(limiter.in_flight(), 0);
        assert!(limiter.available(late) > 0);
    }

    #[test]
    fn the_anchor_is_the_last_pong_of_the_group() {
        let base = start();
        let mut limiter = BucketBound::new(1, 5, base);
        // bound 1 + 4 = 5: full. One token drains one second after the anchor.
        assert!(limiter.begin_group(base, 4));
        limiter.on_pong(ms(base, 50));
        limiter.on_pong(ms(base, 60));
        limiter.on_pong(ms(base, 70));
        limiter.on_pong(ms(base, 80));
        assert_eq!(limiter.available(ms(base, 80 + 999)), 0);
        assert_eq!(limiter.available(ms(base, 80 + 1000)), 1);
        // Counting from the first pong instead would be too early.
        assert_eq!(limiter.next_available(ms(base, 90)), Some(ms(base, 80 + 1000)));
    }

    #[test]
    fn next_available_matches_available_for_every_millisecond() {
        for (rate, burst) in PARAMETERS {
            let base = start();
            let mut limiter = BucketBound::new(rate, burst, base);
            let first = limiter.available(base);
            assert!(limiter.begin_group(base, first.max(1).min(first)) || first == 0);
            for _ in 0..first {
                limiter.on_pong(ms(base, 10));
            }
            let from = ms(base, 10);
            let predicted = limiter.next_available(from).unwrap();
            let predicted_ms = u64::try_from(predicted.duration_since(base).as_millis()).unwrap();
            if predicted_ms > 10 {
                assert_eq!(
                    limiter.available(ms(base, predicted_ms - 1)),
                    0,
                    "rate {rate} burst {burst}"
                );
            }
            assert!(limiter.available(predicted) >= 1, "rate {rate} burst {burst}");
        }
    }

    #[test]
    fn begin_group_refuses_more_than_available_and_zero() {
        let base = start();
        let mut limiter = BucketBound::new(1, 5, base);
        assert!(!limiter.begin_group(base, 0));
        assert!(!limiter.begin_group(base, 5));
        assert_eq!(limiter.in_flight(), 0, "a refused group changes nothing");
        assert_eq!(limiter.available(base), 4);
        assert!(limiter.begin_group(base, 4));
    }

    #[test]
    fn pongs_without_a_group_are_ignored() {
        let base = start();
        let mut limiter = BucketBound::new(1, 5, base);
        limiter.on_pong(ms(base, 5000));
        assert_eq!(limiter.in_flight(), 0);
        // The anchor stayed at ServerSync: 4 tokens at time 0.
        assert_eq!(limiter.available(base), 4);
    }

    #[test]
    fn a_zero_rate_or_burst_is_read_as_one() {
        let base = start();
        let limiter = BucketBound::new(0, 0, base);
        assert_eq!(limiter.available(ms(base, 1000)), 1);
    }

    #[test]
    fn clock_going_backwards_does_not_panic_or_underflow() {
        let base = start();
        let mut limiter = BucketBound::new(1, 5, ms(base, 1000));
        assert_eq!(limiter.available(base), 4);
        assert!(limiter.begin_group(base, 1));
        limiter.on_pong(base);
        assert!(limiter.next_available(base).is_some());
    }
}
