//! The actor task that owns the state and the command pipeline of one bot.
//!
//! One actor lives across the reconnects of a bot. It owns the state cache, the connection counter and the
//! reconnect backoff, and moves through [`Phase`]s: waiting for the next attempt, connecting (the handshake runs in
//! a task of its own, so the actor keeps serving requests), connected, and finally stopped. It only ever awaits the
//! arms of one `select!` and never waits for a consumer of its events.

mod commands;
mod live;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use mumble_client::handshake::HandshakeOutcome;
use mumble_client::message::Message;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until};
use tracing::{debug, info, warn};
use zeroize::Zeroize;

use self::live::Live;
use crate::backoff::Backoff;
use crate::blob::BlobCache;
use crate::blob_store::BlobStore;
use crate::bot::ConnectionStatus;
use crate::clock;
use crate::command::{CommandError, Reply, Requested};
use crate::config::{BotConfig, ConfigError, ReconnectPolicy, RejectPolicy};
use crate::connect::{ConnectError, Connector, Established, establish_reporting};
use crate::event::{Event, EventEnvelope};
use crate::ids::{ConnectionSeq, SessionId};
use crate::state::{ServerState, StateError, StateLimits, StateMut};
use crate::stats::{StatsAtomics, Welford};
use crate::task::AbortOnDrop;
use crate::trust::CertificateOutcome;
use crate::voice::{ConnectionVoice, PlayError, PlayRequest, RawSink, VoicePacket};

/// What a [`Bot`](crate::bot::Bot) handle asks of the actor.
#[derive(Debug)]
pub(crate) enum Request {
    /// Send a command and answer it through `reply`.
    Command { kind: Requested, reply: Reply },
    /// Start a playback.
    Play(Box<PlayRequest>),
    /// Set the bandwidth voice asks for, now and on later connections.
    SetBandwidth {
        bits_per_second: u32,
        reply: oneshot::Sender<()>,
    },
    /// Stop: finish what is in flight, close the connection, end the actor.
    Shutdown,
    /// Makes the actor panic, to test that the status still ends in `Stopped`.
    #[cfg(test)]
    Panic,
}

/// What the actor is doing.
#[derive(Debug)]
enum Phase {
    /// Waiting for the delay before the next attempt to elapse.
    Waiting { until: Instant },
    /// The handshake of attempt `attempt` is running in `task`.
    Connecting {
        attempt: u32,
        task: AbortOnDrop<Result<Established, ConnectError>>,
    },
    /// A connection is up.
    Connected(Box<Live>),
    /// The actor is done.
    Stopped,
}

/// Everything [`run`] needs; the `Bot` side keeps the other ends.
pub(crate) struct Args {
    pub(crate) config: Arc<BotConfig>,
    pub(crate) connector: Arc<dyn Connector>,
    pub(crate) requests: mpsc::Receiver<Request>,
    pub(crate) status: watch::Sender<ConnectionStatus>,
    pub(crate) state: watch::Sender<Arc<ServerState>>,
    pub(crate) events: broadcast::Sender<Arc<EventEnvelope>>,
    pub(crate) stats: Arc<StatsAtomics>,
    /// The queue of raw voice packets; `None` unless the bot receives raw voice.
    pub(crate) voice_packets: Option<mpsc::Sender<VoicePacket>>,
    /// Answers `Bot::connect`: the first attempt's result. With it, a failed first attempt ends the bot.
    pub(crate) first: Option<oneshot::Sender<Result<ConnectionSeq, ConnectError>>>,
    /// Where the outcome of each certificate check is published.
    pub(crate) certificate: watch::Sender<Option<CertificateOutcome>>,
}

/// Publishes `Stopped` when the actor ends, however it ends (a panic included).
struct StopGuard(watch::Sender<ConnectionStatus>);

impl Drop for StopGuard {
    fn drop(&mut self) {
        self.0.send_replace(ConnectionStatus::Stopped);
    }
}

/// Runs the actor until the bot stops.
pub(crate) async fn run(args: Args) {
    let _guard = StopGuard(args.status.clone());
    let mut actor = Actor::new(args);
    actor.begin_connect(false);
    while !matches!(actor.phase, Phase::Stopped) {
        actor.step().await;
    }
    actor.finish();
}

/// The result of waiting in a phase that holds no connection.
enum Idle {
    /// A request arrived (`None`: every `Bot` handle is gone).
    Request(Option<Request>),
    /// The phase's own event happened.
    Due,
}

struct Actor {
    config: Arc<BotConfig>,
    connector: Arc<dyn Connector>,
    requests: mpsc::Receiver<Request>,
    status: watch::Sender<ConnectionStatus>,
    state_tx: watch::Sender<Arc<ServerState>>,
    events: broadcast::Sender<Arc<EventEnvelope>>,
    stats: Arc<StatsAtomics>,
    voice_packets: Option<mpsc::Sender<VoicePacket>>,
    first: Option<oneshot::Sender<Result<ConnectionSeq, ConnectError>>>,
    backoff: Backoff,
    state: StateMut,
    /// The `seq` of the last event published.
    seq: u64,
    /// The last connection counter handed out.
    connection: ConnectionSeq,
    /// The attempts started since the last stable connection.
    attempt: u32,
    /// Round trips of TCP pings, across connections.
    rtt: Welford,
    /// Whether the request channel is still open (it closes when the last `Bot` handle is dropped).
    requests_open: bool,
    /// Set once a shutdown has begun, so that the end of the connection does not schedule a retry.
    stopping: bool,
    /// The bandwidth voice asks for, in bits per second, across connections. Every voice task subscribes: a change
    /// reaches it as the latest value and is never queued or dropped.
    bandwidth: watch::Sender<u32>,
    /// The outcome of the certificate check of the latest attempt that saw a certificate. Written by the connection
    /// task before the attempt's result reaches the actor, so before the matching event.
    certificate: Arc<watch::Sender<Option<CertificateOutcome>>>,
    /// Whether UDP was found broken on an earlier connection: the next one starts on the tunnel. In memory for the
    /// bot's runtime only, never persisted.
    udp_broken: Arc<AtomicBool>,
    /// Blob content by hash, across connections.
    blobs: BlobCache,
    /// The on-disk blob cache, when the configuration names a directory.
    store: Option<BlobStore>,
    phase: Phase,
}

impl Actor {
    fn new(args: Args) -> Self {
        let Args {
            config,
            connector,
            requests,
            status,
            state,
            events,
            stats,
            voice_packets,
            first,
            certificate,
        } = args;
        let limits = StateLimits::from(&config.limits);
        let store = config
            .blob_dir
            .as_deref()
            .map(|dir| BlobStore::spawn(dir, &config.server, Arc::clone(&stats), config.limits.blob_disk_bytes));
        Self {
            blobs: BlobCache::new(config.limits.blob_cache_bytes),
            bandwidth: watch::channel(config.voice.bandwidth).0,
            certificate: Arc::new(certificate),
            udp_broken: Arc::default(),
            store,
            backoff: Backoff::new(&config.reconnect),
            state: StateMut::disconnected(limits),
            config,
            connector,
            requests,
            status,
            state_tx: state,
            events,
            stats,
            voice_packets,
            first,
            seq: 0,
            connection: ConnectionSeq::new(0),
            attempt: 0,
            rtt: Welford::default(),
            requests_open: true,
            stopping: false,
            phase: Phase::Stopped,
        }
    }

    async fn step(&mut self) {
        match &self.phase {
            Phase::Waiting { until } => {
                let until = *until;
                self.step_waiting(until).await;
            }
            Phase::Connecting { .. } => self.step_connecting().await,
            Phase::Connected(_) => self.step_connected().await,
            Phase::Stopped => {}
        }
    }

    // ---- publishing -----------------------------------------------------------------------------------------

    /// Publishes a batch: assigns the sequence numbers, publishes the snapshot that reflects them, and only then
    /// broadcasts the events in order, so no subscriber sees an event ahead of the snapshot.
    fn publish(&mut self, connection: Option<ConnectionSeq>, events: Vec<Event>) {
        if events.is_empty() {
            return;
        }
        let envelopes: Vec<Arc<EventEnvelope>> = events
            .into_iter()
            .map(|event| {
                self.seq += 1;
                Arc::new(EventEnvelope {
                    seq: self.seq,
                    connection,
                    event,
                })
            })
            .collect();
        self.state_tx.send_replace(Arc::new(self.state.snapshot(self.seq)));
        for envelope in envelopes {
            self.broadcast(envelope);
        }
    }

    fn broadcast(&self, envelope: Arc<EventEnvelope>) {
        // An error only means that nobody subscribes.
        let _ = self.events.send(envelope);
    }

    fn set_status(&self, status: ConnectionStatus) {
        self.status.send_replace(status);
    }

    // ---- waiting and connecting -----------------------------------------------------------------------------

    async fn step_waiting(&mut self, until: Instant) {
        // `biased;`: a shutdown request is looked at before the retry timer.
        let idle = tokio::select! {
            biased;
            request = self.requests.recv() => Idle::Request(request),
            () = sleep_until(until) => Idle::Due,
        };
        match idle {
            Idle::Due => self.begin_connect(true),
            Idle::Request(request) => self.idle_request(request),
        }
    }

    async fn step_connecting(&mut self) {
        let Phase::Connecting { attempt, mut task } = std::mem::replace(&mut self.phase, Phase::Stopped) else {
            return;
        };
        // `biased;`: a shutdown request is looked at before the result of the attempt.
        let result = tokio::select! {
            biased;
            request = self.requests.recv() => Err(request),
            joined = &mut task => Ok(joined),
        };
        match result {
            Ok(Ok(Ok(established))) => self.connected(established),
            Ok(Ok(Err(error))) => self.connect_failed(attempt, error),
            Ok(Err(join_error)) => {
                warn!(%join_error, "the connection task did not finish");
                self.connect_failed(attempt, ConnectError::Internal);
            }
            Err(Some(Request::Shutdown) | None) => {
                // The credentials inside the task wipe themselves when the task is aborted. The task is
                // awaited, so a poll that was running on another worker finishes (and may write the outcome of the
                // certificate check) before the status becomes `Stopped`.
                task.abort();
                let _ = (&mut task).await;
                self.stopping = true;
                self.phase = Phase::Stopped;
            }
            Err(request) => {
                // A request that is not a shutdown leaves the attempt running.
                self.phase = Phase::Connecting { attempt, task };
                self.idle_request(request);
            }
        }
    }

    /// Handles a request while no connection is up: a shutdown ends the bot (aborting a running attempt).
    fn idle_request(&mut self, request: Option<Request>) {
        match request {
            Some(Request::Command { reply, .. }) => {
                // The caller may have stopped waiting.
                let _ = reply.send(Err(CommandError::NotConnected));
            }
            Some(Request::Play(request)) => {
                // The caller may have stopped waiting.
                let _ = request.reply.send(Err(PlayError::NotConnected));
            }
            Some(Request::SetBandwidth { bits_per_second, reply }) => {
                self.bandwidth.send_replace(bits_per_second);
                let _ = reply.send(());
            }
            Some(Request::Shutdown) | None => {
                if let Phase::Connecting { task, .. } = &self.phase {
                    // The credentials inside the task wipe themselves when the task is aborted.
                    task.abort();
                }
                self.stopping = true;
                self.phase = Phase::Stopped;
            }
            #[cfg(test)]
            Some(Request::Panic) => panic_for_test(),
        }
    }

    /// Starts an attempt. `retry` tells that it follows a wait.
    fn begin_connect(&mut self, retry: bool) {
        self.attempt = self.attempt.saturating_add(1);
        let attempt = self.attempt;
        if retry {
            self.stats.add_reconnect();
        }
        info!(attempt, "connecting");
        self.set_status(ConnectionStatus::Connecting { attempt });
        self.publish(None, vec![Event::Connecting { attempt }]);
        let connector = Arc::clone(&self.connector);
        let config = Arc::clone(&self.config);
        let certificate = Arc::clone(&self.certificate);
        let task = AbortOnDrop::new(tokio::spawn(async move {
            establish_reporting(connector.as_ref(), &config, (attempt, &certificate)).await
        }));
        self.phase = Phase::Connecting { attempt, task };
    }

    /// Takes the result of a successful attempt: builds the state, starts the connection tasks and announces it.
    fn connected(&mut self, established: Established) {
        let attempt = self.attempt;
        let connection = self.connection.next();
        let Established {
            connection: link,
            mut outcome,
            mut early,
            udp_peer,
            server_config_seen,
            certificate,
        } = established;
        // The last `ServerConfig` of the handshake overrides the bandwidth of `ServerSync`.
        let server_bandwidth = early
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::ServerConfig(config) => config.max_bandwidth,
                _ => None,
            })
            .or(outcome.max_bandwidth);
        debug!(server_config_seen, early = early.len(), "handshake complete");
        let limits = StateLimits::from(&self.config.limits);
        let state = StateMut::from_handshake(&outcome, connection, limits).and_then(|mut state| {
            state.set_server_certificate(certificate);
            // What the server sent between `ServerSync` and its `ServerConfig` belongs to the initial state; the
            // snapshot of `Connected` already holds it, so its changes are not events.
            for message in &early {
                state.apply(message)?;
            }
            Ok(state)
        });
        let state = match state {
            Ok(state) => state,
            Err(error) => {
                wipe_handshake_secrets(&mut outcome, &mut early);
                self.connect_failed(attempt, handshake_state_error(&error));
                return;
            }
        };
        self.connection = connection;
        self.state = state;
        let raw = self
            .voice_packets
            .as_ref()
            .map(|packets| RawSink::new(packets.clone(), self.state_tx.subscribe(), Arc::clone(&self.stats)));
        let voice = ConnectionVoice {
            udp_mode: self.config.voice.udp,
            udp_peer,
            known_broken: &self.udp_broken,
            raw: raw.as_ref(),
            bandwidth: &self.bandwidth,
            server_bandwidth,
            crypt_setup: outcome.crypt_setup.as_ref(),
            server_version: outcome.server_version.as_ref(),
        };
        let live = Live::start(
            link,
            &self.config,
            connection,
            SessionId(outcome.session),
            Arc::clone(&self.stats),
            voice,
        );
        // The voice task has built its session from the key material; the copies of the handshake are wiped.
        wipe_handshake_secrets(&mut outcome, &mut early);
        self.seq += 1;
        let snapshot = Arc::new(self.state.snapshot(self.seq));
        self.state_tx.send_replace(Arc::clone(&snapshot));
        self.set_status(ConnectionStatus::Connected {
            connection,
            own: SessionId(outcome.session),
        });
        info!(connection = connection.get(), session = outcome.session, "connected");
        self.broadcast(Arc::new(EventEnvelope {
            seq: self.seq,
            connection: Some(connection),
            event: Event::Connected {
                connection,
                own: SessionId(outcome.session),
                state: snapshot,
                welcome_text: outcome.welcome_text,
            },
        }));
        if let Some(first) = self.first.take() {
            // The caller of `Bot::connect` may have stopped waiting.
            let _ = first.send(Ok(connection));
        }
        self.phase = Phase::Connected(Box::new(live));
    }

    /// An attempt failed: reports it and schedules the retry the policy allows.
    fn connect_failed(&mut self, attempt: u32, error: ConnectError) {
        if let Some(first) = self.first.take() {
            // `Bot::connect` wants the first attempt to succeed: no retry, the error goes to the caller.
            self.publish(
                None,
                vec![Event::ConnectFailed {
                    attempt,
                    error: Arc::new(error.clone()),
                    retry_in: None,
                }],
            );
            log_connect_failure(&error, None, None);
            let _ = first.send(Err(error));
            self.phase = Phase::Stopped;
            return;
        }
        let retry_in = self.retry_delay(&error);
        log_connect_failure(&error, Some(attempt), retry_in);
        self.publish(
            None,
            vec![Event::ConnectFailed {
                attempt,
                error: Arc::new(error),
                retry_in,
            }],
        );
        match retry_in {
            Some(delay) => self.wait(delay),
            None => self.phase = Phase::Stopped,
        }
    }

    /// The delay before the next attempt after `error`, or `None` when the bot must not retry.
    fn retry_delay(&mut self, error: &ConnectError) -> Option<Duration> {
        retry_delay(&self.config.reconnect, &mut self.backoff, error)
    }

    /// Moves to the wait before the next attempt.
    fn wait(&mut self, delay: Duration) {
        let until = clock::deadline(Instant::now(), delay);
        let attempt = self.attempt.saturating_add(1);
        self.set_status(ConnectionStatus::Waiting {
            attempt,
            retry_at: until,
        });
        self.phase = Phase::Waiting { until };
    }

    // ---- the end --------------------------------------------------------------------------------------------

    /// Final bookkeeping when the loop ends.
    fn finish(&mut self) {
        if let Some(first) = self.first.take() {
            let _ = first.send(Err(ConnectError::Shutdown));
        }
        self.set_status(ConnectionStatus::Stopped);
        debug!("the actor ended");
    }
}

/// Wipes the key material the handshake left behind: the `CryptSetup` of the outcome and the ones among the messages
/// that followed `ServerSync`. `CryptSetup` has `Zeroize` but no `Drop`, so each copy the bot owns is wiped where it
/// ends.
fn wipe_handshake_secrets(outcome: &mut HandshakeOutcome, early: &mut [Message]) {
    outcome.crypt_setup.zeroize();
    for message in early {
        if let Message::CryptSetup(setup) = message {
            setup.zeroize();
        }
    }
}

/// Logs a failed connection attempt. The generic record of a certificate refusal carries no error text, which holds
/// the presented fingerprint: it names the kind only, and the details go to the target of the trust module, which a
/// consumer can filter as a group.
fn log_connect_failure(error: &ConnectError, attempt: Option<u32>, retry_in: Option<Duration>) {
    match (error, attempt) {
        (ConnectError::UntrustedCertificate { .. }, _) => {
            warn!(
                attempt,
                kind = "untrusted certificate",
                ?retry_in,
                "connection attempt failed"
            );
            warn!(target: crate::trust::LOG_TARGET, attempt, %error, "connection attempt refused");
        }
        (_, None) => warn!(%error, "the first connection attempt failed"),
        (_, Some(attempt)) => warn!(attempt, %error, ?retry_in, "connection attempt failed"),
    }
}

/// The delay before the next attempt after `error` under `policy`, or `None` when the bot must not retry.
///
/// A rejection for a configuration reason and a refusal for a limit are deterministic: the same server refuses again
/// until a person changes something, and every attempt spends a slot of the connection budget. Both follow
/// [`ReconnectPolicy::on_reject`] instead of the normal backoff.
fn retry_delay(policy: &ReconnectPolicy, backoff: &mut Backoff, error: &ConnectError) -> Option<Duration> {
    if !policy.enabled {
        return None;
    }
    match error {
        ConnectError::Rejected { kind, .. } if kind.is_configuration() => reject_delay(policy, backoff),
        ConnectError::Handshake(protocol) if protocol.is_limit_refusal() => reject_delay(policy, backoff),
        // A certificate a person must look at, or a trust configuration that cannot be used: another attempt
        // would only spend a connection of the budget on the same refusal.
        ConnectError::Shutdown
        | ConnectError::UntrustedCertificate { .. }
        | ConnectError::Config(ConfigError::Trust(_)) => None,
        _ => Some(backoff.next_delay()),
    }
}

/// The delay [`RejectPolicy`] gives to a deterministic refusal.
fn reject_delay(policy: &ReconnectPolicy, backoff: &mut Backoff) -> Option<Duration> {
    match policy.on_reject {
        RejectPolicy::Stop => None,
        RejectPolicy::SlowRetry => Some(backoff.max_delay()),
        RejectPolicy::Retry => Some(backoff.next_delay()),
    }
}

fn handshake_state_error(error: &StateError) -> ConnectError {
    ConnectError::Handshake(error.protocol_error())
}

#[cfg(test)]
fn panic_for_test() -> ! {
    panic!("the actor was told to panic");
}

#[cfg(test)]
mod tests {
    use mumble_client::message::SecretCryptSetup;
    use mumble_client::mumble_proto::tcp::{CryptSetup, ServerConfig};

    use super::*;
    use crate::error::ProtocolError;

    fn setup() -> SecretCryptSetup {
        CryptSetup {
            key: Some(vec![1; 16]),
            client_nonce: Some(vec![2; 16]),
            server_nonce: Some(vec![3; 16]),
        }
        .into()
    }

    fn limit_refusals() -> [ConnectError; 3] {
        [
            ConnectError::Handshake(ProtocolError::TooManyUsers { limit: 1 }),
            ConnectError::Handshake(ProtocolError::TooManyChannels { limit: 1 }),
            ConnectError::Handshake(ProtocolError::TooMuchState { limit: 1 }),
        ]
    }

    fn policy_with(on_reject: RejectPolicy) -> ReconnectPolicy {
        ReconnectPolicy {
            on_reject,
            ..ReconnectPolicy::default()
        }
    }

    #[test]
    fn a_limit_refusal_follows_the_reject_policy() {
        for error in limit_refusals() {
            let policy = policy_with(RejectPolicy::Stop);
            assert_eq!(
                retry_delay(&policy, &mut Backoff::new(&policy), &error),
                None,
                "{error:?}"
            );

            // The default policy waits the (jittered) maximum, at least half of it.
            let policy = policy_with(RejectPolicy::SlowRetry);
            let slow = retry_delay(&policy, &mut Backoff::new(&policy), &error).unwrap();
            assert!(
                slow >= policy.max_delay / 2 && slow <= policy.max_delay,
                "{error:?}: {slow:?}"
            );

            // `Retry` is the normal backoff: the first delay is within the initial delay.
            let policy = policy_with(RejectPolicy::Retry);
            let normal = retry_delay(&policy, &mut Backoff::new(&policy), &error).unwrap();
            assert!(normal <= policy.initial_delay, "{error:?}: {normal:?}");
        }
    }

    #[test]
    fn other_protocol_errors_keep_the_normal_backoff() {
        let policy = policy_with(RejectPolicy::Stop);
        for error in [
            ConnectError::Handshake(ProtocolError::MissingSession),
            ConnectError::Handshake(ProtocolError::ClosedBeforeConfiguration),
            ConnectError::Handshake(ProtocolError::FrameTooLarge { length: 1 }),
            ConnectError::Internal,
        ] {
            let delay = retry_delay(&policy, &mut Backoff::new(&policy), &error).unwrap();
            assert!(delay <= policy.initial_delay, "{error:?}: {delay:?}");
        }
    }

    #[test]
    fn a_disabled_reconnect_never_retries() {
        let policy = ReconnectPolicy {
            enabled: false,
            ..policy_with(RejectPolicy::Retry)
        };
        for error in limit_refusals() {
            assert_eq!(retry_delay(&policy, &mut Backoff::new(&policy), &error), None);
        }
    }

    #[test]
    fn the_handshake_crypt_setup_is_wiped_after_the_voice_session_starts() {
        let mut outcome = HandshakeOutcome::default();
        outcome.crypt_setup = Some(setup());
        let mut early = vec![
            Message::CryptSetup(setup()),
            Message::ServerConfig(ServerConfig {
                max_bandwidth: Some(72_000),
                ..ServerConfig::default()
            }),
        ];
        wipe_handshake_secrets(&mut outcome, &mut early);
        assert!(
            outcome
                .crypt_setup
                .as_ref()
                .is_none_or(|setup| *setup == SecretCryptSetup::default()),
            "the outcome keeps no key material"
        );
        let Message::CryptSetup(wiped) = &early[0] else {
            panic!("the message kept its type");
        };
        assert_eq!(
            *wiped,
            SecretCryptSetup::default(),
            "the early message keeps no key material"
        );
        assert!(
            matches!(&early[1], Message::ServerConfig(config) if config.max_bandwidth == Some(72_000)),
            "other messages are left alone"
        );
    }
}
