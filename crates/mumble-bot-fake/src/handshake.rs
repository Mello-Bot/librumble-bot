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
//! The model of this file covers admission: the credentials (a registered name with its password, a registered
//! certificate, `SuperUser`), a server password, the user name, a name in use (the old connection of the same
//! address or certificate is kicked as a ghost, `Messages.cpp:268-277,362-370`), a full server, a required
//! certificate, the right to enter the root channel and the faults injected by the test. The `PermissionQuery` of
//! `userEnterChannel` comes before the own `UserState` (`Messages.cpp:471`, `Server.cpp:2152-2192`).

use mumble_client::handshake::{pack_version_v2, to_legacy_version};
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::tcp::reject::RejectType;
use mumble_client::tcp::{Frame, MessageType};

use crate::model::{UserRecord, valid_user_name};
use crate::perms::{Subject, perm};
use crate::script::Out;
use crate::users::{self, Ctx};
use crate::world::{Config, ConnId, Control, Fault, Phase, Shared, State};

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

/// What `Server::authenticate` makes of the credentials (`Server.cpp:2680-2857`).
enum Identity {
    /// Nobody registered matches (`UNKNOWN_USER`, -2).
    Unknown,
    /// A registered user matches the name or certificate but the proof is wrong (`AUTHENTICATION_FAILED`, -1).
    Failed,
    /// A registered user, with the name as registered.
    Registered { id: u32, name: String },
}

/// `Server::authenticate` for the built-in database: password for a registered name, else certificate.
///
/// The name is matched ignoring case, as `Server::msgAuthenticate` compares names (`qsName.toLower()`); the lookup
/// of `registeredUserNameToID` is in the database layer, which is not among the fetched sources. E-mail based
/// authentication needs a certificate signed by a trusted authority and is not modelled.
fn identify(state: &State, name: &str, password: &str, certificate: Option<&str>) -> Identity {
    let lowered = name.to_lowercase();
    let reserved = state.registered.values().find(|row| row.name.to_lowercase() == lowered);
    let mut found = None;
    if let Some(row) = reserved {
        match &row.password {
            Some(stored) if !stored.is_empty() => {
                if stored == password {
                    found = Some(row);
                } else {
                    return Identity::Failed;
                }
            }
            // A password sent for an account without one fails, so a server password cannot be used to take a
            // registered name (`:2776-2780`); `SuperUser` has to use its password (`:2781-2784`).
            _ if !password.is_empty() || row.id == 0 => return Identity::Failed,
            _ => {}
        }
    }
    if found.is_none() {
        let Some(hash) = certificate else {
            return if reserved.is_some() {
                Identity::Failed
            } else {
                Identity::Unknown
            };
        };
        found = state
            .registered
            .values()
            .find(|row| row.certificate.as_deref() == Some(hash));
    }
    match found {
        Some(row) => Identity::Registered {
            id: row.id,
            name: row.name.clone(),
        },
        None if reserved.is_some() => Identity::Failed,
        None => Identity::Unknown,
    }
}

/// Decides on an `Authenticate`; on admission it registers the user and announces it to the other connections.
///
/// The checks are those of `Server::msgAuthenticate` (`Messages.cpp:171-340`), in its order, where a later
/// failure replaces the reason of an earlier one: identity (invalid name, wrong credentials, wrong server
/// password), a name in use, a full server, a missing certificate, then the right to enter the root channel.
#[expect(
    clippy::too_many_lines,
    reason = "the function follows msgAuthenticate step by step so that each check can be compared with its source"
)]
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

    let mut name = auth.username.as_deref().unwrap_or_default().trim().to_owned();
    let password = auth.password.as_deref().unwrap_or_default();
    let (address, certificate) = state
        .conns
        .get(&id)
        .map(|entry| (entry.address.clone(), entry.certificate.clone()))
        .unwrap_or_default();

    let identity = identify(&state, &name, password, certificate.as_deref());
    let mut failure: Option<(RejectType, String)> = None;
    let user_id = match &identity {
        Identity::Registered { id, .. } => Some(*id),
        Identity::Unknown | Identity::Failed => None,
    };
    let server_password = state.config.server_password.clone().filter(|pw| !pw.is_empty());
    match &identity {
        Identity::Unknown if !valid_user_name(&name) => {
            failure = Some((RejectType::InvalidUsername, "Invalid username".to_owned()));
        }
        Identity::Failed => {
            failure = Some((
                RejectType::WrongUserPw,
                "Wrong certificate or password for existing user".to_owned(),
            ));
        }
        Identity::Unknown if server_password.as_deref().is_some_and(|pw| pw != password) => {
            failure = Some((RejectType::WrongServerPw, "Invalid server password".to_owned()));
        }
        Identity::Unknown | Identity::Registered { .. } => {}
    }
    if let Identity::Registered { name: registered, .. } = &identity {
        name.clone_from(registered);
    }

    // Another user with the same registered id or name: a ghost, kicked below. An unregistered newcomer may
    // reuse a name only from the same address or with the same certificate (`Messages.cpp:268-277`).
    let lowered = name.to_lowercase();
    let old = state
        .users
        .iter()
        .find(|(_, user)| (user_id.is_some() && user.user_id == user_id) || user.name.to_lowercase() == lowered)
        .map(|(session, user)| (*session, user.conn, user.certificate.clone()));
    if failure.is_none()
        && user_id.is_none()
        && let Some((_, old_conn, old_certificate)) = &old
    {
        let same_address = old_conn
            .and_then(|conn| state.conns.get(&conn))
            .is_some_and(|entry| entry.address == address);
        let same_certificate = certificate.is_some() && certificate == *old_certificate;
        if !same_address && !same_certificate {
            failure = Some((RejectType::UsernameInUse, "Username already in use".to_owned()));
        }
    }
    let max_users = state.config.max_users;
    if user_id != Some(0) && state.users.len() >= max_users as usize {
        failure = Some((
            RejectType::ServerFull,
            format!("Server is full (max {max_users} users)"),
        ));
    }
    if user_id != Some(0) && certificate.is_none() && state.config.certificate_required {
        failure = Some((
            RejectType::NoCertificate,
            "A certificate is required to connect to this server".to_owned(),
        ));
    }

    let session = state.next_session;
    let subject = Subject {
        session,
        name: name.clone(),
        user_id,
        certificate: certificate.clone(),
    };
    if failure.is_none() {
        // The root channel is the last place a user can be put (`Messages.cpp:316-333`).
        if !state.subject_has_permission(&subject, 0, perm::ENTER) {
            failure = Some((
                RejectType::None,
                "You do not have permission to enter this server".to_owned(),
            ));
        } else if root_is_full(&state, &subject) {
            failure = Some((RejectType::ServerFull, "Server channels are full".to_owned()));
        }
    }
    if let Some((kind, reason)) = failure {
        return reject(kind, reason);
    }

    if let Some((old_session, old_conn, _)) = old {
        kick_ghost(&mut state, old_session, old_conn, id);
    }

    state.next_session += 1;
    let mut record = UserRecord::new(name.clone(), 0, Some(id));
    record.user_id = user_id;
    record.certificate = certificate;
    if let Some(row) = user_id.and_then(|id| state.registered.get(&id)) {
        // `loadComment` for every registered user, `loadTexture` for ids above 0 (`Server.cpp:2895-2970`).
        let (comment, texture) = (row.comment.clone(), row.texture.clone());
        record.set_comment(&comment);
        if row.id > 0 {
            record.set_texture(&texture);
        }
    }
    state.users.insert(session, record);
    if let Some(entry) = state.conns.get_mut(&id) {
        entry.session = Some(session);
        entry.phase = Phase::Live;
    }

    // `userEnterChannel(uSource, root, mpus)`: the suppress flag and the permission the client is told about
    // come before the own `UserState`.
    let mut own = proto::UserState::default();
    let mut ctx = Ctx::default();
    users::entered(&mut state, &mut ctx, session, None, 0, &mut own);
    let permission_queries = ctx.take_for(session);
    fill_state(&state, session, &mut own, true);
    // The own state goes to everybody authenticated, the new user included once it is Live.
    state.broadcast(&Message::UserState(own.clone()), Some(id));
    let burst = burst(&state, session, &subject, permission_queries, own);
    Verdict::Admit { burst }
}

/// Whether the root channel cannot take the user (`isChannelFull`, `Server.cpp:2559-2570`, for a user that is not
/// in the world yet).
fn root_is_full(state: &State, subject: &Subject) -> bool {
    if state.subject_has_permission(subject, 0, perm::WRITE) {
        return false;
    }
    let Some(root) = state.channels.get(&0) else {
        return false;
    };
    let present = state.users.values().filter(|user| user.channel_id == 0).count();
    root.max_users != 0 && present >= usize::try_from(root.max_users).unwrap_or(usize::MAX)
}

/// Fills the `UserState` the handshake sends for a user. The own state always names its channel; the others'
/// only when it is not the root, and they carry the flags that are set (`Messages.cpp:468-510`, `:512-566`).
fn fill_state(state: &State, session: u32, message: &mut proto::UserState, own: bool) {
    let Some(user) = state.users.get(&session) else {
        return;
    };
    message.session = Some(session);
    message.name = Some(user.name.clone());
    message.user_id = user.user_id;
    if let Some(hash) = &user.texture_hash {
        message.texture_hash = Some(hash.clone());
    } else if !user.texture.is_empty() {
        message.texture = Some(user.texture.clone());
    }
    if let Some(hash) = &user.comment_hash {
        message.comment_hash = Some(hash.clone());
    } else if !user.comment.is_empty() {
        message.comment = Some(user.comment.clone());
    }
    message.hash.clone_from(&user.certificate);
    if own || user.channel_id != 0 {
        message.channel_id = Some(user.channel_id);
    }
    if !own {
        if user.deaf {
            message.deaf = Some(true);
        } else if user.mute {
            message.mute = Some(true);
        }
        if user.suppress {
            message.suppress = Some(true);
        }
        if user.priority_speaker {
            message.priority_speaker = Some(true);
        }
        if user.recording {
            message.recording = Some(true);
        }
        if user.self_deaf {
            message.self_deaf = Some(true);
        } else if user.self_mute {
            message.self_mute = Some(true);
        }
    }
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

/// The `ChannelState` of a channel whose name is not valid UTF-8, as raw bytes: id, parent and the name verbatim.
/// `None` for a channel without such a name, or one that was renamed since.
fn raw_channel_state(channel_id: u32, channel: &crate::model::ChannelRecord) -> Option<Message> {
    fn varint(mut value: u32, out: &mut Vec<u8>) {
        while value >= 0x80 {
            out.push(u8::try_from(value & 0x7f).unwrap_or(0) | 0x80);
            value >>= 7;
        }
        out.push(u8::try_from(value).unwrap_or(0));
    }
    let raw = channel
        .raw_name
        .as_ref()
        .filter(|raw| String::from_utf8_lossy(raw) == channel.name)?;
    let mut payload = vec![0x08];
    varint(channel_id, &mut payload);
    if let Some(parent) = channel.parent {
        payload.push(0x10);
        varint(parent, &mut payload);
    }
    payload.push(0x1a);
    varint(u32::try_from(raw.len()).ok()?, &mut payload);
    payload.extend_from_slice(raw);
    Some(Message::Other(Frame {
        type_id: MessageType::ChannelState.into(),
        payload: payload.into(),
    }))
}

/// The messages a new user gets, `CryptSetup` to `ServerConfig`. `permission_queries` are the `PermissionQuery`s
/// of `userEnterChannel`, which come right before the own `UserState`.
fn burst(
    state: &State,
    session: u32,
    subject: &Subject,
    permission_queries: Vec<Message>,
    own: proto::UserState,
) -> Vec<Message> {
    let config = &state.config;
    let mut out = Vec::new();

    // Valid but fixed key material: reproducible runs, and the fake never decrypts UDP.
    let bytes = |seed: u8| {
        (0..16u8)
            .map(|i| seed.wrapping_add(i.wrapping_mul(7)))
            .collect::<Vec<u8>>()
    };
    let seed = u8::try_from(session & 0xff).unwrap_or(0);
    out.push(Message::CryptSetup(
        proto::CryptSetup {
            key: Some(bytes(seed)),
            client_nonce: Some(bytes(seed.wrapping_add(1))),
            server_nonce: Some(bytes(seed.wrapping_add(2))),
        }
        .into(),
    ));
    out.push(Message::CodecVersion(proto::CodecVersion {
        alpha: CODEC_ALPHA,
        beta: 0,
        prefer_alpha: true,
        opus: Some(true),
    }));

    // Breadth first from the root, children in id order (`Messages.cpp:405-440`).
    let mut order = Vec::new();
    let mut queue = std::collections::VecDeque::from([0u32]);
    while let Some(channel_id) = queue.pop_front() {
        let Some(channel) = state.channels.get(&channel_id) else {
            continue;
        };
        order.push(channel_id);
        let mut message = proto::ChannelState {
            channel_id: Some(channel_id),
            parent: channel.parent,
            name: Some(channel.name.clone()),
            position: Some(channel.position),
            max_users: Some(channel.max_users),
            is_enter_restricted: Some(false),
            can_enter: Some(state.subject_has_permission(subject, channel_id, perm::ENTER)),
            ..Default::default()
        };
        if let Some(hash) = &channel.description_hash {
            message.description_hash = Some(hash.clone());
        } else if !channel.description.is_empty() {
            message.description = Some(channel.description.clone());
        }
        match raw_channel_state(channel_id, channel) {
            Some(raw) => out.push(raw),
            None => out.push(Message::ChannelState(message)),
        }
        queue.extend(
            state
                .channels
                .iter()
                .filter(|(_, c)| c.parent == Some(channel_id))
                .map(|(id, _)| *id),
        );
    }
    // The links follow the whole tree (`:446-461`).
    for channel_id in order {
        if let Some(channel) = state.channels.get(&channel_id).filter(|c| !c.links.is_empty()) {
            out.push(Message::ChannelState(proto::ChannelState {
                channel_id: Some(channel_id),
                links: channel.links.iter().copied().collect(),
                ..Default::default()
            }));
        }
    }

    out.extend(permission_queries);
    out.push(Message::UserState(own));
    for other in state.users.keys().filter(|other| **other != session) {
        let mut message = proto::UserState::default();
        fill_state(state, *other, &mut message, false);
        out.push(Message::UserState(message));
    }

    let permissions = if subject.user_id == Some(0) {
        u64::from(perm::ALL)
    } else {
        config
            .sync_permissions
            .unwrap_or_else(|| u64::from(state.effective_permissions(subject, 0)))
    };
    out.push(Message::ServerSync(proto::ServerSync {
        session: Some(session),
        max_bandwidth: Some(config.max_bandwidth),
        welcome_text: (!config.welcome_text.is_empty()).then(|| config.welcome_text.clone()),
        permissions: Some(permissions),
    }));
    out.push(Message::ServerConfig(proto::ServerConfig {
        max_bandwidth: None,
        welcome_text: None,
        allow_html: Some(config.allow_html),
        message_length: Some(config.message_length),
        image_message_length: Some(config.image_message_length),
        max_users: Some(config.max_users),
        recording_allowed: Some(config.allow_recording),
    }));
    out
}
