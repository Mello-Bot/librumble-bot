//! The source task of a playback: reads PCM from the caller's reader, one frame at a time.
//!
//! A pool of [`POOL_FRAMES`] buffers circulates between the source task and the voice task through two bounded
//! channels: the source takes an empty buffer, fills it with one frame and sends it as [`SourceItem::Frame`]; the
//! voice task encodes it and hands the buffer back. Nothing is allocated per frame. The only await of the source
//! task besides the two channels is the read, which is cancel-safe, so aborting the task is harmless.

use std::io;
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// The reader of a playback: signed 16-bit little-endian PCM at 48 kHz, interleaved as the configuration's channels.
pub(crate) type PcmSource = Box<dyn AsyncRead + Send + Unpin>;

/// Samples per channel in a frame of 20 ms.
pub(crate) const FRAME_SAMPLES: usize = 960;

/// Frames in the pool: 160 ms of audio buffered between the source and the voice task.
pub(crate) const POOL_FRAMES: usize = 8;

/// What the source task hands to the voice task.
#[derive(Debug)]
pub(crate) enum SourceItem {
    /// One frame of `FRAME_SAMPLES × channels` samples.
    Frame(Vec<i16>),
    /// The source ended, cleanly (`None`) or with an error. Nothing follows.
    End(Option<Arc<io::Error>>),
}

/// The voice task's ends of a running source.
#[derive(Debug)]
pub(crate) struct Source {
    /// Frames and the end, in order.
    pub(crate) filled: mpsc::Receiver<SourceItem>,
    /// Returns a buffer to the pool.
    pub(crate) recycle: mpsc::Sender<Vec<i16>>,
    /// Aborts the task when the playback ends.
    pub(crate) _task: AbortOnDrop,
}

/// Aborts the task it holds when dropped.
#[derive(Debug)]
pub(crate) struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Starts the source task for `reader`, with frames of `channels` interleaved channels.
pub(crate) fn spawn(reader: PcmSource, channels: usize) -> Source {
    let samples = FRAME_SAMPLES * channels;
    let (filled_tx, filled) = mpsc::channel(POOL_FRAMES + 1);
    let (recycle, recycle_rx) = mpsc::channel(POOL_FRAMES);
    for _ in 0..POOL_FRAMES {
        // The channel has room for every buffer of the pool.
        let _ = recycle.try_send(vec![0; samples]);
    }
    let task = AbortOnDrop(tokio::spawn(run(reader, samples, filled_tx, recycle_rx)));
    Source {
        filled,
        recycle,
        _task: task,
    }
}

/// How a read of one frame ended.
enum Read {
    /// The buffer holds a whole frame.
    Full,
    /// The source ended after this many bytes of a frame, which the caller pads.
    Partial(usize),
    /// The source ended on a frame boundary.
    Ended,
    Failed(io::Error),
}

async fn read_frame(reader: &mut PcmSource, scratch: &mut [u8]) -> Read {
    let mut filled = 0;
    while filled < scratch.len() {
        match reader.read(&mut scratch[filled..]).await {
            Ok(0) => {
                return if filled == 0 {
                    Read::Ended
                } else {
                    Read::Partial(filled)
                };
            }
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Read::Failed(error),
        }
    }
    Read::Full
}

/// Decodes little-endian bytes into `samples`; bytes missing at the end (a partial frame) become silence.
fn fill(samples: &mut [i16], bytes: &[u8]) {
    let mut pairs = bytes.chunks_exact(2);
    for (sample, pair) in samples.iter_mut().zip(&mut pairs) {
        *sample = i16::from_le_bytes([pair[0], pair[1]]);
    }
    // A trailing odd byte is half a sample and is dropped.
    let decoded = (bytes.len() / 2).min(samples.len());
    samples[decoded..].fill(0);
}

async fn run(
    mut reader: PcmSource,
    samples: usize,
    filled: mpsc::Sender<SourceItem>,
    mut empty: mpsc::Receiver<Vec<i16>>,
) {
    let mut scratch = vec![0_u8; samples * 2];
    loop {
        // The voice task hands buffers back; a closed channel means the playback is over.
        let Some(mut buffer) = empty.recv().await else {
            return;
        };
        let end = match read_frame(&mut reader, &mut scratch).await {
            Read::Full => {
                fill(&mut buffer, &scratch);
                if filled.send(SourceItem::Frame(buffer)).await.is_err() {
                    return;
                }
                continue;
            }
            Read::Partial(bytes) => {
                fill(&mut buffer, &scratch[..bytes]);
                if filled.send(SourceItem::Frame(buffer)).await.is_err() {
                    return;
                }
                None
            }
            Read::Ended => None,
            Read::Failed(error) => Some(Arc::new(error)),
        };
        // The voice task may already be gone.
        let _ = filled.send(SourceItem::End(end)).await;
        return;
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use tokio::io::ReadBuf;

    use super::*;

    fn pcm(frames: usize, extra_bytes: usize, channels: usize) -> Vec<u8> {
        let samples = frames * FRAME_SAMPLES * channels;
        let mut bytes: Vec<u8> = (0..samples)
            .flat_map(|i| i16::try_from(i % 20_000).unwrap_or(0).to_le_bytes())
            .collect();
        bytes.extend(std::iter::repeat_n(0x11, extra_bytes));
        bytes
    }

    async fn drain(source: &mut Source) -> (Vec<Vec<i16>>, Option<Option<String>>) {
        let mut frames = Vec::new();
        loop {
            match source.filled.recv().await {
                Some(SourceItem::Frame(frame)) => {
                    frames.push(frame.clone());
                    // The voice task gives the buffer back.
                    // The task has ended once it has sent the end, so a late buffer has nowhere to go.
                    let _ = source.recycle.send(frame).await;
                }
                Some(SourceItem::End(error)) => return (frames, Some(error.map(|e| e.to_string()))),
                None => return (frames, None),
            }
        }
    }

    #[tokio::test]
    async fn whole_frames_are_read_in_order_then_the_end() {
        let bytes = pcm(3, 0, 1);
        let mut source = spawn(Box::new(Cursor::new(bytes.clone())), 1);
        let (frames, end) = drain(&mut source).await;
        assert_eq!(frames.len(), 3);
        assert_eq!(end, Some(None));
        assert!(frames.iter().all(|frame| frame.len() == FRAME_SAMPLES));
        assert_eq!(frames[1][0], i16::try_from((FRAME_SAMPLES) % 20_000).unwrap());
    }

    #[tokio::test]
    async fn a_partial_last_frame_is_padded_with_silence() {
        // 1.5 frames of mono audio: 960 samples plus 480 samples (960 bytes).
        let bytes = pcm(1, FRAME_SAMPLES, 1);
        let mut source = spawn(Box::new(Cursor::new(bytes)), 1);
        let (frames, end) = drain(&mut source).await;
        assert_eq!(frames.len(), 2);
        assert_eq!(end, Some(None));
        // 0x1111 for the 480 samples that were read, zeros for the rest.
        assert!(frames[1][..480].iter().all(|&s| s == 0x1111));
        assert!(frames[1][480..].iter().all(|&s| s == 0));
    }

    #[tokio::test]
    async fn an_odd_trailing_byte_is_dropped() {
        let bytes = pcm(1, 3, 1);
        let mut source = spawn(Box::new(Cursor::new(bytes)), 1);
        let (frames, _) = drain(&mut source).await;
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1][0], 0x1111, "one whole sample of the three bytes");
        assert_eq!(frames[1][1], 0, "the half sample is not read");
    }

    #[tokio::test]
    async fn stereo_frames_hold_both_channels() {
        let bytes = pcm(2, 0, 2);
        let mut source = spawn(Box::new(Cursor::new(bytes)), 2);
        let (frames, end) = drain(&mut source).await;
        assert_eq!((frames.len(), end), (2, Some(None)));
        assert!(frames.iter().all(|frame| frame.len() == FRAME_SAMPLES * 2));
    }

    #[tokio::test]
    async fn an_empty_source_ends_without_a_frame() {
        let mut source = spawn(Box::new(Cursor::new(Vec::new())), 1);
        let (frames, end) = drain(&mut source).await;
        assert!(frames.is_empty());
        assert_eq!(end, Some(None));
    }

    /// Yields `data`, then fails.
    struct Failing {
        data: Cursor<Vec<u8>>,
    }

    impl AsyncRead for Failing {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            let before = buf.filled().len();
            let result = Pin::new(&mut self.data).poll_read(cx, buf);
            if matches!(result, Poll::Ready(Ok(()))) && buf.filled().len() == before {
                return Poll::Ready(Err(io::Error::other("the pipe broke")));
            }
            result
        }
    }

    #[tokio::test]
    async fn a_read_error_follows_the_frames_that_were_read() {
        let reader = Failing {
            data: Cursor::new(pcm(2, 100, 1)),
        };
        let mut source = spawn(Box::new(reader), 1);
        let (frames, end) = drain(&mut source).await;
        assert_eq!(frames.len(), 2, "the partial frame at the failure is not played");
        assert_eq!(end, Some(Some("the pipe broke".to_owned())));
    }

    #[tokio::test]
    async fn the_source_stops_when_the_pool_is_not_refilled() {
        // 20 frames available, but nothing is recycled: only the pool's frames are read.
        let mut source = spawn(Box::new(Cursor::new(pcm(20, 0, 1))), 1);
        let mut frames = 0;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        while let Ok(item) = source.filled.try_recv() {
            assert!(matches!(item, SourceItem::Frame(_)));
            frames += 1;
        }
        assert_eq!(frames, POOL_FRAMES, "a source never runs ahead of its pool");
    }

    #[tokio::test]
    async fn dropping_the_source_ends_the_task() {
        let source = spawn(Box::new(Cursor::new(pcm(20, 0, 1))), 1);
        let Source {
            filled,
            recycle,
            _task: task,
        } = source;
        drop(task);
        // The task is aborted, so the sender of the filled channel is gone and the receiver ends.
        let mut filled = filled;
        while filled.recv().await.is_some() {}
        drop(recycle);
    }
}
