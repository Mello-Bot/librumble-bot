//! The scenario harness: each scenario is written once against [`Backend`] and runs on the fake server (always)
//! and on a real Murmur (`tests/conformance.rs`, ignored by default).
//!
//! A backend provides bots in three roles and two ordinary channels below the root; the scenarios read everything
//! else (sessions, channels) from the bots' own state, so they say nothing a real server could not confirm.
#![allow(dead_code, reason = "every test file uses a different subset of the scenarios")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]

pub(crate) mod blob;
pub(crate) mod channel;
pub(crate) mod record;
pub(crate) mod session;
pub(crate) mod text;
pub(crate) mod user;
pub(crate) mod voice;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use mumble_bot::bot::Bot;
use mumble_bot::budget::ConnectionBudget;
use mumble_bot::config::{BotConfig, ServerAddress, UdpMode, VoiceConfig, VoiceReceive};
use mumble_bot::connect::{BoxStream, ConnectError, Connector, Transport};
use mumble_bot::event::Events;
use mumble_bot::ids::{ChannelId, SessionId};
use mumble_bot_fake::{ConnId, FakeServer, PermissionPolicy, Registration};
use mumble_client::connection::Connection;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::support::{FakeConnector, config, settle};
use record::{Participants, Tapped};

/// A name that no other run, process or scenario of this one uses, for channels a scenario creates.
pub(crate) fn unique(prefix: &str) -> String {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let number = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{prefix}-{}-{number}", std::process::id())
}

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
    /// The transcript text of the bots connected so far (see [`record`]); the handshake burst is part of it when
    /// `full`.
    async fn transcript(&self, full: bool) -> String;
    /// An ordinary channel below the root.
    fn lobby(&self) -> ChannelId;
    /// A second ordinary channel below the root.
    fn music(&self) -> ChannelId;
    /// Sends a text to the user `to` over a raw connection that writes `message` into the text without checking
    /// that it is valid UTF-8, and returns once the server has processed it.
    async fn raw_text(&self, to: SessionId, message: &[u8]);
    /// Logs in as `name` over a raw librumble connection (no bot, no certificate, no password) that sends nothing
    /// by itself: the server therefore relays voice to it through the TCP tunnel.
    async fn raw_connection(&self, name: &str) -> Connection<BoxStream>;
    /// Connects a bot of the target role that receives raw voice, with `udp` as its voice transport.
    async fn receiver(&self, udp: UdpMode) -> TestBot;
}

/// The voice configuration of a bot that receives raw voice.
pub(crate) fn receiving(udp: UdpMode) -> VoiceConfig {
    let mut voice = VoiceConfig::default();
    voice.udp = udp;
    voice.receive = VoiceReceive::Raw;
    voice
}

/// Writes a `TextMessage` to `to` whose `message` holds `bytes` as they are, then a ping, and waits for its pong, so
/// the server has processed the text when this returns. The connection ends afterwards.
pub(crate) async fn deliver_raw_text<S>(connection: Connection<S>, to: SessionId, bytes: &[u8])
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    use mumble_client::message::{Message, read_message, write_message};
    use mumble_client::mumble_proto::tcp::Ping;
    use mumble_client::tcp::{MessageType, write_frame};

    let mut stream = connection.into_inner();
    // `session` (field 2) and `message` (field 5), the latter not checked as UTF-8.
    let mut payload = vec![0x10];
    let mut session = to.0;
    while session >= 0x80 {
        payload.push(u8::try_from(session & 0x7f).unwrap() | 0x80);
        session >>= 7;
    }
    payload.push(u8::try_from(session).unwrap());
    payload.push(0x2a);
    payload.push(u8::try_from(bytes.len()).expect("a short text"));
    payload.extend_from_slice(bytes);
    write_frame(&mut stream, MessageType::TextMessage.into(), &payload)
        .await
        .expect("write the text");
    let ping = Ping {
        timestamp: Some(77),
        ..Ping::default()
    };
    write_message(&mut stream, MessageType::Ping, &ping)
        .await
        .expect("write the ping");
    loop {
        if let Message::Ping(pong) = read_message(&mut stream).await.expect("read until the pong")
            && pong.timestamp == Some(77)
        {
            return;
        }
    }
}

/// The fake server with two channels and one all-powerful user name.
pub(crate) struct FakeBackend {
    pub(crate) server: FakeServer,
    pub(crate) connector: Arc<FakeConnector>,
    tapped: Arc<Tapped<SharedConnector>>,
    participants: Participants,
    counter: std::sync::atomic::AtomicU32,
    privileged: std::sync::atomic::AtomicU32,
}

/// A [`FakeConnector`] the backend and its recording wrapper share.
pub(crate) struct SharedConnector(Arc<FakeConnector>);

impl Connector for SharedConnector {
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
        Connector::connect(&*self.0, server, budget)
    }
}

/// The password of the registered accounts of the privileged bots.
pub(crate) const ADMIN_PASSWORD: &str = "admin-secret";

/// How many registered privileged accounts (`admin0`, `admin1`, ...) the fake has.
const ADMIN_ACCOUNTS: u32 = 16;

/// The user name the fake's policy grants every permission.
pub(crate) const ADMIN_PREFIX: &str = "admin";

/// A policy that grants everything to names starting with [`ADMIN_PREFIX`] and Murmur's default root ACL to the rest.
pub(crate) fn admin_policy() -> PermissionPolicy {
    let default = PermissionPolicy::default();
    PermissionPolicy::new(move |subject, channel, bit| {
        subject.name.starts_with(ADMIN_PREFIX) || default.allows(subject, channel, bit)
    })
}

/// The welcome text of the pinned Murmur image's configuration, which its `ServerSync` carries.
const WELCOME_TEXT: &str =
    "<br />Welcome to this server, running the official Mumble Docker image.<br />Enjoy your stay!<br />";

impl FakeBackend {
    pub(crate) fn new() -> Self {
        Self::with(|builder| builder)
    }

    /// A fake whose builder the caller may extend.
    pub(crate) fn with(
        tune: impl FnOnce(mumble_bot_fake::FakeServerBuilder) -> mumble_bot_fake::FakeServerBuilder,
    ) -> Self {
        // Creating a channel needs a registered user or a certificate (`Messages.cpp:1394-1413`), so the
        // privileged bots log in to registered accounts, as the conformance backend's admin does.
        let mut builder = FakeServer::builder()
            .channel(1, 0, "Lobby")
            .channel(2, 0, "Music")
            .welcome_text(WELCOME_TEXT)
            .permission_policy(admin_policy());
        for number in 0..ADMIN_ACCOUNTS {
            builder = builder
                .register(Registration::new(number + 1, format!("{ADMIN_PREFIX}{number}")).password(ADMIN_PASSWORD));
        }
        let server = tune(builder).build();
        let connector = FakeConnector::new(server.clone());
        let tapped = Arc::new(Tapped::new(Arc::new(SharedConnector(Arc::clone(&connector)))));
        Self {
            server,
            connector,
            tapped,
            participants: Participants::default(),
            counter: std::sync::atomic::AtomicU32::new(0),
            privileged: std::sync::atomic::AtomicU32::new(0),
        }
    }

    /// Connects a bot with `name` and the configuration `tune` produces from the default one.
    pub(crate) async fn bot_with(&self, name: &str, tune: impl FnOnce(BotConfig) -> BotConfig) -> TestBot {
        self.bot_as(Role::Target, name, tune).await
    }

    /// Like [`FakeBackend::bot_with`], counted as a bot of `role` in the transcript.
    pub(crate) async fn bot_as(&self, role: Role, name: &str, tune: impl FnOnce(BotConfig) -> BotConfig) -> TestBot {
        let mut config = tune(config());
        config.username = name.to_owned();
        let (bot, events) = Bot::connect_with(config, self.tapped.clone()).await.unwrap();
        self.participants.add(role, name, self.tapped.last_tap(), bot.clone());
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
        if role == Role::Privileged {
            let account = self.privileged.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            assert!(
                account < ADMIN_ACCOUNTS,
                "the fake has {ADMIN_ACCOUNTS} privileged accounts"
            );
            let name = format!("{ADMIN_PREFIX}{account}");
            return self
                .bot_as(Role::Privileged, &name, |config| config.with_password(ADMIN_PASSWORD))
                .await;
        }
        let name = match role {
            Role::Unprivileged => format!("guest{number}"),
            _ => format!("target{number}"),
        };
        self.bot_as(role, &name, |config| config).await
    }

    async fn transcript(&self, full: bool) -> String {
        self.participants.render(1, 2, full).await
    }

    fn lobby(&self) -> ChannelId {
        ChannelId(1)
    }

    fn music(&self) -> ChannelId {
        ChannelId(2)
    }

    async fn raw_text(&self, to: SessionId, message: &[u8]) {
        use mumble_client::handshake::{ClientInfo, Credentials};
        let (_, stream) = self.server.connect();
        let credentials = Credentials {
            username: "raw-sender".to_owned(),
            password: None,
            tokens: Vec::new(),
        };
        let (connection, _) = Connection::from_stream(stream, &ClientInfo::default(), &credentials)
            .await
            .expect("handshake of the raw connection");
        deliver_raw_text(connection, to, message).await;
    }

    async fn receiver(&self, udp: UdpMode) -> TestBot {
        self.bot_with(&unique("receiver"), |config| config.with_voice(receiving(udp)))
            .await
    }

    async fn raw_connection(&self, name: &str) -> Connection<BoxStream> {
        use mumble_client::handshake::{ClientInfo, Credentials};
        let (_, stream) = self.server.connect();
        let credentials = Credentials {
            username: name.to_owned(),
            password: None,
            tokens: Vec::new(),
        };
        let stream: BoxStream = Box::new(stream);
        let (connection, _) = Connection::from_stream(stream, &ClientInfo::default(), &credentials)
            .await
            .expect("handshake of the raw connection");
        connection
    }
}
