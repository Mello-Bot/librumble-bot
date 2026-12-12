//! The reader task: decodes the server's messages and queues them for the actor.
use std::num::NonZeroU32;
use std::sync::Arc;

use mumble_client::connection::{ConnectionReader, Event};
use mumble_client::message::{Message, MessageError};
use mumble_client::tcp::{FrameLimit, PROTOCOL_MAX_PAYLOAD_LEN};
use tokio::io::AsyncRead;
use tokio::sync::mpsc;

use super::inbound::{ByteBudget, Inbound, weight};
use crate::error::ProtocolError;
use crate::stats::StatsAtomics;

/// Headroom above the largest image message, for the rest of the message.
const FRAME_HEADROOM: u64 = 64 * 1024;

/// Why the reader ended.
#[derive(Debug, Clone)]
pub(crate) enum ReaderEnd {
    /// The transport ended: a clean EOF, an EOF inside a frame, or a TLS close without `close_notify`.
    Closed,
    /// A transport error.
    Io(Arc<std::io::Error>),
    /// A frame above the limit or a payload that cannot be decoded; the server is broken.
    Protocol(ProtocolError),
    /// The actor dropped the inbound channel.
    Detached,
}

impl From<MessageError> for ReaderEnd {
    fn from(error: MessageError) -> Self {
        match ProtocolError::from_message(error) {
            Ok(protocol) => Self::Protocol(protocol),
            Err(error) => Self::Io(Arc::new(error)),
        }
    }
}

/// The frame limit for a server that announced `image_message_length`: `max(floor, 3 × length + 64 KiB)` capped at
/// the protocol maximum; an unlimited server (`None`) gets the protocol maximum.
///
/// The largest legitimate frames are an image message of up to `image_message_length` UTF-16 units (at most three
/// UTF-8 bytes each) and a texture of up to `image_message_length` bytes.
pub(crate) fn adaptive_frame_limit(floor: FrameLimit, image_message_length: Option<NonZeroU32>) -> FrameLimit {
    let Some(length) = image_message_length else {
        return FrameLimit::PROTOCOL_MAX;
    };
    let wanted = (u64::from(length.get()) * 3 + FRAME_HEADROOM)
        .max(u64::from(floor.max_payload_len()))
        .min(u64::from(PROTOCOL_MAX_PAYLOAD_LEN));
    // `wanted` lies between the floor and the protocol maximum, so it is accepted; the floor is the fallback.
    u32::try_from(wanted)
        .ok()
        .and_then(|bytes| FrameLimit::new(bytes).ok())
        .unwrap_or(floor)
}

/// Reads until the connection ends, queueing every message for the actor.
///
/// A message waits for byte-budget permits before it is queued. After a `ServerConfig` the frame limit follows the
/// announced image message length (see [`adaptive_frame_limit`]). Messages that had to be repaired to decode, the
/// handshake's included, are added to `stats` before the message that followed them is queued. The last item queued is
/// [`Inbound::ReaderEnded`], and the same value is returned.
pub(crate) async fn run_reader<R: AsyncRead + Unpin>(
    mut reader: ConnectionReader<R>,
    inbound: mpsc::Sender<Inbound>,
    budget: ByteBudget,
    frame_floor: FrameLimit,
    stats: Arc<StatsAtomics>,
) -> ReaderEnd {
    // The reader's counter starts at the handshake's count, so each connection is counted once from its first byte.
    let mut counted = 0;
    let mut count_repairs = |reader: &ConnectionReader<R>| {
        let total = reader.repaired_decodes();
        stats.add_repaired_decodes(total.saturating_sub(counted));
        counted = total;
    };
    count_repairs(&reader);
    let end = loop {
        let next = reader.next_event().await;
        count_repairs(&reader);
        match next {
            Ok(Event::Message(message)) => {
                let is_config = matches!(*message, Message::ServerConfig(_));
                let permit = budget.acquire(weight(&message)).await;
                if is_config {
                    let limit = adaptive_frame_limit(frame_floor, reader.server_limits().image_message_length());
                    reader.set_frame_limit(limit);
                }
                if inbound.send(Inbound::Message { message, permit }).await.is_err() {
                    return ReaderEnd::Detached;
                }
            }
            Ok(Event::Closed) => break ReaderEnd::Closed,
            Err(error) => break ReaderEnd::from(error),
        }
    };
    // A closed channel only means the actor is gone; the end is returned either way.
    let _ = inbound.send(Inbound::ReaderEnded(end.clone())).await;
    end
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use mumble_bot_fake::{ConnId, FakeServer};
    use mumble_client::mumble_proto::tcp::{ServerConfig, TextMessage};
    use mumble_client::tcp::MessageType;
    use tokio::time::{sleep, timeout};

    use super::*;
    use crate::io::testutil::login;

    fn floor() -> FrameLimit {
        FrameLimit::MIN
    }

    fn limit(bytes: u32) -> FrameLimit {
        FrameLimit::new(bytes).unwrap()
    }

    fn text(message: &str) -> Message {
        Message::TextMessage(TextMessage {
            message: message.to_owned(),
            ..TextMessage::default()
        })
    }

    async fn settle() {
        sleep(Duration::from_millis(50)).await;
    }

    struct Rig {
        server: FakeServer,
        conn: ConnId,
        inbound: mpsc::Receiver<Inbound>,
        budget: ByteBudget,
        task: tokio::task::JoinHandle<ReaderEnd>,
        _writer: mumble_client::connection::ConnectionWriter<tokio::io::WriteHalf<tokio::io::DuplexStream>>,
    }

    async fn rig(server: FakeServer, budget_bytes: usize) -> Rig {
        let (conn, connection) = login(&server, floor()).await;
        let (reader, writer) = connection.into_split();
        let (tx, inbound) = mpsc::channel(256);
        let budget = ByteBudget::new(budget_bytes);
        let task = tokio::spawn(run_reader(
            reader,
            tx,
            budget.clone(),
            floor(),
            Arc::new(StatsAtomics::default()),
        ));
        Rig {
            server,
            conn,
            inbound,
            budget,
            task,
            _writer: writer,
        }
    }

    async fn next_message(rig: &mut Rig) -> (Message, OwnedPermit) {
        match timeout(Duration::from_secs(5), rig.inbound.recv()).await.unwrap() {
            Some(Inbound::Message { message, permit }) => (*message, permit),
            other => panic!("{other:?}"),
        }
    }

    type OwnedPermit = tokio::sync::OwnedSemaphorePermit;

    #[test]
    fn frame_limit_is_the_floor_for_small_images() {
        let two_mib = limit(2 * 1024 * 1024);
        let length = NonZeroU32::new(131_072);
        assert_eq!(adaptive_frame_limit(two_mib, length), two_mib);
    }

    #[test]
    fn frame_limit_is_raised_from_the_image_message_length() {
        let two_mib = limit(2 * 1024 * 1024);
        // Murmur's default of 1 MiB gives 3 MiB + 64 KiB.
        let got = adaptive_frame_limit(two_mib, NonZeroU32::new(1_048_576));
        assert_eq!(got.max_payload_len(), 3 * 1_048_576 + 64 * 1024);
    }

    #[test]
    fn frame_limit_is_capped_at_the_protocol_maximum() {
        let two_mib = limit(2 * 1024 * 1024);
        assert_eq!(
            adaptive_frame_limit(two_mib, NonZeroU32::new(u32::MAX)),
            FrameLimit::PROTOCOL_MAX
        );
        assert_eq!(
            adaptive_frame_limit(two_mib, NonZeroU32::new(3_000_000)),
            FrameLimit::PROTOCOL_MAX
        );
    }

    #[test]
    fn unlimited_image_length_gives_the_protocol_maximum() {
        assert_eq!(adaptive_frame_limit(floor(), None), FrameLimit::PROTOCOL_MAX);
    }

    #[test]
    fn a_floor_above_the_computed_limit_wins() {
        assert_eq!(
            adaptive_frame_limit(limit(4_000_000), NonZeroU32::new(1)),
            limit(4_000_000)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn messages_are_routed_in_order_then_the_end_is_reported() {
        let mut rig = rig(FakeServer::new(), 1 << 20).await;
        rig.server.push(rig.conn, text("one")).unwrap();
        rig.server.push(rig.conn, text("two")).unwrap();
        assert!(matches!(next_message(&mut rig).await.0, Message::TextMessage(m) if m.message == "one"));
        assert!(matches!(next_message(&mut rig).await.0, Message::TextMessage(m) if m.message == "two"));
        rig.server.drop_connection(rig.conn).unwrap();
        assert!(matches!(
            rig.inbound.recv().await,
            Some(Inbound::ReaderEnded(ReaderEnd::Closed))
        ));
        assert!(matches!(rig.task.await.unwrap(), ReaderEnd::Closed));
    }

    #[tokio::test(start_paused = true)]
    async fn inbound_byte_budget_backpressures_the_reader() {
        let body = "x".repeat(100);
        let one = weight(&text(&body));
        // Room for two messages and a bit.
        let mut rig = rig(FakeServer::new(), one * 2 + one / 2).await;
        for _ in 0..6 {
            rig.server.push(rig.conn, text(&body)).unwrap();
        }
        settle().await;
        let mut held = Vec::new();
        while let Ok(Inbound::Message { permit, .. }) = rig.inbound.try_recv() {
            held.push(permit);
        }
        assert_eq!(
            held.len(),
            2,
            "the budget holds two messages while the actor has not released any"
        );
        assert!(rig.budget.available() < one);
        // Releasing one lets exactly one more through.
        held.pop();
        settle().await;
        let mut more = 0;
        while let Ok(Inbound::Message { permit, .. }) = rig.inbound.try_recv() {
            held.push(permit);
            more += 1;
        }
        assert_eq!(more, 1);
        drop(held);
        settle().await;
        let mut rest = 0;
        while let Ok(Inbound::Message { .. }) = rig.inbound.try_recv() {
            rest += 1;
        }
        assert!(rest >= 1, "the remaining messages flow once permits return");
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_above_the_budget_takes_the_whole_budget() {
        let budget = ByteBudget::new(100);
        let permit = budget.acquire(10_000).await;
        assert_eq!(budget.available(), 0);
        drop(permit);
        assert_eq!(budget.available(), 100);
    }

    #[tokio::test(start_paused = true)]
    async fn a_malformed_frame_is_fatal() {
        let mut rig = rig(FakeServer::new(), 1 << 20).await;
        // A TextMessage whose protobuf is cut inside a field.
        rig.server
            .push_raw(rig.conn, MessageType::TextMessage.into(), vec![0x0a, 0x7f, b'x'])
            .unwrap();
        rig.server.push(rig.conn, text("never read")).unwrap();
        assert!(matches!(
            rig.inbound.recv().await,
            Some(Inbound::ReaderEnded(ReaderEnd::Protocol(_)))
        ));
        assert!(matches!(rig.task.await.unwrap(), ReaderEnd::Protocol(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_frame_above_the_floor_is_fatal_before_the_server_config() {
        let mut rig = rig(FakeServer::new(), 1 << 22).await;
        rig.server.push(rig.conn, text(&"a".repeat(200_000))).unwrap();
        assert!(matches!(
            rig.inbound.recv().await,
            Some(Inbound::ReaderEnded(ReaderEnd::Protocol(_)))
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn the_frame_limit_follows_a_server_config() {
        let mut rig = rig(FakeServer::new(), 1 << 22).await;
        let config = ServerConfig {
            image_message_length: Some(100_000),
            ..ServerConfig::default()
        };
        rig.server.push(rig.conn, Message::ServerConfig(config)).unwrap();
        // 3 × 100 000 + 64 KiB is above the 200 000 byte text that follows.
        rig.server.push(rig.conn, text(&"a".repeat(200_000))).unwrap();
        assert!(matches!(next_message(&mut rig).await.0, Message::ServerConfig(_)));
        assert!(matches!(next_message(&mut rig).await.0, Message::TextMessage(m) if m.message.len() == 200_000));
    }

    #[tokio::test(start_paused = true)]
    async fn losing_the_actor_detaches_the_reader() {
        let rig = rig(FakeServer::new(), 1 << 20).await;
        let Rig {
            server,
            conn,
            inbound,
            task,
            ..
        } = rig;
        drop(inbound);
        server.push(conn, text("x")).unwrap();
        assert!(matches!(task.await.unwrap(), ReaderEnd::Detached));
    }
}
