//! The `Bot` handle.
//!
//! A [`Bot`] is a cheap, cloneable handle to the actor task of one bot. The actor lives across reconnects; the
//! handle reads what the actor publishes (status, state snapshots, events, statistics) and sends it requests.
//! When the last handle is dropped the bot shuts down as if [`Bot::shutdown`] had been called.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use tokio::io::AsyncRead;
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tracing::{Instrument as _, info_span};

use crate::actor::{self, Request};
use crate::command::{
    Answer, ChannelLifetime, CommandError, CommandKind, CommandResult, Outcome, Payload, Requested, TextOutcome,
    TextTarget,
};
use crate::config::{BotConfig, ConfigError, VoiceReceive};
use crate::connect::{ConnectError, Connector, TcpTlsConnector};
use crate::event::Events;
use crate::ids::{ChannelId, ConnectionSeq, SessionId};
use crate::state::{Channel, ServerState, User};
use crate::stats::{BotStats, OutcomeKind, StatsAtomics};
use crate::trust::CertificateOutcome;
use crate::voice::{self, Gain, PlayError, PlayRequest, Playback, VoicePackets};

/// Where a bot stands in its connection cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectionStatus {
    /// An attempt is running.
    Connecting {
        /// The number of the attempt since the last stable connection (1 for the first).
        attempt: u32,
    },
    /// The bot is connected.
    Connected {
        /// The connection.
        connection: ConnectionSeq,
        /// The bot's own session.
        own: SessionId,
    },
    /// The bot waits for the next attempt.
    Waiting {
        /// The number of the attempt that follows the wait.
        attempt: u32,
        /// When the attempt starts; a delay of 30 years or more, `Duration::MAX` included, means "no limit" and reads
        /// about 30 years ahead.
        retry_at: tokio::time::Instant,
    },
    /// The bot has stopped for good: shut down, or ended by its policy.
    Stopped,
}

/// A handle to one bot. Cloning is cheap; every method takes `&self`.
///
/// Commands fail fast with [`CommandError::NotConnected`] while the bot is not connected; use
/// [`Bot::wait_connected`] to wait. Dropping the last handle shuts the bot down.
#[derive(Clone)]
pub struct Bot {
    shared: Arc<Shared>,
}

/// What the handles share. It owns the only request sender, so dropping the last handle closes the actor's
/// request channel.
struct Shared {
    label: String,
    requests: mpsc::Sender<Request>,
    status: watch::Receiver<ConnectionStatus>,
    state: watch::Receiver<Arc<ServerState>>,
    certificate: watch::Receiver<Option<CertificateOutcome>>,
    /// Weak, so that the events end when the actor ends: a strong sender held here would keep the channel open for
    /// as long as any handle exists, and [`Events::recv`] would never report `Closed`.
    events: broadcast::WeakSender<Arc<crate::event::EventEnvelope>>,
    stats: Arc<StatsAtomics>,
    /// The raw voice queue until a consumer takes it; `None` without raw receive.
    voice_packets: Mutex<Option<VoicePackets>>,
}

impl fmt::Debug for Bot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bot")
            .field("label", &self.shared.label)
            .field("status", &self.status())
            .finish()
    }
}

impl Bot {
    /// Starts a bot that connects over TCP and TLS and retries from the start: a failed first attempt is retried
    /// with backoff like any later one. Returns at once; follow the connection through [`Events`], [`Bot::status`]
    /// or [`Bot::wait_connected`].
    ///
    /// The runtime must have its time and I/O drivers enabled (`#[tokio::main]` and `Builder::enable_all()` both do):
    /// the bot's timers and sockets panic otherwise, and only the presence of a runtime is checked here.
    ///
    /// # Errors
    ///
    /// [`ConfigError::NoRuntime`] outside a tokio runtime, or the error [`BotConfig::validate`] finds.
    pub fn spawn(config: BotConfig) -> Result<(Self, Events), ConfigError> {
        let connector = Arc::new(TcpTlsConnector::from_config(&config));
        Self::spawn_with(config, connector)
    }

    /// Like [`Bot::spawn`], over the transport of `connector`.
    ///
    /// # Errors
    ///
    /// As [`Bot::spawn`].
    pub fn spawn_with(config: BotConfig, connector: Arc<dyn Connector>) -> Result<(Self, Events), ConfigError> {
        Self::start(config, connector, None)
    }

    /// Starts a bot over TCP and TLS and waits for its first connection, which must succeed: the first failed
    /// attempt is returned and no bot is left running. Later losses are retried as the reconnect policy says.
    ///
    /// The returned [`Events`] already holds the events of the first attempt, `Connected` included.
    ///
    /// The runtime must have its time and I/O drivers enabled, as for [`Bot::spawn`].
    ///
    /// # Errors
    ///
    /// [`ConnectError::Config`] for an unusable configuration, otherwise the error of the first attempt.
    pub async fn connect(config: BotConfig) -> Result<(Self, Events), ConnectError> {
        let connector = Arc::new(TcpTlsConnector::from_config(&config));
        Self::connect_with(config, connector).await
    }

    /// Like [`Bot::connect`], over the transport of `connector`.
    ///
    /// # Errors
    ///
    /// As [`Bot::connect`].
    pub async fn connect_with(
        config: BotConfig,
        connector: Arc<dyn Connector>,
    ) -> Result<(Self, Events), ConnectError> {
        let (first_tx, first_rx) = oneshot::channel();
        let (bot, events) = Self::start(config, connector, Some(first_tx))?;
        match first_rx.await {
            Ok(Ok(_connection)) => Ok((bot, events)),
            Ok(Err(error)) => Err(error),
            // The actor ended without an answer: it was shut down.
            Err(_) => Err(ConnectError::Shutdown),
        }
    }

    fn start(
        config: BotConfig,
        connector: Arc<dyn Connector>,
        first: Option<oneshot::Sender<Result<ConnectionSeq, ConnectError>>>,
    ) -> Result<(Self, Events), ConfigError> {
        let runtime = Handle::try_current().map_err(|_| ConfigError::NoRuntime)?;
        config.validate()?;
        let (requests, request_rx) = mpsc::channel(config.limits.request_queue);
        let (status_tx, status_rx) = watch::channel(ConnectionStatus::Connecting { attempt: 1 });
        let (state_tx, state_rx) = watch::channel(Arc::new(ServerState::disconnected(0)));
        let (events_tx, events_rx) = broadcast::channel(config.limits.event_capacity);
        let stats = Arc::new(StatsAtomics::default());
        let (voice_sender, voice_packets) = match config.voice.receive {
            VoiceReceive::Raw => {
                let (sender, packets) = voice::packet_channel(config.limits.voice_packet_queue);
                (Some(sender), Some(packets))
            }
            _ => (None, None),
        };
        let (certificate_tx, certificate_rx) = watch::channel(None);
        let label = config.label.clone();
        let span = info_span!("mumble_bot", bot = %label);
        let args = actor::Args {
            config: Arc::new(config),
            connector,
            requests: request_rx,
            status: status_tx,
            state: state_tx,
            events: events_tx.clone(),
            stats: Arc::clone(&stats),
            voice_packets: voice_sender,
            first,
            certificate: certificate_tx,
        };
        // The actor reports its end through the status, so the join handle is not kept.
        runtime.spawn(actor::run(args).instrument(span));
        let bot = Self {
            shared: Arc::new(Shared {
                label,
                requests,
                status: status_rx,
                state: state_rx,
                certificate: certificate_rx,
                events: events_tx.downgrade(),
                stats: Arc::clone(&stats),
                voice_packets: Mutex::new(voice_packets),
            }),
        };
        Ok((bot, Events::new(events_rx, stats)))
    }

    /// The current connection status.
    pub fn status(&self) -> ConnectionStatus {
        *self.shared.status.borrow()
    }

    /// Waits until the bot is connected and returns the connection.
    ///
    /// # Errors
    ///
    /// [`CommandError::Terminated`] when the bot has stopped.
    pub async fn wait_connected(&self) -> Result<ConnectionSeq, CommandError> {
        let mut status = self.shared.status.clone();
        let reached = status
            .wait_for(|status| matches!(status, ConnectionStatus::Connected { .. } | ConnectionStatus::Stopped))
            .await
            .map(|status| *status);
        match reached {
            Ok(ConnectionStatus::Connected { connection, .. }) => Ok(connection),
            _ => Err(CommandError::Terminated),
        }
    }

    /// The latest state snapshot: empty while the bot is not connected.
    pub fn state(&self) -> Arc<ServerState> {
        Arc::clone(&self.shared.state.borrow())
    }

    /// A receiver of state snapshots, for a consumer that wants to be woken by changes.
    pub fn watch_state(&self) -> watch::Receiver<Arc<ServerState>> {
        self.shared.state.clone()
    }

    /// A receiver of the outcome of the certificate check: `None` until an attempt has seen a certificate, then the
    /// outcome of the latest such attempt, accepted or refused.
    ///
    /// Every outcome carries a `seq`, one more than the outcome it replaces and never reset: deduplicate by it, not by
    /// `attempt`, which starts again after a stable connection.
    ///
    /// The value is written before the `Connected` or `ConnectFailed` event of the same attempt and before the status
    /// becomes `Stopped`, so a consumer that reads it when it receives the event finds it. Unlike the event stream it
    /// never lags, and it keeps its last value after the bot has stopped. A connector that reports no certificate
    /// (an in-memory one) writes nothing. An attempt that fails before TLS completes, or after the certificate was
    /// accepted and before the connection is up, leaves the previous value or its own accepted outcome as it is.
    pub fn watch_certificate(&self) -> watch::Receiver<Option<CertificateOutcome>> {
        let mut receiver = self.shared.certificate.clone();
        // A receiver starts with its current value marked as seen. An outcome written before this call is marked as
        // changed, so `changed()` returns for it at once: the caller never misses an outcome written before it
        // subscribed.
        if receiver.borrow().is_some() {
            receiver.mark_changed();
        }
        receiver
    }

    /// Subscribes to the events from now on.
    ///
    /// Subscribe before reading [`Bot::state`] and skip events whose `seq` is not above the snapshot's. On a bot that
    /// has stopped, the first [`Events::recv`] returns [`EventsError::Closed`](crate::event::EventsError::Closed).
    pub fn subscribe(&self) -> Events {
        let receiver = if let Some(sender) = self.shared.events.upgrade() {
            sender.subscribe()
        } else {
            // The actor is gone and dropped its sender: a receiver of a closed channel reports `Closed`.
            let (sender, receiver) = broadcast::channel(1);
            drop(sender);
            receiver
        };
        Events::new(receiver, Arc::clone(&self.shared.stats))
    }

    /// A copy of the counters.
    pub fn stats(&self) -> BotStats {
        self.shared.stats.snapshot()
    }

    // ---- user commands --------------------------------------------------------------------------------------

    /// Moves `user` into `channel`.
    ///
    /// Moving the bot itself goes through the rate-limited lane, moving another user does not. `Applied` carries
    /// the user as the state holds it after the command. A user already in `channel` gives
    /// `NoEffect(AlreadyInState)`; a user or channel that is absent from the state is refused before anything is
    /// sent ([`CommandError::UserNotPresent`], [`CommandError::ChannelNotPresent`]).
    pub async fn move_user(&self, user: SessionId, channel: ChannelId) -> CommandResult<Arc<User>> {
        self.user_command(CommandKind::MoveUser { user, channel }).await
    }

    /// Moves the bot into `channel`; see [`Bot::move_user`].
    ///
    /// The bot's own session is resolved when the actor accepts the command, against the connection that accepts
    /// it: a command that waited across a reconnect never moves the session number of the connection before.
    ///
    /// # Errors
    ///
    /// [`CommandError::NotConnected`] while the bot is not connected, otherwise as [`Bot::move_user`].
    pub async fn join_channel(&self, channel: ChannelId) -> CommandResult<Arc<User>> {
        self.user_command(Requested::JoinChannel(channel)).await
    }

    /// Mutes or unmutes `user` (the administrative flag, not the user's own).
    pub async fn set_mute(&self, user: SessionId, mute: bool) -> CommandResult<Arc<User>> {
        self.user_command(CommandKind::SetMute { user, mute }).await
    }

    /// Deafens or undeafens `user` (the administrative flag, not the user's own).
    pub async fn set_deaf(&self, user: SessionId, deaf: bool) -> CommandResult<Arc<User>> {
        self.user_command(CommandKind::SetDeaf { user, deaf }).await
    }

    /// Mutes or unmutes the bot itself.
    pub async fn set_self_mute(&self, mute: bool) -> CommandResult<Arc<User>> {
        self.user_command(CommandKind::SetSelfMute(mute)).await
    }

    /// Deafens or undeafens the bot itself.
    pub async fn set_self_deaf(&self, deaf: bool) -> CommandResult<Arc<User>> {
        self.user_command(CommandKind::SetSelfDeaf(deaf)).await
    }

    /// Sets the comment (HTML) of the bot itself.
    ///
    /// There is no such command for other users: on another user the server denies a non-empty comment, and it
    /// applies an empty one to the requester's own comment while telling everybody that the target's was cleared.
    pub async fn set_own_comment(&self, html: String) -> CommandResult<Arc<User>> {
        self.user_command(CommandKind::SetOwnComment(html)).await
    }

    /// Removes `user` from the server; the user can reconnect.
    pub async fn kick(&self, user: SessionId, reason: Option<String>) -> CommandResult<()> {
        self.removal(user, reason, false).await
    }

    /// Removes `user` and bans its address and certificate.
    pub async fn ban(&self, user: SessionId, reason: Option<String>) -> CommandResult<()> {
        self.removal(user, reason, true).await
    }

    async fn removal(&self, user: SessionId, reason: Option<String>, ban: bool) -> CommandResult<()> {
        self.unit_command(CommandKind::RemoveUser { user, reason, ban }).await
    }

    // ---- channel commands -----------------------------------------------------------------------------------

    /// Creates the channel `name` below `parent`; a [`ChannelLifetime::Temporary`] channel disappears
    /// when it is empty.
    ///
    /// `Applied` carries the new channel as the state holds it after the command. A temporary channel moves its
    /// creator in. A name the server refuses (invalid, or taken by a sibling) is `Denied(ChannelName)`. Two
    /// bots creating the same name concurrently: the one the server processes second is denied.
    pub async fn create_channel(
        &self,
        parent: ChannelId,
        name: String,
        lifetime: ChannelLifetime,
    ) -> CommandResult<Arc<Channel>> {
        self.channel_command(CommandKind::CreateChannel {
            parent,
            name,
            temporary: lifetime.is_temporary(),
        })
        .await
    }

    /// Renames `channel`.
    ///
    /// Renaming a channel to the name it has is `Denied(ChannelName)`: the server's sibling check includes the
    /// channel itself.
    pub async fn rename_channel(&self, channel: ChannelId, name: String) -> CommandResult<Arc<Channel>> {
        self.channel_command(CommandKind::RenameChannel { channel, name }).await
    }

    /// Sets the description (HTML) of `channel`.
    pub async fn set_channel_description(&self, channel: ChannelId, html: String) -> CommandResult<Arc<Channel>> {
        self.channel_command(CommandKind::SetChannelDescription {
            channel,
            description: html,
        })
        .await
    }

    /// Moves `channel` below `parent`. A channel already below `parent` gives `NoEffect(AlreadyInState)`.
    pub async fn move_channel(&self, channel: ChannelId, parent: ChannelId) -> CommandResult<Arc<Channel>> {
        self.channel_command(CommandKind::MoveChannel { channel, parent }).await
    }

    /// Sets the user limit of `channel`; 0 removes the limit.
    pub async fn set_channel_max_users(&self, channel: ChannelId, max_users: u32) -> CommandResult<Arc<Channel>> {
        self.channel_command(CommandKind::SetChannelMaxUsers { channel, max_users })
            .await
    }

    /// Removes `channel` with its sub-channels; the users in them move to the nearest parent they may enter.
    ///
    /// A channel message carries no actor, so a removal of the same channel by someone else inside this
    /// command's window is reported as `Applied` too: the state is as requested either way. The same holds
    /// for the other channel commands.
    pub async fn remove_channel(&self, channel: ChannelId) -> CommandResult<()> {
        self.unit_command(CommandKind::RemoveChannel(channel)).await
    }

    // ---- text and blobs -------------------------------------------------------------------------------------

    /// Sends `html` to one target.
    ///
    /// One target per call: the server drops a message with several targets entirely when it denies one.
    /// [`TextTarget::CurrentChannel`] is the channel the bot is in on the connection that accepts the command: the
    /// actor resolves it from its state, not the handle from a snapshot. The server does not
    /// echo a text to its sender, so delivery is never claimed: [`TextOutcome::NotRefused`] means no denial
    /// came back and the target still exists, which also holds for a text the server dropped silently (rate
    /// limit, filtering). Texts go through the rate-limited lane, so a burst is delayed, not dropped. Splitting a
    /// long message is the caller's job: a text above the server's limits is refused locally
    /// ([`CommandError::Rejected`]), an empty one is [`CommandError::InvalidArgument`].
    pub async fn send_text(&self, target: TextTarget, html: String) -> Result<TextOutcome, CommandError> {
        let requested = match target.recipient() {
            Some(to) => Requested::Kind(CommandKind::Text { to, message: html }),
            None => Requested::TextToCurrentChannel(html),
        };
        let result = self.send_answer(requested).await.and_then(|answer| match answer {
            Answer::Text(outcome) => Ok(outcome),
            Answer::Outcome(_) => Err(CommandError::CorrelationLost),
        });
        let kind = match &result {
            Ok(TextOutcome::NotRefused) => OutcomeKind::Applied,
            Ok(TextOutcome::Denied(_)) => OutcomeKind::Denied,
            Ok(TextOutcome::TargetGone) => OutcomeKind::NoEffect,
            Err(_) => OutcomeKind::Failed,
        };
        self.shared.stats.count_outcome(kind);
        result
    }

    /// The comment (HTML) of `user`.
    ///
    /// Answered from the state when the server sent it inline, from the in-memory or on-disk cache when the
    /// content was seen before, otherwise by asking the server. A user without a comment gives
    /// `NoEffect(Empty)`; one that left meanwhile `NoEffect(TargetGone)`.
    pub async fn user_comment(&self, user: SessionId) -> CommandResult<Arc<str>> {
        self.text_command(CommandKind::UserComment(user)).await
    }

    /// The texture (an image) of `user`; see [`Bot::user_comment`] for where the content comes from.
    pub async fn user_texture(&self, user: SessionId) -> CommandResult<Bytes> {
        let result = self
            .send(CommandKind::UserTexture(user))
            .await
            .and_then(|outcome| match outcome {
                Outcome::Applied(Payload::Bytes(bytes)) => Ok(Outcome::Applied(bytes)),
                Outcome::Applied(_) => Err(CommandError::CorrelationLost),
                Outcome::Denied(denial) => Ok(Outcome::Denied(denial)),
                Outcome::NoEffect(reason) => Ok(Outcome::NoEffect(reason)),
            });
        self.count(&result);
        result
    }

    /// The description (HTML) of `channel`; see [`Bot::user_comment`] for where the content comes from.
    pub async fn channel_description(&self, channel: ChannelId) -> CommandResult<Arc<str>> {
        self.text_command(CommandKind::ChannelDescription(channel)).await
    }

    async fn unit_command(&self, kind: CommandKind) -> CommandResult<()> {
        let result = self.send(kind).await.and_then(|outcome| match outcome {
            Outcome::Applied(Payload::Unit) => Ok(Outcome::Applied(())),
            Outcome::Applied(_) => Err(CommandError::CorrelationLost),
            Outcome::Denied(denial) => Ok(Outcome::Denied(denial)),
            Outcome::NoEffect(reason) => Ok(Outcome::NoEffect(reason)),
        });
        self.count(&result);
        result
    }

    async fn channel_command(&self, kind: CommandKind) -> CommandResult<Arc<Channel>> {
        let result = self.send(kind).await.and_then(|outcome| match outcome {
            Outcome::Applied(Payload::Channel(channel)) => Ok(Outcome::Applied(channel)),
            Outcome::Applied(_) => Err(CommandError::CorrelationLost),
            Outcome::Denied(denial) => Ok(Outcome::Denied(denial)),
            Outcome::NoEffect(reason) => Ok(Outcome::NoEffect(reason)),
        });
        self.count(&result);
        result
    }

    async fn text_command(&self, kind: CommandKind) -> CommandResult<Arc<str>> {
        let result = self.send(kind).await.and_then(|outcome| match outcome {
            Outcome::Applied(Payload::Text(text)) => Ok(Outcome::Applied(text)),
            Outcome::Applied(_) => Err(CommandError::CorrelationLost),
            Outcome::Denied(denial) => Ok(Outcome::Denied(denial)),
            Outcome::NoEffect(reason) => Ok(Outcome::NoEffect(reason)),
        });
        self.count(&result);
        result
    }

    async fn user_command(&self, kind: impl Into<Requested>) -> CommandResult<Arc<User>> {
        let result = self.send(kind).await.and_then(|outcome| match outcome {
            Outcome::Applied(Payload::User(user)) => Ok(Outcome::Applied(user)),
            Outcome::Applied(_) => Err(CommandError::CorrelationLost),
            Outcome::Denied(denial) => Ok(Outcome::Denied(denial)),
            Outcome::NoEffect(reason) => Ok(Outcome::NoEffect(reason)),
        });
        self.count(&result);
        result
    }

    /// Hands a command to the actor and waits for its definite answer.
    ///
    /// Dropping the future before the command is written sends nothing; after that the command completes on the
    /// server and its window is consumed all the same.
    async fn send(&self, kind: impl Into<Requested>) -> CommandResult<Payload> {
        match self.send_answer(kind).await? {
            Answer::Outcome(outcome) => Ok(outcome),
            // A text answer to a non-text command cannot be matched to it.
            Answer::Text(_) => Err(CommandError::CorrelationLost),
        }
    }

    async fn send_answer(&self, kind: impl Into<Requested>) -> Result<Answer, CommandError> {
        let (reply, answer) = oneshot::channel();
        self.shared
            .requests
            .send(Request::Command {
                kind: kind.into(),
                reply,
            })
            .await
            .map_err(|_| CommandError::Terminated)?;
        // The actor dropped the reply sender: it ended without answering.
        answer.await.unwrap_or(Err(CommandError::Terminated))
    }

    fn count<T>(&self, result: &CommandResult<T>) {
        let kind = match result {
            Ok(Outcome::Applied(_)) => OutcomeKind::Applied,
            Ok(Outcome::Denied(_)) => OutcomeKind::Denied,
            Ok(Outcome::NoEffect(_)) => OutcomeKind::NoEffect,
            Err(_) => OutcomeKind::Failed,
        };
        self.shared.stats.count_outcome(kind);
    }

    // ---- voice ----------------------------------------------------------------------------------------------

    /// Plays `pcm` into the channel the bot is in: signed 16-bit little-endian samples at 48 kHz, interleaved as
    /// many channels as [`VoiceConfig::channels`](crate::config::VoiceConfig::channels) says. Returns once the
    /// playback has started.
    ///
    /// The source is read one frame of 20 ms at a time as the frames are due, so a slow source delays the audio
    /// instead of filling memory, and a live source (a pipe) plays as it arrives. The end of the source pads a
    /// partial last frame with silence. A terminator frame ends every talk spurt (the end of the source, a stop, a
    /// pause longer than 100 ms) so other clients stop showing the bot as talking.
    ///
    /// One playback runs at a time: a second call ends the first with [`PlaybackEnd::Replaced`](crate::voice::PlaybackEnd::Replaced). Dropping the
    /// returned [`Playback`] does not stop it; the playback also ends with [`PlaybackEnd::Disconnected`](crate::voice::PlaybackEnd::Disconnected) when the
    /// connection ends. Voice goes over UDP while UDP works and through the TCP tunnel otherwise
    /// ([`UdpMode`](crate::config::UdpMode)).
    ///
    /// The server silently drops the audio of a user who is muted, suppressed or self-muted, and the bot does not
    /// check: the playback runs, nobody hears it.
    ///
    /// # Errors
    ///
    /// [`PlayError::NotConnected`] while the bot is not connected, [`PlayError::VoiceUnavailable`] when this
    /// connection cannot carry voice (see [`VoiceUnavailable`](crate::voice::VoiceUnavailable)), and
    /// [`PlayError::Terminated`] when the bot has stopped.
    pub async fn play<R>(&self, pcm: R, gain: Gain) -> Result<Playback, PlayError>
    where
        R: AsyncRead + Send + Unpin + 'static,
    {
        let (reply, answer) = oneshot::channel();
        let request = PlayRequest {
            source: Box::new(pcm),
            gain,
            reply,
        };
        self.shared
            .requests
            .send(Request::Play(Box::new(request)))
            .await
            .map_err(|_| PlayError::Terminated)?;
        match answer.await {
            Ok(result) => result,
            // The request was dropped unanswered: the connection ended, or the actor did.
            Err(_) if matches!(self.status(), ConnectionStatus::Stopped) => Err(PlayError::Terminated),
            Err(_) => Err(PlayError::NotConnected),
        }
    }

    /// Sets the total bandwidth voice asks for, in bits per second, capped by the server's maximum.
    ///
    /// The Opus bitrate follows at once (the per-packet overhead is subtracted, see [`VoiceConfig::bandwidth`]) and
    /// the value applies to later connections too. A value below what voice needs (22.8 kb/s over UDP, 27.6 kb/s
    /// through the tunnel) ends a running playback with [`PlaybackEnd::BandwidthTooLow`](crate::voice::PlaybackEnd::BandwidthTooLow) and makes
    /// [`Bot::play`] fail with [`VoiceUnavailable::BandwidthTooLow`](crate::voice::VoiceUnavailable::BandwidthTooLow)
    /// until it is raised.
    ///
    /// The value reaches the voice task as the latest one, never queued behind other commands and never dropped:
    /// several calls in a row coalesce to the last, and a value set while a frame is being planned applies from the
    /// next frame.
    ///
    /// # Errors
    ///
    /// [`CommandError::Terminated`] when the bot has stopped. The setting is stored while the bot is not connected.
    ///
    /// [`VoiceConfig::bandwidth`]: crate::config::VoiceConfig::bandwidth
    pub async fn set_bandwidth(&self, bits_per_second: u32) -> Result<(), CommandError> {
        let (reply, answer) = oneshot::channel();
        self.shared
            .requests
            .send(Request::SetBandwidth { bits_per_second, reply })
            .await
            .map_err(|_| CommandError::Terminated)?;
        answer.await.map_err(|_| CommandError::Terminated)
    }

    /// The queue of raw voice packets of other users, with [`VoiceReceive::Raw`].
    ///
    /// Returns the queue the first time and `None` afterwards, and always `None` while receive is off: one consumer
    /// reads it. Packets are queued from the start, whether or not this has been called, until
    /// `ResourceLimits::voice_packet_queue` is reached; later ones are dropped and counted in
    /// [`BotStats::voice_packets_dropped`](crate::stats::BotStats::voice_packets_dropped). Only audio of sessions in
    /// [`Bot::state`] is delivered, and nothing is decoded. The queue lasts across reconnects.
    pub fn voice_packets(&self) -> Option<VoicePackets> {
        self.shared
            .voice_packets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Shuts the bot down and waits until it has stopped. Idempotent.
    ///
    /// Commands in flight get up to `Timeouts::shutdown_drain` to finish, then the connection is closed cleanly and
    /// the actor ends; a handle used afterwards reports [`CommandError::Terminated`] or
    /// [`CommandError::NotConnected`].
    pub async fn shutdown(&self) {
        // A closed channel means that the actor has already ended.
        let _ = self.shared.requests.send(Request::Shutdown).await;
        let mut status = self.shared.status.clone();
        // An error means that the actor dropped its sender, which it only does when it ends.
        let _ = status
            .wait_for(|status| matches!(status, ConnectionStatus::Stopped))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::time::Duration;

    use mumble_bot_fake::FakeServer;
    use tokio::time::sleep;

    use super::*;
    use crate::budget::ConnectionBudget;
    use crate::config::ServerAddress;
    use crate::connect::Transport;

    struct Fake(FakeServer);

    impl Connector for Fake {
        fn connect<'a>(
            &'a self,
            _server: &'a ServerAddress,
            _budget: &'a ConnectionBudget,
        ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
            Box::pin(async move {
                let (_, stream) = self.0.connect();
                Ok(Transport {
                    stream: Box::new(stream),
                    udp_peer: None,
                })
            })
        }
    }

    fn config() -> BotConfig {
        BotConfig::new("mumble.example.org", 64738, "alice").with_connection_budget(ConnectionBudget::unlimited())
    }

    #[tokio::test(start_paused = true)]
    async fn actor_panic_publishes_stopped() {
        let (bot, mut events) = Bot::spawn_with(config(), Arc::new(Fake(FakeServer::new()))).unwrap();
        bot.wait_connected().await.unwrap();
        bot.shared.requests.send(Request::Panic).await.unwrap();
        sleep(Duration::from_millis(10)).await;
        // The guard publishes `Stopped` while the panic unwinds.
        assert_eq!(bot.wait_connected().await, Err(CommandError::Terminated));
        assert_eq!(bot.status(), ConnectionStatus::Stopped);
        // Later requests find nobody, and a shutdown still returns.
        sleep(Duration::from_millis(10)).await;
        assert!(bot.shared.requests.send(Request::Shutdown).await.is_err());
        bot.shutdown().await;
        // The events of the dead actor end.
        drop(bot);
        while events.recv().await.is_ok() {}
    }

    #[tokio::test(start_paused = true)]
    async fn the_panic_while_connecting_also_stops() {
        let server = FakeServer::new();
        server.hang_next();
        let (bot, _events) = Bot::spawn_with(config(), Arc::new(Fake(server))).unwrap();
        sleep(Duration::from_millis(10)).await;
        bot.shared.requests.send(Request::Panic).await.unwrap();
        assert_eq!(bot.wait_connected().await, Err(CommandError::Terminated));
    }

    /// Sets a flag when it is dropped.
    struct DropFlag(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// A connector whose connect never completes and drops its flag when the future is dropped.
    struct Hanging(Arc<std::sync::atomic::AtomicBool>);

    impl Connector for Hanging {
        fn connect<'a>(
            &'a self,
            _server: &'a ServerAddress,
            _budget: &'a ConnectionBudget,
        ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
            let flag = DropFlag(Arc::clone(&self.0));
            Box::pin(async move {
                let _flag = flag;
                std::future::pending().await
            })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_panicking_actor_aborts_the_connect_task() {
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (bot, _events) = Bot::spawn_with(config(), Arc::new(Hanging(Arc::clone(&dropped)))).unwrap();
        sleep(Duration::from_millis(10)).await;
        assert!(
            !dropped.load(std::sync::atomic::Ordering::SeqCst),
            "the attempt is still running"
        );
        bot.shared.requests.send(Request::Panic).await.unwrap();
        // The wait stays inside the runtime: dropping the runtime would also drop an orphaned task and set the flag
        // for the wrong reason.
        for _ in 0..100 {
            if dropped.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert!(
            dropped.load(std::sync::atomic::Ordering::SeqCst),
            "the connect task outlives the actor that spawned it"
        );
        assert_eq!(bot.wait_connected().await, Err(CommandError::Terminated));
    }

    #[tokio::test]
    async fn status_and_debug_show_the_label() {
        let config = config().with_label("music");
        let (bot, _events) = Bot::spawn_with(config, Arc::new(Fake(FakeServer::new()))).unwrap();
        let text = format!("{bot:?}");
        assert!(text.contains("music"), "{text}");
        bot.shutdown().await;
        assert_eq!(bot.status(), ConnectionStatus::Stopped);
    }

    /// A handle whose requests arrive on the returned receiver, with no actor behind it, and whose status is
    /// `status`.
    fn handle_without_actor(status: ConnectionStatus) -> (Bot, mpsc::Receiver<Request>) {
        let (requests, request_rx) = mpsc::channel(4);
        let (_status, status_rx) = watch::channel(status);
        let (_state, state_rx) = watch::channel(Arc::new(ServerState::disconnected(0)));
        let (events, _) = broadcast::channel(1);
        let bot = Bot {
            shared: Arc::new(Shared {
                label: "test".into(),
                requests,
                status: status_rx,
                state: state_rx,
                certificate: watch::channel(None).1,
                events: events.downgrade(),
                stats: Arc::default(),
                voice_packets: Mutex::new(None),
            }),
        };
        (bot, request_rx)
    }

    /// Connected as session 1, a number that a later connection can give to somebody else.
    fn connected() -> ConnectionStatus {
        ConnectionStatus::Connected {
            connection: ConnectionSeq::new(1),
            own: SessionId(1),
        }
    }

    /// The request the one call hands to the actor; the call is answered `Terminated`.
    async fn sent_request<F: Future>(call: F, requests: &mut mpsc::Receiver<Request>) -> Requested {
        let mut call = std::pin::pin!(call);
        let request = tokio::select! {
            _ = &mut call => panic!("the call ended before it sent a command"),
            request = requests.recv() => request,
        };
        let Some(Request::Command { kind, reply }) = request else {
            panic!("no command was sent");
        };
        // The reply sender is dropped, so the call ends; it has nothing more to say.
        drop(reply);
        call.await;
        kind
    }

    #[tokio::test]
    async fn join_channel_carries_no_session() {
        let (bot, mut requests) = handle_without_actor(connected());
        let sent = sent_request(bot.join_channel(ChannelId(3)), &mut requests).await;
        assert_eq!(sent, Requested::JoinChannel(ChannelId(3)));
    }

    #[tokio::test]
    async fn the_handle_does_not_decide_on_connectivity_for_the_two_unresolved_commands() {
        // Only the actor knows whether a connection accepts the command, so a status that is not `Connected` does
        // not make the handle refuse it; the actor answers `NotConnected`.
        for status in [
            ConnectionStatus::Connecting { attempt: 2 },
            ConnectionStatus::Waiting {
                attempt: 1,
                retry_at: tokio::time::Instant::now(),
            },
        ] {
            let (bot, mut requests) = handle_without_actor(status);
            let sent = sent_request(bot.join_channel(ChannelId(3)), &mut requests).await;
            assert_eq!(sent, Requested::JoinChannel(ChannelId(3)));
            let sent = sent_request(bot.send_text(TextTarget::CurrentChannel, "hi".into()), &mut requests).await;
            assert_eq!(sent, Requested::TextToCurrentChannel("hi".into()));
        }
    }

    #[tokio::test]
    async fn send_text_to_the_current_channel_sends_the_target_unresolved() {
        let (bot, mut requests) = handle_without_actor(connected());
        let sent = sent_request(bot.send_text(TextTarget::CurrentChannel, "hi".into()), &mut requests).await;
        assert_eq!(sent, Requested::TextToCurrentChannel("hi".into()));
    }

    #[tokio::test]
    async fn send_text_to_a_fixed_target_is_resolved_by_the_handle_alone() {
        let (bot, mut requests) = handle_without_actor(connected());
        let sent = sent_request(
            bot.send_text(TextTarget::Channel(ChannelId(7)), "hi".into()),
            &mut requests,
        )
        .await;
        assert_eq!(
            sent,
            Requested::Kind(CommandKind::Text {
                to: crate::command::Recipient::Channel(ChannelId(7)),
                message: "hi".into()
            })
        );
    }
}
