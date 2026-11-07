#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! The scenarios of `scenarios` against a real Murmur (the pinned image of D20), recording or checking the
//! transcripts of `tests/transcripts/`.
//!
//! Every test is `#[ignore]`d; a conformance run starts a disposable server, prepares it, sets the environment and
//! passes `--ignored`. The server runs with `MUMBLE_CONFIG_REMEMBERCHANNEL=false`: Murmur otherwise puts a registered
//! user back into the channel it left last, so the admin bot would start a scenario wherever the previous one ended.
//! Murmur bans an address that opens more than 10 connections within 120 seconds; the bots go through the default
//! connection budget, and a run of all scenarios takes about 13 minutes for that reason. The ban of `ban_applied`
//! is lifted by the test itself, but a run that fails inside it leaves the address banned: restart the container.
//!
//! ```text
//! docker run -d --rm --name mumble-bot-conformance -p 127.0.0.1:64738:64738/tcp -p 127.0.0.1:64738:64738/udp \
//!     -e MUMBLE_SUPERUSER_PASSWORD="$PW" -e MUMBLE_CONFIG_REMEMBERCHANNEL=false \
//!     docker.io/mumblevoip/mumble-server@sha256:2373aaf071dfcea95b0d45bc2ddf6c10318674a313a7e4816e826e9ba4bca942
//! export MUMBLE_BOT_MURMUR_ADDR=127.0.0.1:64738 MUMBLE_BOT_SUPERUSER_PASSWORD="$PW" MUMBLE_BOT_ADMIN_USER=conf-admin
//! cargo run -p mumble-bot --example conformance_setup
//! cargo test -p mumble-bot --test conformance -- --ignored --test-threads=1          # compare with the transcripts
//! MUMBLE_BOT_RECORD=1 cargo test -p mumble-bot --test conformance -- --ignored --test-threads=1   # re-record
//! ```
//!
//! The environment:
//!
//! - `MUMBLE_BOT_MURMUR_ADDR`: `host:port` of the server;
//! - `MUMBLE_BOT_SUPERUSER_PASSWORD`: the password of `SuperUser`, used on a raw connection only to lift the ban
//!   `ban_applied` makes (all bots connect from one address);
//! - `MUMBLE_BOT_ADMIN_USER`: a registered account in the admin group (the bot refuses to log in as `SuperUser`,
//!   so the privileged role cannot be `SuperUser` itself). The account is recognised by the fixture identity of
//!   the tests; `MUMBLE_BOT_ADMIN_PASSWORD` is sent as well when set;
//! - the server has two channels below the root named `Lobby` and `Music`.
//!
//! `cargo run -p mumble-bot --example conformance_setup` prepares a fresh server this way.
//!
//! The other roles log in with a fresh user name each and no certificate, so Murmur's default ACL applies to them.

mod scenarios;
mod support;

use std::sync::atomic::{AtomicU32, Ordering};

use std::sync::Arc;

use mumble_bot::bot::Bot;
use mumble_bot::budget::ConnectionBudget;
use mumble_bot::config::BotConfig;
use mumble_bot::config::ServerAddress;
use mumble_bot::connect::{Connector, TcpTlsConnector};
use mumble_bot::identity::Identity;
use mumble_bot::ids::{ChannelId, SessionId};
use mumble_client::handshake::{ClientInfo, Credentials};
use scenarios::record::{self, Participants, Tapped};
use scenarios::{Backend, Role, TestBot, blob, channel, session, text, user, voice};

/// The identity of the admin account (also used by `examples/conformance_setup.rs`).
const ADMIN_IDENTITY: &[u8] = include_bytes!("fixtures/identity_pkcs1.pem");

struct MurmurBackend {
    host: String,
    port: u16,
    admin: (String, Option<String>),
    lobby: ChannelId,
    music: ChannelId,
    counter: AtomicU32,
    participants: Participants,
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set for a conformance run"))
}

/// The ids of `Lobby` and `Music`, read once per run so that every scenario does not spend a connection on it.
static CHANNELS: tokio::sync::OnceCell<(ChannelId, ChannelId)> = tokio::sync::OnceCell::const_new();

impl MurmurBackend {
    async fn from_env() -> Self {
        let addr = env("MUMBLE_BOT_MURMUR_ADDR");
        let (host, port) = addr.rsplit_once(':').expect("host:port");
        let mut backend = Self {
            host: host.to_owned(),
            port: port.parse().expect("a port number"),
            admin: (
                env("MUMBLE_BOT_ADMIN_USER"),
                std::env::var("MUMBLE_BOT_ADMIN_PASSWORD").ok(),
            ),
            lobby: ChannelId(0),
            music: ChannelId(0),
            counter: AtomicU32::new(0),
            participants: Participants::default(),
        };
        let (lobby, music) = *CHANNELS
            .get_or_init(|| async {
                let probe = backend.bot(Role::Privileged).await;
                let state = probe.bot.state();
                let find = |name: &str| {
                    let channel = state.channels().find(|channel| channel.name == name);
                    channel.expect("the server has the channel").id
                };
                let ids = (find("Lobby"), find("Music"));
                probe.bot.shutdown().await;
                ids
            })
            .await;
        support::set_settle(std::time::Duration::from_millis(150));
        backend.lobby = lobby;
        backend.music = music;
        backend.participants = Participants::default();
        backend
    }

    /// Connects as `SuperUser` over a raw librumble connection (no bot) to administer the server where the bot has no
    /// command, never for voice. The admin account cannot do it: a registered user who logs in twice from one address
    /// kicks the first session as a ghost.
    async fn raw_superuser(&self) -> mumble_client::connection::Connection<mumble_bot::connect::BoxStream> {
        self.raw_login("SuperUser".to_owned(), Some(env("MUMBLE_BOT_SUPERUSER_PASSWORD")))
            .await
    }

    /// Logs in over a raw librumble connection.
    async fn raw_login(
        &self,
        username: String,
        password: Option<String>,
    ) -> mumble_client::connection::Connection<mumble_bot::connect::BoxStream> {
        let connector = TcpTlsConnector::new(None, std::time::Duration::from_secs(10));
        let address = ServerAddress::new(self.host.clone(), self.port);
        let transport = connector
            .connect(&address, &ConnectionBudget::process_default())
            .await
            .expect("connect");
        let info = ClientInfo {
            hide_os: true,
            ..ClientInfo::default()
        };
        let credentials = Credentials {
            username,
            password,
            tokens: Vec::new(),
        };
        let (connection, _) = mumble_client::connection::Connection::from_stream(transport.stream, &info, &credentials)
            .await
            .expect("handshake");
        connection
    }
}

impl MurmurBackend {
    /// Connects a bot in `role` with the configuration `tune` produces from the default one.
    async fn bot_tuned(&self, role: Role, tune: impl FnOnce(BotConfig) -> BotConfig) -> TestBot {
        let number = self.counter.fetch_add(1, Ordering::Relaxed);
        let (name, password) = match role {
            Role::Privileged => (self.admin.0.clone(), self.admin.1.clone()),
            Role::Unprivileged => (format!("guest-{}-{number}", std::process::id()), None),
            Role::Target => (format!("target-{}-{number}", std::process::id()), None),
        };
        let mut config = BotConfig::new(self.host.clone(), self.port, name.clone());
        if let Some(password) = password {
            config = config.with_password(password);
        }
        if role == Role::Privileged {
            config = config.with_identity(Identity::from_pem(ADMIN_IDENTITY).expect("the fixture identity"));
        }
        let config = tune(config);
        let connector = Arc::new(Tapped::new(Arc::new(TcpTlsConnector::from_config(&config))));
        let (bot, events) = Bot::connect_with(config, connector.clone())
            .await
            .expect("connect to the server");
        self.participants.add(role, &name, connector.last_tap(), bot.clone());
        // The other bots learn of the newcomer through the server's broadcast; a scenario may use it at once.
        support::settle().await;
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
}

impl Backend for MurmurBackend {
    async fn bot(&self, role: Role) -> TestBot {
        self.bot_tuned(role, |config| config).await
    }

    async fn receiver(&self, udp: mumble_bot::config::UdpMode) -> TestBot {
        self.bot_tuned(Role::Target, |config| config.with_voice(scenarios::receiving(udp)))
            .await
    }

    async fn transcript(&self, full: bool) -> String {
        self.participants.render(self.lobby.0, self.music.0, full).await
    }

    fn lobby(&self) -> ChannelId {
        self.lobby
    }

    fn music(&self) -> ChannelId {
        self.music
    }

    async fn raw_text(&self, to: SessionId, message: &[u8]) {
        let connection = self.raw_superuser().await;
        scenarios::deliver_raw_text(connection, to, message).await;
    }

    async fn raw_connection(
        &self,
        name: &str,
    ) -> mumble_client::connection::Connection<mumble_bot::connect::BoxStream> {
        self.raw_login(name.to_owned(), None).await
    }
}

/// Runs a scenario on Murmur and records or checks its transcript.
macro_rules! on_murmur {
    ($module:ident: $($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            #[ignore = "needs a Murmur server, see the module documentation"]
            async fn $name() {
                let backend = MurmurBackend::from_env().await;
                $module::$name(&backend).await;
                record::check(stringify!($name), &backend.transcript(false).await);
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
    kick_and_ban_denied_without_permission,
);

on_murmur!(channel:
    create_channel_applied,
    create_channel_denied_without_permission,
    create_channel_with_a_taken_name_is_denied,
    temporary_channel_create_moves_the_creator_in,
    channel_ids_follow_the_highest_stored_id,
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

/// Murmur forwards a text with invalid UTF-8 as it is; a bot that receives it carries on. The raw sender makes the
/// bots' transcripts depend on its join, so the scenario asserts and records nothing.
#[tokio::test]
#[ignore = "needs a Murmur server, see the module documentation"]
async fn invalid_utf8_text_does_not_disconnect() {
    let backend = MurmurBackend::from_env().await;
    text::invalid_utf8_text_does_not_disconnect(&backend).await;
}

on_murmur!(blob: user_comment_is_read_inline_fetched_and_empty);

/// Voice relayed through the TCP tunnel to a raw listener (the speaker's own voice goes over UDP in `udp_voice_is_relayed`). A bot's transcript holds no voice, and the listener's
/// join would be part of the other bots' transcripts, so these scenarios assert and record nothing else.
macro_rules! on_murmur_unrecorded {
    ($module:ident: $($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            #[ignore = "needs a Murmur server, see the module documentation"]
            async fn $name() {
                let backend = MurmurBackend::from_env().await;
                $module::$name(&backend).await;
            }
        )*
    };
}

on_murmur_unrecorded!(
    voice: tunnel_voice_is_relayed,
    stopped_playback_ends_with_a_terminator,
    udp_voice_is_relayed,
    raw_receive_over_the_tunnel,
    raw_receive_over_udp
);

/// The bots of every scenario connect from one address, so a ban removes the whole test host from the server. A raw
/// `SuperUser` connection made before the scenario lifts it afterwards (an existing connection is not affected by a ban).
#[tokio::test]
#[ignore = "needs a Murmur server, see the module documentation"]
async fn ban_applied() {
    use mumble_client::mumble_proto::tcp::BanList;
    use mumble_client::tcp::MessageType;

    let backend = MurmurBackend::from_env().await;
    let mut raw = backend.raw_superuser().await;
    user::ban_applied(&backend).await;
    let lift = BanList {
        bans: Vec::new(),
        query: Some(false),
    };
    raw.send_raw(MessageType::BanList, &lift).await.expect("lift the ban");
    // The server answers a ban list update with nothing; a ping round trip shows it was processed.
    raw.send_ping(1, &mumble_client::ping::PingStats::default())
        .await
        .expect("ping");
    loop {
        match raw.next_event().await.expect("read") {
            mumble_client::connection::Event::Message(message)
                if matches!(*message, mumble_client::message::Message::Ping(_)) =>
            {
                break;
            }
            mumble_client::connection::Event::Closed => panic!("the server closed the raw connection"),
            mumble_client::connection::Event::Message(_) => {}
        }
    }
    // The text is taken before the raw connection ends: its departure is not part of the scenario.
    let text = backend.transcript(false).await;
    let _ = raw.shutdown().await;
    record::check("ban_applied", &text);
}

/// The whole handshake burst of two bots that connect one after the other.
#[tokio::test]
#[ignore = "needs a Murmur server, see the module documentation"]
async fn handshake_burst() {
    let backend = MurmurBackend::from_env().await;
    session::handshake_burst(&backend).await;
    record::check("handshake_burst", &backend.transcript(true).await);
}
