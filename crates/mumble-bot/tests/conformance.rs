#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! The scenarios of `scenarios::user` against a real Murmur (the pinned image of D20).
//!
//! Every test is `#[ignore]`d; a conformance run sets the environment and passes `--ignored`:
//!
//! - `MUMBLE_BOT_MURMUR_ADDR`: `host:port` of the server;
//! - `MUMBLE_BOT_ADMIN_USER` and `MUMBLE_BOT_ADMIN_PASSWORD`: a registered account in the admin group (the bot
//!   refuses to log in as `SuperUser`, so the privileged role cannot be `SuperUser` itself);
//! - the server has two channels below the root named `Lobby` and `Music`.
//!
//! The other roles log in with a fresh user name each and no certificate, so Murmur's default ACL applies to them.

mod scenarios;
mod support;

use std::sync::atomic::{AtomicU32, Ordering};

use mumble_bot::bot::Bot;
use mumble_bot::config::BotConfig;
use mumble_bot::ids::{ChannelId, SessionId};
use scenarios::{Backend, Role, TestBot, blob, channel, text, user};

struct MurmurBackend {
    host: String,
    port: u16,
    admin: (String, String),
    lobby: ChannelId,
    music: ChannelId,
    counter: AtomicU32,
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set for a conformance run"))
}

impl MurmurBackend {
    async fn from_env() -> Self {
        let addr = env("MUMBLE_BOT_MURMUR_ADDR");
        let (host, port) = addr.rsplit_once(':').expect("host:port");
        let mut backend = Self {
            host: host.to_owned(),
            port: port.parse().expect("a port number"),
            admin: (env("MUMBLE_BOT_ADMIN_USER"), env("MUMBLE_BOT_ADMIN_PASSWORD")),
            lobby: ChannelId(0),
            music: ChannelId(0),
            counter: AtomicU32::new(0),
        };
        let probe = backend.bot(Role::Privileged).await;
        let state = probe.bot.state();
        let find = |name: &str| {
            let channel = state.channels().find(|channel| channel.name == name);
            channel.expect("the server has the channel").id
        };
        backend.lobby = find("Lobby");
        backend.music = find("Music");
        probe.bot.shutdown().await;
        backend
    }
}

impl Backend for MurmurBackend {
    async fn bot(&self, role: Role) -> TestBot {
        let number = self.counter.fetch_add(1, Ordering::Relaxed);
        let (name, password) = match role {
            Role::Privileged => (self.admin.0.clone(), Some(self.admin.1.clone())),
            Role::Unprivileged => (format!("guest-{}-{number}", std::process::id()), None),
            Role::Target => (format!("target-{}-{number}", std::process::id()), None),
        };
        let mut config = BotConfig::new(self.host.clone(), self.port, name.clone());
        if let Some(password) = password {
            config = config.with_password(password);
        }
        let (bot, events) = Bot::connect(config).await.expect("connect to the server");
        let state = bot.state();
        let session: SessionId = state.connection().expect("connected").own_session;
        TestBot {
            bot,
            events,
            session,
            name,
            conn: None,
        }
    }

    fn lobby(&self) -> ChannelId {
        self.lobby
    }

    fn music(&self) -> ChannelId {
        self.music
    }
}

macro_rules! on_murmur {
    ($module:ident: $($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            #[ignore = "needs a Murmur server, see the module documentation"]
            async fn $name() {
                $module::$name(&MurmurBackend::from_env().await).await;
            }
        )*
    };
}

on_murmur!(user:
    move_user_applied,
    move_user_denied_without_permission,
    move_user_already_there_is_no_effect,
    join_channel_moves_the_bot,
    mute_and_deaf_applied,
    mute_and_deaf_denied_without_permission,
    self_mute_and_deaf_applied,
    own_comment_applied,
    kick_applied,
    ban_applied,
    kick_and_ban_denied_without_permission,
);

on_murmur!(channel:
    create_channel_applied,
    create_channel_denied_without_permission,
    create_channel_with_a_taken_name_is_denied,
    temporary_channel_create_moves_the_creator_in,
    rename_channel_applied,
    rename_to_same_name_is_denied_channel_name,
    channel_edits_denied_without_permission,
    channel_description_applied,
    move_channel_applied,
    channel_max_users_applied,
    remove_channel_cascades_and_moves_users,
);

on_murmur!(text:
    text_to_a_user_is_received,
    text_to_channels_reaches_their_users,
    text_burst_of_20_all_delivered,
    texts_refused_locally,
);

on_murmur!(blob: user_comment_is_read_inline_fetched_and_empty);
