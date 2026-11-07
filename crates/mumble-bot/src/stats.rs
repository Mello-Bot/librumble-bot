//! Counters and round-trip statistics of a bot.
//!
//! The owners of the numbers (actor, voice task) update a shared `StatsAtomics` with relaxed atomics; a caller reads
//! a [`BotStats`] copy through `Bot::stats`. No metrics crate is involved.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use mumble_client::mumble_proto::tcp::Ping;
use mumble_client::ping::PingStats;

/// A running mean and variance (Welford's online algorithm) of round-trip times in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Welford {
    count: u64,
    mean: f64,
    m2: f64,
}

impl Welford {
    /// Adds one sample in milliseconds; non-finite samples are ignored.
    pub(crate) fn push(&mut self, sample_ms: f64) {
        if !sample_ms.is_finite() {
            return;
        }
        self.count = self.count.saturating_add(1);
        let delta = sample_ms - self.mean;
        // The count stays far below 2^53, so the conversion is exact.
        #[expect(clippy::cast_precision_loss, reason = "sample counts stay below 2^53")]
        let count = self.count as f64;
        self.mean += delta / count;
        self.m2 += delta * (sample_ms - self.mean);
    }

    /// The number of samples.
    #[cfg(test)]
    pub(crate) fn count(&self) -> u64 {
        self.count
    }

    /// The mean in milliseconds, 0 without samples.
    #[cfg(test)]
    pub(crate) fn mean(&self) -> f64 {
        self.mean
    }

    /// The population variance in square milliseconds (what Mumble's `Ping` message calls `*_ping_var`), 0 with
    /// fewer than two samples.
    pub(crate) fn variance(&self) -> f64 {
        if self.count < 2 {
            return 0.0;
        }
        #[expect(clippy::cast_precision_loss, reason = "sample counts stay below 2^53")]
        let count = self.count as f64;
        (self.m2 / count).max(0.0)
    }

    /// The standard deviation in milliseconds.
    pub(crate) fn deviation(&self) -> f64 {
        self.variance().sqrt()
    }

    /// A copy for publication.
    pub(crate) fn summary(&self) -> RttSummary {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "milliseconds are reported with f32 precision"
        )]
        let to_f32 = |value: f64| value as f32;
        RttSummary {
            samples: self.count,
            mean_ms: to_f32(self.mean),
            deviation_ms: to_f32(self.deviation()),
        }
    }
}

/// Round-trip times seen so far.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct RttSummary {
    /// How many round trips were measured.
    pub samples: u64,
    /// Mean round-trip time in milliseconds.
    pub mean_ms: f32,
    /// Standard deviation of the round-trip time in milliseconds.
    pub deviation_ms: f32,
}

/// How many commands ended in each way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct OutcomeCounts {
    /// The server applied the command (a text that was not refused counts here too).
    pub applied: u64,
    /// The server refused the command.
    pub denied: u64,
    /// The server processed the command without an attributable effect.
    pub no_effect: u64,
    /// No answer: refused locally, never sent, or the connection was lost.
    pub failed: u64,
}

/// The way a command ended, for `StatsAtomics::count_outcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutcomeKind {
    Applied,
    Denied,
    NoEffect,
    Failed,
}

/// A copy of the counters of a bot, from `Bot::stats`.
///
/// Each number is read on its own, so a copy taken while the bot is busy is not one consistent instant.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct BotStats {
    /// Reconnections after a lost or failed connection.
    pub reconnects: u64,
    /// Commands by the way they ended.
    pub commands: OutcomeCounts,
    /// Times a rate-limited command had to wait for the limiter.
    pub limiter_waits: u64,
    /// The most commands that were in flight at once.
    pub in_flight_high_water: u64,
    /// Round trips of TCP pings.
    pub tcp_rtt: RttSummary,
    /// Round trips of UDP pings.
    pub udp_rtt: RttSummary,
    /// Voice frames sent.
    pub voice_frames_sent: u64,
    /// Voice frames dropped because a send queue was full.
    pub voice_frames_dropped: u64,
    /// Ticks at which playback had no frame ready.
    pub voice_underruns: u64,
    /// Raw voice packets queued for [`Bot::voice_packets`](crate::bot::Bot::voice_packets).
    pub voice_packets_received: u64,
    /// Raw voice packets that would have been delivered but were dropped because a receive queue was full: the queue
    /// of [`Bot::voice_packets`](crate::bot::Bot::voice_packets) or the internal queue that carries tunnelled packets.
    /// Audio of senders the state does not know and packets that are not audio are not counted.
    pub voice_packets_dropped: u64,
    /// Events subscribers missed because they lagged.
    pub events_lagged: u64,
    /// Blobs not written to the on-disk cache because the store's queue was full.
    pub blob_writes_dropped: u64,
    /// Received messages that held invalid UTF-8 (or another damage the C++ protobuf runtime of Murmur accepts)
    /// and were repaired to decode, handshakes included, over every connection of the bot.
    pub repaired_decodes: u64,
}

/// The crypt counters of the voice session of one connection, published by the voice task for the TCP pings.
///
/// The counters are zero on a connection without voice. Each one is read on its own.
#[derive(Debug, Default)]
pub(crate) struct CryptCounters {
    good: AtomicU32,
    late: AtomicU32,
    lost: AtomicU32,
    resync: AtomicU32,
}

impl CryptCounters {
    /// Publishes the counters of the crypt state, their single owner.
    pub(crate) fn store(&self, counters: PingStats) {
        self.good.store(counters.good, Ordering::Relaxed);
        self.late.store(counters.late, Ordering::Relaxed);
        self.lost.store(counters.lost, Ordering::Relaxed);
        self.resync.store(counters.resync, Ordering::Relaxed);
    }

    /// Reads the counters.
    pub(crate) fn load(&self) -> PingStats {
        PingStats {
            good: self.good.load(Ordering::Relaxed),
            late: self.late.load(Ordering::Relaxed),
            lost: self.lost.load(Ordering::Relaxed),
            resync: self.resync.load(Ordering::Relaxed),
        }
    }
}

/// What a TCP `Ping` reports about the connection: the crypt counters of the connection and the round-trip
/// statistics of both transports. Keep-alive and barrier pings alike carry it, since Murmur stores what a ping
/// reports for the user's statistics.
#[derive(Debug, Clone)]
pub(crate) struct PingSource {
    crypt: Arc<CryptCounters>,
    stats: Arc<StatsAtomics>,
}

impl PingSource {
    pub(crate) fn new(crypt: Arc<CryptCounters>, stats: Arc<StatsAtomics>) -> Self {
        Self { crypt, stats }
    }

    /// The `Ping` message for `timestamp`.
    pub(crate) fn ping(&self, timestamp: u64) -> Ping {
        let crypt = self.crypt.load();
        let tcp = self.stats.tcp_rtt.load();
        let udp = self.stats.udp_rtt.load();
        let packets = |samples: u64| u32::try_from(samples).unwrap_or(u32::MAX);
        Ping {
            timestamp: Some(timestamp),
            good: Some(crypt.good),
            late: Some(crypt.late),
            lost: Some(crypt.lost),
            resync: Some(crypt.resync),
            udp_packets: Some(packets(udp.samples)),
            tcp_packets: Some(packets(tcp.samples)),
            udp_ping_avg: Some(udp.mean_ms),
            udp_ping_var: Some(udp.deviation_ms * udp.deviation_ms),
            tcp_ping_avg: Some(tcp.mean_ms),
            tcp_ping_var: Some(tcp.deviation_ms * tcp.deviation_ms),
        }
    }
}

/// The shared, lock-free counters behind [`BotStats`].
#[derive(Debug, Default)]
pub(crate) struct StatsAtomics {
    reconnects: AtomicU64,
    applied: AtomicU64,
    denied: AtomicU64,
    no_effect: AtomicU64,
    failed: AtomicU64,
    limiter_waits: AtomicU64,
    in_flight_high_water: AtomicU64,
    tcp_rtt: RttAtomics,
    udp_rtt: RttAtomics,
    voice_frames_sent: AtomicU64,
    voice_frames_dropped: AtomicU64,
    voice_underruns: AtomicU64,
    voice_packets_received: AtomicU64,
    voice_packets_dropped: AtomicU64,
    events_lagged: AtomicU64,
    blob_writes_dropped: AtomicU64,
    repaired_decodes: AtomicU64,
}

/// A round-trip summary in atomics; the `f32`s are stored as bits.
#[derive(Debug, Default)]
struct RttAtomics {
    samples: AtomicU64,
    mean_bits: AtomicU32,
    deviation_bits: AtomicU32,
}

impl RttAtomics {
    fn store(&self, summary: RttSummary) {
        self.samples.store(summary.samples, Ordering::Relaxed);
        self.mean_bits.store(summary.mean_ms.to_bits(), Ordering::Relaxed);
        self.deviation_bits
            .store(summary.deviation_ms.to_bits(), Ordering::Relaxed);
    }

    fn load(&self) -> RttSummary {
        RttSummary {
            samples: self.samples.load(Ordering::Relaxed),
            mean_ms: f32::from_bits(self.mean_bits.load(Ordering::Relaxed)),
            deviation_ms: f32::from_bits(self.deviation_bits.load(Ordering::Relaxed)),
        }
    }
}

impl StatsAtomics {
    pub(crate) fn add_reconnect(&self) {
        self.reconnects.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_outcome(&self, kind: OutcomeKind) {
        let counter = match kind {
            OutcomeKind::Applied => &self.applied,
            OutcomeKind::Denied => &self.denied,
            OutcomeKind::NoEffect => &self.no_effect,
            OutcomeKind::Failed => &self.failed,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn add_limiter_wait(&self) {
        self.limiter_waits.fetch_add(1, Ordering::Relaxed);
    }

    /// Records that `in_flight` commands are in flight; keeps the largest value.
    pub(crate) fn observe_in_flight(&self, in_flight: usize) {
        let value = u64::try_from(in_flight).unwrap_or(u64::MAX);
        self.in_flight_high_water.fetch_max(value, Ordering::Relaxed);
    }

    /// Publishes the TCP round-trip statistics of their single owner.
    pub(crate) fn set_tcp_rtt(&self, rtt: &Welford) {
        self.tcp_rtt.store(rtt.summary());
    }

    /// Publishes the UDP round-trip statistics of their single owner, the voice task.
    pub(crate) fn set_udp_rtt(&self, rtt: &Welford) {
        self.udp_rtt.store(rtt.summary());
    }

    pub(crate) fn add_voice_frames_sent(&self, frames: u64) {
        self.voice_frames_sent.fetch_add(frames, Ordering::Relaxed);
    }

    pub(crate) fn add_voice_frames_dropped(&self, frames: u64) {
        self.voice_frames_dropped.fetch_add(frames, Ordering::Relaxed);
    }

    pub(crate) fn add_voice_underrun(&self) {
        self.voice_underruns.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn add_voice_packet_received(&self) {
        self.voice_packets_received.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn add_voice_packet_dropped(&self) {
        self.voice_packets_dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn add_events_lagged(&self, events: u64) {
        self.events_lagged.fetch_add(events, Ordering::Relaxed);
    }

    pub(crate) fn add_blob_write_dropped(&self) {
        self.blob_writes_dropped.fetch_add(1, Ordering::Relaxed);
    }

    /// Counts `messages` more repaired decodes.
    pub(crate) fn add_repaired_decodes(&self, messages: u64) {
        self.repaired_decodes.fetch_add(messages, Ordering::Relaxed);
    }

    /// Reads every counter.
    pub(crate) fn snapshot(&self) -> BotStats {
        BotStats {
            reconnects: self.reconnects.load(Ordering::Relaxed),
            commands: OutcomeCounts {
                applied: self.applied.load(Ordering::Relaxed),
                denied: self.denied.load(Ordering::Relaxed),
                no_effect: self.no_effect.load(Ordering::Relaxed),
                failed: self.failed.load(Ordering::Relaxed),
            },
            limiter_waits: self.limiter_waits.load(Ordering::Relaxed),
            in_flight_high_water: self.in_flight_high_water.load(Ordering::Relaxed),
            tcp_rtt: self.tcp_rtt.load(),
            udp_rtt: self.udp_rtt.load(),
            voice_frames_sent: self.voice_frames_sent.load(Ordering::Relaxed),
            voice_frames_dropped: self.voice_frames_dropped.load(Ordering::Relaxed),
            voice_underruns: self.voice_underruns.load(Ordering::Relaxed),
            voice_packets_received: self.voice_packets_received.load(Ordering::Relaxed),
            voice_packets_dropped: self.voice_packets_dropped.load(Ordering::Relaxed),
            events_lagged: self.events_lagged.load(Ordering::Relaxed),
            blob_writes_dropped: self.blob_writes_dropped.load(Ordering::Relaxed),
            repaired_decodes: self.repaired_decodes.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn welford_matches_the_direct_formulas() {
        let samples = [10.0, 12.0, 23.0, 23.0, 16.0, 23.0, 21.0, 16.0];
        let mut w = Welford::default();
        for s in samples {
            w.push(s);
        }
        let mean = samples.iter().sum::<f64>() / 8.0;
        let variance = samples.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / 8.0;
        assert_eq!(w.count(), 8);
        assert!(close(w.mean(), mean));
        assert!(close(w.variance(), variance));
        assert!(close(w.deviation(), variance.sqrt()));
    }

    #[test]
    fn welford_edge_cases() {
        let mut w = Welford::default();
        assert_eq!(w.count(), 0);
        assert!(w.mean().abs() < f64::EPSILON && w.variance().abs() < f64::EPSILON);
        w.push(5.0);
        assert!(close(w.mean(), 5.0));
        assert!(w.variance().abs() < f64::EPSILON, "one sample has no spread");
        w.push(f64::NAN);
        w.push(f64::INFINITY);
        assert_eq!(w.count(), 1, "non-finite samples are ignored");
        for _ in 0..1000 {
            w.push(5.0);
        }
        assert!(close(w.variance(), 0.0));
    }

    #[test]
    fn welford_is_stable_for_large_offsets() {
        let mut w = Welford::default();
        for s in [1e9 + 4.0, 1e9 + 7.0, 1e9 + 13.0, 1e9 + 16.0] {
            w.push(s);
        }
        assert!((w.variance() - 22.5).abs() < 1e-3, "variance {}", w.variance());
    }

    #[test]
    fn counters_start_at_zero_and_accumulate() {
        let stats = StatsAtomics::default();
        assert_eq!(stats.snapshot(), BotStats::default());
        stats.add_reconnect();
        stats.add_reconnect();
        stats.count_outcome(OutcomeKind::Applied);
        stats.count_outcome(OutcomeKind::Denied);
        stats.count_outcome(OutcomeKind::NoEffect);
        stats.count_outcome(OutcomeKind::Failed);
        stats.count_outcome(OutcomeKind::Failed);
        stats.add_limiter_wait();
        stats.add_voice_frames_sent(50);
        stats.add_voice_frames_dropped(3);
        stats.add_voice_underrun();
        stats.add_voice_packet_received();
        stats.add_voice_packet_received();
        stats.add_voice_packet_dropped();
        stats.add_events_lagged(7);
        stats.add_events_lagged(1);
        stats.add_blob_write_dropped();
        let snapshot = stats.snapshot();
        assert_eq!(snapshot.reconnects, 2);
        assert_eq!(
            snapshot.commands,
            OutcomeCounts {
                applied: 1,
                denied: 1,
                no_effect: 1,
                failed: 2
            }
        );
        assert_eq!(snapshot.limiter_waits, 1);
        assert_eq!(
            (
                snapshot.voice_frames_sent,
                snapshot.voice_frames_dropped,
                snapshot.voice_underruns
            ),
            (50, 3, 1)
        );
        assert_eq!(
            (snapshot.voice_packets_received, snapshot.voice_packets_dropped),
            (2, 1)
        );
        assert_eq!(snapshot.events_lagged, 8);
        assert_eq!(snapshot.blob_writes_dropped, 1);
    }

    #[test]
    fn in_flight_keeps_the_high_water_mark() {
        let stats = StatsAtomics::default();
        for n in [1, 5, 3, 0, 4] {
            stats.observe_in_flight(n);
        }
        assert_eq!(stats.snapshot().in_flight_high_water, 5);
    }

    #[test]
    fn rtt_is_published_as_a_summary() {
        let stats = StatsAtomics::default();
        let mut tcp = Welford::default();
        for s in [40.0, 60.0] {
            tcp.push(s);
        }
        stats.set_tcp_rtt(&tcp);
        let snapshot = stats.snapshot();
        assert_eq!(snapshot.tcp_rtt.samples, 2);
        assert!((snapshot.tcp_rtt.mean_ms - 50.0).abs() < 1e-4);
        assert!((snapshot.tcp_rtt.deviation_ms - 10.0).abs() < 1e-4);
        assert_eq!(snapshot.udp_rtt, RttSummary::default());
    }

    #[test]
    fn counters_are_exact_under_concurrent_updates() {
        let stats = Arc::new(StatsAtomics::default());
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let stats = Arc::clone(&stats);
                std::thread::spawn(move || {
                    for _ in 0..1000 {
                        stats.add_voice_frames_sent(1);
                        stats.observe_in_flight(7);
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let snapshot = stats.snapshot();
        assert_eq!(snapshot.voice_frames_sent, 4000);
        assert_eq!(snapshot.in_flight_high_water, 7);
    }
}
