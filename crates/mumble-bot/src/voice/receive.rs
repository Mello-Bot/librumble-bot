//! Raw voice receive: the Opus packets other users send, forwarded without decoding.
//!
//! With [`VoiceReceive::Raw`](crate::config::VoiceReceive::Raw) the voice task hands every audio packet it parses,
//! from a UDP datagram or from the TCP tunnel, to a [`RawSink`]. The sink forwards the packets of sessions that the
//! published state snapshot knows and drops the rest: a session the cache has never heard of is not a user the
//! consumer can name. Packets travel on a bounded queue; a packet that finds it full is dropped and counted
//! ([`BotStats::voice_packets_dropped`](crate::stats::BotStats::voice_packets_dropped)), so a consumer that does not
//! read never holds memory or delays the voice task.
//!
//! The consumer reads [`VoicePackets`], which [`Bot::voice_packets`](crate::bot::Bot::voice_packets) hands out once.
//! The queue belongs to the bot, not to a connection: it keeps working across reconnects.
//!
//! The only allocation per packet is the [`Bytes`] of a delivered [`VoicePacket`], which the consumer owns: the Opus
//! bytes are borrowed from the datagram or tunnel packet, copied once the sender is known, and the queue's slots
//! exist from the start. A packet that is not delivered costs no allocation.

use std::fmt;
use std::sync::Arc;

use bytes::Bytes;
#[cfg(test)]
use mumble_client::voice::RawVoiceEvent;
use mumble_client::voice::RawVoiceEventRef;
use tokio::sync::{mpsc, watch};

use crate::ids::SessionId;
use crate::state::ServerState;
use crate::stats::StatsAtomics;

/// One Opus packet of another user, as the server relayed it.
///
/// The audio is user content: `Debug` prints its length, never the bytes.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct VoicePacket {
    /// The speaker's session, the number the state cache and the server use.
    pub sender: SessionId,
    /// The sequence number of the frame, which grows by two for each 20 ms frame of a talk spurt.
    pub frame_number: u64,
    /// One Opus packet, exactly as received.
    pub opus: Bytes,
    /// Whether this packet ends the talk spurt.
    pub is_terminator: bool,
    /// The context the audio was sent in: 0 normal speech, 1 shout, 2 whisper, 3 channel listener.
    pub context: u32,
    /// How loud the server asks to play it, a factor that is finite and above zero: 1.0 for unchanged. Not applied to
    /// `opus`, and without a ceiling.
    pub volume_adjustment: f32,
}

impl fmt::Debug for VoicePacket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoicePacket")
            .field("sender", &self.sender)
            .field("frame_number", &self.frame_number)
            .field("opus", &crate::redact::Len(self.opus.len()))
            .field("is_terminator", &self.is_terminator)
            .field("context", &self.context)
            .field("volume_adjustment", &self.volume_adjustment)
            .finish()
    }
}

/// The receiving end of the raw voice queue of a bot.
#[derive(Debug)]
pub struct VoicePackets {
    packets: mpsc::Receiver<VoicePacket>,
}

impl VoicePackets {
    /// The next packet; `None` once the bot has stopped and the queue is empty.
    pub async fn recv(&mut self) -> Option<VoicePacket> {
        self.packets.recv().await
    }

    /// The next packet if one is queued; `None` when the queue is empty (or the bot has stopped and it is drained).
    pub fn try_recv(&mut self) -> Option<VoicePacket> {
        self.packets.try_recv().ok()
    }
}

/// A queue of `capacity` packets: the sender goes to the actor, the receiver to the consumer.
pub(crate) fn channel(capacity: usize) -> (mpsc::Sender<VoicePacket>, VoicePackets) {
    let (sender, packets) = mpsc::channel(capacity);
    (sender, VoicePackets { packets })
}

/// What happened to an event offered to the sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// The packet is on the queue.
    Queued,
    /// The event is not audio.
    NotAudio,
    /// The sender is not in the state cache.
    UnknownSender,
    /// The queue was full: the packet is dropped and counted.
    Dropped,
    /// The consumer dropped [`VoicePackets`]: nobody wants the packet.
    NoConsumer,
}

/// Where the voice task puts the audio it receives; one per connection, over the queue of the bot.
#[derive(Debug, Clone)]
pub(crate) struct RawSink {
    packets: mpsc::Sender<VoicePacket>,
    /// The snapshots the actor publishes, which say which sessions exist.
    snapshots: watch::Receiver<Arc<ServerState>>,
    counters: Arc<StatsAtomics>,
}

impl RawSink {
    pub(crate) fn new(
        packets: mpsc::Sender<VoicePacket>,
        snapshots: watch::Receiver<Arc<ServerState>>,
        counters: Arc<StatsAtomics>,
    ) -> Self {
        Self {
            packets,
            snapshots,
            counters,
        }
    }

    /// The capacity of the queue, which sizes the queue that carries tunnelled packets to the voice task.
    pub(crate) fn capacity(&self) -> usize {
        self.packets.max_capacity()
    }

    /// Whether [`RawSink::deliver_ref`] would take the plaintext tunnel `packet` into account: it is audio whose sender
    /// is in the published snapshot. Reads the sender from the wire format without decoding or allocating.
    pub(crate) fn would_count(&self, packet: &[u8]) -> bool {
        peek_sender_session(packet).is_some_and(|sender| self.snapshots.borrow().user(SessionId(sender)).is_some())
    }

    /// Forwards an audio packet of a known session to the consumer.
    ///
    /// The sender is checked against the latest published snapshot, so a user whose arrival the actor has not
    /// published yet is not known; the first packet of a talk spurt that races its `UserJoined` is lost.
    /// The payload is copied into the packet's [`Bytes`] only once the sender is known, so a packet nobody asked for
    /// costs nothing.
    pub(crate) fn deliver_ref(&self, event: RawVoiceEventRef<'_>) -> Delivery {
        let RawVoiceEventRef::Audio {
            sender_session,
            frame_number,
            context,
            volume_adjustment,
            opus_data,
            is_terminator,
        } = event
        else {
            return Delivery::NotAudio;
        };
        let sender = SessionId(sender_session);
        // The borrow is a read lock held for the lookup only.
        if self.snapshots.borrow().user(sender).is_none() {
            return Delivery::UnknownSender;
        }
        // The room is taken before the payload is copied, so a packet that finds no room costs no allocation.
        let permit = match self.packets.try_reserve() {
            Ok(permit) => permit,
            Err(mpsc::error::TrySendError::Full(())) => {
                self.counters.add_voice_packet_dropped();
                return Delivery::Dropped;
            }
            Err(mpsc::error::TrySendError::Closed(())) => return Delivery::NoConsumer,
        };
        permit.send(VoicePacket {
            sender,
            frame_number,
            opus: Bytes::copy_from_slice(opus_data),
            is_terminator,
            context,
            volume_adjustment,
        });
        self.counters.add_voice_packet_received();
        Delivery::Queued
    }

    /// [`RawSink::deliver_ref`] for an owned event, which the unit tests build.
    #[cfg(test)]
    pub(crate) fn deliver(&self, event: &RawVoiceEvent) -> Delivery {
        self.deliver_ref(match event {
            RawVoiceEvent::Audio {
                sender_session,
                frame_number,
                context,
                volume_adjustment,
                opus_data,
                is_terminator,
            } => RawVoiceEventRef::Audio {
                sender_session: *sender_session,
                frame_number: *frame_number,
                context: *context,
                volume_adjustment: *volume_adjustment,
                opus_data,
                is_terminator: *is_terminator,
            },
            RawVoiceEvent::Ping { timestamp } => RawVoiceEventRef::Ping { timestamp: *timestamp },
        })
    }
}

/// The type byte of an audio packet in the protobuf wire format.
const AUDIO_TYPE: u8 = 0;

/// The field number of `sender_session` in `Audio`.
const SENDER_SESSION_FIELD: u64 = 3;

/// Reads a protobuf varint from the start of `bytes`; returns it with the bytes after it.
fn varint(bytes: &[u8]) -> Option<(u64, &[u8])> {
    let mut value = 0_u64;
    for (index, &byte) in bytes.iter().enumerate().take(10) {
        value |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return Some((value, &bytes[index + 1..]));
        }
    }
    None
}

/// The `sender_session` of a plaintext protobuf-format audio packet, found by walking the fields; `None` for a packet
/// that is not audio, has no sender or is malformed. Allocates nothing.
fn peek_sender_session(packet: &[u8]) -> Option<u32> {
    let (&type_byte, mut rest) = packet.split_first()?;
    if type_byte != AUDIO_TYPE {
        return None;
    }
    while !rest.is_empty() {
        let (tag, after) = varint(rest)?;
        rest = after;
        match tag & 7 {
            0 => {
                let (value, after) = varint(rest)?;
                rest = after;
                if tag >> 3 == SENDER_SESSION_FIELD {
                    return u32::try_from(value).ok();
                }
            }
            1 => rest = rest.get(8..)?,
            2 => {
                let (len, after) = varint(rest)?;
                rest = after.get(usize::try_from(len).ok()?..)?;
            }
            5 => rest = rest.get(4..)?,
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use mumble_client::mumble_proto::tcp::UserState;

    use super::*;
    use crate::state::{StateLimits, StateMut};

    fn encoded(audio: &mumble_client::mumble_proto::udp::Audio) -> Vec<u8> {
        mumble_client::udp::encode(&mumble_client::udp::UdpMessage::Audio(audio.clone())).to_vec()
    }

    #[test]
    fn the_sender_is_peeked_from_the_wire_format() {
        use mumble_client::mumble_proto::udp::{Audio, audio::Header};
        for sender in [1_u32, 5, 127, 128, 300, 70_000, u32::MAX] {
            let packet = encoded(&Audio {
                header: Some(Header::Context(2)),
                sender_session: sender,
                frame_number: 123_456,
                opus_data: vec![9; 40],
                positional_data: vec![1.0, 2.0, 3.0],
                volume_adjustment: 0.5,
                is_terminator: true,
            });
            assert_eq!(peek_sender_session(&packet), Some(sender));
        }
        let no_sender = encoded(&Audio {
            opus_data: vec![1],
            ..Audio::default()
        });
        assert_eq!(
            peek_sender_session(&no_sender),
            None,
            "an unset sender is not a session"
        );
    }

    #[test]
    fn peeking_refuses_what_is_not_audio_or_is_cut_short() {
        use mumble_client::mumble_proto::udp::{Audio, Ping};
        use mumble_client::udp::{UdpMessage, encode};
        assert_eq!(peek_sender_session(&[]), None);
        assert_eq!(peek_sender_session(&encode(&UdpMessage::Ping(Ping::default()))), None);
        let packet = encoded(&Audio {
            sender_session: 300,
            opus_data: vec![1; 8],
            ..Audio::default()
        });
        // Every prefix either has the sender or is refused; none panics, and a cut inside the length-delimited
        // field is refused.
        for end in 0..packet.len() {
            let _ = peek_sender_session(&packet[..end]);
        }
        assert_eq!(peek_sender_session(&[0, 0x18]), None, "a varint without its value");
        assert_eq!(
            peek_sender_session(&[0, 0x2a, 0x7f, 1]),
            None,
            "a length beyond the packet"
        );
        assert_eq!(peek_sender_session(&[0, 0x1b]), None, "a group wire type");
        assert_eq!(
            peek_sender_session(&[0, 0x18, 0xff, 0xff, 0xff, 0xff, 0xff]),
            None,
            "an unterminated varint"
        );
    }

    fn audio(sender: u32, frame_number: u64) -> RawVoiceEvent {
        RawVoiceEvent::Audio {
            sender_session: sender,
            frame_number,
            context: 0,
            volume_adjustment: 1.0,
            opus_data: vec![7, 8, 9],
            is_terminator: false,
        }
    }

    /// A state that holds the given sessions.
    fn state_with(sessions: &[u32]) -> Arc<ServerState> {
        let mut state = StateMut::disconnected(StateLimits {
            max_users: 100,
            max_channels: 100,
        });
        for &session in sessions {
            let message = mumble_client::message::Message::UserState(UserState {
                session: Some(session),
                name: Some(format!("user{session}")),
                channel_id: Some(0),
                ..UserState::default()
            });
            state.apply(&message).unwrap();
        }
        Arc::new(state.snapshot(1))
    }

    fn sink(
        capacity: usize,
        sessions: &[u32],
    ) -> (
        RawSink,
        VoicePackets,
        watch::Sender<Arc<ServerState>>,
        Arc<StatsAtomics>,
    ) {
        let (sender, packets) = channel(capacity);
        let (state_tx, state_rx) = watch::channel(state_with(sessions));
        let stats = Arc::new(StatsAtomics::default());
        (
            RawSink::new(sender, state_rx, Arc::clone(&stats)),
            packets,
            state_tx,
            stats,
        )
    }

    #[test]
    fn raw_receive_only_for_known_sessions() {
        let (sink, mut packets, publisher, stats) = sink(8, &[5]);
        assert_eq!(sink.deliver(&audio(5, 0)), Delivery::Queued);
        assert_eq!(sink.deliver(&audio(6, 0)), Delivery::UnknownSender);
        let got = packets.try_recv().expect("the packet of the known session");
        assert_eq!(got.sender, SessionId(5));
        assert!(packets.try_recv().is_none(), "nothing of the unknown session");
        // A user that appears in a later snapshot is known from then on.
        publisher.send_replace(state_with(&[5, 6]));
        assert_eq!(sink.deliver(&audio(6, 2)), Delivery::Queued);
        // A user that leaves is unknown again.
        publisher.send_replace(state_with(&[6]));
        assert_eq!(sink.deliver(&audio(5, 4)), Delivery::UnknownSender);
        let counters = stats.snapshot();
        assert_eq!(
            (counters.voice_packets_received, counters.voice_packets_dropped),
            (2, 0),
            "an unknown sender is not a drop"
        );
    }

    #[test]
    fn a_full_queue_drops_and_counts_and_recovers_when_read() {
        let (sink, mut packets, _publisher, stats) = sink(2, &[5]);
        let outcomes: Vec<Delivery> = (0..5).map(|n| sink.deliver(&audio(5, n * 2))).collect();
        assert_eq!(
            outcomes,
            [
                Delivery::Queued,
                Delivery::Queued,
                Delivery::Dropped,
                Delivery::Dropped,
                Delivery::Dropped
            ]
        );
        let counters = stats.snapshot();
        assert_eq!(
            (counters.voice_packets_received, counters.voice_packets_dropped),
            (2, 3)
        );
        // The oldest packets are the ones kept, in order.
        assert_eq!(packets.try_recv().map(|p| p.frame_number), Some(0));
        assert_eq!(packets.try_recv().map(|p| p.frame_number), Some(2));
        assert!(packets.try_recv().is_none());
        assert_eq!(sink.deliver(&audio(5, 10)), Delivery::Queued, "room again once read");
    }

    #[test]
    fn the_packet_carries_what_the_server_relayed() {
        let (sink, mut packets, _publisher, _stats) = sink(4, &[5]);
        let event = RawVoiceEvent::Audio {
            sender_session: 5,
            frame_number: 42,
            context: 2,
            volume_adjustment: 0.5,
            opus_data: vec![1, 2, 3, 4],
            is_terminator: true,
        };
        assert_eq!(sink.deliver(&event), Delivery::Queued);
        let packet = packets.try_recv().unwrap();
        assert_eq!(packet.sender, SessionId(5));
        assert_eq!(packet.frame_number, 42);
        assert_eq!(packet.context, 2);
        assert!((packet.volume_adjustment - 0.5).abs() < f32::EPSILON);
        assert!(packet.is_terminator);
        assert_eq!(&packet.opus[..], &[1, 2, 3, 4]);
    }

    #[test]
    fn pings_are_not_packets() {
        let (sink, mut packets, _publisher, stats) = sink(4, &[5]);
        assert_eq!(sink.deliver(&RawVoiceEvent::Ping { timestamp: 1 }), Delivery::NotAudio);
        assert!(packets.try_recv().is_none());
        assert_eq!(stats.snapshot().voice_packets_received, 0);
    }

    #[test]
    fn a_consumer_that_is_gone_is_not_an_error_or_a_drop() {
        let (sink, packets, _publisher, stats) = sink(4, &[5]);
        drop(packets);
        assert_eq!(sink.deliver(&audio(5, 0)), Delivery::NoConsumer);
        let counters = stats.snapshot();
        assert_eq!(
            (counters.voice_packets_received, counters.voice_packets_dropped),
            (0, 0)
        );
    }

    #[test]
    fn debug_shows_the_length_of_the_audio_not_its_bytes() {
        let packet = VoicePacket {
            sender: SessionId(5),
            frame_number: 0,
            opus: Bytes::from_static(&[0xAB, 0xCD, 0xEF, 0x12]),
            is_terminator: false,
            context: 0,
            volume_adjustment: 1.0,
        };
        let text = format!("{packet:?} {packet:#?}");
        assert!(text.contains("<4 bytes>"), "{text}");
        for leaked in ["171", "205", "239", "AB", "ab"] {
            assert!(!text.contains(leaked), "the audio leaks as {leaked}: {text}");
        }
    }
}
