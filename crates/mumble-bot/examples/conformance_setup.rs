//! Prepares a fresh Murmur for `tests/conformance.rs`.
//!
//! Connects as `SuperUser` (never for voice, only to administer), creates the channels `Lobby` and `Music` below
//! the root and links them (Murmur then sends a second `ChannelState` for each of the two when a client connects,
//! which is what the handshake caps of `tests/conformance.rs` are checked against), registers the test admin account (the fixture identity of the tests, logged in without a password) and
//! adds it to the `admin` group of the root channel. Run once per fresh server:
//!
//! ```text
//! MUMBLE_BOT_MURMUR_ADDR=127.0.0.1:64738 MUMBLE_BOT_SUPERUSER_PASSWORD=... MUMBLE_BOT_ADMIN_USER=conf-admin \
//!     cargo run -p mumble-bot --example conformance_setup
//! ```
//!
//! It prints the root ACL the server answered with, which documents the defaults of the pinned image, and the pin of
//! the server's certificate as `MUMBLE_BOT_MURMUR_PIN=sha256:<hex>` (read from the first connection, which accepts
//! every certificate), so that other suites can be compared against the same container.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "an operator tool, failing loudly is the point"
)]
#![allow(clippy::print_stdout, reason = "an operator tool")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mumble_bot::budget::ConnectionBudget;
use mumble_bot::config::ServerAddress;
use mumble_bot::connect::{BoxStream, Connector, TcpTlsConnector};
use mumble_bot::identity::Identity;
use mumble_client::connection::{ClientType, Connection, ConnectionOptions, Event};
use mumble_client::handshake::{ClientInfo, Credentials};
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::tcp::MessageType;
use tokio::time::timeout;

/// Whether the server's pin was printed: the certificate is the same on every connection.
static PIN_PRINTED: AtomicBool = AtomicBool::new(false);

/// The identity the conformance backend logs its admin bot in with.
const ADMIN_IDENTITY: &[u8] = include_bytes!("../tests/fixtures/identity_pkcs1.pem");

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set"))
}

async fn login(
    address: &ServerAddress,
    name: &str,
    password: Option<String>,
    identity: Option<&Identity>,
) -> (Connection<BoxStream>, u32) {
    let connector = TcpTlsConnector::new(identity, Duration::from_secs(10));
    let transport = connector
        .connect(address, &ConnectionBudget::unlimited())
        .await
        .expect("connect");
    if let Some(certificate) = &transport.certificate
        && !PIN_PRINTED.swap(true, Ordering::Relaxed)
    {
        println!("MUMBLE_BOT_MURMUR_PIN={}", certificate.pin);
    }
    let info = ClientInfo {
        hide_os: true,
        ..ClientInfo::default()
    };
    let credentials = match password {
        Some(password) => Credentials::new(name).with_password(zeroize::Zeroizing::new(password)),
        None => Credentials::new(name),
    };
    let options = ConnectionOptions::default().with_client_type(ClientType::Bot);
    let (connection, outcome) = Connection::from_stream_with_options(transport.stream, &info, &credentials, options)
        .await
        .expect("handshake");
    (connection, outcome.session)
}

/// Reads messages until `pick` accepts one.
async fn until<T>(connection: &mut Connection<BoxStream>, mut pick: impl FnMut(&Message) -> Option<T>) -> T {
    timeout(Duration::from_secs(10), async {
        loop {
            match connection.next_event().await.expect("read") {
                Event::Message(message) => {
                    if let Message::PermissionDenied(denied) = &*message {
                        panic!("permission denied: {denied:?}");
                    }
                    if let Some(found) = pick(&message) {
                        return found;
                    }
                }
                Event::Closed => panic!("the server closed the connection"),
            }
        }
    })
    .await
    .expect("no answer within the timeout")
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let addr = env("MUMBLE_BOT_MURMUR_ADDR");
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let address = ServerAddress::new(host, port.parse().expect("a port number"));
    let admin_name = env("MUMBLE_BOT_ADMIN_USER");

    let (mut su, _) = login(&address, "SuperUser", Some(env("MUMBLE_BOT_SUPERUSER_PASSWORD")), None).await;
    let mut ids = Vec::new();
    for name in ["Lobby", "Music"] {
        let create = proto::ChannelState {
            parent: Some(0),
            name: Some(name.to_owned()),
            ..Default::default()
        };
        su.send_raw(MessageType::ChannelState, &create).await.expect("send");
        let id = until(&mut su, |message| match message {
            Message::ChannelState(state) if state.name.as_deref() == Some(name) => state.channel_id,
            _ => None,
        })
        .await;
        println!("channel {name} = {id}");
        ids.push(id);
    }

    // The link of two channels: the server sends the link of a channel as a `ChannelState` of its own after the
    // tree. A ping round trip shows the server processed the change; a refusal arrives as `PermissionDenied`, which
    // `until` turns into a failure.
    let link = proto::ChannelState {
        channel_id: Some(ids[0]),
        links_add: vec![ids[1]],
        ..Default::default()
    };
    su.send_raw(MessageType::ChannelState, &link).await.expect("send");
    su.send_ping(1, &mumble_client::ping::PingStats::default())
        .await
        .expect("ping");
    until(&mut su, |message| matches!(message, Message::Ping(_)).then_some(())).await;
    println!("channels {} and {} are linked", ids[0], ids[1]);

    let identity = Identity::from_pem(ADMIN_IDENTITY).expect("fixture identity");
    let (mut admin, admin_session) = login(&address, &admin_name, None, Some(&identity)).await;
    let register = proto::UserState {
        session: Some(admin_session),
        user_id: Some(0),
        ..Default::default()
    };
    su.send_raw(MessageType::UserState, &register).await.expect("send");
    let user_id = until(&mut su, |message| match message {
        Message::UserState(state) if state.session == Some(admin_session) => state.user_id,
        _ => None,
    })
    .await;
    println!("registered {admin_name} as user {user_id}");

    let query = proto::Acl {
        channel_id: 0,
        query: Some(true),
        ..Default::default()
    };
    su.send_raw(MessageType::Acl, &query).await.expect("send");
    let mut acl = until(&mut su, |message| match message {
        Message::Acl(acl) if acl.channel_id == 0 => Some(acl.clone()),
        _ => None,
    })
    .await;
    println!("root ACL as the server sent it: {acl:#?}");
    let admin_group = acl
        .groups
        .iter_mut()
        .find(|group| group.name == "admin")
        .expect("the default admin group");
    admin_group.add.push(user_id);
    acl.query = Some(false);
    su.send_raw(MessageType::Acl, &acl).await.expect("send");
    // The server answers an ACL change with nothing; a ping round trip shows it was processed.
    su.send_ping(1, &mumble_client::ping::PingStats::default())
        .await
        .expect("ping");
    until(&mut su, |message| matches!(message, Message::Ping(_)).then_some(())).await;
    println!("{admin_name} is in the admin group");
    let _ = admin.shutdown().await;
    let _ = su.shutdown().await;
}
