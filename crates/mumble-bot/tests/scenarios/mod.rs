//! The scenario harness: each scenario is written once against [`Backend`] and runs on the fake server (always)
//! and on a real Murmur (`tests/conformance.rs`, ignored by default).
//!
//! A backend provides bots in three roles and two ordinary channels below the root; the scenarios read everything
//! else (sessions, channels) from the bots' own state, so they say nothing a real server could not confirm.
#![allow(dead_code, reason = "every test file uses a different subset of the scenarios")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]

pub(crate) mod user;

use std::sync::Arc;

use mumble_bot::bot::Bot;
use mumble_bot::config::BotConfig;
use mumble_bot::event::Events;
use mumble_bot::ids::{ChannelId, SessionId};
use mumble_bot_fake::{ConnId, FakeServer, PermissionPolicy, perm};

use crate::support::{FakeConnector, config, settle};

/// What a bot of a scenario may do on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// Holds the permissions the commands need (move, mute, kick, ban).
    Privileged,
    /// Holds only the default permissions of the root ACL.
    Unprivileged,
    /// The user the commands act on; unprivileged too.
    Target,
}

/// A connected bot of a scenario with its event stream.
pub(crate) struct TestBot {
    pub(crate) bot: Bot,
    pub(crate) events: Events,
    pub(crate) session: SessionId,
    pub(crate) name: String,
    /// The fake's connection of this bot; `None` on a real server.
    pub(crate) conn: Option<ConnId>,
}

impl TestBot {
    /// The bot's own user as its own state shows it.
    pub(crate) fn own(&self) -> Arc<mumble_bot::state::User> {
        self.bot
            .state()
            .user(self.session)
            .cloned()
            .expect("own user in the state")
    }

    /// The user of `session` as this bot's state shows it.
    pub(crate) fn user(&self, session: SessionId) -> Option<Arc<mumble_bot::state::User>> {
        self.bot.state().user(session).cloned()
    }
}

/// A server the scenarios run on.
pub(crate) trait Backend {
    /// Connects a new bot in `role`.
    async fn bot(&self, role: Role) -> TestBot;
    /// An ordinary channel below the root.
    fn lobby(&self) -> ChannelId;
    /// A second ordinary channel below the root.
    fn music(&self) -> ChannelId;
}

/// The fake server with two channels and one all-powerful user name.
pub(crate) struct FakeBackend {
    pub(crate) server: FakeServer,
    pub(crate) connector: Arc<FakeConnector>,
    counter: std::sync::atomic::AtomicU32,
}

/// The user name the fake's policy grants every permission.
pub(crate) const ADMIN_PREFIX: &str = "admin";

/// A policy that grants everything to names starting with [`ADMIN_PREFIX`] and the default to the rest.
pub(crate) fn admin_policy() -> PermissionPolicy {
    PermissionPolicy::new(|subject, _channel, bit| {
        subject.name.starts_with(ADMIN_PREFIX) || perm::DEFAULT_GRANT & bit != 0
    })
}

impl FakeBackend {
    pub(crate) fn new() -> Self {
        Self::with(|builder| builder)
    }

    /// A fake whose builder the caller may extend.
    pub(crate) fn with(
        tune: impl FnOnce(mumble_bot_fake::FakeServerBuilder) -> mumble_bot_fake::FakeServerBuilder,
    ) -> Self {
        let builder = FakeServer::builder()
            .channel(1, 0, "Lobby")
            .channel(2, 0, "Music")
            .permission_policy(admin_policy());
        let server = tune(builder).build();
        let connector = FakeConnector::new(server.clone());
        Self {
            server,
            connector,
            counter: std::sync::atomic::AtomicU32::new(0),
        }
    }

    /// Connects a bot with `name` and the configuration `tune` produces from the default one.
    pub(crate) async fn bot_with(&self, name: &str, tune: impl FnOnce(BotConfig) -> BotConfig) -> TestBot {
        let mut config = tune(config());
        config.username = name.to_owned();
        let (bot, events) = Bot::connect_with(config, self.connector.clone()).await.unwrap();
        let conn = self.connector.last().unwrap();
        let session = SessionId(self.server.session_of(conn).expect("session of the connection"));
        settle().await;
        TestBot {
            bot,
            events,
            session,
            name: name.to_owned(),
            conn: Some(conn),
        }
    }
}

impl Backend for FakeBackend {
    async fn bot(&self, role: Role) -> TestBot {
        let number = self.counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = match role {
            Role::Privileged => format!("{ADMIN_PREFIX}{number}"),
            Role::Unprivileged => format!("guest{number}"),
            Role::Target => format!("target{number}"),
        };
        self.bot_with(&name, |config| config).await
    }

    fn lobby(&self) -> ChannelId {
        ChannelId(1)
    }

    fn music(&self) -> ChannelId {
        ChannelId(2)
    }
}
