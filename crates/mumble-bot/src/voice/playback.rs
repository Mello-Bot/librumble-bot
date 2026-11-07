//! The handle of a running playback and the state it shares with the voice task.
//!
//! [`Bot::play`](crate::bot::Bot::play) returns a [`Playback`]. The voice task owns the other end: it reads the
//! gain and the stop request from [`PlaybackShared`], counts the frames it sends there, and publishes how the
//! playback ended through a watch channel. Dropping the handle does not stop the playback.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::{Notify, watch};

use super::Gain;
use super::pacer::FRAME;

/// Why a playback ended.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum PlaybackEnd {
    /// The source reached its end; its last frame was padded with silence and a terminator followed.
    SourceEnded,
    /// The source failed, or the encoder refused a frame: nothing more can be played.
    SourceError(Arc<io::Error>),
    /// [`Playback::stop`] was called; a terminator was sent.
    Stopped,
    /// A later [`Bot::play`](crate::bot::Bot::play) took over.
    Replaced,
    /// The connection ended before the playback did.
    Disconnected,
    /// The bandwidth the server allows (or the one set with [`Bot::set_bandwidth`](crate::bot::Bot::set_bandwidth))
    /// dropped below what the lowest Opus bitrate needs.
    BandwidthTooLow,
    /// The bot was shut down; a terminator was sent.
    Shutdown,
}

/// What the handle and the voice task share.
#[derive(Debug)]
pub(crate) struct PlaybackShared {
    /// The gain as `f32` bits.
    gain: AtomicU32,
    frames_sent: AtomicU64,
    /// Wakes the voice task for a stop; a permit is kept when the task is not waiting yet.
    wake: Notify,
}

impl PlaybackShared {
    pub(crate) fn new(gain: Gain) -> Self {
        Self {
            gain: AtomicU32::new(gain.get().to_bits()),
            frames_sent: AtomicU64::new(0),
            wake: Notify::new(),
        }
    }

    /// The gain to apply to the next frame.
    pub(crate) fn gain(&self) -> Gain {
        // The bits only ever come from a valid gain; a corrupt value would be read as silence.
        Gain::new(f32::from_bits(self.gain.load(Ordering::Relaxed))).unwrap_or(Gain::SILENT)
    }

    pub(crate) fn add_frame_sent(&self) {
        self.frames_sent.fetch_add(1, Ordering::Relaxed);
    }

    /// Resolves once a stop was requested since the last time this future completed.
    pub(crate) async fn stop_signal(&self) {
        self.wake.notified().await;
    }
}

/// A playback in progress.
///
/// The handle controls the playback (gain, stop) and reports how far it is and how it ended. Dropping it leaves the
/// playback running to its end; keep it to stop or follow the playback later.
#[derive(Debug)]
pub struct Playback {
    shared: Arc<PlaybackShared>,
    end: watch::Receiver<Option<PlaybackEnd>>,
}

impl Playback {
    pub(crate) fn new(shared: Arc<PlaybackShared>, end: watch::Receiver<Option<PlaybackEnd>>) -> Self {
        Self { shared, end }
    }

    /// Ends the playback: a terminator frame follows the last frame, then [`Playback::finished`] resolves with
    /// [`PlaybackEnd::Stopped`]. Does nothing when the playback has already ended.
    pub fn stop(&self) {
        self.shared.wake.notify_one();
    }

    /// Sets the gain applied to the frames that have not been encoded yet.
    pub fn set_gain(&self, gain: Gain) {
        self.shared.gain.store(gain.get().to_bits(), Ordering::Relaxed);
    }

    /// The frames of 20 ms sent to the server so far. A frame the writer could not take is counted in
    /// [`BotStats::voice_frames_dropped`](crate::stats::BotStats::voice_frames_dropped) instead; terminators are not
    /// counted.
    pub fn frames_sent(&self) -> u64 {
        self.shared.frames_sent.load(Ordering::Relaxed)
    }

    /// How much audio has been sent: [`Playback::frames_sent`] times 20 ms.
    pub fn position(&self) -> Duration {
        FRAME.saturating_mul(u32::try_from(self.frames_sent()).unwrap_or(u32::MAX))
    }

    /// Waits until the playback has ended and says how. Resolves at once when it already has.
    pub async fn finished(&mut self) -> PlaybackEnd {
        let ended = self.end.wait_for(Option::is_some).await;
        // A sender that is gone without a value cannot happen (its guard publishes `Disconnected`); the match keeps
        // the function total.
        match ended {
            Ok(end) => end.clone().unwrap_or(PlaybackEnd::Disconnected),
            Err(_) => PlaybackEnd::Disconnected,
        }
    }
}

/// The voice task's end of the playback's result.
///
/// Publishes the end exactly once. A guard that is dropped without an end (the voice task was aborted with its
/// connection) publishes [`PlaybackEnd::Disconnected`], so a waiting [`Playback::finished`] never hangs.
#[derive(Debug)]
pub(crate) struct EndGuard {
    tx: watch::Sender<Option<PlaybackEnd>>,
}

impl EndGuard {
    pub(crate) fn new(tx: watch::Sender<Option<PlaybackEnd>>) -> Self {
        Self { tx }
    }

    /// Publishes `end` unless an end was published already.
    pub(crate) fn finish(&self, end: PlaybackEnd) {
        self.tx.send_if_modified(|current| {
            if current.is_some() {
                return false;
            }
            *current = Some(end);
            true
        });
    }
}

impl Drop for EndGuard {
    fn drop(&mut self) {
        self.finish(PlaybackEnd::Disconnected);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;

    fn pair(gain: Gain) -> (Playback, Arc<PlaybackShared>, EndGuard) {
        let shared = Arc::new(PlaybackShared::new(gain));
        let (tx, rx) = watch::channel(None);
        (Playback::new(Arc::clone(&shared), rx), shared, EndGuard::new(tx))
    }

    #[test]
    fn gain_round_trips_through_the_handle() {
        let (playback, shared, _guard) = pair(Gain::UNITY);
        assert_eq!(shared.gain(), Gain::UNITY);
        playback.set_gain(Gain::new(0.25).unwrap());
        assert!((shared.gain().get() - 0.25).abs() < f32::EPSILON);
        playback.set_gain(Gain::SILENT);
        assert_eq!(shared.gain(), Gain::SILENT);
    }

    #[test]
    fn position_is_twenty_milliseconds_per_frame() {
        let (playback, shared, _guard) = pair(Gain::UNITY);
        assert_eq!((playback.frames_sent(), playback.position()), (0, Duration::ZERO));
        for _ in 0..150 {
            shared.add_frame_sent();
        }
        assert_eq!(playback.frames_sent(), 150);
        assert_eq!(playback.position(), Duration::from_secs(3));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_before_the_task_waits_is_not_lost() {
        let (playback, shared, _guard) = pair(Gain::UNITY);
        playback.stop();
        timeout(Duration::from_secs(1), shared.stop_signal())
            .await
            .expect("the stored permit wakes the task");
    }

    #[tokio::test(start_paused = true)]
    async fn finished_reports_the_first_end_only() {
        let (mut playback, _shared, guard) = pair(Gain::UNITY);
        guard.finish(PlaybackEnd::SourceEnded);
        guard.finish(PlaybackEnd::Stopped);
        assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
        // Asking again gives the same answer.
        assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_guard_means_disconnected() {
        let (mut playback, _shared, guard) = pair(Gain::UNITY);
        drop(guard);
        assert!(matches!(playback.finished().await, PlaybackEnd::Disconnected));
    }

    #[tokio::test(start_paused = true)]
    async fn finished_waits_for_the_end() {
        let (mut playback, _shared, guard) = pair(Gain::UNITY);
        let waiting = tokio::spawn(async move { playback.finished().await });
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!waiting.is_finished());
        guard.finish(PlaybackEnd::BandwidthTooLow);
        assert!(matches!(waiting.await.unwrap(), PlaybackEnd::BandwidthTooLow));
    }
}
