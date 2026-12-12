#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! A shutdown during a connection attempt must not leave a certificate outcome behind `Stopped`.
//!
//! The attempt runs in a task of its own; it publishes the outcome of the certificate check in the same poll in which
//! the connector's future returns. A shutdown aborts the task and must wait for it, or the outcome of a poll that was
//! already running on another worker is written after the status reads `Stopped`. On a current-thread runtime an
//! abort and a poll never overlap, so the test builds a multi-thread runtime of its own and holds the poll open on
//! purpose: the connector blocks its worker, synchronously, inside the poll that returns the transport.

use std::future::Future;
use std::pin::Pin;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use mumble_bot::bot::{Bot, ConnectionStatus};
use mumble_bot::budget::ConnectionBudget;
use mumble_bot::config::{BotConfig, ServerAddress};
use mumble_bot::connect::{ConnectError, Connector, Transport};
use mumble_bot::trust::{ServerCertificate, TrustBasis};
use mumble_bot_fake::FakeServer;

/// How long the shutdown is given to report `Stopped` while the poll is held (a bound on a negative observation).
const HELD_WINDOW: Duration = Duration::from_millis(200);

/// How long anything that must happen does get before the test gives up.
const LIMIT: Duration = Duration::from_secs(20);

/// A connector whose future signals that it is inside its poll, blocks the worker thread until released and then
/// returns a transport with a certificate report.
struct Blocking {
    server: FakeServer,
    entered: Mutex<Sender<()>>,
    release: Mutex<Receiver<()>>,
}

impl Connector for Blocking {
    fn connect<'a>(
        &'a self,
        _server: &'a ServerAddress,
        _budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
        Box::pin(async move {
            self.entered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .send(())
                .expect("the test is listening");
            // Test code: this blocks one worker of three, on purpose, to hold the poll open.
            self.release
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .recv_timeout(LIMIT)
                .expect("the test released the poll");
            let (_, stream) = self.server.connect();
            let pin = format!("sha256:{}", "ab".repeat(32)).parse().unwrap();
            Ok(Transport::new(Box::new(stream)).with_certificate(ServerCertificate::new(pin, TrustBasis::NotChecked)))
        })
    }
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < LIMIT, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn no_certificate_outcome_after_stopped() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let connector = Arc::new(Blocking {
        server: FakeServer::new(),
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
    });
    let config =
        BotConfig::new("mumble.example.org", 64738, "alice").with_connection_budget(ConnectionBudget::unlimited());
    let (bot, _events) = Bot::spawn_with(config, connector).unwrap();
    let outcomes = bot.watch_certificate();

    // The connection task is inside its poll, with a worker blocked in it.
    entered_rx.recv_timeout(LIMIT).expect("the attempt started");
    assert!(
        outcomes.borrow().is_none(),
        "nothing is published before the poll returns"
    );

    let stopper = bot.clone();
    let shutdown = runtime.spawn(async move { stopper.shutdown().await });

    // While the poll is held, the shutdown has to wait for the task: `Stopped` must not show.
    let start = Instant::now();
    while start.elapsed() < HELD_WINDOW {
        assert_ne!(
            bot.status(),
            ConnectionStatus::Stopped,
            "Stopped was reported while the connection task was still running"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    // Let the poll finish: it publishes the outcome of the check, then the abort takes effect.
    release_tx.send(()).unwrap();
    wait_until("the status to read Stopped", || {
        bot.status() == ConnectionStatus::Stopped
    });
    let at_stop = outcomes.borrow().clone();
    runtime.block_on(shutdown).unwrap();

    // Whatever the poll wrote, it wrote before `Stopped`: nothing arrives afterwards.
    std::thread::sleep(HELD_WINDOW);
    assert_eq!(
        outcomes.borrow().as_ref().map(|outcome| outcome.seq),
        at_stop.as_ref().map(|outcome| outcome.seq),
        "a certificate outcome was published after Stopped"
    );
    runtime.shutdown_timeout(Duration::from_secs(5));
}
