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
//! The budget is per process, Murmur's count is per address: two test processes started within 130 seconds of each
//! other can add up to more than 10 connections, so restart the container between runs (or wait).
//!
//! The voice scenarios and the UDP outage tests need the server's UDP port published as well (`-p ...:64738/udp`).
//! `reconnect_storm_without_a_budget_is_banned` is the control of the storm test; it bans the host, so run it last,
//! on its own, and restart the container afterwards (`--skip` it for a full run).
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
//! - the server has two channels below the root named `Lobby` and `Music`, linked to each other.
//!
//! `cargo run -p mumble-bot --example conformance_setup` prepares a fresh server this way.
//!
//! The other roles log in with a fresh user name each and no certificate, so Murmur's default ACL applies to them.

mod scenarios;
mod support;

use std::future::Future;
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
        let credentials = match password {
            Some(password) => Credentials::new(username).with_password(zeroize::Zeroizing::new(password)),
            None => Credentials::new(username),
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

/// Reads messages of a raw connection until `pick` accepts one; a refusal fails the test.
async fn raw_until<T>(
    raw: &mut mumble_client::connection::Connection<mumble_bot::connect::BoxStream>,
    mut pick: impl FnMut(&mumble_client::message::Message) -> Option<T>,
) -> T {
    use mumble_client::connection::Event;
    use mumble_client::message::Message;

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            match raw.next_event().await.expect("read") {
                Event::Message(message) => {
                    if let Message::PermissionDenied(denied) = &*message {
                        panic!("permission denied: {denied:?}");
                    }
                    if let Some(found) = pick(&message) {
                        return found;
                    }
                }
                Event::Closed => panic!("the server closed the raw connection"),
            }
        }
    })
    .await
    .expect("no answer within the timeout")
}

/// Creates two channels below the root and links them; returns their ids.
async fn link_two_channels(
    raw: &mut mumble_client::connection::Connection<mumble_bot::connect::BoxStream>,
) -> Vec<u32> {
    use mumble_client::message::Message;
    use mumble_client::mumble_proto::tcp::ChannelState;
    use mumble_client::tcp::MessageType;

    let mut ids = Vec::new();
    for suffix in ["a", "b"] {
        let name = format!("link-{}-{suffix}", std::process::id());
        let create = ChannelState {
            parent: Some(0),
            name: Some(name.clone()),
            ..Default::default()
        };
        raw.send_raw(MessageType::ChannelState, &create).await.expect("send");
        let id = raw_until(raw, |message| match message {
            Message::ChannelState(state) if state.name.as_deref() == Some(name.as_str()) => state.channel_id,
            _ => None,
        })
        .await;
        ids.push(id);
    }
    let link = ChannelState {
        channel_id: Some(ids[0]),
        links_add: vec![ids[1]],
        ..Default::default()
    };
    raw.send_raw(MessageType::ChannelState, &link).await.expect("send");
    // The server does not confirm a link with a message of a fixed shape; a ping round trip shows it was processed (a
    // refusal arrives as `PermissionDenied`, which `raw_until` turns into a failure).
    raw.send_ping(1, &mumble_client::ping::PingStats::default())
        .await
        .expect("ping");
    raw_until(raw, |message| matches!(message, Message::Ping(_)).then_some(())).await;
    ids
}

/// Removes channels by id and waits for the server to confirm each removal.
async fn remove_channels(raw: &mut mumble_client::connection::Connection<mumble_bot::connect::BoxStream>, ids: &[u32]) {
    use mumble_client::message::Message;
    use mumble_client::mumble_proto::tcp::ChannelRemove;
    use mumble_client::tcp::MessageType;

    for &id in ids {
        raw.send_raw(MessageType::ChannelRemove, &ChannelRemove { channel_id: id })
            .await
            .expect("send");
        raw_until(raw, |message| {
            matches!(message, Message::ChannelRemove(removed) if removed.channel_id == id).then_some(())
        })
        .await;
    }
}

/// The handshake caps count distinct channels, not messages: Murmur sends a second `ChannelState` for each linked
/// channel. The test creates its own pair of linked channels (through a raw `SuperUser` connection, so the shared
/// fixture and the recorded handshake transcript stay unchanged) and removes them at the end. A bot whose
/// `max_channels` is the server's exact channel count, the new channels included, connects; one below it is refused
/// during the handshake, and that refusal waits for a delay of the reject policy (between half of the longest delay and
/// the longest delay, jitter included) instead of the normal backoff. Five connections: the raw one, one that counts
/// the channels and three attempts.
#[tokio::test]
#[ignore = "needs a Murmur server, see the module documentation"]
async fn handshake_caps_accept_linked_channels_at_the_exact_count() {
    use mumble_bot::connect::ConnectError;
    use mumble_bot::error::ProtocolError;

    let backend = MurmurBackend::from_env().await;
    let mut raw = backend.raw_superuser().await;
    let ids = link_two_channels(&mut raw).await;

    let probe = backend.bot(Role::Unprivileged).await;
    let count = probe.bot.state().channels().count();
    probe.bot.shutdown().await;
    assert!(count >= 3, "the root and the two linked channels at least: {count}");

    let config = |max_channels: usize| {
        let number = backend.counter.fetch_add(1, Ordering::Relaxed);
        let mut config = BotConfig::new(
            backend.host.clone(),
            backend.port,
            format!("caps-{}-{number}", std::process::id()),
        );
        config.limits.max_channels = max_channels;
        config
    };

    let (bot, _events) = Bot::connect(config(count))
        .await
        .expect("a server at the exact channel cap connects");
    assert_eq!(bot.state().channels().count(), count);
    bot.shutdown().await;

    let below = config(count - 1);
    let delay = below.reconnect.max_delay;
    let initial_delay = below.reconnect.initial_delay;
    let Err(error) = Bot::connect(below.clone()).await else {
        panic!("one channel over the cap must be refused");
    };
    match error {
        ConnectError::Handshake(ProtocolError::TooManyChannels { limit }) => assert_eq!(limit, count - 1),
        other => panic!("{other:?}"),
    }

    let (bot, mut events) = Bot::spawn(config(count - 1)).expect("spawn");
    let retry_in = loop {
        let envelope = tokio::time::timeout(std::time::Duration::from_secs(30), events.recv())
            .await
            .expect("no event in time")
            .expect("the event stream ended");
        if let mumble_bot::event::Event::ConnectFailed { retry_in, .. } = &envelope.event {
            break *retry_in;
        }
    };
    let retry_in = retry_in.expect("a limit refusal is retried");
    assert!(
        retry_in >= delay / 2 && retry_in <= delay,
        "a limit refusal waits between half of the longest delay and the longest delay: {retry_in:?}"
    );
    assert!(
        retry_in > initial_delay,
        "a limit refusal follows the reject policy, not the backoff: {retry_in:?}"
    );
    bot.shutdown().await;

    // The pair is removed so that the server is as the fixture left it.
    remove_channels(&mut raw, &ids).await;
}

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

/// The certificate of the server, seen three ways, each with one `Bot::connect` (a first attempt, never a retry): with
/// no trust configuration (reported unchecked, with its pin), pinned by that pin, and against a pin it does not have
/// (refused inside the TLS handshake, with the presented pin), and refused as not valid with `FirstUse::Refuse` and no
/// pin, with the outcome in `watch_certificate`. Four connections through the budget of the suite.
#[tokio::test]
#[ignore = "needs a Murmur server, see the module documentation"]
async fn server_certificate_first_use_then_pinned_then_refused() {
    use mumble_bot::connect::ConnectError;
    use mumble_bot::trust::{CertificatePin, ServerTrust, TrustBasis, UntrustedReason};

    let backend = MurmurBackend::from_env().await;
    let config = |trust: Option<ServerTrust>| {
        let number = backend.counter.fetch_add(1, Ordering::Relaxed);
        let config = BotConfig::new(
            backend.host.clone(),
            backend.port,
            format!("cert-{}-{number}", std::process::id()),
        );
        match trust {
            Some(trust) => config.with_trust(trust),
            None => config,
        }
    };

    let (bot, _events) = Bot::connect(config(None)).await.expect("connect without trust");
    let certificate = bot
        .state()
        .connection()
        .and_then(|info| info.server_certificate.clone())
        .expect("the TLS connector reports the certificate");
    assert_eq!(certificate.trust, TrustBasis::NotChecked);
    let pin = certificate.pin;
    bot.shutdown().await;
    match std::env::var("MUMBLE_BOT_MURMUR_PIN") {
        Ok(expected) => assert_eq!(pin.to_string(), expected, "the pin printed by conformance_setup"),
        Err(_) => eprintln!("MUMBLE_BOT_MURMUR_PIN is not set: the pin was not compared with conformance_setup's"),
    }

    let pinned = ServerTrust::new().with_pins(vec![pin.clone()]);
    let (bot, _events) = Bot::connect(config(Some(pinned))).await.expect("connect pinned");
    let certificate = bot
        .state()
        .connection()
        .and_then(|info| info.server_certificate.clone())
        .expect("the TLS connector reports the certificate");
    assert_eq!((certificate.pin, certificate.trust), (pin.clone(), TrustBasis::Pinned));
    bot.shutdown().await;

    let wrong: CertificatePin = format!("sha256:{}", "00".repeat(32)).parse().expect("a pin");
    let refused = ServerTrust::new().with_pins(vec![wrong]);
    let Err(error) = Bot::connect(config(Some(refused))).await else {
        panic!("a certificate that matches no pin must be refused");
    };
    match error {
        ConnectError::UntrustedCertificate { presented, reason, .. } => {
            assert_eq!(presented, pin);
            assert_eq!(reason, UntrustedReason::Changed);
        }
        other => panic!("{other:?}"),
    }

    // `FirstUse::Refuse` without a pin (near's setting): refused as `NotValid`, with the pin in the error and in the
    // outcome of `watch_certificate`. One more connection.
    let fetch = ServerTrust::new().with_first_use(mumble_bot::trust::FirstUse::Refuse);
    let (bot, mut events) = Bot::spawn(config(Some(fetch))).expect("spawn");
    let failed = loop {
        let envelope = tokio::time::timeout(std::time::Duration::from_secs(30), events.recv())
            .await
            .expect("no event in time")
            .expect("the event stream ended");
        if let mumble_bot::event::Event::ConnectFailed { error, retry_in, .. } = &envelope.event {
            break ((**error).clone(), *retry_in);
        }
    };
    match failed.0 {
        ConnectError::UntrustedCertificate { presented, reason, .. } => {
            assert_eq!(presented, pin);
            assert_eq!(reason, UntrustedReason::NotValid);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(failed.1, None, "a refused certificate is not retried");
    let outcome = bot.watch_certificate().borrow().clone().expect("the outcome");
    assert_eq!(outcome.presented, pin);
    assert_eq!(
        outcome.verdict,
        mumble_bot::trust::Verdict::Refused(UntrustedReason::NotValid)
    );
}

/// The whole handshake burst of two bots that connect one after the other.
#[tokio::test]
#[ignore = "needs a Murmur server, see the module documentation"]
async fn handshake_burst() {
    let backend = MurmurBackend::from_env().await;
    session::handshake_burst(&backend).await;
    record::check("handshake_burst", &backend.transcript(true).await);
}

/// A stream the test can cut: after [`Gate::cut`] every read and write fails, as if the network had dropped, and the
/// bot closes its end, which Murmur counts as a lost connection.
#[derive(Default)]
struct Gate {
    cut: std::sync::atomic::AtomicBool,
    wakers: std::sync::Mutex<Vec<std::task::Waker>>,
}

impl Gate {
    fn cut(&self) {
        self.cut.store(true, Ordering::SeqCst);
        let wakers = std::mem::take(&mut *self.wakers.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        for waker in wakers {
            waker.wake();
        }
    }

    fn is_cut(&self) -> bool {
        self.cut.load(Ordering::SeqCst)
    }

    fn watch(&self, waker: &std::task::Waker) {
        self.wakers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(waker.clone());
    }
}

struct Severable {
    inner: mumble_bot::connect::BoxStream,
    gate: Arc<Gate>,
}

fn dropped() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::ConnectionReset, "the test cut the connection")
}

impl tokio::io::AsyncRead for Severable {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.gate.is_cut() {
            return std::task::Poll::Ready(Err(dropped()));
        }
        self.gate.watch(cx.waker());
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for Severable {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if self.gate.is_cut() {
            return std::task::Poll::Ready(Err(dropped()));
        }
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Connects like the TCP connector and keeps a [`Gate`] per connection, so that the test can drop all of them at once.
struct Severing {
    inner: TcpTlsConnector,
    gates: std::sync::Mutex<Vec<Arc<Gate>>>,
    connects: std::sync::Mutex<Vec<std::time::Instant>>,
}

impl Severing {
    fn cut_all(&self) {
        let gates = std::mem::take(&mut *self.gates.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        for gate in gates {
            gate.cut();
        }
    }
}

impl Connector for Severing {
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<mumble_bot::connect::Transport, mumble_bot::connect::ConnectError>> + Send + 'a>,
    > {
        Box::pin(async move {
            let mut transport = self.inner.connect(server, budget).await?;
            self.connects
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(std::time::Instant::now());
            let gate = Arc::new(Gate::default());
            self.gates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(Arc::clone(&gate));
            let stream = std::mem::replace(&mut transport.stream, Box::new(tokio::io::empty()));
            transport.stream = Box::new(Severable { inner: stream, gate });
            Ok(transport)
        })
    }
}

/// What a storm of dropped connections produced.
struct Storm {
    /// When each TCP connection was made.
    connects: Vec<std::time::Instant>,
    /// `Connected` events over all bots.
    connected: usize,
    /// `ConnectFailed` events over all bots, with the errors.
    failures: Vec<String>,
}

/// Runs `bots` bots that reconnect for `rounds` rounds of 10 seconds, cutting every connection at the end of each round.
async fn storm(backend: &MurmurBackend, bots: usize, rounds: u32, budget: Option<Arc<ConnectionBudget>>) -> Storm {
    let connector = Arc::new(Severing {
        inner: TcpTlsConnector::new(None, std::time::Duration::from_secs(10)),
        gates: std::sync::Mutex::default(),
        connects: std::sync::Mutex::default(),
    });
    let counts = Arc::new((AtomicU32::new(0), std::sync::Mutex::new(Vec::<String>::new())));
    let mut running = Vec::new();
    let mut watchers = Vec::new();
    for n in 0..bots {
        let mut config = BotConfig::new(
            backend.host.clone(),
            backend.port,
            format!("storm-{}-{n}", std::process::id()),
        );
        if let Some(budget) = &budget {
            config = config.with_connection_budget(Arc::clone(budget));
        }
        let (bot, mut events) = Bot::spawn_with(config, connector.clone()).expect("spawn");
        let counts = Arc::clone(&counts);
        watchers.push(tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(envelope) => match &envelope.event {
                        mumble_bot::event::Event::Connected { .. } => {
                            counts.0.fetch_add(1, Ordering::Relaxed);
                        }
                        mumble_bot::event::Event::ConnectFailed { error, .. } => {
                            counts.1.lock().unwrap().push(error.to_string());
                        }
                        _ => {}
                    },
                    Err(mumble_bot::event::EventsError::Lagged(_)) => {}
                    Err(_) => break,
                }
            }
        }));
        running.push(bot);
    }
    for _ in 0..rounds {
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        connector.cut_all();
    }
    for bot in running {
        bot.shutdown().await;
    }
    for watcher in watchers {
        let _ = watcher.await;
    }
    let connects = connector.connects.lock().unwrap().clone();
    let failures = counts.1.lock().unwrap().clone();
    Storm {
        connects,
        connected: usize::try_from(counts.0.load(Ordering::Relaxed)).unwrap(),
        failures,
    }
}

/// Twelve bots lose their connection every ten seconds for five minutes and reconnect through the default
/// connection budget: Murmur's autoban (more than 10 connections from one address within 120 seconds) never triggers.
/// A raw login at the end proves the address is not banned.
#[tokio::test]
#[ignore = "needs a Murmur server, see the module documentation; takes about six minutes"]
async fn reconnect_storm_respects_attempt_budget() {
    let backend = MurmurBackend::from_env().await;
    let storm = storm(&backend, 12, 30, None).await;
    // A connection the test cut while its handshake was still running fails by design; anything else is the server
    // refusing the bot.
    let (cut, refused): (Vec<&String>, Vec<&String>) = storm
        .failures
        .iter()
        .partition(|error| error.contains("the test cut the connection"));
    assert!(refused.is_empty(), "no attempt was refused: {refused:?}");
    assert!(
        storm.connects.len() > 20,
        "the bots did reconnect: {}",
        storm.connects.len()
    );
    assert_eq!(
        storm.connected + cut.len(),
        storm.connects.len(),
        "every connection either completed its handshake or was cut during it"
    );
    for &start in &storm.connects {
        let in_window = storm
            .connects
            .iter()
            .filter(|&&at| at >= start && at <= start + std::time::Duration::from_mins(2))
            .count();
        assert!(in_window <= 8, "{in_window} connections within 120 s");
    }
    let mut raw = backend.raw_superuser().await;
    let _ = raw.shutdown().await;
}

/// The control of the storm test: the same storm with no budget is banned, so the test above can fail. The ban lasts
/// five minutes and cannot be lifted by a connection of the same address: restart the container afterwards.
#[tokio::test]
#[ignore = "bans the test host from the server; restart the container afterwards"]
async fn reconnect_storm_without_a_budget_is_banned() {
    let backend = MurmurBackend::from_env().await;
    let storm = storm(&backend, 12, 6, Some(ConnectionBudget::unlimited())).await;
    let refused = storm
        .failures
        .iter()
        .filter(|error| !error.contains("the test cut the connection"))
        .count();
    assert!(
        refused > 0,
        "the control storm must be banned or the storm test proves nothing: {} connections",
        storm.connects.len()
    );
}

/// A UDP relay between a bot and the server that the test can interrupt: datagrams of both directions are dropped
/// while it is paused, as if the path had failed.
#[derive(Default)]
struct Relay {
    paused: std::sync::atomic::AtomicBool,
    /// Datagrams forwarded to the server, and those of them that are too large for a ping (voice).
    up: AtomicU32,
    up_voice: AtomicU32,
    /// Datagrams forwarded to the bot.
    down: AtomicU32,
}

impl Relay {
    fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }

    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    async fn run(self: Arc<Self>, front: tokio::net::UdpSocket, back: tokio::net::UdpSocket) {
        let mut from_bot = vec![0_u8; 2048];
        let mut from_server = vec![0_u8; 2048];
        let mut client = None;
        loop {
            tokio::select! {
                received = front.recv_from(&mut from_bot) => {
                    let Ok((len, bot)) = received else { continue };
                    client = Some(bot);
                    if !self.is_paused() && back.send(&from_bot[..len]).await.is_ok() {
                        self.up.fetch_add(1, Ordering::Relaxed);
                        if len > 40 {
                            self.up_voice.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                received = back.recv(&mut from_server) => {
                    let Ok(len) = received else { continue };
                    if let (false, Some(bot)) = (self.is_paused(), client)
                        && front.send_to(&from_server[..len], bot).await.is_ok()
                    {
                        self.down.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
    }
}

/// Connects like the TCP connector but points the bot's UDP path at a [`Relay`] in front of the server's.
struct Relayed {
    inner: TcpTlsConnector,
    relay: Arc<Relay>,
}

impl Connector for Relayed {
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<mumble_bot::connect::Transport, mumble_bot::connect::ConnectError>> + Send + 'a>,
    > {
        Box::pin(async move {
            let mut transport = self.inner.connect(server, budget).await?;
            if let Some(peer) = transport.udp_peer {
                let front = tokio::net::UdpSocket::bind("127.0.0.1:0")
                    .await
                    .expect("bind the relay");
                let back = tokio::net::UdpSocket::bind("127.0.0.1:0")
                    .await
                    .expect("bind the relay");
                back.connect(peer).await.expect("connect the relay");
                transport.udp_peer = Some(front.local_addr().expect("relay address"));
                tokio::spawn(Arc::clone(&self.relay).run(front, back));
            }
            Ok(transport)
        })
    }
}

/// A fresh playback of 25 frames reaches the listener, complete, with the bot's session.
async fn plays_to_the_listener(bot: &Bot, listener: &voice::Listener) {
    let before = listener.heard().len();
    let mut again = bot
        .play(
            std::io::Cursor::new(voice::tone_pcm(25, 2, 8000.0)),
            mumble_bot::voice::Gain::UNITY,
        )
        .await
        .expect("playback starts");
    assert!(matches!(
        again.finished().await,
        mumble_bot::voice::PlaybackEnd::SourceEnded
    ));
    let heard = listener
        .until("the voice played after the outage", |heard| {
            heard.len() >= before + 26 && heard.last().is_some_and(|h| h.audio.is_terminator)
        })
        .await;
    assert!(
        heard[before..]
            .iter()
            .all(|h| h.audio.sender_session == bot.state().connection().unwrap().own_session.0)
    );
}

/// The speaker's UDP path fails for `outage` while it plays, then heals. Afterwards the server answers the bot's UDP
/// pings again, whichever transport the bot used meanwhile (a bot falls back to the tunnel 15 to 30 seconds after the
/// path breaks, by the official client's rule that librumble implements), and voice played afterwards reaches a
/// listener: the encryption state of the datagrams that were lost has been repaired.
///
/// The outage is below 15 seconds (the bot stays on UDP) or from 35 seconds on (it has fallen back at least a few
/// seconds before the outage ends); anything in between depends on the phase of the keep-alive and is refused.
async fn udp_outage_is_repaired(backend: &MurmurBackend, outage: std::time::Duration) {
    assert!(
        outage < std::time::Duration::from_secs(15) || outage >= std::time::Duration::from_secs(35),
        "an outage of {outage:?} may or may not end on the tunnel: use less than 15 s or at least 35 s"
    );
    let relay = Arc::new(Relay::default());
    let connector = Arc::new(Relayed {
        inner: TcpTlsConnector::new(None, std::time::Duration::from_secs(10)),
        relay: Arc::clone(&relay),
    });
    let name = format!("outage-{}-{}", std::process::id(), outage.as_secs());
    let config = BotConfig::new(backend.host.clone(), backend.port, name);
    let (bot, _events) = Bot::connect_with(config, connector).await.expect("connect");
    let listener = voice::Listener::join(
        backend,
        &format!("listener-{}-{}", std::process::id(), outage.as_secs()),
    )
    .await;
    for _ in 0..200 {
        if bot.stats().udp_rtt.samples > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(bot.stats().udp_rtt.samples > 0, "no UDP pong within 10 s");

    let seconds = usize::try_from(outage.as_secs()).unwrap() + 10;
    let mut playback = bot
        .play(
            std::io::Cursor::new(voice::tone_pcm(seconds * 50, 2, 8000.0)),
            mumble_bot::voice::Gain::UNITY,
        )
        .await
        .expect("playback starts");
    listener
        .until("audio before the outage", |heard| heard.len() >= 10)
        .await;

    relay.pause();
    let start = std::time::Instant::now();
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let during = listener.heard().len();
    let sent_during = relay.up_voice.load(Ordering::Relaxed);
    tokio::time::sleep(outage.saturating_sub(std::time::Duration::from_secs(2))).await;
    let end = listener.heard().len();
    eprintln!(
        "outage {outage:?}: heard {during} at 2 s and {end} at the end, udp voice datagrams to the server {sent_during} -> {}, transport udp samples {}",
        relay.up_voice.load(Ordering::Relaxed),
        bot.stats().udp_rtt.samples
    );
    if outage < std::time::Duration::from_secs(15) {
        assert_eq!(
            during, end,
            "the relay carries nothing while paused, and the bot stays on UDP"
        );
    } else {
        assert!(
            end > during,
            "after the fallback the bot tunnels its voice, and the server relays it"
        );
    }
    relay.resume();
    let healed = start.elapsed();
    playback.stop();
    let _ = playback.finished().await;
    let up_voice_at_heal = relay.up_voice.load(Ordering::Relaxed);
    let samples = bot.stats().udp_rtt.samples;
    let waited = std::time::Instant::now();
    for _ in 0..600 {
        if bot.stats().udp_rtt.samples >= samples + 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    eprintln!(
        "outage {outage:?}: healed at {healed:?}, UDP pongs back after {:?} ({} -> {} samples), down {} up {} voice {}",
        waited.elapsed(),
        samples,
        bot.stats().udp_rtt.samples,
        relay.down.load(Ordering::Relaxed),
        relay.up.load(Ordering::Relaxed),
        relay.up_voice.load(Ordering::Relaxed)
    );
    assert!(
        bot.stats().udp_rtt.samples >= samples + 3,
        "the server answers UDP pings again within 60 s"
    );

    if outage >= std::time::Duration::from_secs(35) {
        bot_returns_to_udp(&bot, &relay, up_voice_at_heal).await;
    }

    plays_to_the_listener(&bot, &listener).await;
    assert_eq!(bot.stats().reconnects, 0, "the bot kept its connection");
    bot.shutdown().await;
}

/// Plays short bursts until the relay has forwarded UDP voice datagrams beyond `up_voice_at_heal`, which shows the bot
/// back on UDP after a fallback, as the server's counters move again.
///
/// The bound follows librumble's return rule (`TransportPolicy`: at least four UDP pings and four echoes since the
/// fallback, one keep-alive tick apart). When this helper starts, the caller has already waited for echoes: each echo
/// is a ping the server decrypted and a reply the bot decrypted, so three of the four counts each way are made. The
/// return then needs about one more ping plus one tick of lag, about two ticks (10 s) of the default 5 s keep-alive.
/// The bound is six ticks, 30 s, deliberately loose: a ceiling for a run against Murmur, not a tight check. The tight
/// timings are checked by the fake-server tests of `voice::udp_tests`. From the heal the whole return takes the
/// server's resync (about 20 s observed, 60 s at most, bounded by the wait of the caller) plus this bound.
async fn bot_returns_to_udp(bot: &Bot, relay: &Relay, up_voice_at_heal: u32) {
    const TICK: std::time::Duration = std::time::Duration::from_secs(5);
    let bound = TICK * 6;
    let started = std::time::Instant::now();
    while relay.up_voice.load(Ordering::Relaxed) <= up_voice_at_heal && started.elapsed() < bound {
        let mut burst = bot
            .play(
                std::io::Cursor::new(voice::tone_pcm(10, 2, 8000.0)),
                mumble_bot::voice::Gain::UNITY,
            )
            .await
            .expect("burst starts");
        let _ = burst.finished().await;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let after = relay.up_voice.load(Ordering::Relaxed);
    eprintln!(
        "return to UDP: voice datagrams to the server {up_voice_at_heal} -> {after} within {:?} of the pongs",
        started.elapsed()
    );
    assert!(
        after > up_voice_at_heal,
        "the bot is back on UDP within {bound:?} of the server answering UDP pings again"
    );
}

#[tokio::test]
#[ignore = "needs a Murmur server, see the module documentation; takes about a minute"]
async fn udp_outage_below_the_grace_period_is_repaired() {
    let backend = MurmurBackend::from_env().await;
    udp_outage_is_repaired(&backend, std::time::Duration::from_secs(8)).await;
}

#[tokio::test]
#[ignore = "needs a Murmur server, see the module documentation; takes about a minute"]
async fn udp_outage_beyond_the_grace_period_is_repaired() {
    let backend = MurmurBackend::from_env().await;
    // The fallback comes 15 to 30 s after the path breaks: 35 s leaves a few seconds on the tunnel.
    udp_outage_is_repaired(&backend, std::time::Duration::from_secs(35)).await;
}
