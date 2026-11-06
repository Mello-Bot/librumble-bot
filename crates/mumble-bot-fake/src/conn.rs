//! One fake connection, processed strictly in order.
//!
//! A connection task owns the server end of a duplex stream. A separate reader task decodes frames with librumble's
//! `read_frame` (which is not cancel-safe, so it never races anything) and hands them over a channel; the task
//! here takes one frame at a time and finishes everything it does for that frame, writes included, before it
//! takes the next. That is the property of Murmur the bot's command correlation rests on: a `Ping` is answered
//! after everything the earlier messages caused.
//!
//! Controls ([`Control`]) and frames meet in one `select!`, controls first: a push made by the test is written
//! before the next frame is processed, and a drop takes effect before it.

use std::sync::Arc;

use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::tcp::{self, Frame, FramingError};
use tokio::io::{AsyncRead, AsyncWriteExt, DuplexStream, WriteHalf};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::time::{Instant, sleep_until};

use crate::handshake::{self, Verdict};
use crate::script::{Out, Script, Step};
use crate::transcript::Entry;
use crate::wire;
use crate::world::{ConnId, Control, Received, Shared};

/// What the reader task hands over.
enum Inbound {
    Frame(Frame),
    /// End of stream or a framing error (including a header announcing more than the protocol maximum, after which
    /// Murmur disconnects): the connection is over either way.
    End,
}

async fn read_loop<R: AsyncRead + Unpin>(mut reader: R, frames: UnboundedSender<Inbound>) {
    loop {
        match tcp::read_frame(&mut reader).await {
            Ok(frame) => {
                if frames.send(Inbound::Frame(frame)).is_err() {
                    return;
                }
            }
            Err(FramingError::Io(_) | FramingError::PayloadTooLarge(_)) => {
                let _ = frames.send(Inbound::End);
                return;
            }
        }
    }
}

/// Whether the connection carries on after a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Continue,
    Stop,
}

/// Where the connection is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Waiting for `Authenticate`.
    AwaitAuth,
    /// Authenticate was left unanswered on purpose.
    Hung,
    /// Authenticated.
    Live,
}

struct Conn {
    shared: Arc<Shared>,
    id: ConnId,
    writer: WriteHalf<DuplexStream>,
    inbox: UnboundedReceiver<Control>,
    frames: UnboundedReceiver<Inbound>,
    stage: Stage,
    script: Option<Script>,
    wake: Option<Instant>,
}

/// Starts the task serving the server end of a connection.
pub(crate) fn spawn(shared: Arc<Shared>, id: ConnId, stream: DuplexStream, inbox: UnboundedReceiver<Control>) {
    tokio::spawn(run(shared, id, stream, inbox));
}

async fn run(shared: Arc<Shared>, id: ConnId, stream: DuplexStream, inbox: UnboundedReceiver<Control>) {
    let (reader, writer) = tokio::io::split(stream);
    let (frames_tx, frames) = mpsc::unbounded_channel();
    let reader = tokio::spawn(read_loop(reader, frames_tx));
    let mut conn = Conn {
        shared: Arc::clone(&shared),
        id,
        writer,
        inbox,
        frames,
        stage: Stage::AwaitAuth,
        script: None,
        wake: None,
    };
    conn.serve().await;
    // Cancel the reader and wait until its half is gone, so the client's writes fail as on a closed socket.
    reader.abort();
    let _ = reader.await;
    let _ = conn.writer.shutdown().await;
    handshake::depart(&shared, id);
}

impl Conn {
    async fn serve(&mut self) {
        let version = handshake::version_message(&self.shared.lock().config);
        if self.write(Out::message(version)).await == Flow::Stop {
            return;
        }
        loop {
            let flow = tokio::select! {
                biased;
                control = self.inbox.recv() => match control {
                    Some(control) => self.control(control).await,
                    None => Flow::Stop,
                },
                () = sleep_until(self.wake.unwrap_or_else(Instant::now)), if self.wake.is_some() => {
                    self.wake = None;
                    self.run_script().await
                }
                inbound = self.frames.recv(), if self.wake.is_none() => match inbound {
                    Some(Inbound::Frame(frame)) => self.frame(frame).await,
                    Some(Inbound::End) | None => Flow::Stop,
                },
            };
            if flow == Flow::Stop {
                return;
            }
        }
    }

    async fn control(&mut self, control: Control) -> Flow {
        match control {
            Control::Send(out) => self.write(out).await,
            Control::Drop => Flow::Stop,
            Control::Script(script) => {
                self.script = Some(script);
                self.wake = None;
                if self.stage == Stage::Live {
                    self.run_script().await
                } else {
                    Flow::Continue
                }
            }
        }
    }

    /// Writes one item and records it in the transcript. Stops the connection when the write fails or the message
    /// is larger than the protocol allows.
    async fn write(&mut self, out: Out) -> Flow {
        let (wire_bytes, entry) = match out {
            Out::Message(message) => match wire::encode_message(&message) {
                Some(bytes) => {
                    let entry = wire::split_frame(&bytes).map(Entry::Frame);
                    (bytes, entry)
                }
                None => return Flow::Stop,
            },
            Out::Raw { type_id, payload } => match wire::frame_bytes(type_id, &payload) {
                Some(bytes) => {
                    let entry = wire::split_frame(&bytes).map(Entry::Frame);
                    (bytes, entry)
                }
                None => return Flow::Stop,
            },
            Out::Bytes(bytes) => {
                let entry = Some(Entry::Bytes(bytes.clone()));
                (bytes, entry)
            }
        };
        if self.writer.write_all(&wire_bytes).await.is_err() || self.writer.flush().await.is_err() {
            return Flow::Stop;
        }
        if let (Some(entry), Some(conn)) = (entry, self.shared.lock().conns.get_mut(&self.id)) {
            conn.sent.push(entry);
        }
        Flow::Continue
    }

    /// Handles one frame to completion.
    async fn frame(&mut self, frame: Frame) -> Flow {
        let type_id = frame.type_id;
        let message = wire::decode_frame(&frame).ok();
        if let Some(entry) = self.shared.lock().conns.get_mut(&self.id) {
            entry.received.push(Received {
                frame,
                message: message.clone(),
            });
        }
        match (self.stage, message) {
            (Stage::AwaitAuth, Some(Message::Version(version))) => {
                handshake::note_version(&self.shared, self.id, &version);
                Flow::Continue
            }
            (Stage::AwaitAuth, Some(Message::Authenticate(auth))) => self.authenticate(&auth).await,
            (Stage::Live, message) if self.script.is_some() => self.script_frame(type_id, message).await,
            (Stage::Live, Some(message)) => self.dispatch(message).await,
            // Before the handshake is done only `Version` and `Authenticate` count; an undecodable frame is ignored.
            (Stage::AwaitAuth | Stage::Hung, _) | (Stage::Live, None) => Flow::Continue,
        }
    }

    async fn authenticate(&mut self, auth: &proto::Authenticate) -> Flow {
        match handshake::authenticate(&self.shared, self.id, auth) {
            Verdict::Hang => {
                self.stage = Stage::Hung;
                Flow::Continue
            }
            Verdict::Reject(reject) => {
                // Murmur closes after the `Reject` (`rejectConnection`).
                self.write(Out::message(Message::Reject(reject))).await;
                Flow::Stop
            }
            Verdict::Admit { burst } => {
                self.stage = Stage::Live;
                for message in burst {
                    if self.write(Out::message(message)).await == Flow::Stop {
                        return Flow::Stop;
                    }
                }
                if self.script.is_none() {
                    self.script = self.shared.lock().scripts.pop_front();
                }
                self.run_script().await
            }
        }
    }

    /// The model of an authenticated connection: the semantics each message type has on the server.
    ///
    /// `Ping` is echoed (`Server::msgPing`, `Messages.cpp:2127-2156`): the timestamp comes back with the server's
    /// own packet statistics, which are zero here because the fake never sees UDP. Every other type is recorded
    /// and otherwise ignored.
    async fn dispatch(&mut self, message: Message) -> Flow {
        match message {
            Message::Ping(ping) => {
                let stalled = self
                    .shared
                    .lock()
                    .conns
                    .get(&self.id)
                    .is_some_and(|entry| entry.stall_pings);
                if stalled {
                    return Flow::Continue;
                }
                let echo = proto::Ping {
                    timestamp: ping.timestamp,
                    good: Some(0),
                    late: Some(0),
                    lost: Some(0),
                    resync: Some(0),
                    ..Default::default()
                };
                self.write(Out::message(Message::Ping(echo))).await
            }
            _ => Flow::Continue,
        }
    }

    /// Runs the steps of the script that need no incoming frame, up to the first one that does (or the end).
    async fn run_script(&mut self) -> Flow {
        loop {
            let Some(script) = self.script.as_mut() else {
                return Flow::Continue;
            };
            match script.front() {
                None => {
                    self.script = None;
                    return Flow::Continue;
                }
                Some(Step::Reply { .. }) => return Flow::Continue,
                Some(Step::Send(_) | Step::Sleep(_) | Step::Close) => {}
            }
            match script.pop() {
                Some(Step::Send(out)) => {
                    if self.write(out).await == Flow::Stop {
                        return Flow::Stop;
                    }
                }
                Some(Step::Sleep(duration)) => {
                    self.wake = Some(Instant::now() + duration);
                    return Flow::Continue;
                }
                Some(Step::Close) => return Flow::Stop,
                Some(Step::Reply { .. }) | None => return Flow::Continue,
            }
        }
    }

    async fn script_frame(&mut self, frame_type: u16, message: Option<Message>) -> Flow {
        let Some(message) = message else { return Flow::Continue };
        let outs = match self.script.as_mut().and_then(Script::front_mut) {
            Some(Step::Reply { type_id, reaction }) if frame_type == *type_id => reaction(&message),
            _ => return Flow::Continue,
        };
        if let Some(script) = self.script.as_mut() {
            script.pop();
        }
        for out in outs {
            if self.write(out).await == Flow::Stop {
                return Flow::Stop;
            }
        }
        self.run_script().await
    }
}
