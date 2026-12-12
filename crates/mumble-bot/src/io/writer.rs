//! The writer task: sends commands, each followed by its barrier ping, and voice tunnel frames.
use std::sync::Arc;

use bytes::Bytes;
use mumble_client::connection::{ConnectionWriter, SendError};
use mumble_client::message::MessageError;
use mumble_client::mumble_proto::tcp::CryptSetup;
use mumble_client::tcp::{FramingError, MessageType};
use tokio::io::AsyncWrite;
use tokio::sync::mpsc;
use zeroize::Zeroize;

use super::inbound::Inbound;
use crate::command::{LimitRejection, Wire};
use crate::stats::PingSource;

/// A job on the control lane. Only the actor sends to this lane.
#[derive(Debug)]
pub(crate) enum WriterJob {
    /// Sends `message`, reports it, then sends the barrier ping `barrier`.
    Command { message: Box<Wire>, barrier: u64 },
    /// Sends a keepalive ping.
    Ping { timestamp: u64 },
    /// Sends a `CryptSetup` (a decrypt-IV reply or a resync request of the voice task).
    CryptSetup(Box<CryptSetup>),
    /// Writes what the voice lane holds, then flushes and shuts the write side down (`close_notify` on TLS), and
    /// ends the writer.
    Close,
}

/// A job on the voice lane.
#[derive(Debug)]
pub(crate) enum VoiceJob {
    /// A plaintext UDP-format packet to tunnel through the TCP connection.
    Tunnel(Bytes),
}

/// Why the writer ended.
#[derive(Debug, Clone)]
pub(crate) enum WriterEnd {
    /// A [`WriterJob::Close`] was carried out.
    Closed,
    /// A transport error.
    Io(Arc<std::io::Error>),
    /// The bot built an outgoing message the library refused for a reason other than the transport: a defect of the
    /// bot. [`LimitRejection`] refuses an oversize command before it is queued, so the case is unreachable.
    Internal,
    /// The actor dropped its end of the control lane.
    Detached,
}

impl From<MessageError> for WriterEnd {
    fn from(error: MessageError) -> Self {
        match error {
            MessageError::Framing(FramingError::Io(error)) => Self::Io(Arc::new(error)),
            _ => Self::Internal,
        }
    }
}

fn message_type(wire: &Wire) -> MessageType {
    match wire {
        Wire::UserState(_) => MessageType::UserState,
        Wire::UserRemove(_) => MessageType::UserRemove,
        Wire::ChannelState(_) => MessageType::ChannelState,
        Wire::ChannelRemove(_) => MessageType::ChannelRemove,
        Wire::TextMessage(_) => MessageType::TextMessage,
        Wire::RequestBlob(_) => MessageType::RequestBlob,
    }
}

async fn send_wire<W: AsyncWrite + Unpin>(writer: &mut ConnectionWriter<W>, wire: &Wire) -> Result<(), SendError> {
    let kind = message_type(wire);
    match wire {
        Wire::UserState(m) => writer.send_raw(kind, m).await,
        Wire::UserRemove(m) => writer.send_raw(kind, m).await,
        Wire::ChannelState(m) => writer.send_raw(kind, m).await,
        Wire::ChannelRemove(m) => writer.send_raw(kind, m).await,
        Wire::TextMessage(m) => writer.send_raw(kind, m).await,
        Wire::RequestBlob(m) => writer.send_raw(kind, m).await,
    }
}

/// Writes jobs until a fatal error, a `Close`, or the loss of the actor.
///
/// A command is sent, then reported (`Written`, or `Rejected` when librumble refuses it against a lowered limit),
/// then followed by its barrier ping in both cases, so the actor's ping FIFO stays aligned. The report is queued
/// before the barrier is written. The control lane wins over the voice lane when both have work. A send is never
/// cancelled half-way: the task only selects between the two receivers. The last item queued is
/// [`Inbound::WriterEnded`], and the same value is returned.
pub(crate) async fn run_writer<W: AsyncWrite + Unpin>(
    mut writer: ConnectionWriter<W>,
    mut control: mpsc::Receiver<WriterJob>,
    mut voice: mpsc::Receiver<VoiceJob>,
    inbound: mpsc::Sender<Inbound>,
    pings: PingSource,
) -> WriterEnd {
    let end = write_loop(&mut writer, &mut control, &mut voice, &inbound, &pings).await;
    let _ = inbound.send(Inbound::WriterEnded(end.clone())).await;
    end
}

async fn write_loop<W: AsyncWrite + Unpin>(
    writer: &mut ConnectionWriter<W>,
    control: &mut mpsc::Receiver<WriterJob>,
    voice: &mut mpsc::Receiver<VoiceJob>,
    inbound: &mpsc::Sender<Inbound>,
    pings: &PingSource,
) -> WriterEnd {
    let mut voice_open = true;
    loop {
        tokio::select! {
            biased;
            job = control.recv() => {
                let Some(job) = job else { return WriterEnd::Detached };
                match job {
                    WriterJob::Command { message, barrier } => {
                        let report = match send_wire(writer, &message).await {
                            Ok(()) => Inbound::Written { id: barrier },
                            Err(SendError::Rejected(error)) => Inbound::Rejected {
                                id: barrier,
                                error: LimitRejection::from_library(error),
                            },
                            Err(SendError::Failed(error)) => return error.into(),
                            Err(_) => return WriterEnd::Internal,
                        };
                        if inbound.send(report).await.is_err() {
                            return WriterEnd::Detached;
                        }
                        if let Err(error) = writer.send_raw(MessageType::Ping, &pings.ping(barrier)).await {
                            return send_failure(error);
                        }
                    }
                    WriterJob::Ping { timestamp } => {
                        if let Err(error) = writer.send_raw(MessageType::Ping, &pings.ping(timestamp)).await {
                            return send_failure(error);
                        }
                    }
                    WriterJob::CryptSetup(mut message) => {
                        let sent = writer.send_raw(MessageType::CryptSetup, &*message).await;
                        // The message may carry key material or a nonce: wiped whether or not it was sent.
                        message.zeroize();
                        if let Err(error) = sent {
                            return send_failure(error);
                        }
                    }
                    WriterJob::Close => {
                        // The voice lane holds at most a few frames; the last of them may be a terminator.
                        while let Ok(VoiceJob::Tunnel(payload)) = voice.try_recv() {
                            if let Err(error) = send_tunnel(writer, &payload).await {
                                return error;
                            }
                        }
                        return match writer.shutdown().await {
                            Ok(()) => WriterEnd::Closed,
                            Err(error) => error.into(),
                        };
                    }
                }
            }
            job = voice.recv(), if voice_open => {
                match job {
                    Some(VoiceJob::Tunnel(payload)) => {
                        if let Err(error) = send_tunnel(writer, &payload).await {
                            return error;
                        }
                    }
                    None => voice_open = false,
                }
            }
        }
    }
}

/// Writes one tunnel payload. A payload above the protocol maximum is dropped; the connection is intact.
async fn send_tunnel<W: AsyncWrite + Unpin>(writer: &mut ConnectionWriter<W>, payload: &[u8]) -> Result<(), WriterEnd> {
    match writer.send_udp_tunnel(payload).await {
        Ok(()) | Err(SendError::Rejected(_)) => Ok(()),
        Err(error) => Err(send_failure(error)),
    }
}

fn send_failure(error: SendError) -> WriterEnd {
    match error {
        SendError::Failed(error) => error.into(),
        // A ping is never refused by a limit; keep the match total without a panic.
        _ => WriterEnd::Internal,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use mumble_bot_fake::FakeServer;
    use mumble_client::message::Message;
    use mumble_client::mumble_proto::tcp::TextMessage;
    use mumble_client::tcp::FrameLimit;
    use tokio::time::{sleep, timeout};

    use super::*;
    use crate::io::testutil::login;

    fn pings() -> PingSource {
        PingSource::new(Arc::default(), Arc::default())
    }

    fn text(message: &str) -> Wire {
        Wire::TextMessage(TextMessage {
            message: message.to_owned(),
            ..TextMessage::default()
        })
    }

    /// The type ids of the frames the server received after the handshake, with ping timestamps.
    fn after_login(server: &FakeServer, conn: mumble_bot_fake::ConnId) -> Vec<String> {
        server
            .received(conn)
            .into_iter()
            .filter_map(|received| match received.message? {
                Message::Ping(ping) => Some(format!("ping {}", ping.timestamp.unwrap_or_default())),
                Message::TextMessage(m) => Some(format!("text {}", m.message)),
                Message::UdpTunnel(bytes) => Some(format!("tunnel {}", bytes.len())),
                _ => None,
            })
            .filter(|line| !line.starts_with("ping 0"))
            .collect()
    }

    async fn settle() {
        sleep(Duration::from_millis(50)).await;
    }

    struct Rig {
        server: FakeServer,
        conn: mumble_bot_fake::ConnId,
        control: mpsc::Sender<WriterJob>,
        voice: mpsc::Sender<VoiceJob>,
        inbound: mpsc::Receiver<Inbound>,
        task: tokio::task::JoinHandle<WriterEnd>,
        _reader: mumble_client::connection::ConnectionReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    }

    async fn rig(server: FakeServer, inbound_capacity: usize) -> Rig {
        let (conn, connection) = login(&server, FrameLimit::PROTOCOL_MAX).await;
        let (reader, writer) = connection.into_split();
        let (control, control_rx) = mpsc::channel(256);
        let (voice, voice_rx) = mpsc::channel(16);
        let (inbound_tx, inbound) = mpsc::channel(inbound_capacity);
        let task = tokio::spawn(run_writer(writer, control_rx, voice_rx, inbound_tx, pings()));
        Rig {
            server,
            conn,
            control,
            voice,
            inbound,
            task,
            _reader: reader,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn command_is_written_reported_then_followed_by_its_barrier() {
        let mut rig = rig(FakeServer::new(), 8).await;
        rig.control
            .send(WriterJob::Command {
                message: Box::new(text("hi")),
                barrier: 7,
            })
            .await
            .unwrap();
        assert!(matches!(rig.inbound.recv().await, Some(Inbound::Written { id: 7 })));
        settle().await;
        assert_eq!(after_login(&rig.server, rig.conn), ["text hi", "ping 7"]);
    }

    #[tokio::test(start_paused = true)]
    async fn report_is_queued_before_the_barrier_is_written() {
        // A full inbound channel holds the report back; the barrier must not overtake it.
        let mut rig = rig(FakeServer::new(), 1).await;
        rig.control
            .send(WriterJob::Command {
                message: Box::new(text("hi")),
                barrier: 7,
            })
            .await
            .unwrap();
        // The single slot holds the first report, so the second report waits and its barrier must wait with it.
        rig.control
            .send(WriterJob::Command {
                message: Box::new(text("again")),
                barrier: 8,
            })
            .await
            .unwrap();
        settle().await;
        assert_eq!(after_login(&rig.server, rig.conn), ["text hi", "ping 7", "text again"]);
        assert!(matches!(rig.inbound.recv().await, Some(Inbound::Written { id: 7 })));
        settle().await;
        assert_eq!(
            after_login(&rig.server, rig.conn),
            ["text hi", "ping 7", "text again", "ping 8"]
        );
        assert!(matches!(rig.inbound.recv().await, Some(Inbound::Written { id: 8 })));
    }

    #[tokio::test(start_paused = true)]
    async fn rejected_command_still_sends_its_barrier() {
        let server = FakeServer::builder().text_limits(true, 10, 0).build();
        let mut rig = rig(server, 8).await;
        rig.control
            .send(WriterJob::Command {
                message: Box::new(text(&"x".repeat(50))),
                barrier: 9,
            })
            .await
            .unwrap();
        match rig.inbound.recv().await {
            Some(Inbound::Rejected { id: 9, error }) => {
                assert!(matches!(error, LimitRejection::TextTooLong { .. }), "{error:?}");
            }
            other => panic!("{other:?}"),
        }
        settle().await;
        assert_eq!(after_login(&rig.server, rig.conn), ["ping 9"]);
        // The connection is intact.
        rig.control
            .send(WriterJob::Command {
                message: Box::new(text("ok")),
                barrier: 10,
            })
            .await
            .unwrap();
        assert!(matches!(rig.inbound.recv().await, Some(Inbound::Written { id: 10 })));
    }

    #[tokio::test(start_paused = true)]
    async fn commands_are_written_in_submission_order_and_the_control_lane_goes_first() {
        let server = FakeServer::new();
        let (conn, connection) = login(&server, FrameLimit::PROTOCOL_MAX).await;
        let (_reader, writer) = connection.into_split();
        let (control, control_rx) = mpsc::channel(256);
        let (voice, voice_rx) = mpsc::channel(16);
        let (inbound_tx, mut inbound) = mpsc::channel(64);
        // Everything is queued before the writer starts, so the lanes compete.
        voice
            .send(VoiceJob::Tunnel(Bytes::from_static(&[1, 2, 3])))
            .await
            .unwrap();
        for n in 1..=3u64 {
            control
                .send(WriterJob::Command {
                    message: Box::new(text(&format!("m{n}"))),
                    barrier: n,
                })
                .await
                .unwrap();
        }
        control.send(WriterJob::Ping { timestamp: 50 }).await.unwrap();
        tokio::spawn(run_writer(writer, control_rx, voice_rx, inbound_tx, pings()));
        settle().await;
        assert_eq!(
            after_login(&server, conn),
            [
                "text m1", "ping 1", "text m2", "ping 2", "text m3", "ping 3", "ping 50", "tunnel 3"
            ]
        );
        for n in 1..=3u64 {
            assert!(matches!(inbound.recv().await, Some(Inbound::Written { id }) if id == n));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_shuts_the_write_side_down_and_ends_the_writer() {
        let mut rig = rig(FakeServer::new(), 8).await;
        rig.control.send(WriterJob::Close).await.unwrap();
        assert!(matches!(rig.task.await.unwrap(), WriterEnd::Closed));
        assert!(matches!(
            rig.inbound.recv().await,
            Some(Inbound::WriterEnded(WriterEnd::Closed))
        ));
        settle().await;
        assert!(rig.server.is_closed(rig.conn), "the server read the end of the stream");
    }

    #[tokio::test(start_paused = true)]
    async fn close_writes_what_the_voice_lane_holds_first() {
        // A terminator queued just before the shutdown must reach the server although the control lane goes first.
        let server = FakeServer::new();
        let (conn, connection) = login(&server, FrameLimit::PROTOCOL_MAX).await;
        let (_reader, writer) = connection.into_split();
        let (control, control_rx) = mpsc::channel(8);
        let (voice, voice_rx) = mpsc::channel(16);
        let (inbound_tx, _inbound) = mpsc::channel(8);
        voice
            .send(VoiceJob::Tunnel(Bytes::from_static(&[1, 2, 3])))
            .await
            .unwrap();
        voice.send(VoiceJob::Tunnel(Bytes::from_static(&[4, 5]))).await.unwrap();
        control.send(WriterJob::Close).await.unwrap();
        let task = tokio::spawn(run_writer(writer, control_rx, voice_rx, inbound_tx, pings()));
        assert!(matches!(task.await.unwrap(), WriterEnd::Closed));
        settle().await;
        assert_eq!(after_login(&server, conn), ["tunnel 3", "tunnel 2"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_crypt_setup_job_is_sent_as_a_crypt_setup() {
        let rig = rig(FakeServer::new(), 8).await;
        let reply = CryptSetup {
            client_nonce: Some(vec![9; 16]),
            ..CryptSetup::default()
        };
        rig.control
            .send(WriterJob::CryptSetup(Box::new(reply.clone())))
            .await
            .unwrap();
        settle().await;
        let sent: Vec<CryptSetup> = rig
            .server
            .received_messages(rig.conn)
            .into_iter()
            .filter_map(|message| match message {
                Message::CryptSetup(setup) => Some(setup.as_proto().clone()),
                _ => None,
            })
            .collect();
        assert_eq!(sent, [reply]);
    }

    #[tokio::test(start_paused = true)]
    async fn losing_the_actor_ends_the_writer_detached() {
        let rig = rig(FakeServer::new(), 8).await;
        drop(rig.control);
        let end = timeout(Duration::from_secs(5), rig.task).await.unwrap().unwrap();
        assert!(matches!(end, WriterEnd::Detached));
        drop(rig.voice);
    }

    #[tokio::test(start_paused = true)]
    async fn a_broken_stream_ends_the_writer_with_the_io_error() {
        let mut rig = rig(FakeServer::new(), 8).await;
        rig.server.drop_connection(rig.conn).unwrap();
        settle().await;
        for n in 1..=3u64 {
            let _ = rig
                .control
                .send(WriterJob::Command {
                    message: Box::new(text("x")),
                    barrier: n,
                })
                .await;
        }
        let end = timeout(Duration::from_secs(5), rig.task).await.unwrap().unwrap();
        assert!(matches!(end, WriterEnd::Io(_)), "{end:?}");
        let mut last = None;
        while let Some(item) = rig.inbound.recv().await {
            last = Some(item);
        }
        assert!(matches!(last, Some(Inbound::WriterEnded(WriterEnd::Io(_)))));
    }

    #[tokio::test(start_paused = true)]
    async fn keepalive_and_barrier_pings_carry_the_crypt_and_rtt_statistics() {
        let server = FakeServer::new();
        let (conn, connection) = login(&server, FrameLimit::PROTOCOL_MAX).await;
        let (_reader, writer) = connection.into_split();
        let (control, control_rx) = mpsc::channel(8);
        let (_voice, voice_rx) = mpsc::channel(16);
        let (inbound_tx, _inbound) = mpsc::channel(8);
        let crypt = Arc::new(crate::stats::CryptCounters::default());
        crypt.store(mumble_client::ping::PingStats {
            good: 11,
            late: 2,
            lost: 3,
            resync: 1,
        });
        let stats = Arc::new(crate::stats::StatsAtomics::default());
        let mut tcp = crate::stats::Welford::default();
        let mut udp = crate::stats::Welford::default();
        for sample in [40.0, 60.0] {
            tcp.push(sample);
        }
        for sample in [10.0, 20.0, 30.0] {
            udp.push(sample);
        }
        stats.set_tcp_rtt(&tcp);
        stats.set_udp_rtt(&udp);
        tokio::spawn(run_writer(
            writer,
            control_rx,
            voice_rx,
            inbound_tx,
            PingSource::new(crypt, stats),
        ));
        control.send(WriterJob::Ping { timestamp: 7 }).await.unwrap();
        control
            .send(WriterJob::Command {
                message: Box::new(text("x")),
                barrier: 8,
            })
            .await
            .unwrap();
        settle().await;
        let pings: Vec<_> = server
            .received(conn)
            .into_iter()
            .filter_map(|received| match received.message? {
                Message::Ping(ping) if ping.timestamp.is_some_and(|t| t > 0) => Some(ping),
                _ => None,
            })
            .collect();
        assert_eq!(pings.len(), 2, "the keep-alive and the barrier");
        for (ping, timestamp) in pings.iter().zip([7, 8]) {
            assert_eq!(ping.timestamp, Some(timestamp));
            assert_eq!(
                (ping.good, ping.late, ping.lost, ping.resync),
                (Some(11), Some(2), Some(3), Some(1))
            );
            assert_eq!((ping.tcp_packets, ping.udp_packets), (Some(2), Some(3)));
            assert!((ping.tcp_ping_avg.unwrap() - 50.0).abs() < 1e-3);
            assert!((ping.tcp_ping_var.unwrap() - 100.0).abs() < 1e-2, "square milliseconds");
            assert!((ping.udp_ping_avg.unwrap() - 20.0).abs() < 1e-3);
            assert!((ping.udp_ping_var.unwrap() - 66.67).abs() < 1e-1);
        }
    }
}
