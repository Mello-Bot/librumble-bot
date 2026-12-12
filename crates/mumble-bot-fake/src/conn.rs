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

use mumble_client::mumble_proto::tcp::reject::RejectType;

use crate::handshake::{self, Verdict};
use crate::script::{Out, Script, Step};
use crate::transcript::Entry;
use crate::users::{self, Ctx};
use crate::wire;
use crate::world::{ConnId, Control, FakeServer, Phase, Received, Shared, State};
use crate::{blobs, channels, text, voice};

/// The reason of the `Reject` a read-only server answers an `Authenticate` with (`Server.cpp:1843-1849`).
const READ_ONLY_REASON: &str = "The server is currently in read-only mode and doesn't accept new connections";

/// The message types that pass the database filter of `Server::message` (`Server.cpp:1817-1857`), as wire type
/// ids: `Version` 0, `Ping` 3, `TextMessage` 11, `QueryUsers` 14, `CryptSetup` 15, `VoiceTarget` 19,
/// `PermissionQuery` 20, `UserStats` 22, `RequestBlob` 23, `PluginDataTransmission` 26. `UDPTunnel` (1) is handled
/// before the filter (`Server.cpp:1780-1812`), so it passes as well.
const READ_ONLY_PASSES: [u16; 11] = [0, 1, 3, 11, 14, 15, 19, 20, 22, 23, 26];

/// The wire type id of `Authenticate`.
const AUTHENTICATE_TYPE: u16 = 2;

/// What the reader task hands over.
enum Inbound {
    Frame(Frame),
    /// End of stream or a framing error (including a header announcing more than the protocol maximum, after which
    /// Murmur disconnects): the connection is over either way.
    End,
}

/// The sending end of the frames read from the client.
///
/// Unbounded by default, so that the fake never pushes back on a client unless a test asks for it: the frames of a
/// scripted scenario are few and the reader must not stall a test that does not care about back-pressure. A test that
/// does (`FakeServerBuilder::inbound_frames`) gets a bounded channel, so that while the connection task does not read
/// (a script is sleeping) the reader waits, the duplex stream fills and the client's writes block, as on a socket
/// whose peer does not read.
enum FrameSender {
    Unbounded(UnboundedSender<Inbound>),
    Bounded(mpsc::Sender<Inbound>),
}

impl FrameSender {
    /// Whether the receiver is still there.
    async fn send(&self, item: Inbound) -> bool {
        match self {
            Self::Unbounded(sender) => sender.send(item).is_ok(),
            Self::Bounded(sender) => sender.send(item).await.is_ok(),
        }
    }
}

/// The receiving end of the frames read from the client.
enum FrameReceiver {
    Unbounded(UnboundedReceiver<Inbound>),
    Bounded(mpsc::Receiver<Inbound>),
}

impl FrameReceiver {
    async fn recv(&mut self) -> Option<Inbound> {
        match self {
            Self::Unbounded(receiver) => receiver.recv().await,
            Self::Bounded(receiver) => receiver.recv().await,
        }
    }
}

/// A channel for the frames read from the client: bounded to `capacity` frames when it is `Some`.
fn frame_channel(capacity: Option<usize>) -> (FrameSender, FrameReceiver) {
    if let Some(capacity) = capacity {
        let (sender, receiver) = mpsc::channel(capacity.max(1));
        (FrameSender::Bounded(sender), FrameReceiver::Bounded(receiver))
    } else {
        let (sender, receiver) = mpsc::unbounded_channel();
        (FrameSender::Unbounded(sender), FrameReceiver::Unbounded(receiver))
    }
}

async fn read_loop<R: AsyncRead + Unpin>(mut reader: R, frames: FrameSender) {
    loop {
        match tcp::read_frame(&mut reader).await {
            Ok(frame) => {
                if !frames.send(Inbound::Frame(frame)).await {
                    return;
                }
            }
            Err(FramingError::Io(_) | FramingError::PayloadTooLarge(_)) => {
                let _ = frames.send(Inbound::End).await;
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
    frames: FrameReceiver,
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
    let (frames_tx, frames) = frame_channel(shared.lock().config.inbound_frames);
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
    users::depart(&mut shared.lock(), id);
}

impl Conn {
    async fn serve(&mut self) {
        let version = handshake::version_message(&self.shared.lock().config);
        if self.write(Out::message(version)).await == Flow::Stop {
            return;
        }
        // A client whose certificate is banned gets the `Version` and is then rejected (`Server::encrypted`,
        // `Server.cpp:1590-1596`): nothing it sends is processed.
        if self.certificate_banned() {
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

    fn certificate_banned(&self) -> bool {
        let state = self.shared.lock();
        let certificate = state.conns.get(&self.id).and_then(|entry| entry.certificate.clone());
        certificate.is_some_and(|hash| {
            state
                .server_bans
                .iter()
                .any(|ban| ban.certificate.as_deref() == Some(hash.as_str()))
        })
    }

    /// Takes every control already queued, so that what another client's action caused is written before the
    /// frame that is about to be processed.
    async fn drain_controls(&mut self) -> Flow {
        while let Ok(control) = self.inbox.try_recv() {
            if self.control(control).await == Flow::Stop {
                return Flow::Stop;
            }
        }
        Flow::Continue
    }

    /// Runs the actions registered with `before_frame` for the frame about to be processed.
    async fn run_hooks(&mut self) -> Flow {
        let due = {
            let mut state = self.shared.lock();
            let index = state.conns.get(&self.id).map_or(0, |entry| entry.received.len());
            let (due, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut state.hooks)
                .into_iter()
                .partition(|hook| hook.conn == self.id && hook.index == index);
            state.hooks = kept;
            due
        };
        if due.is_empty() {
            return Flow::Continue;
        }
        let server = FakeServer::from_shared(Arc::clone(&self.shared));
        for hook in due {
            (hook.action)(&server);
        }
        self.drain_controls().await
    }

    /// Handles one frame to completion.
    async fn frame(&mut self, frame: Frame) -> Flow {
        if self.run_hooks().await == Flow::Stop {
            return Flow::Stop;
        }
        let type_id = frame.type_id;
        let payload = frame.payload.clone();
        let message = wire::decode_frame(&frame).ok();
        let (rejected, read_only) = {
            let mut state = self.shared.lock();
            let read_only = state.read_only;
            let rejected = state.conns.get_mut(&self.id).is_none_or(|entry| {
                entry.received.push(Received {
                    frame,
                    message: message.clone(),
                });
                entry.phase == Phase::Closed
            });
            (rejected, read_only)
        };
        // A rejected connection takes no more messages (`ServerUser::Rejected`, `Server.cpp:1769-1771`).
        if rejected {
            return Flow::Continue;
        }
        // The database filter comes before every handler (`Server.cpp:1817-1857`); a script owns the connection and
        // sees everything.
        if read_only && self.script.is_none() && !READ_ONLY_PASSES.contains(&type_id) {
            if type_id == AUTHENTICATE_TYPE {
                let reject = proto::Reject {
                    r#type: Some(RejectType::NoNewConnections as i32),
                    reason: Some(READ_ONLY_REASON.to_owned()),
                };
                self.write(Out::message(Message::Reject(reject))).await;
                return Flow::Stop;
            }
            return Flow::Continue;
        }
        // `Version` costs a token wherever it arrives (`Messages.cpp:2212`); a limited one is dropped unprocessed.
        if matches!(message, Some(Message::Version(_))) && self.script.is_none() && self.version_is_limited() {
            return Flow::Continue;
        }
        match (self.stage, message) {
            (Stage::AwaitAuth, Some(Message::Version(version))) => {
                handshake::note_version(&self.shared, self.id, &version);
                Flow::Continue
            }
            (Stage::AwaitAuth, Some(Message::Authenticate(auth))) => self.authenticate(&auth).await,
            (Stage::Live, Some(Message::Version(version))) if self.script.is_none() => {
                handshake::note_version(&self.shared, self.id, &version);
                Flow::Continue
            }
            (Stage::Live, message) if self.script.is_some() => self.script_frame(type_id, message).await,
            (Stage::Live, Some(message)) => self.dispatch(message, &payload).await,
            // Before the handshake is done only `Version` and `Authenticate` count; an undecodable frame is ignored.
            (Stage::AwaitAuth | Stage::Hung, _) | (Stage::Live, None) => Flow::Continue,
        }
    }

    fn version_is_limited(&self) -> bool {
        let now = Instant::now();
        self.shared
            .lock()
            .conns
            .get_mut(&self.id)
            .is_some_and(|entry| entry.bucket.ratelimit(now))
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

    /// Runs a handler of [`crate::users`] for this connection's user and applies what it asks for.
    fn model(&self, handler: impl FnOnce(&mut State, &mut Ctx, u32, Instant)) {
        let mut state = self.shared.lock();
        let Some(session) = state.conns.get(&self.id).and_then(|entry| entry.session) else {
            return;
        };
        let mut ctx = Ctx::default();
        handler(&mut state, &mut ctx, session, Instant::now());
        users::finish(&mut state, ctx, Some(self.id));
    }

    /// The model of an authenticated connection: the semantics each message type has on the server.
    ///
    /// `Ping` is echoed (`Server::msgPing`, `Messages.cpp:2127-2156`): the timestamp comes back with the server's
    /// own packet statistics, which are zero here because the fake never sees UDP; the effects posted by earlier
    /// frames of this connection follow the pong (see [`FakeServer::async_effects`]). `UserState` and
    /// `UserRemove` are the semantics of [`crate::users`], `ChannelState` and `ChannelRemove` of
    /// [`crate::channels`], `TextMessage` of [`crate::text`], `RequestBlob` of [`crate::blobs`] and `UDPTunnel` of
    /// [`crate::voice`]. Every other type is recorded and otherwise ignored.
    async fn dispatch(&mut self, message: Message, payload: &[u8]) -> Flow {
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
                let flow = self.write(Out::message(Message::Ping(echo))).await;
                users::run_posted(&mut self.shared.lock(), Some(self.id));
                flow
            }
            Message::UserState(msg) => {
                self.model(|state, ctx, session, now| users::handle_user_state(state, ctx, session, msg, now));
                Flow::Continue
            }
            Message::UserRemove(msg) => {
                self.model(|state, ctx, session, _| users::handle_user_remove(state, ctx, session, msg));
                Flow::Continue
            }
            Message::ChannelState(msg) => {
                self.model(|state, ctx, session, now| channels::handle_channel_state(state, ctx, session, msg, now));
                Flow::Continue
            }
            Message::ChannelRemove(msg) => {
                self.model(|state, ctx, session, _| channels::handle_channel_remove(state, ctx, session, msg));
                Flow::Continue
            }
            // The text is relayed from the raw payload, which keeps what is not valid UTF-8 (`crate::text`).
            Message::TextMessage(_) => {
                self.model(|state, ctx, session, now| text::handle_text_message(state, ctx, session, payload, now));
                Flow::Continue
            }
            Message::RequestBlob(msg) => {
                self.model(|state, ctx, session, _| blobs::handle_request_blob(state, ctx, session, &msg));
                Flow::Continue
            }
            Message::UdpTunnel(packet) => {
                self.model(|state, ctx, session, now| voice::handle_tunnel(state, ctx, session, &packet, now));
                Flow::Continue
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
