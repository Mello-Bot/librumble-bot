//! Shared helpers of the integration tests: a connector over the fake server and event helpers.
#![allow(dead_code, reason = "every test file uses a different subset of the helpers")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mumble_bot::budget::ConnectionBudget;
use mumble_bot::config::{BotConfig, ServerAddress};
use mumble_bot::connect::{ConnectError, Connector, Transport};
use mumble_bot::event::{Event, EventEnvelope, Events};
use mumble_bot_fake::{ConnId, FakeServer};
use tokio::time::{Instant, sleep, timeout};

/// How long a test waits for an event before it fails; virtual time under `start_paused`.
const EVENT_TIMEOUT: Duration = Duration::from_mins(15);

#[derive(Default)]
struct Inner {
    conns: Vec<(ConnId, Instant)>,
    failures: VecDeque<ConnectError>,
    attempts: usize,
    /// The first attempts take this long to complete their TCP connect: (how many are left, delay).
    slow: Option<(usize, Duration)>,
    /// The UDP address the transports report; `None` means a transport without a UDP path.
    udp_peer: Option<std::net::SocketAddr>,
}

/// Connects bots to a [`FakeServer`] over in-memory streams.
///
/// Like the TCP connector it charges every attempt to the connection budget first, so budget behaviour can be
/// tested without sockets. Attempts can be made to fail with [`FakeConnector::fail_next`].
pub(crate) struct FakeConnector {
    pub(crate) server: FakeServer,
    inner: Mutex<Inner>,
}

impl FakeConnector {
    pub(crate) fn new(server: FakeServer) -> Arc<Self> {
        Arc::new(Self {
            server,
            inner: Mutex::new(Inner::default()),
        })
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes the next attempt fail with `error` (after it has been charged to the budget).
    pub(crate) fn fail_next(&self, error: ConnectError) {
        self.inner().failures.push_back(error);
    }

    /// Makes the TCP connect of the next `count` attempts complete only after `delay`, as a lost SYN would. The
    /// server counts such an attempt when the connect completes.
    pub(crate) fn delay_next_connects(&self, count: usize, delay: Duration) {
        self.inner().slow = Some((count, delay));
    }

    /// Makes the transports of the next connections report `peer` as the address UDP voice goes to.
    pub(crate) fn set_udp_peer(&self, peer: Option<std::net::SocketAddr>) {
        self.inner().udp_peer = peer;
    }

    /// Every connection made, with the time it was made, in order.
    pub(crate) fn conns(&self) -> Vec<(ConnId, Instant)> {
        self.inner().conns.clone()
    }

    /// The connection made last.
    pub(crate) fn last(&self) -> Option<ConnId> {
        self.inner().conns.last().map(|&(id, _)| id)
    }

    /// Attempts made, failed ones included.
    pub(crate) fn attempts(&self) -> usize {
        self.inner().attempts
    }
}

impl Connector for FakeConnector {
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
        Box::pin(async move {
            let slot = budget.reserve(&server.host).await;
            let (failure, delay) = {
                let mut inner = self.inner();
                inner.attempts += 1;
                let delay = match inner.slow {
                    Some((left, delay)) if left > 0 => {
                        inner.slow = Some((left - 1, delay));
                        delay
                    }
                    _ => Duration::ZERO,
                };
                (inner.failures.pop_front(), delay)
            };
            sleep(delay).await;
            slot.mark().connected();
            drop(slot);
            if let Some(error) = failure {
                return Err(error);
            }
            let (id, stream) = self.server.connect();
            self.inner().conns.push((id, Instant::now()));
            let mut transport = Transport::new(Box::new(stream));
            transport.udp_peer = self.inner().udp_peer;
            Ok(transport)
        })
    }
}

/// A configuration for the fake server with an unlimited connection budget.
pub(crate) fn config() -> BotConfig {
    BotConfig::new("mumble.example.org", 64738, "alice").with_connection_budget(ConnectionBudget::unlimited())
}

/// How long [`settle`] waits, in milliseconds.
static SETTLE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Sets how long [`settle`] waits: a real server needs a few network round trips, the fake one clock tick.
pub(crate) fn set_settle(wait: Duration) {
    let millis = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
    SETTLE_MS.store(millis, std::sync::atomic::Ordering::Relaxed);
}

/// Lets every runnable task run (and, under paused time, the clock move to the next timer); on a real server it
/// also gives what the server broadcast time to arrive.
pub(crate) async fn settle() {
    sleep(Duration::from_millis(
        SETTLE_MS.load(std::sync::atomic::Ordering::Relaxed),
    ))
    .await;
}

/// Waits for the next event; fails the test instead of hanging.
pub(crate) async fn next_event(events: &mut Events) -> Arc<EventEnvelope> {
    let received = timeout(EVENT_TIMEOUT, events.recv())
        .await
        .expect("no event within the timeout");
    received.expect("the event stream ended")
}

/// Skips events until `matches` accepts one.
pub(crate) async fn event_where(events: &mut Events, matches: impl Fn(&Event) -> bool) -> Arc<EventEnvelope> {
    loop {
        let envelope = next_event(events).await;
        if matches(&envelope.event) {
            return envelope;
        }
    }
}

/// Waits for `Connected`.
pub(crate) async fn connected(events: &mut Events) -> Arc<EventEnvelope> {
    event_where(events, |event| matches!(event, Event::Connected { .. })).await
}

/// Waits for `Disconnected`.
pub(crate) async fn disconnected(events: &mut Events) -> Arc<EventEnvelope> {
    event_where(events, |event| matches!(event, Event::Disconnected { .. })).await
}
