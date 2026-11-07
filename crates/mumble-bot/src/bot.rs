//! The `Bot` handle.
//!
//! A [`Bot`] is a cheap, cloneable handle to the actor task of one bot. The actor lives across reconnects; the
//! handle reads what the actor publishes (status, state snapshots, events, statistics) and sends it requests.
//! When the last handle is dropped the bot shuts down as if [`Bot::shutdown`] had been called.

use std::fmt;
use std::sync::Arc;

use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tracing::{Instrument as _, info_span};

use crate::actor::{self, Request};
use crate::command::CommandError;
use crate::config::{BotConfig, ConfigError};
use crate::connect::{ConnectError, Connector, TcpTlsConnector};
use crate::event::Events;
use crate::ids::{ConnectionSeq, SessionId};
use crate::state::ServerState;
use crate::stats::{BotStats, StatsAtomics};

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
        /// When the attempt starts.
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
    events: broadcast::Sender<Arc<crate::event::EventEnvelope>>,
    stats: Arc<StatsAtomics>,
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
            first,
        };
        // The actor reports its end through the status, so the join handle is not kept.
        runtime.spawn(actor::run(args).instrument(span));
        let bot = Self {
            shared: Arc::new(Shared {
                label,
                requests,
                status: status_rx,
                state: state_rx,
                events: events_tx,
                stats: Arc::clone(&stats),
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

    /// Subscribes to the events from now on.
    ///
    /// Subscribe before reading [`Bot::state`] and skip events whose `seq` is not above the snapshot's.
    pub fn subscribe(&self) -> Events {
        Events::new(self.shared.events.subscribe(), Arc::clone(&self.shared.stats))
    }

    /// A copy of the counters.
    pub fn stats(&self) -> BotStats {
        self.shared.stats.snapshot()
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

    #[tokio::test]
    async fn status_and_debug_show_the_label() {
        let config = config().with_label("music");
        let (bot, _events) = Bot::spawn_with(config, Arc::new(Fake(FakeServer::new()))).unwrap();
        let text = format!("{bot:?}");
        assert!(text.contains("music"), "{text}");
        bot.shutdown().await;
        assert_eq!(bot.status(), ConnectionStatus::Stopped);
    }
}
