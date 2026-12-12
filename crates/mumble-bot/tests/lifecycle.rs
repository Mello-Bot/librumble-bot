#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! Lifecycle of a bot against the fake server: connecting, snapshots and events, reconnection, liveness,
//! keep-alives and shutdown. Time is paused wherever the test is about time.

mod support;

use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use mumble_bot::bot::{Bot, ConnectionStatus};
use mumble_bot::budget::ConnectionBudget;
use mumble_bot::command::CommandError;
use mumble_bot::config::{
    BotConfig, ConfigError, FRAME_LIMIT_MIN, ReconnectPolicy, RejectPolicy, ResourceLimits, Timeouts,
};
use mumble_bot::connect::{ConnectError, RejectKind};
use mumble_bot::error::ProtocolError;
use mumble_bot::event::{DisconnectReason, Event, Events, EventsError};
use mumble_bot::ids::{ChannelId, SessionId};
use mumble_bot_fake::{ConnId, FakeServer, Script};
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp::reject::RejectType;
use mumble_client::mumble_proto::tcp::{
    PermissionDenied, Ping, ServerConfig, ServerSync, TextMessage, UserRemove, UserState,
};
use support::{FakeConnector, config, connected, disconnected, event_where, next_event, settle};
use tokio::time::{Instant, sleep, timeout};

fn user_state(session: u32, name: &str, channel: u32) -> Message {
    Message::UserState(UserState {
        session: Some(session),
        name: Some(name.to_owned()),
        channel_id: Some(channel),
        ..UserState::default()
    })
}

fn pings(server: &FakeServer, conn: ConnId) -> usize {
    server
        .received_messages(conn)
        .iter()
        .filter(|message| matches!(message, Message::Ping(_)))
        .count()
}

/// Shuts the bot down; a bot that does not stop fails the test instead of hanging it.
async fn stop(bot: &Bot) {
    timeout(Duration::from_mins(5), bot.shutdown())
        .await
        .expect("the bot did not stop");
}

async fn quiet(events: &mut Events) -> bool {
    timeout(Duration::from_millis(100), events.recv()).await.is_err()
}

fn policy(on_reject: RejectPolicy) -> ReconnectPolicy {
    let mut policy = ReconnectPolicy::default();
    policy.on_reject = on_reject;
    policy
}

async fn connect_fake() -> (Bot, Events, FakeServer, Arc<FakeConnector>, ConnId) {
    let server = FakeServer::builder()
        .channel(1, 0, "Lobby")
        .user(7, "bob", 1)
        .welcome_text("welcome")
        .build();
    let connector = FakeConnector::new(server.clone());
    let (bot, events) = Bot::connect_with(config(), connector.clone()).await.unwrap();
    let conn = connector.last().unwrap();
    (bot, events, server, connector, conn)
}

// ---- connecting ---------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn connect_publishes_snapshot_and_connected_event() {
    let (bot, mut events, _server, _connector, _conn) = connect_fake().await;
    let first = next_event(&mut events).await;
    assert!(matches!(first.event, Event::Connecting { attempt: 1 }), "{first:?}");
    assert_eq!(first.connection, None);
    let envelope = next_event(&mut events).await;
    let Event::Connected {
        connection,
        own,
        state,
        welcome_text,
    } = &envelope.event
    else {
        panic!("{envelope:?}");
    };
    assert_eq!(connection.get(), 1);
    assert_eq!(envelope.connection, Some(*connection));
    assert_eq!(welcome_text.as_deref(), Some("welcome"));
    assert!(envelope.seq > first.seq);

    // The snapshot the event carries is the one published, and it is complete without any join event.
    assert!(Arc::ptr_eq(state, &bot.state()));
    assert_eq!(bot.state().seq(), envelope.seq);
    assert_eq!(
        bot.status(),
        ConnectionStatus::Connected {
            connection: *connection,
            own: *own
        }
    );
    let state = bot.state();
    assert_eq!(state.own_user().unwrap().name, "alice");
    assert_eq!(state.user(SessionId(7)).unwrap().name, "bob");
    assert_eq!(state.channel(ChannelId(1)).unwrap().name, "Lobby");
    assert!(
        quiet(&mut events).await,
        "the initial users and channels produce no events"
    );
}

#[tokio::test(start_paused = true)]
async fn connected_waits_for_server_config() {
    let server = FakeServer::new();
    server.hang_next();
    let connector = FakeConnector::new(server.clone());
    let (bot, mut events) = Bot::spawn_with(config(), connector.clone()).unwrap();
    settle().await;
    let conn = connector.last().unwrap();
    server
        .push(
            conn,
            Message::ServerSync(ServerSync {
                session: Some(5),
                ..ServerSync::default()
            }),
        )
        .unwrap();
    settle().await;
    assert_eq!(bot.status(), ConnectionStatus::Connecting { attempt: 1 });
    assert!(bot.state().connection().is_none());
    let early = next_event(&mut events).await;
    assert!(matches!(early.event, Event::Connecting { .. }));
    assert!(quiet(&mut events).await, "no Connected before the ServerConfig");

    server
        .push(
            conn,
            Message::ServerConfig(ServerConfig {
                message_length: Some(1234),
                ..ServerConfig::default()
            }),
        )
        .unwrap();
    let envelope = connected(&mut events).await;
    assert!(matches!(envelope.event, Event::Connected { own: SessionId(5), .. }));
    let limit = bot.state().connection().unwrap().text_limits.message_length();
    assert_eq!(limit.map(std::num::NonZeroU32::get), Some(1234));
}

#[tokio::test(start_paused = true)]
async fn connect_returns_rejected_and_leaves_no_bot_running() {
    let server = FakeServer::new();
    server.reject_next(RejectType::ServerFull, "no room");
    let connector = FakeConnector::new(server);
    let error = Bot::connect_with(config(), connector.clone()).await.unwrap_err();
    match error {
        ConnectError::Rejected { kind, reason } => {
            assert_eq!(kind, RejectKind::ServerFull);
            assert_eq!(reason.as_deref(), Some("no room"));
        }
        other => panic!("{other:?}"),
    }
    sleep(Duration::from_mins(10)).await;
    assert_eq!(connector.attempts(), 1, "no retry after the first failure");
}

#[tokio::test(start_paused = true)]
async fn connect_with_an_invalid_configuration_reports_it() {
    let connector = FakeConnector::new(FakeServer::new());
    let bad = BotConfig::new("mumble.example.org", 64738, "SuperUser");
    let error = Bot::connect_with(bad, connector.clone()).await.unwrap_err();
    assert!(
        matches!(error, ConnectError::Config(ConfigError::SuperUserUsername)),
        "{error:?}"
    );
    assert_eq!(connector.attempts(), 0);
}

#[test]
fn spawn_outside_a_runtime_is_an_error() {
    let error = Bot::spawn(config()).unwrap_err();
    assert_eq!(error, ConfigError::NoRuntime);
}

#[tokio::test]
async fn spawn_validates_the_configuration() {
    let bad = BotConfig::new("", 64738, "alice");
    assert!(matches!(Bot::spawn(bad), Err(ConfigError::InvalidHost(_))));
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_connect_stops_the_bot() {
    let server = FakeServer::new();
    server.hang_next();
    let connector = FakeConnector::new(server.clone());
    let attempt = timeout(Duration::from_secs(1), Bot::connect_with(config(), connector.clone())).await;
    assert!(attempt.is_err(), "the server never answers");
    settle().await;
    let conn = connector.last().unwrap();
    assert!(server.is_closed(conn), "dropping the handle aborted the attempt");
    sleep(Duration::from_mins(10)).await;
    assert_eq!(connector.attempts(), 1);
}

// ---- reconnection -------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn spawn_retries_with_backoff_and_equal_jitter_bounds() {
    let connector = FakeConnector::new(FakeServer::new());
    for _ in 0..8 {
        connector.fail_next(ConnectError::Timeout);
    }
    let (bot, mut events) = Bot::spawn_with(config(), connector.clone()).unwrap();
    for n in 0..8_u32 {
        let failed = event_where(&mut events, |event| matches!(event, Event::ConnectFailed { .. })).await;
        let Event::ConnectFailed {
            attempt,
            error,
            retry_in: Some(delay),
        } = &failed.event
        else {
            panic!("{failed:?}");
        };
        assert_eq!(*attempt, n + 1);
        assert!(matches!(**error, ConnectError::Timeout));
        let base = Duration::from_secs(1u64 << n).min(Duration::from_mins(1));
        assert!(
            *delay >= base / 2 && *delay <= base,
            "attempt {attempt}: {delay:?} is outside [{:?}, {base:?}]",
            base / 2
        );
        if let ConnectionStatus::Waiting {
            attempt: next,
            retry_at,
        } = bot.status()
        {
            assert_eq!(next, n + 2);
            assert_eq!(retry_at, Instant::now() + *delay);
        } else {
            panic!("{:?}", bot.status());
        }
        let waited_from = Instant::now();
        event_where(&mut events, |event| matches!(event, Event::Connecting { .. })).await;
        // The timer wheel rounds up to a millisecond.
        let waited = waited_from.elapsed();
        assert!(
            waited >= *delay && waited <= *delay + Duration::from_millis(1),
            "the next attempt starts when the delay is over: {waited:?} for {delay:?}"
        );
    }
    connected(&mut events).await;
    assert_eq!(bot.stats().reconnects, 8);
}

#[tokio::test(start_paused = true)]
async fn backoff_resets_after_stable_connection() {
    let server = FakeServer::new();
    let connector = FakeConnector::new(server.clone());
    for _ in 0..3 {
        connector.fail_next(ConnectError::Timeout);
    }
    let (_bot, mut events) = Bot::spawn_with(config(), connector.clone()).unwrap();
    connected(&mut events).await;
    // Stable for longer than `reset_after`: the next delay starts from the beginning, not from 8 s.
    sleep(Duration::from_secs(61)).await;
    server.drop_connection(connector.last().unwrap()).unwrap();
    disconnected(&mut events).await;
    let lost_at = Instant::now();
    event_where(&mut events, |event| matches!(event, Event::Connecting { .. })).await;
    assert!(lost_at.elapsed() <= Duration::from_secs(1), "{:?}", lost_at.elapsed());
    connected(&mut events).await;

    // A short connection keeps the delay growing.
    sleep(Duration::from_secs(1)).await;
    server.drop_connection(connector.last().unwrap()).unwrap();
    disconnected(&mut events).await;
    let lost_at = Instant::now();
    event_where(&mut events, |event| matches!(event, Event::Connecting { .. })).await;
    let waited = lost_at.elapsed();
    assert!(
        waited >= Duration::from_secs(1) && waited <= Duration::from_secs(2),
        "{waited:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn config_reject_retries_at_max_delay() {
    let server = FakeServer::new();
    server.reject_next(RejectType::WrongUserPw, "bad password");
    server.reject_next(RejectType::UsernameInUse, "still there");
    let connector = FakeConnector::new(server);
    let (_bot, mut events) = Bot::spawn_with(config(), connector).unwrap();

    let first = event_where(&mut events, |event| matches!(event, Event::ConnectFailed { .. })).await;
    let Event::ConnectFailed { error, retry_in, .. } = &first.event else {
        panic!("{first:?}");
    };
    assert!(matches!(
        **error,
        ConnectError::Rejected {
            kind: RejectKind::WrongUserPassword,
            ..
        }
    ));
    let delay = retry_in.unwrap();
    assert!(
        delay >= Duration::from_secs(30) && delay <= Duration::from_mins(1),
        "{delay:?}"
    );

    // A transient reject uses the normal backoff, which the slow retry did not advance.
    let second = event_where(&mut events, |event| matches!(event, Event::ConnectFailed { .. })).await;
    let Event::ConnectFailed { error, retry_in, .. } = &second.event else {
        panic!("{second:?}");
    };
    assert!(matches!(
        **error,
        ConnectError::Rejected {
            kind: RejectKind::UsernameInUse,
            ..
        }
    ));
    let delay = retry_in.unwrap();
    assert!(
        delay >= Duration::from_millis(500) && delay <= Duration::from_secs(1),
        "{delay:?}"
    );
    connected(&mut events).await;
}

#[tokio::test(start_paused = true)]
async fn reject_policy_retry_uses_the_normal_backoff() {
    let server = FakeServer::new();
    server.reject_next(RejectType::WrongServerPw, "bad");
    let connector = FakeConnector::new(server);
    let config = config().with_reconnect(policy(RejectPolicy::Retry));
    let (_bot, mut events) = Bot::spawn_with(config, connector).unwrap();
    let failed = event_where(&mut events, |event| matches!(event, Event::ConnectFailed { .. })).await;
    let Event::ConnectFailed { retry_in, .. } = &failed.event else {
        panic!("{failed:?}");
    };
    assert!(retry_in.unwrap() <= Duration::from_secs(1));
    connected(&mut events).await;
}

#[tokio::test(start_paused = true)]
async fn reject_policy_stop_stops() {
    let server = FakeServer::new();
    server.reject_next(RejectType::WrongUserPw, "bad password");
    let connector = FakeConnector::new(server);
    let config = config().with_reconnect(policy(RejectPolicy::Stop));
    let (bot, mut events) = Bot::spawn_with(config, connector.clone()).unwrap();
    let failed = event_where(&mut events, |event| matches!(event, Event::ConnectFailed { .. })).await;
    assert!(
        matches!(failed.event, Event::ConnectFailed { retry_in: None, .. }),
        "{failed:?}"
    );
    assert_eq!(bot.wait_connected().await, Err(CommandError::Terminated));
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    sleep(Duration::from_mins(10)).await;
    assert_eq!(connector.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn reject_policy_stop_keeps_retrying_transient_rejects() {
    let server = FakeServer::new();
    server.reject_next(RejectType::ServerFull, "full");
    let connector = FakeConnector::new(server);
    let config = config().with_reconnect(policy(RejectPolicy::Stop));
    let (_bot, mut events) = Bot::spawn_with(config, connector).unwrap();
    connected(&mut events).await;
}

#[tokio::test(start_paused = true)]
async fn disabled_reconnect_stops_after_the_connection_is_lost() {
    let mut reconnect = ReconnectPolicy::default();
    reconnect.enabled = false;
    let server = FakeServer::new();
    let connector = FakeConnector::new(server.clone());
    let (bot, mut events) = Bot::spawn_with(config().with_reconnect(reconnect), connector.clone()).unwrap();
    connected(&mut events).await;
    server.drop_connection(connector.last().unwrap()).unwrap();
    disconnected(&mut events).await;
    assert_eq!(bot.wait_connected().await, Err(CommandError::Terminated));
    sleep(Duration::from_mins(10)).await;
    assert_eq!(connector.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn sessions_unchanged_across_bot_reconnect() {
    let (bot, mut events, server, connector, conn) = connect_fake().await;
    let before = bot.state();
    let bob = Arc::clone(before.user(SessionId(7)).unwrap());
    server.drop_connection(conn).unwrap();
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::ServerClosed,
                ..
            }
        ),
        "{gone:?}"
    );
    assert!(
        bot.state().connection().is_none(),
        "the state is empty while disconnected"
    );
    assert!(matches!(bot.status(), ConnectionStatus::Waiting { .. }));

    let envelope = connected(&mut events).await;
    assert_eq!(connector.conns().len(), 2);
    let Event::Connected { connection, .. } = &envelope.event else {
        panic!("{envelope:?}");
    };
    assert_eq!(connection.get(), 2);
    let after = bot.state();
    // Other users keep their session numbers: near and the MPS rely on it.
    assert_eq!(**after.user(SessionId(7)).unwrap(), *bob);
    assert!(envelope.seq > gone.seq);
}

#[tokio::test(start_paused = true)]
async fn reconnect_storm_respects_attempt_budget() {
    // The process-wide default, which no other test of this binary uses (they run on an unlimited budget).
    let (conns, failures) = storm(ConnectionBudget::process_default()).await;
    assert_eq!(failures, 0, "no attempt was refused as banned");
    assert!(conns.len() > 20, "the bots did reconnect: {}", conns.len());
    for &start in &conns {
        let in_window = conns
            .iter()
            .filter(|&&at| at >= start && at < start + Duration::from_mins(2))
            .count();
        assert!(in_window <= 8, "{in_window} connections within 120 s");
    }
}

#[tokio::test(start_paused = true)]
async fn reconnect_storm_with_slow_first_connects_respects_attempt_budget() {
    // The first eight attempts complete their TCP connect 25 s after they were reserved, as after lost SYNs; the
    // server counts them then. A budget that dated them at the reservation would free eight more slots 130 s after
    // the reservation, 105 s after the server counted the first eight: 16 attempts inside Murmur's window.
    // The default limits on a budget of its own: virtual clocks of different tests must not share one.
    let budget = ConnectionBudget::new(8, Duration::from_secs(130));
    let (conns, failures) = storm_with(budget, |connector| {
        connector.delay_next_connects(8, Duration::from_secs(25));
    })
    .await;
    assert_eq!(failures, 0, "no attempt was refused as banned");
    assert!(conns.len() > 20, "the bots did reconnect: {}", conns.len());
    for &start in &conns {
        let in_window = conns
            .iter()
            .filter(|&&at| at >= start && at <= start + Duration::from_mins(2))
            .count();
        assert!(in_window <= 10, "{in_window} connections within an inclusive 120 s");
    }
}

#[tokio::test(start_paused = true)]
async fn reconnect_storm_without_a_budget_trips_the_autoban() {
    let (_conns, failures) = storm(ConnectionBudget::unlimited()).await;
    assert!(
        failures > 0,
        "the control run must be banned, or the storm test proves nothing"
    );
}

/// Runs 20 bots against a fake server with Murmur's default autoban, dropping every connection every 10 s for
/// ten minutes. Returns the times of all connections and the number of failed attempts the bots reported.
async fn storm(budget: Arc<ConnectionBudget>) -> (Vec<Instant>, usize) {
    storm_with(budget, |_| {}).await
}

async fn storm_with(budget: Arc<ConnectionBudget>, setup: impl FnOnce(&FakeConnector)) -> (Vec<Instant>, usize) {
    let server = FakeServer::new();
    let connector = FakeConnector::new(server.clone());
    setup(&connector);
    let mut bots = Vec::new();
    for n in 0..20 {
        let config =
            BotConfig::new("mumble.example.org", 64738, format!("bot{n}")).with_connection_budget(Arc::clone(&budget));
        bots.push(Bot::spawn_with(config, connector.clone()).unwrap());
    }
    for _ in 0..60 {
        sleep(Duration::from_secs(10)).await;
        for conn in server.connections() {
            // Connections that already ended refuse the command.
            let _ = server.drop_connection(conn);
        }
    }
    let mut failures = 0;
    for (_bot, events) in &mut bots {
        while let Ok(Ok(envelope)) = timeout(Duration::from_millis(1), events.recv()).await {
            failures += usize::from(matches!(envelope.event, Event::ConnectFailed { .. }));
        }
    }
    (connector.conns().into_iter().map(|(_, at)| at).collect(), failures)
}

// ---- keep-alive and liveness --------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn keepalive_every_five_seconds() {
    let (_bot, _events, server, _connector, conn) = connect_fake().await;
    let start = pings(&server, conn);
    sleep(Duration::from_millis(4900)).await;
    assert_eq!(pings(&server, conn), start, "no ping before the first interval");
    for count in 1..=4 {
        sleep(Duration::from_secs(5)).await;
        assert_eq!(pings(&server, conn), start + count);
    }
}

/// Connects a bot over the fake server with the timeouts `adjust` sets.
async fn connect_fake_timeouts(
    adjust: impl FnOnce(&mut Timeouts),
) -> (Bot, Events, FakeServer, Arc<FakeConnector>, ConnId) {
    let server = FakeServer::builder().channel(1, 0, "Lobby").user(7, "bob", 1).build();
    let connector = FakeConnector::new(server.clone());
    let mut timeouts = config().timeouts.clone();
    adjust(&mut timeouts);
    let (bot, events) = Bot::connect_with(config().with_timeouts(timeouts), connector.clone())
        .await
        .unwrap();
    let conn = connector.last().unwrap();
    (bot, events, server, connector, conn)
}

/// Lets the actor and the fake server process what the clock just released.
async fn yield_a_lot() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn missed_keepalive_ticks_are_delayed() {
    let (_bot, _events, server, _connector, conn) = connect_fake().await;
    let start = pings(&server, conn);
    // The clock jumps over four ticks at once: one ping, and the next tick is a full interval after it.
    tokio::time::advance(Duration::from_secs(22)).await;
    yield_a_lot().await;
    assert_eq!(
        pings(&server, conn),
        start + 1,
        "missed ticks are not caught up in a burst"
    );
    tokio::time::advance(Duration::from_millis(4900)).await;
    yield_a_lot().await;
    assert_eq!(
        pings(&server, conn),
        start + 1,
        "the next tick is not aligned to the original grid"
    );
    tokio::time::advance(Duration::from_millis(100)).await;
    yield_a_lot().await;
    assert_eq!(pings(&server, conn), start + 2);
}

#[tokio::test(start_paused = true)]
async fn a_disabled_liveness_check_never_disconnects() {
    let (_bot, mut events, server, _connector, conn) =
        connect_fake_timeouts(|timeouts| timeouts.max_in_flight_pings = 0).await;
    connected(&mut events).await;
    let start = pings(&server, conn);
    server.stall_pings(conn);
    sleep(Duration::from_secs(61)).await;
    assert!(quiet(&mut events).await, "no Disconnected without a liveness check");
    assert!(!server.is_closed(conn));
    assert_eq!(pings(&server, conn) - start, 12, "one ping every 5 s all the same");
}

#[tokio::test(start_paused = true)]
async fn a_custom_in_flight_limit_ends_the_connection_at_its_tick() {
    let (_bot, mut events, server, _connector, conn) = connect_fake_timeouts(|timeouts| {
        timeouts.max_in_flight_pings = 2;
        timeouts.ping_interval = Duration::from_secs(2);
    })
    .await;
    connected(&mut events).await;
    let start = Instant::now();
    let before = pings(&server, conn);
    server.stall_pings(conn);
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::LivenessTimeout,
                ..
            }
        ),
        "{gone:?}"
    );
    // Ticks at 2 s and 4 s ping, the tick at 6 s finds two unanswered.
    assert_eq!(start.elapsed(), Duration::from_secs(6));
    assert_eq!(pings(&server, conn) - before, 2);
}

#[tokio::test(start_paused = true)]
async fn a_ping_interval_beyond_the_clock_means_no_keepalive() {
    let (bot, mut events, server, _connector, conn) =
        connect_fake_timeouts(|timeouts| timeouts.ping_interval = Duration::MAX).await;
    connected(&mut events).await;
    let start = pings(&server, conn);
    sleep(Duration::from_hours(1)).await;
    assert_eq!(pings(&server, conn), start, "no keep-alive ping");
    assert!(
        matches!(bot.status(), ConnectionStatus::Connected { .. }),
        "{:?}",
        bot.status()
    );
}

#[tokio::test(start_paused = true)]
async fn a_shutdown_drain_beyond_the_clock_does_not_panic() {
    let (bot, mut events, _server, _connector, _conn) =
        connect_fake_timeouts(|timeouts| timeouts.shutdown_drain = Duration::MAX).await;
    connected(&mut events).await;
    stop(&bot).await;
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::Shutdown,
                ..
            }
        ),
        "{gone:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_delay_beyond_the_clock_does_not_panic() {
    let connector = FakeConnector::new(FakeServer::new());
    connector.fail_next(ConnectError::Timeout);
    let mut reconnect = ReconnectPolicy::default();
    reconnect.initial_delay = Duration::MAX;
    reconnect.max_delay = Duration::MAX;
    let (bot, mut events) = Bot::spawn_with(config().with_reconnect(reconnect), connector.clone()).unwrap();
    event_where(&mut events, |event| matches!(event, Event::ConnectFailed { .. })).await;
    sleep(Duration::from_hours(1)).await;
    assert!(
        matches!(bot.status(), ConnectionStatus::Waiting { .. }),
        "{:?}",
        bot.status()
    );
    assert_eq!(connector.attempts(), 1, "the next attempt never comes");
    stop(&bot).await;
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
}

#[tokio::test(start_paused = true)]
async fn four_unanswered_keepalives_disconnect_at_fifth_tick() {
    let (_bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    let start = Instant::now();
    let before = pings(&server, conn);
    server.stall_pings(conn);
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::LivenessTimeout,
                ..
            }
        ),
        "{gone:?}"
    );
    assert_eq!(start.elapsed(), Duration::from_secs(25));
    assert_eq!(
        pings(&server, conn) - before,
        4,
        "the fifth tick disconnects instead of pinging"
    );
    assert!(server.is_closed(conn));
}

#[tokio::test(start_paused = true)]
async fn any_pong_resets_in_flight_count() {
    let (_bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    let start = Instant::now();
    server.stall_pings(conn);
    sleep(Duration::from_secs(16)).await; // the pings 1, 2 and 3 of the ticks at 5, 10 and 15 are unanswered
    // The server catches up, in order: the first pong already proves that it is alive.
    for timestamp in 1..=3 {
        server
            .push(
                conn,
                Message::Ping(Ping {
                    timestamp: Some(timestamp),
                    ..Ping::default()
                }),
            )
            .unwrap();
    }
    server.resume_pings(conn);
    sleep(Duration::from_secs(5)).await; // the tick at 20 is answered
    server.stall_pings(conn);
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::LivenessTimeout,
                ..
            }
        ),
        "{gone:?}"
    );
    // Ticks at 25, 30, 35 and 40 are lost, the one at 45 finds four unanswered.
    assert_eq!(start.elapsed(), Duration::from_secs(45));
}

#[tokio::test(start_paused = true)]
async fn a_pong_for_a_later_ping_is_correlation_lost() {
    let (_bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    server.stall_pings(conn);
    sleep(Duration::from_secs(11)).await; // pings 1 and 2 are in flight
    server
        .push(
            conn,
            Message::Ping(Ping {
                timestamp: Some(2),
                ..Ping::default()
            }),
        )
        .unwrap();
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::CorrelationLost,
                ..
            }
        ),
        "{gone:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_pong_with_an_unknown_timestamp_is_ignored() {
    let (bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    server
        .push(
            conn,
            Message::Ping(Ping {
                timestamp: Some(999),
                ..Ping::default()
            }),
        )
        .unwrap();
    settle().await;
    assert!(matches!(bot.status(), ConnectionStatus::Connected { .. }));
    assert!(quiet(&mut events).await);
}

#[tokio::test(start_paused = true)]
async fn ping_round_trips_are_counted() {
    let (bot, _events, _server, _connector, _conn) = connect_fake().await;
    sleep(Duration::from_secs(12)).await;
    assert_eq!(bot.stats().tcp_rtt.samples, 2);
}

#[tokio::test(start_paused = true)]
async fn malformed_frame_tears_down_within_budget() {
    let (_bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    let start = Instant::now();
    // A frame header that announces a payload above every limit.
    server.push_bytes(conn, vec![0, 3, 0xff, 0xff, 0xff, 0xff]).unwrap();
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::Protocol(ProtocolError::FrameTooLarge { length: u32::MAX }),
                ..
            }
        ),
        "{gone:?}"
    );
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn a_structurally_broken_message_tears_the_connection_down() {
    let (_bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    // UserState (9) with a truncated varint.
    server.push_raw(conn, 9, vec![0x08, 0xff]).unwrap();
    let gone = disconnected(&mut events).await;
    let Event::Disconnected {
        reason: DisconnectReason::Protocol(error),
        ..
    } = &gone.event
    else {
        panic!("{gone:?}");
    };
    assert!(matches!(error, ProtocolError::Decode { .. }), "{error:?}");
    // The library's error is reachable as the source, and its text is part of the message.
    let source = std::error::Error::source(error).expect("a decode error has a source");
    assert!(error.to_string().contains(&source.to_string()), "{error}");
}

#[tokio::test(start_paused = true)]
async fn too_many_users_after_the_sync_is_typed() {
    let (events, server, connector, _bot) = over_the_user_cap(RejectPolicy::Stop).await;
    let mut events = events;
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::Protocol(ProtocolError::TooManyUsers { limit: 2 }),
                ..
            }
        ),
        "{gone:?}"
    );
    drop(server);
    assert_eq!(connector.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_cap_hit_after_the_sync_follows_the_reject_policy_stop() {
    let (mut events, _server, connector, bot) = over_the_user_cap(RejectPolicy::Stop).await;
    disconnected(&mut events).await;
    assert_eq!(bot.wait_connected().await, Err(CommandError::Terminated));
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    sleep(Duration::from_mins(10)).await;
    assert_eq!(connector.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_cap_hit_after_the_sync_waits_the_slow_retry_not_the_backoff() {
    let (mut events, _server, connector, _bot) = over_the_user_cap(RejectPolicy::SlowRetry).await;
    let start = Instant::now();
    disconnected(&mut events).await;
    // The normal backoff would retry within a second; the slow retry waits the (jittered) maximum, 30 s at least.
    sleep(Duration::from_secs(20)).await;
    assert_eq!(connector.attempts(), 1, "no attempt within 20 s");
    connected(&mut events).await;
    assert!(start.elapsed() >= Duration::from_secs(30), "{:?}", start.elapsed());
    assert_eq!(connector.attempts(), 2);
}

/// A bot with a cap of two users whose server announces more after the sync.
async fn over_the_user_cap(on_reject: RejectPolicy) -> (Events, FakeServer, Arc<FakeConnector>, Bot) {
    let server = FakeServer::new();
    let connector = FakeConnector::new(server.clone());
    let mut config = config().with_reconnect(policy(on_reject));
    config.limits.max_users = 2;
    let (bot, mut events) = Bot::connect_with(config, connector.clone()).await.unwrap();
    connected(&mut events).await;
    let conn = connector.last().unwrap();
    for session in 50..54 {
        server
            .push(conn, user_state(session, &format!("user{session}"), 0))
            .unwrap();
    }
    (events, server, connector, bot)
}

#[tokio::test(start_paused = true)]
async fn a_panicked_connection_attempt_is_internal() {
    struct Panicking;
    impl mumble_bot::connect::Connector for Panicking {
        fn connect<'a>(
            &'a self,
            _server: &'a mumble_bot::config::ServerAddress,
            _budget: &'a ConnectionBudget,
        ) -> std::pin::Pin<Box<dyn Future<Output = Result<mumble_bot::connect::Transport, ConnectError>> + Send + 'a>>
        {
            Box::pin(async { panic!("the connector failed") })
        }
    }
    let error = Bot::connect_with(config(), Arc::new(Panicking)).await.unwrap_err();
    assert!(matches!(error, ConnectError::Internal), "{error:?}");
}

#[tokio::test(start_paused = true)]
async fn being_kicked_is_the_disconnect_reason() {
    let (bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    let own = server.session_of(conn).unwrap();
    server
        .push(
            conn,
            Message::UserRemove(UserRemove {
                session: own,
                actor: Some(7),
                reason: Some("enough".to_owned()),
                ban: Some(false),
                ..UserRemove::default()
            }),
        )
        .unwrap();
    let left = event_where(&mut events, |event| matches!(event, Event::UserLeft { .. })).await;
    assert!(
        matches!(
            left.event,
            Event::UserLeft {
                actor: Some(SessionId(7)),
                ..
            }
        ),
        "{left:?}"
    );
    let gone = disconnected(&mut events).await;
    match &gone.event {
        Event::Disconnected {
            reason: DisconnectReason::Kicked { actor, reason, ban },
            ..
        } => {
            assert_eq!(*actor, Some(SessionId(7)));
            assert_eq!(reason.as_deref(), Some("enough"));
            assert!(!ban);
        }
        other => panic!("{other:?}"),
    }
    assert!(bot.state().connection().is_none());
}

// ---- events and snapshots -----------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn server_messages_become_events_in_order() {
    let (bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    server.push(conn, user_state(20, "carol", 1)).unwrap();
    server.push(conn, user_state(20, "carol", 0)).unwrap();
    server
        .push(
            conn,
            Message::TextMessage(TextMessage {
                actor: Some(20),
                channel_id: vec![0],
                message: "hello".to_owned(),
                ..TextMessage::default()
            }),
        )
        .unwrap();
    server
        .push(
            conn,
            Message::UserRemove(UserRemove {
                session: 20,
                ..UserRemove::default()
            }),
        )
        .unwrap();
    server
        .push(conn, Message::PermissionDenied(PermissionDenied::default()))
        .unwrap();

    let joined = next_event(&mut events).await;
    assert!(
        matches!(&joined.event, Event::UserJoined { user } if user.name == "carol"),
        "{joined:?}"
    );
    let updated = next_event(&mut events).await;
    let Event::UserUpdated {
        user, previous, actor, ..
    } = &updated.event
    else {
        panic!("{updated:?}");
    };
    assert_eq!((user.channel, previous.channel), (ChannelId(0), ChannelId(1)));
    assert_eq!(*actor, None);
    let text = next_event(&mut events).await;
    let Event::TextMessage(text) = &text.event else {
        panic!("{text:?}");
    };
    assert_eq!((text.actor, text.html.as_str()), (Some(SessionId(20)), "hello"));
    let left = next_event(&mut events).await;
    assert!(
        matches!(&left.event, Event::UserLeft { user, .. } if user.session == SessionId(20)),
        "{left:?}"
    );
    let denial = next_event(&mut events).await;
    assert!(matches!(denial.event, Event::UnattributedDenial(_)), "{denial:?}");
    assert_eq!(
        [joined.seq, updated.seq, left.seq, denial.seq]
            .windows(2)
            .filter(|w| w[0] >= w[1])
            .count(),
        0,
        "seq increases"
    );
    assert_eq!(bot.state().seq(), denial.seq);
}

#[tokio::test(start_paused = true)]
async fn events_seq_and_snapshot_seq_align() {
    let (bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    let mut changes = bot.watch_state();
    changes.mark_unchanged();
    server.push(conn, user_state(20, "carol", 1)).unwrap();
    let joined = next_event(&mut events).await;
    assert_eq!(bot.state().seq(), joined.seq);
    assert!(changes.has_changed().unwrap(), "the snapshot channel was notified");
    server.push(conn, user_state(21, "dave", 1)).unwrap();
    server.push(conn, user_state(22, "erin", 1)).unwrap();
    let second = next_event(&mut events).await;
    let third = next_event(&mut events).await;
    assert_eq!((second.seq, third.seq), (joined.seq + 1, joined.seq + 2));
    assert_eq!(bot.state().seq(), third.seq);
    assert_eq!(bot.state().users().count(), 5);
}

const MESSAGES: u32 = 400;

/// Records the snapshot's `seq` at the moment its waker is woken, that is, inside the broadcast of an event.
struct Probe {
    bot: Bot,
    seen: Mutex<Vec<u64>>,
}

impl Wake for Probe {
    fn wake(self: Arc<Self>) {
        self.seen.lock().unwrap().push(self.bot.state().seq());
    }
}

#[tokio::test(start_paused = true)]
async fn snapshot_is_published_before_the_event_is_broadcast() {
    let (bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    let probe = Arc::new(Probe {
        bot: bot.clone(),
        seen: Mutex::new(Vec::new()),
    });
    let waker = Waker::from(Arc::clone(&probe));
    let mut context = Context::from_waker(&waker);
    let mut receive = Box::pin(events.recv());
    assert!(receive.as_mut().poll(&mut context).is_pending());
    server.push(conn, user_state(40, "frank", 1)).unwrap();
    settle().await;
    let Poll::Ready(Ok(envelope)) = receive.as_mut().poll(&mut context) else {
        panic!("the event did not arrive");
    };
    let seen = probe.seen.lock().unwrap();
    assert!(!seen.is_empty(), "the broadcast woke the subscriber");
    assert!(
        seen.iter().all(|&seq| seq >= envelope.seq),
        "the subscriber was woken with a snapshot at {seen:?}, behind event {}",
        envelope.seq
    );
}

async fn event_never_ahead_of_snapshot_run() {
    let (bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    let consumer = {
        let bot = bot.clone();
        tokio::spawn(async move {
            let mut seen = 0;
            while seen < MESSAGES {
                let envelope = next_event(&mut events).await;
                let state = bot.state();
                assert!(
                    state.seq() >= envelope.seq,
                    "event {} ahead of snapshot {}",
                    envelope.seq,
                    state.seq()
                );
                match &envelope.event {
                    Event::UserJoined { user } | Event::UserUpdated { user, .. } => {
                        assert!(
                            state.user(user.session).is_some(),
                            "{:?} not found in the snapshot",
                            user.session
                        );
                        assert!(state.channel(user.channel).is_some() || user.channel == ChannelId(0));
                        seen += 1;
                    }
                    _ => {}
                }
            }
        })
    };
    // Bursts of random sizes, so that batch boundaries fall everywhere.
    let mut x = 0x2545_f491_4f6c_dd1d_u64;
    let mut sent = 0;
    while sent < MESSAGES {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let burst = (x % 9) as u32 + 1;
        for _ in 0..burst.min(MESSAGES - sent) {
            let session = 100 + sent % 25;
            server
                .push(conn, user_state(session, &format!("user{session}"), sent % 2))
                .unwrap();
            sent += 1;
        }
        if x.is_multiple_of(3) {
            tokio::task::yield_now().await;
        }
    }
    consumer.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn event_never_ahead_of_snapshot() {
    event_never_ahead_of_snapshot_run().await;
}

#[tokio::test(start_paused = true)]
async fn lagged_subscriber_gets_lagged_then_continues() {
    let server = FakeServer::new();
    let connector = FakeConnector::new(server.clone());
    let mut limits = ResourceLimits::default();
    limits.event_capacity = 4;
    let (bot, mut events) = Bot::connect_with(config().with_limits(limits), connector.clone())
        .await
        .unwrap();
    let conn = connector.last().unwrap();
    for n in 0..10 {
        server.push(conn, user_state(30 + n, "user", 0)).unwrap();
    }
    settle().await;
    let missed = match events.recv().await {
        Err(EventsError::Lagged(missed)) => missed,
        other => panic!("{other:?}"),
    };
    assert!(missed > 0);
    assert_eq!(bot.stats().events_lagged, missed);
    // The subscriber continues with the oldest event still queued, in order, up to the last one.
    let mut last = 0;
    for _ in 0..4 {
        let envelope = events.recv().await.unwrap();
        assert!(envelope.seq > last);
        last = envelope.seq;
    }
    assert_eq!(last, bot.state().seq());
}

// ---- shutdown -----------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn shutdown_drains_then_closes() {
    let (bot, mut events, server, connector, conn) = connect_fake().await;
    connected(&mut events).await;
    stop(&bot).await;
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    assert!(server.is_closed(conn), "the stream was closed");
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::Shutdown,
                ..
            }
        ),
        "{gone:?}"
    );
    assert!(bot.state().connection().is_none());
    assert_eq!(bot.state().seq(), gone.seq);
    // Idempotent, and nothing reconnects.
    stop(&bot).await;
    assert_eq!(bot.wait_connected().await, Err(CommandError::Terminated));
    sleep(Duration::from_mins(10)).await;
    assert_eq!(connector.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn shutdown_while_waiting_stops_at_once() {
    let connector = FakeConnector::new(FakeServer::new());
    connector.fail_next(ConnectError::Timeout);
    let (bot, mut events) = Bot::spawn_with(config(), connector.clone()).unwrap();
    event_where(&mut events, |event| matches!(event, Event::ConnectFailed { .. })).await;
    assert!(matches!(bot.status(), ConnectionStatus::Waiting { .. }));
    let start = Instant::now();
    stop(&bot).await;
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    sleep(Duration::from_mins(10)).await;
    assert_eq!(connector.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn shutdown_while_connecting_aborts_the_attempt() {
    let server = FakeServer::new();
    server.hang_next();
    let connector = FakeConnector::new(server.clone());
    let (bot, _events) = Bot::spawn_with(config(), connector.clone()).unwrap();
    settle().await;
    stop(&bot).await;
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
    assert!(server.is_closed(connector.last().unwrap()));
}

#[tokio::test(start_paused = true)]
async fn drop_last_handle_shuts_down() {
    let (bot, mut events, server, connector, conn) = connect_fake().await;
    connected(&mut events).await;
    let clone = bot.clone();
    drop(bot);
    settle().await;
    assert!(!server.is_closed(conn), "a clone keeps the bot running");
    drop(clone);
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::Shutdown,
                ..
            }
        ),
        "{gone:?}"
    );
    assert!(server.is_closed(conn));
    // With the handles gone and the actor ended, the stream of events ends.
    assert_eq!(events.recv().await.unwrap_err(), EventsError::Closed);
    sleep(Duration::from_mins(10)).await;
    assert_eq!(connector.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn events_end_after_shutdown_while_a_handle_is_held() {
    let (bot, mut events, _server, _connector, _conn) = connect_fake().await;
    connected(&mut events).await;
    stop(&bot).await;
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::Shutdown,
                ..
            }
        ),
        "{gone:?}"
    );
    // The handle is still alive, and the stream still ends.
    let ended = timeout(Duration::from_mins(1), events.recv())
        .await
        .expect("recv never returned");
    assert_eq!(ended.unwrap_err(), EventsError::Closed);
    // A subscription made after the stop ends at once, too.
    let mut late = bot.subscribe();
    let ended = timeout(Duration::from_mins(1), late.recv())
        .await
        .expect("recv never returned");
    assert_eq!(ended.unwrap_err(), EventsError::Closed);
    assert_eq!(bot.status(), ConnectionStatus::Stopped);
}

#[tokio::test(start_paused = true)]
async fn wait_connected_returns_the_connection() {
    let connector = FakeConnector::new(FakeServer::new());
    let (bot, _events) = Bot::spawn_with(config(), connector).unwrap();
    assert_eq!(bot.wait_connected().await.unwrap().get(), 1);
    let again = bot.clone();
    assert_eq!(again.wait_connected().await.unwrap().get(), 1);
}

// ---- commands in the lifecycle ------------------------------------------------------------------------------

/// Holds the server for `duration`: it reads nothing, so what the bot writes waits in the stream.
fn hold(server: &FakeServer, conn: ConnId, duration: Duration) {
    server.script(conn, Script::new().sleep(duration)).unwrap();
}

fn user_commands_sent(server: &FakeServer, conn: ConnId) -> usize {
    server
        .received_messages(conn)
        .iter()
        .filter(|message| matches!(message, Message::UserState(_) | Message::UserRemove(_)))
        .count()
}

#[tokio::test(start_paused = true)]
async fn commands_when_disconnected_fail_fast() {
    let server = FakeServer::new();
    let connector = FakeConnector::new(server.clone());
    // Connecting: the handshake never completes.
    server.hang_next();
    let (bot, _events) = Bot::spawn_with(config(), connector.clone()).unwrap();
    settle().await;
    assert!(
        matches!(bot.status(), ConnectionStatus::Connecting { .. }),
        "{:?}",
        bot.status()
    );
    assert_eq!(bot.set_self_mute(true).await.unwrap_err(), CommandError::NotConnected);
    assert_eq!(
        bot.join_channel(ChannelId(0)).await.unwrap_err(),
        CommandError::NotConnected
    );
    stop(&bot).await;

    // Waiting for the next attempt.
    connector.fail_next(ConnectError::Timeout);
    let (bot, _events) = Bot::spawn_with(config(), connector.clone()).unwrap();
    settle().await;
    assert!(
        matches!(bot.status(), ConnectionStatus::Waiting { .. }),
        "{:?}",
        bot.status()
    );
    assert_eq!(
        bot.kick(SessionId(7), None).await.unwrap_err(),
        CommandError::NotConnected
    );
    // After the end: the actor is gone.
    stop(&bot).await;
    assert_eq!(bot.set_self_mute(true).await.unwrap_err(), CommandError::Terminated);
}

#[tokio::test(start_paused = true)]
async fn command_for_absent_session_is_user_not_present() {
    let (bot, _events, server, _connector, conn) = connect_fake().await;
    let absent = SessionId(999);
    assert_eq!(
        bot.set_mute(absent, true).await.unwrap_err(),
        CommandError::UserNotPresent(absent)
    );
    assert_eq!(
        bot.set_deaf(absent, true).await.unwrap_err(),
        CommandError::UserNotPresent(absent)
    );
    assert_eq!(
        bot.move_user(absent, ChannelId(1)).await.unwrap_err(),
        CommandError::UserNotPresent(absent)
    );
    assert_eq!(
        bot.kick(absent, None).await.unwrap_err(),
        CommandError::UserNotPresent(absent)
    );
    assert_eq!(
        bot.ban(absent, None).await.unwrap_err(),
        CommandError::UserNotPresent(absent)
    );
    settle().await;
    assert_eq!(user_commands_sent(&server, conn), 0, "nothing was sent");
    assert_eq!(bot.stats().commands.failed, 5);
}

#[tokio::test(start_paused = true)]
async fn command_for_absent_channel_is_channel_not_present() {
    let (bot, _events, server, _connector, conn) = connect_fake().await;
    let absent = ChannelId(99);
    assert_eq!(
        bot.move_user(SessionId(7), absent).await.unwrap_err(),
        CommandError::ChannelNotPresent(absent)
    );
    assert_eq!(
        bot.join_channel(absent).await.unwrap_err(),
        CommandError::ChannelNotPresent(absent)
    );
    settle().await;
    assert_eq!(user_commands_sent(&server, conn), 0, "nothing was sent");
}

#[tokio::test(start_paused = true)]
async fn in_flight_command_lost_reports_written() {
    let (bot, _events, server, _connector, conn) = connect_fake().await;
    hold(&server, conn, Duration::from_secs(1));
    let sent = tokio::spawn({
        let bot = bot.clone();
        async move { bot.set_self_mute(true).await }
    });
    settle().await;
    server.drop_connection(conn).unwrap();
    let result = sent.await.unwrap();
    assert_eq!(result.unwrap_err(), CommandError::ConnectionLost { written: true });
    stop(&bot).await;
}

#[tokio::test(start_paused = true)]
async fn queued_command_lost_reports_not_written() {
    let (bot, _events, server, _connector, conn) = connect_fake().await;
    hold(&server, conn, Duration::from_secs(1));
    // The bucket allows a group of four (burst 5, one token spent by the handshake); the fifth waits for the pongs.
    let tasks: Vec<_> = (0..5)
        .map(|index| {
            let bot = bot.clone();
            tokio::spawn(async move { bot.set_self_mute(index % 2 == 0).await })
        })
        .collect();
    settle().await;
    server.drop_connection(conn).unwrap();
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await.unwrap().unwrap_err());
    }
    assert_eq!(
        results,
        [
            CommandError::ConnectionLost { written: true },
            CommandError::ConnectionLost { written: true },
            CommandError::ConnectionLost { written: true },
            CommandError::ConnectionLost { written: true },
            CommandError::ConnectionLost { written: false },
        ]
    );
    stop(&bot).await;
}

#[tokio::test(start_paused = true)]
async fn barrier_pings_do_not_count_towards_liveness() {
    let (bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    let start = Instant::now();
    let before = pings(&server, conn);
    server.stall_pings(conn);
    // Eight commands, each followed by a barrier ping that is never answered. They are kicks of a user that
    // the server refuses to remove, so each one only costs a ping.
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let bot = bot.clone();
            tokio::spawn(async move { bot.kick(SessionId(7), None).await })
        })
        .collect();
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::LivenessTimeout,
                ..
            }
        ),
        "{gone:?}"
    );
    assert_eq!(start.elapsed(), Duration::from_secs(25), "only keep-alives count");
    assert_eq!(
        pings(&server, conn) - before,
        8 + 4,
        "eight barriers and four keep-alives"
    );
    for task in tasks {
        let result = task.await.unwrap();
        // The first window already holds the server's denial; the others never got a pong.
        assert!(
            matches!(result, Ok(_) | Err(CommandError::ConnectionLost { written: true })),
            "{result:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_waits_for_commands_in_flight() {
    let (bot, _events, server, _connector, conn) = connect_fake().await;
    hold(&server, conn, Duration::from_secs(1));
    let command = tokio::spawn({
        let bot = bot.clone();
        async move { bot.set_self_mute(true).await }
    });
    settle().await;
    let start = Instant::now();
    stop(&bot).await;
    // The held server answers after one second, inside the drain of two.
    assert!(start.elapsed() >= Duration::from_millis(990), "{:?}", start.elapsed());
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    assert!(command.await.unwrap().unwrap().is_applied());
    assert!(server.is_closed(conn));
}

#[tokio::test(start_paused = true)]
async fn shutdown_gives_up_on_commands_after_the_drain() {
    let (bot, _events, server, _connector, conn) = connect_fake().await;
    hold(&server, conn, Duration::from_mins(1));
    let command = tokio::spawn({
        let bot = bot.clone();
        async move { bot.set_self_mute(true).await }
    });
    settle().await;
    let start = Instant::now();
    stop(&bot).await;
    assert_eq!(start.elapsed(), Duration::from_secs(2));
    assert_eq!(
        command.await.unwrap().unwrap_err(),
        CommandError::ConnectionLost { written: true }
    );
}

#[tokio::test(start_paused = true)]
async fn commands_after_shutdown_began_are_terminated() {
    let (bot, _events, server, _connector, conn) = connect_fake().await;
    hold(&server, conn, Duration::from_secs(1));
    let command = tokio::spawn({
        let bot = bot.clone();
        async move { bot.set_self_mute(true).await }
    });
    settle().await;
    let stopper = tokio::spawn({
        let bot = bot.clone();
        async move { bot.shutdown().await }
    });
    settle().await;
    assert_eq!(bot.set_self_deaf(true).await.unwrap_err(), CommandError::Terminated);
    stopper.await.unwrap();
    assert!(command.await.unwrap().unwrap().is_applied());
}

// ---- client type, lenient decoding and the frame limit -------------------------------------------------------

/// A `TextMessage` payload whose `message` (field 5) is `bytes`, which need not be valid UTF-8.
fn raw_text(bytes: &[u8]) -> Vec<u8> {
    let mut payload = vec![0x2a, u8::try_from(bytes.len()).unwrap()];
    payload.extend_from_slice(bytes);
    payload
}

const TEXT_MESSAGE: u16 = 11;

async fn text_event(events: &mut Events) -> String {
    let envelope = event_where(events, |event| matches!(event, Event::TextMessage(_))).await;
    let Event::TextMessage(text) = &envelope.event else {
        panic!("{envelope:?}");
    };
    text.html.clone()
}

fn long_text(len: usize) -> Message {
    Message::TextMessage(TextMessage {
        message: "a".repeat(len),
        ..TextMessage::default()
    })
}

#[tokio::test(start_paused = true)]
async fn client_type_bot_is_sent() {
    let (_bot, _events, server, _connector, conn) = connect_fake().await;
    assert_eq!(server.hello(conn).client_type, Some(1));
}

#[tokio::test(start_paused = true)]
async fn invalid_utf8_text_does_not_disconnect() {
    let (bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    assert_eq!(bot.stats().repaired_decodes, 0);
    server
        .push_raw(conn, TEXT_MESSAGE, raw_text(&[b'h', 0xff, 0xfe]))
        .unwrap();
    assert_eq!(text_event(&mut events).await, "h\u{fffd}\u{fffd}");
    assert_eq!(bot.stats().repaired_decodes, 1);
    // The connection survived: a later message still arrives and no reconnection happened.
    server.push(conn, long_text(3)).unwrap();
    assert_eq!(text_event(&mut events).await, "aaa");
    assert_eq!(bot.stats().repaired_decodes, 1, "a well-formed message is not counted");
    assert_eq!(bot.stats().reconnects, 0);
    assert!(matches!(bot.status(), ConnectionStatus::Connected { .. }));
}

#[tokio::test(start_paused = true)]
async fn invalid_utf8_channel_name_in_handshake_connects() {
    let server = FakeServer::builder()
        .channel(1, 0, "x")
        .channel_name_bytes(1, b"Lob\xffby")
        .build();
    let connector = FakeConnector::new(server);
    let (bot, mut events) = Bot::connect_with(config(), connector.clone()).await.unwrap();
    connected(&mut events).await;
    assert_eq!(bot.state().channel(ChannelId(1)).unwrap().name, "Lob\u{fffd}by");
    assert_eq!(bot.stats().repaired_decodes, 1, "the handshake's repair is counted");
    assert_eq!(connector.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn repaired_decodes_add_up_over_reconnections() {
    let (bot, mut events, server, _connector, conn) = connect_fake().await;
    connected(&mut events).await;
    server.push_raw(conn, TEXT_MESSAGE, raw_text(&[0xff])).unwrap();
    text_event(&mut events).await;
    server.drop_connection(conn).unwrap();
    connected(&mut events).await;
    let second = server.connections().into_iter().max().unwrap();
    server.push_raw(second, TEXT_MESSAGE, raw_text(&[0xfe])).unwrap();
    text_event(&mut events).await;
    assert_eq!(bot.stats().repaired_decodes, 2);
}

#[tokio::test(start_paused = true)]
async fn frame_limit_floor_before_server_config() {
    // The welcome text arrives in the handshake burst, before the `ServerConfig` can raise the limit: a floor
    // below its size ends the handshake, a floor above it does not.
    let server = FakeServer::builder().welcome_text("w".repeat(100 * 1024)).build();
    let mut small = ResourceLimits::default();
    small.frame_limit_bytes = FRAME_LIMIT_MIN;
    let connector = FakeConnector::new(server.clone());
    let error = Bot::connect_with(config().with_limits(small), connector)
        .await
        .unwrap_err();
    assert!(matches!(error, ConnectError::Handshake(_)), "{error:?}");

    let connector = FakeConnector::new(server);
    let (_bot, mut events) = Bot::connect_with(config(), connector).await.unwrap();
    connected(&mut events).await;
}

#[tokio::test(start_paused = true)]
async fn frame_limit_raised_from_image_message_length() {
    // Murmur's default of 1 MiB: the limit is 3 MiB + 64 KiB, above the 2 MiB floor.
    let server = FakeServer::builder().text_limits(true, 5000, 1_048_576).build();
    let connector = FakeConnector::new(server.clone());
    let (bot, mut events) = Bot::connect_with(config(), connector).await.unwrap();
    let conn = connected_conn(&server);
    connected(&mut events).await;
    let allowed = 3 * 1_048_576;
    server.push(conn, long_text(allowed)).unwrap();
    assert_eq!(text_event(&mut events).await.len(), allowed);
    server.push(conn, long_text(allowed + 128 * 1024)).unwrap();
    let gone = disconnected(&mut events).await;
    assert!(
        matches!(
            gone.event,
            Event::Disconnected {
                reason: DisconnectReason::Protocol(ProtocolError::FrameTooLarge { .. }),
                ..
            }
        ),
        "{gone:?}"
    );
    drop(bot);
}

#[tokio::test(start_paused = true)]
async fn unlimited_image_length_gives_protocol_max() {
    let server = FakeServer::builder().text_limits(true, 0, 0).build();
    let connector = FakeConnector::new(server.clone());
    let (bot, mut events) = Bot::connect_with(config(), connector).await.unwrap();
    let conn = connected_conn(&server);
    connected(&mut events).await;
    let big = 6 * 1_048_576;
    server.push(conn, long_text(big)).unwrap();
    assert_eq!(text_event(&mut events).await.len(), big);
    assert_eq!(bot.stats().reconnects, 0);
}

/// The only connection of a server that one bot connected to.
fn connected_conn(server: &FakeServer) -> ConnId {
    server.connections().into_iter().next().unwrap()
}
