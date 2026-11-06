//! The server side of the Mumble handshake.
//!
//! Murmur sends its `Version` as soon as the connection is up (`Server::encrypted`, `Server.cpp:1556-1566`) and
//! then waits for the client's `Version` and `Authenticate`. A client that passes the checks of
//! `Server::msgAuthenticate` (`Messages.cpp:171-340`) gets, in this order (`:379-630`): `CryptSetup`,
//! `CodecVersion`, the channel tree (breadth first), its own `UserState` (also broadcast to every other
//! authenticated user), the `UserState`s of the others, `ServerSync` and `ServerConfig`. A failed check is a
//! `Reject` followed by the end of the connection. Messages other than `Version` and `Authenticate` are dropped
//! until the client is authenticated (`MSG_SETUP`, `Messages.cpp:42-52`).
//!
//! The model of this file covers admission only: a server password, the user name, a name in use (the old
//! connection of the same address is kicked as a ghost, `Messages.cpp:262-277,347-355`), a full server and the
//! faults injected by the test. Registered users, certificates and the `SuperUser` account belong to the
//! permission model.

use mumble_client::handshake::{pack_version_v2, to_legacy_version};
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::tcp::reject::RejectType;

use crate::script::Out;
use crate::world::{Config, ConnId, Control, Fault, Phase, Shared, State, UserRecord};

/// The reason the old connection of a ghost reads in its `UserRemove` (`Messages.cpp:350`).
const GHOST_REASON: &str = "You connected to the server from another device";

/// The `CodecVersion.alpha` Murmur reports for a server without CELT versions of its own (`0x8000000b`).
const CODEC_ALPHA: i32 = i32::from_ne_bytes(0x8000_000b_u32.to_ne_bytes());

/// What the server decides when a client sends `Authenticate`.
#[derive(Debug)]
pub(crate) enum Verdict {
    /// Answer nothing, ever.
    Hang,
    /// Answer with this `Reject` and close.
    Reject(proto::Reject),
    /// Write `burst` (ending with `ServerSync` and `ServerConfig`); the user is registered and announced.
    Admit { burst: Vec<Message> },
}

/// The `Version` message the server opens the connection with.
pub(crate) fn version_message(config: &Config) -> Message {
    let (major, minor, patch) = config.version;
    let version_v2 = pack_version_v2(major, minor, patch);
    Message::Version(proto::Version {
        version_v1: Some(to_legacy_version(version_v2)),
        version_v2: Some(version_v2),
        release: Some(config.release.clone()),
        os: Some("Linux".to_owned()),
        os_version: Some("fake".to_owned()),
    })
}

/// Remembers what a client said in its `Version`.
pub(crate) fn note_version(shared: &Shared, id: ConnId, version: &proto::Version) {
    if let Some(entry) = shared.lock().conns.get_mut(&id) {
        entry.hello.release.clone_from(&version.release);
        entry.hello.version_v2 = version.version_v2.or_else(|| version.version_v1.map(legacy_to_v2));
    }
}

fn legacy_to_v2(version_v1: u32) -> u64 {
    pack_version_v2(
        (version_v1 >> 16) as u16,
        ((version_v1 >> 8) & 0xff) as u16,
        (version_v1 & 0xff) as u16,
    )
}

fn reject(kind: RejectType, reason: impl Into<String>) -> Verdict {
    Verdict::Reject(proto::Reject {
        r#type: Some(kind as i32),
        reason: Some(reason.into()),
    })
}

/// Decides on an `Authenticate`; on admission it registers the user and announces it to the other connections.
pub(crate) fn authenticate(shared: &Shared, id: ConnId, auth: &proto::Authenticate) -> Verdict {
    let mut state = shared.lock();
    if let Some(entry) = state.conns.get_mut(&id) {
        entry.hello.username.clone_from(&auth.username);
        entry.hello.client_type = auth.client_type;
        entry.hello.opus = auth.opus.unwrap_or(false);
        entry.hello.token_count = auth.tokens.len();
    }
    match state.faults.pop_front() {
        Some(Fault::Hang) => return Verdict::Hang,
        Some(Fault::Reject(rejection)) => return Verdict::Reject(rejection),
        None => {}
    }

    let name = auth.username.as_deref().unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        return reject(RejectType::InvalidUsername, "Invalid username");
    }
    if let Some(password) = &state.config.server_password
        && auth.password.as_deref().unwrap_or_default() != password
    {
        return reject(RejectType::WrongServerPw, "Invalid server password");
    }

    let address = state
        .conns
        .get(&id)
        .map(|entry| entry.address.clone())
        .unwrap_or_default();
    let lowered = name.to_lowercase();
    let old = state
        .users
        .iter()
        .find(|(_, user)| user.name.to_lowercase() == lowered)
        .map(|(s, u)| (*s, u.conn));
    if let Some((_, old_conn)) = old {
        let same_address = old_conn
            .and_then(|conn| state.conns.get(&conn))
            .is_some_and(|entry| entry.address == address);
        if !same_address {
            return reject(RejectType::UsernameInUse, "Username already in use");
        }
    }
    let max_users = state.config.max_users;
    if state.users.len() >= max_users as usize {
        return reject(
            RejectType::ServerFull,
            format!("Server is full (max {max_users} users)"),
        );
    }

    if let Some((old_session, old_conn)) = old {
        kick_ghost(&mut state, old_session, old_conn, id);
    }

    let session = state.next_session;
    state.next_session += 1;
    state.users.insert(
        session,
        UserRecord {
            name: name.clone(),
            channel_id: 0,
            conn: Some(id),
        },
    );
    let own = proto::UserState {
        session: Some(session),
        name: Some(name),
        channel_id: Some(0),
        ..Default::default()
    };
    // The own state goes to everybody authenticated, the new user included once it is Live.
    if let Some(entry) = state.conns.get_mut(&id) {
        entry.session = Some(session);
        entry.phase = Phase::Live;
    }
    state.broadcast(&Message::UserState(own), Some(id));
    let burst = burst(&state, session);
    Verdict::Admit { burst }
}

/// Disconnects the old user of a name that is reused from the same address.
fn kick_ghost(state: &mut State, old_session: u32, old_conn: Option<ConnId>, new_conn: ConnId) {
    state.users.remove(&old_session);
    let removal = Message::UserRemove(proto::UserRemove {
        session: old_session,
        reason: Some(GHOST_REASON.to_owned()),
        ..Default::default()
    });
    if let Some(entry) = old_conn.and_then(|conn| state.conns.get_mut(&conn)) {
        entry.session = None;
        entry.phase = Phase::Closed;
        let _ = entry.control.send(Control::Send(Out::message(removal)));
        let _ = entry.control.send(Control::Drop);
    }
    let announced = Message::UserRemove(proto::UserRemove {
        session: old_session,
        ..Default::default()
    });
    state.broadcast(&announced, Some(new_conn));
}

/// The messages a new user gets, `CryptSetup` to `ServerConfig`.
fn burst(state: &State, session: u32) -> Vec<Message> {
    let config = &state.config;
    let mut out = Vec::new();

    // Valid but fixed key material: reproducible runs, and the fake never decrypts UDP.
    let bytes = |seed: u8| {
        (0..16u8)
            .map(|i| seed.wrapping_add(i.wrapping_mul(7)))
            .collect::<Vec<u8>>()
    };
    let seed = u8::try_from(session & 0xff).unwrap_or(0);
    out.push(Message::CryptSetup(proto::CryptSetup {
        key: Some(bytes(seed)),
        client_nonce: Some(bytes(seed.wrapping_add(1))),
        server_nonce: Some(bytes(seed.wrapping_add(2))),
    }));
    out.push(Message::CodecVersion(proto::CodecVersion {
        alpha: CODEC_ALPHA,
        beta: 0,
        prefer_alpha: true,
        opus: Some(true),
    }));

    // Breadth first from the root, children in id order (`Messages.cpp:405-440`).
    let mut queue = std::collections::VecDeque::from([0u32]);
    while let Some(channel_id) = queue.pop_front() {
        let Some(channel) = state.channels.get(&channel_id) else {
            continue;
        };
        out.push(Message::ChannelState(proto::ChannelState {
            channel_id: Some(channel_id),
            parent: channel.parent,
            name: Some(channel.name.clone()),
            position: Some(0),
            max_users: Some(0),
            is_enter_restricted: Some(false),
            can_enter: Some(true),
            ..Default::default()
        }));
        queue.extend(
            state
                .channels
                .iter()
                .filter(|(_, c)| c.parent == Some(channel_id))
                .map(|(id, _)| *id),
        );
    }

    if let Some(own) = state.users.get(&session) {
        out.push(Message::UserState(proto::UserState {
            session: Some(session),
            name: Some(own.name.clone()),
            channel_id: Some(own.channel_id),
            ..Default::default()
        }));
    }
    for (other, user) in state.users.iter().filter(|(other, _)| **other != session) {
        out.push(Message::UserState(proto::UserState {
            session: Some(*other),
            name: Some(user.name.clone()),
            channel_id: (user.channel_id != 0).then_some(user.channel_id),
            ..Default::default()
        }));
    }

    out.push(Message::ServerSync(proto::ServerSync {
        session: Some(session),
        max_bandwidth: Some(config.max_bandwidth),
        welcome_text: (!config.welcome_text.is_empty()).then(|| config.welcome_text.clone()),
        permissions: Some(config.sync_permissions),
    }));
    out.push(Message::ServerConfig(proto::ServerConfig {
        max_bandwidth: None,
        welcome_text: None,
        allow_html: Some(config.allow_html),
        message_length: Some(config.message_length),
        image_message_length: Some(config.image_message_length),
        max_users: Some(config.max_users),
        recording_allowed: Some(true),
    }));
    out
}

/// Removes a closed connection's user and tells the others (`Server::connectionClosed` sends a `UserRemove`
/// without actor or reason).
pub(crate) fn depart(shared: &Shared, id: ConnId) {
    let mut state = shared.lock();
    let Some(entry) = state.conns.get_mut(&id) else { return };
    entry.phase = Phase::Closed;
    if let Some(session) = entry.session.take() {
        state.users.remove(&session);
        let removal = Message::UserRemove(proto::UserRemove {
            session,
            ..Default::default()
        });
        state.broadcast(&removal, Some(id));
    }
}
