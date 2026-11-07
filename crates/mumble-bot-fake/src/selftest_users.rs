//! Self-tests of the permission model, the user messages and the controls of the fake, driven by raw librumble
//! connections. Each test names the upstream path whose behaviour it pins (`mumble@08ac9b7:src/murmur/`).
//!
//! Users are `admin` (session 1), `bob` (2) and `carol` (3) unless a test says otherwise; `show` renders messages
//! with those names. A window is what the server writes between a command and the pong of the `Ping` that follows
//! it, as the bot's barrier sees it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use mumble_client::connection::Event;
use mumble_client::handshake::{Credentials, HandshakeError};
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::tcp::permission_denied::DenyType;
use mumble_client::mumble_proto::tcp::reject::RejectType;
use mumble_client::ping::PingStats;
use mumble_client::tcp::MessageType;
use tokio::time::sleep;

use crate::selftest::{Client, info, login, next};
use crate::{
    ActError, ConnId, FakeServer, FakeServerBuilder, Names, PermissionPolicy, Registration, perm, render_message,
};

// ---- helpers ----------------------------------------------------------------------------------------------

static TIMESTAMP: AtomicU64 = AtomicU64::new(1);

pub(crate) struct Peer {
    pub(crate) id: ConnId,
    pub(crate) client: Client,
    pub(crate) session: u32,
}

pub(crate) async fn join(server: &FakeServer, name: &str) -> Peer {
    let (id, client, outcome) = login(server, name).await;
    Peer {
        id,
        client,
        session: outcome.session,
    }
}

/// Joins `names` in order and lets everybody read what the others' arrivals caused.
pub(crate) async fn join_all(server: &FakeServer, names: &[&str]) -> Vec<Peer> {
    let mut peers = Vec::new();
    for name in names {
        peers.push(join(server, name).await);
    }
    for peer in &mut peers {
        window(peer).await;
    }
    peers
}

/// Sends a `Ping` and returns everything that arrives before its pong.
pub(crate) async fn window(peer: &mut Peer) -> Vec<Message> {
    let timestamp = TIMESTAMP.fetch_add(1, Ordering::Relaxed);
    peer.client.send_ping(timestamp, &PingStats::default()).await.unwrap();
    let mut out = Vec::new();
    loop {
        let message = next(&mut peer.client).await;
        if matches!(&message, Message::Ping(p) if p.timestamp == Some(timestamp)) {
            return out;
        }
        out.push(message);
    }
}

/// Sends `message` and returns the window it opens.
pub(crate) async fn command(peer: &mut Peer, message: proto::UserState) -> Vec<Message> {
    peer.client.send_raw(MessageType::UserState, &message).await.unwrap();
    window(peer).await
}

async fn kick(peer: &mut Peer, remove: proto::UserRemove) -> Vec<Message> {
    peer.client.send_raw(MessageType::UserRemove, &remove).await.unwrap();
    window(peer).await
}

fn names() -> Names {
    Names::new()
        .session(1, "admin")
        .session(2, "bob")
        .session(3, "carol")
        .channel(0, "root")
        .channel(1, "lobby")
        .channel(2, "deep")
        .channel(5, "temp")
}

fn show(messages: &[Message]) -> Vec<String> {
    let names = names();
    messages.iter().map(|m| render_message(m, &names)).collect()
}

/// `admin` holds every permission, everybody else the default ones.
pub(crate) fn admin_policy() -> PermissionPolicy {
    PermissionPolicy::new(|subject, _, bit| subject.name == "admin" || perm::DEFAULT_GRANT & bit != 0)
}

pub(crate) fn admin_server() -> FakeServerBuilder {
    FakeServer::builder()
        .channel(1, 0, "lobby")
        .channel(2, 1, "deep")
        .permission_policy(admin_policy())
}

fn state(session: u32) -> proto::UserState {
    proto::UserState {
        session: Some(session),
        ..Default::default()
    }
}

fn own_state() -> proto::UserState {
    proto::UserState::default()
}

pub(crate) fn denial(message: &Message) -> &proto::PermissionDenied {
    match message {
        Message::PermissionDenied(denial) => denial,
        other => panic!("expected a denial, got {other:?}"),
    }
}

pub(crate) fn user(server: &FakeServer, session: u32) -> crate::UserInfo {
    server.users().into_iter().find(|u| u.session == session).unwrap()
}

fn registered(server: &FakeServer, id: u32) -> crate::RegisteredInfo {
    server.registered_users().into_iter().find(|row| row.id == id).unwrap()
}

pub(crate) async fn login_as(
    server: &FakeServer,
    certificate: Option<&str>,
    name: &str,
    password: Option<&str>,
) -> Result<(ConnId, Client, mumble_client::handshake::HandshakeOutcome), HandshakeError> {
    let (id, stream) = match certificate {
        Some(hash) => server.connect_with_certificate(hash),
        None => server.connect(),
    };
    let credentials = Credentials {
        username: name.into(),
        password: password.map(Into::into),
        tokens: vec![],
    };
    let (mut client, outcome) =
        mumble_client::connection::Connection::from_stream(stream, &info(), &credentials).await?;
    // `ServerConfig` follows `ServerSync`, so it is the first event after the handshake.
    assert!(matches!(next(&mut client).await, Message::ServerConfig(_)));
    Ok((id, client, outcome))
}

fn reject_type(result: &Result<(ConnId, Client, mumble_client::handshake::HandshakeOutcome), HandshakeError>) -> i32 {
    match result {
        Err(HandshakeError::Rejected(reject)) => reject.r#type.unwrap(),
        Err(other) => panic!("expected a rejection, got {other:?}"),
        Ok(_) => panic!("expected a rejection, the login succeeded"),
    }
}

// ---- credentials: SuperUser, registered users, certificates ------------------------------------------------

#[tokio::test(start_paused = true)]
async fn superuser_gets_every_permission_and_no_permission_query() {
    // `Messages.cpp:581-583` reports `ChanACL::All`; `Server::sendClientPermission` skips id 0 (`Server.cpp:2207`).
    let server = FakeServer::builder().superuser_password("secret").build();
    let (id, _client, outcome) = login_as(&server, None, "SuperUser", Some("secret")).await.unwrap();
    assert_eq!(outcome.permissions, Some(u64::from(perm::ALL)));
    assert_eq!(user(&server, outcome.session).user_id, Some(0));
    assert!(
        !crate::selftest::lines(&server, id)
            .iter()
            .any(|line| line.starts_with("PermissionQuery"))
    );
    assert_eq!(outcome.user_states[0].user_id, Some(0));
}

#[tokio::test(start_paused = true)]
async fn superuser_needs_its_password() {
    // `Server::authenticate` fails a password sent for an account without one and forces `SuperUser` to use its
    // own (`Server.cpp:2776-2784`).
    let without = FakeServer::new();
    assert_eq!(
        reject_type(&login_as(&without, None, "SuperUser", None).await),
        RejectType::WrongUserPw as i32
    );
    assert_eq!(
        reject_type(&login_as(&without, None, "SuperUser", Some("anything")).await),
        RejectType::WrongUserPw as i32
    );
    let with = FakeServer::builder().superuser_password("secret").build();
    assert_eq!(
        reject_type(&login_as(&with, None, "superuser", Some("wrong")).await),
        RejectType::WrongUserPw as i32
    );
    assert_eq!(
        reject_type(&login_as(&with, None, "SuperUser", None).await),
        RejectType::WrongUserPw as i32
    );
    // The name is matched ignoring case and the registered spelling is used.
    let (_, _client, outcome) = login_as(&with, None, "superuser", Some("secret")).await.unwrap();
    assert_eq!(user(&with, outcome.session).name, "SuperUser");
}

#[tokio::test(start_paused = true)]
async fn registered_user_logs_in_by_password_and_cannot_be_impersonated() {
    let server = FakeServer::builder()
        .server_password("door")
        .register(Registration::new(1, "carol").password("pw"))
        .build();
    let (_, _client, outcome) = login_as(&server, None, "Carol", Some("pw")).await.unwrap();
    let carol = user(&server, outcome.session);
    assert_eq!((carol.user_id, carol.name.as_str()), (Some(1), "carol"));

    // Neither a wrong password, nor none, nor the server password gets the registered name.
    for password in [Some("nope"), None, Some("door")] {
        assert_eq!(
            reject_type(&login_as(&server, None, "carol", password).await),
            RejectType::WrongUserPw as i32,
            "{password:?}"
        );
    }
    // The server password is only asked of unregistered names.
    assert_eq!(
        reject_type(&login_as(&server, None, "mallory", Some("wrong")).await),
        RejectType::WrongServerPw as i32
    );
    assert!(login_as(&server, None, "mallory", Some("door")).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn certificate_authentication_finds_the_registered_user() {
    let server = FakeServer::builder()
        .register(Registration::new(2, "Dave").certificate("AB12"))
        .build();
    // The certificate identifies the user whatever name it sends, and the registered name is used.
    let (_, _client, outcome) = login_as(&server, Some("ab12"), "whoever", None).await.unwrap();
    let dave = user(&server, outcome.session);
    assert_eq!(
        (dave.user_id, dave.name.as_str(), dave.certificate.as_deref()),
        (Some(2), "Dave", Some("ab12"))
    );
    assert_eq!(
        outcome.user_states[0].hash.as_deref(),
        Some("ab12"),
        "the own state carries the hash"
    );

    // The reserved name without the certificate is refused (`usedReservedName`, `Server.cpp:2792`, `:2826`)...
    let other = FakeServer::builder()
        .register(Registration::new(2, "Dave").certificate("ab12"))
        .build();
    assert_eq!(
        reject_type(&login_as(&other, Some("ffff"), "Dave", None).await),
        RejectType::WrongUserPw as i32
    );
    assert_eq!(
        reject_type(&login_as(&other, None, "Dave", None).await),
        RejectType::WrongUserPw as i32
    );
    // ...while an unknown certificate under a free name is an unregistered user.
    let (_, _client, outcome) = login_as(&other, Some("ffff"), "erin", None).await.unwrap();
    let erin = user(&other, outcome.session);
    assert_eq!((erin.user_id, erin.certificate.as_deref()), (None, Some("ffff")));
}

#[tokio::test(start_paused = true)]
async fn an_unregistered_name_is_reused_only_from_the_same_address_or_certificate() {
    // `Messages.cpp:268-277`.
    let server = FakeServer::new();
    let (_, mut first, _) = {
        let (id, stream) = server.connect_from_with_certificate("host-a", "c1");
        let credentials = crate::selftest::credentials("alice");
        let (mut client, outcome) = mumble_client::connection::Connection::from_stream(stream, &info(), &credentials)
            .await
            .unwrap();
        assert!(matches!(next(&mut client).await, Message::ServerConfig(_)));
        (id, client, outcome)
    };

    let attempt = |address: &'static str, certificate: Option<&'static str>| {
        let server = server.clone();
        async move {
            let (id, stream) = match certificate {
                Some(hash) => server.connect_from_with_certificate(address, hash),
                None => server.connect_from(address),
            };
            let credentials = crate::selftest::credentials("alice");
            let result = mumble_client::connection::Connection::from_stream(stream, &info(), &credentials).await;
            (id, result)
        }
    };
    let (_, other_host) = attempt("host-b", None).await;
    assert!(
        matches!(other_host, Err(HandshakeError::Rejected(r)) if r.r#type == Some(RejectType::UsernameInUse as i32))
    );
    let (_, other_certificate) = attempt("host-b", Some("c2")).await;
    assert!(matches!(
        other_certificate,
        Err(HandshakeError::Rejected(r)) if r.r#type == Some(RejectType::UsernameInUse as i32)
    ));

    // The same certificate from another host takes the name over: the old connection is the ghost.
    let (_, takeover) = attempt("host-b", Some("c1")).await;
    assert!(takeover.is_ok());
    match next(&mut first).await {
        Message::UserRemove(remove) => assert_eq!(
            remove.reason.as_deref(),
            Some("You connected to the server from another device")
        ),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_registered_user_logging_in_again_kicks_the_old_session_from_any_address() {
    let server = FakeServer::builder()
        .register(Registration::new(1, "carol").password("pw"))
        .build();
    let (_, mut old, _) = login_as(&server, None, "carol", Some("pw")).await.unwrap();
    let (id, stream) = server.connect_from("elsewhere");
    let credentials = Credentials {
        username: "carol".into(),
        password: Some("pw".into()),
        tokens: vec![],
    };
    let result = mumble_client::connection::Connection::from_stream(stream, &info(), &credentials).await;
    assert!(result.is_ok());
    assert!(matches!(next(&mut old).await, Message::UserRemove(_)));
    assert!(matches!(old.next_event().await.unwrap(), Event::Closed));
    assert_eq!(server.users().len(), 1);
    assert!(server.session_of(id).is_some());
}

#[tokio::test(start_paused = true)]
async fn the_reason_of_a_later_check_replaces_an_earlier_one() {
    // `Messages.cpp:268-290` assigns `reason` and `rtType` in sequence: a full server wins over a wrong server
    // password, and a missing certificate over both.
    let server = FakeServer::builder()
        .server_password("pw")
        .max_users(1)
        .user(7, "taken", 0)
        .build();
    let result = login_as(&server, None, "alice", Some("wrong")).await;
    assert_eq!(reject_type(&result), RejectType::ServerFull as i32);

    let strict = FakeServer::builder()
        .server_password("pw")
        .max_users(1)
        .user(7, "taken", 0)
        .certificate_required(true)
        .build();
    let result = login_as(&strict, None, "alice", Some("wrong")).await;
    assert_eq!(reject_type(&result), RejectType::NoCertificate as i32);
}

#[tokio::test(start_paused = true)]
async fn superuser_is_exempt_from_a_full_server_and_from_the_certificate_rule() {
    // `(id != 0) &&` guards both checks (`Messages.cpp:278-287`).
    let server = FakeServer::builder()
        .superuser_password("secret")
        .max_users(1)
        .user(7, "taken", 0)
        .certificate_required(true)
        .build();
    assert!(login_as(&server, None, "SuperUser", Some("secret")).await.is_ok());
    assert_eq!(
        reject_type(&login_as(&server, None, "alice", None).await),
        RejectType::NoCertificate as i32
    );
}

#[tokio::test(start_paused = true)]
async fn a_user_who_may_not_enter_the_root_is_rejected_without_a_type() {
    // `Messages.cpp:316-333`.
    let server = FakeServer::builder()
        .permission_policy(PermissionPolicy::new(|subject, _, bit| {
            subject.name != "mallory" && perm::DEFAULT_GRANT & bit != 0
        }))
        .build();
    match login_as(&server, None, "mallory", None).await {
        Err(HandshakeError::Rejected(reject)) => {
            assert_eq!(reject.r#type, Some(RejectType::None as i32));
            assert_eq!(
                reject.reason.as_deref(),
                Some("You do not have permission to enter this server")
            );
        }
        other => panic!("expected a rejection, got {:?}", other.map(|_| ())),
    }
    assert!(login_as(&server, None, "alice", None).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn the_sync_permissions_and_can_enter_follow_the_policy() {
    let server = FakeServer::builder()
        .channel(1, 0, "closed")
        .permission_policy(PermissionPolicy::new(|_, channel, bit| {
            let grant = perm::DEFAULT_GRANT | perm::MOVE;
            (channel != 1 || bit != perm::ENTER) && grant & bit != 0
        }))
        .build();
    let (_, _client, outcome) = login_as(&server, None, "alice", None).await.unwrap();
    assert_eq!(
        outcome.permissions,
        Some(u64::from(perm::DEFAULT_GRANT | perm::MOVE | perm::CACHED))
    );
    let closed = outcome.channel_states.iter().find(|c| c.channel_id == Some(1)).unwrap();
    assert_eq!(closed.can_enter, Some(false));
    let root = outcome.channel_states.iter().find(|c| c.channel_id == Some(0)).unwrap();
    assert_eq!(root.can_enter, Some(true));
}

#[tokio::test(start_paused = true)]
async fn a_user_who_may_not_speak_is_suppressed_from_the_start() {
    // `userEnterChannel` mirrors the permission to speak into `suppress` (`Server.cpp:2162-2168`).
    let server = FakeServer::builder()
        .permission_policy(PermissionPolicy::new(|subject, _, bit| {
            subject.name != "quiet" && perm::DEFAULT_GRANT & bit != 0 || bit == perm::ENTER
        }))
        .build();
    let (_, _client, outcome) = login_as(&server, None, "quiet", None).await.unwrap();
    assert_eq!(outcome.user_states[0].suppress, Some(true));
    assert!(user(&server, outcome.session).suppress);
}

#[tokio::test(start_paused = true)]
async fn a_read_only_server_rejects_every_authenticate() {
    // `Server.cpp:1843-1849`.
    let server = FakeServer::builder().read_only(true).build();
    match login_as(&server, None, "alice", None).await {
        Err(HandshakeError::Rejected(reject)) => {
            assert_eq!(reject.r#type, Some(RejectType::NoNewConnections as i32));
            assert_eq!(
                reject.reason.as_deref(),
                Some("The server is currently in read-only mode and doesn't accept new connections")
            );
        }
        other => panic!("expected a rejection, got {:?}", other.map(|_| ())),
    }
}

// ---- the message limiter ------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn the_handshake_version_uses_one_token_and_the_sixth_own_state_is_dropped() {
    // `Version` costs a token (`Messages.cpp:2212`); own `UserState`s cost one each (`:816-818`); the burst is 5.
    let server = FakeServer::new();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let bob = &mut peers[1];
    let mut echoes = 0;
    for n in 0..6 {
        let toggle = proto::UserState {
            self_mute: Some(n % 2 == 0),
            ..own_state()
        };
        bob.client.send_raw(MessageType::UserState, &toggle).await.unwrap();
        echoes += window(bob).await.len();
        if n == 3 {
            assert_eq!(echoes, 4, "tokens 2 to 5 of the burst");
        }
    }
    assert_eq!(echoes, 4, "the fifth and sixth were dropped without a word");
    // A token leaks per second; the bucket has been idle since the first drop.
    sleep(Duration::from_secs(1)).await;
    let w = command(
        bob,
        proto::UserState {
            self_mute: Some(true),
            ..own_state()
        },
    )
    .await;
    assert_eq!(w.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_limiter_is_configurable_and_does_not_apply_to_other_users_states() {
    let server = admin_server().message_limit(1, 2).build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let bob = peers[1].session;
    // Burst 2 and the handshake's Version used one token: the next own state passes, the one after is dropped.
    let first = command(
        &mut peers[1],
        proto::UserState {
            self_mute: Some(true),
            ..own_state()
        },
    )
    .await;
    let second = command(
        &mut peers[1],
        proto::UserState {
            self_mute: Some(false),
            ..own_state()
        },
    )
    .await;
    assert_eq!((first.len(), second.len()), (1, 0));
    window(&mut peers[0]).await;
    // Messages about another user are not limited (`:816` is inside `if (uSource == pDstServerUser)`).
    for n in 0..5 {
        let w = command(
            &mut peers[0],
            proto::UserState {
                mute: Some(n % 2 == 0),
                ..state(bob)
            },
        )
        .await;
        assert_eq!(w.len(), 1, "mute {n}");
    }
}

// ---- UserState: own flags, echo and broadcast ---------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn an_own_flag_is_echoed_with_the_actor_and_broadcast() {
    // Echo to the requester, then to the others (`Messages.cpp:1235`, `:1243`); the actor is set at `:808-809`.
    let server = FakeServer::new();
    let mut peers = join_all(&server, &["admin", "bob", "carol"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            self_mute: Some(true),
            ..own_state()
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=bob self_mute=true"]);
    assert_eq!(
        show(&window(&mut peers[2]).await),
        ["UserState session=bob actor=bob self_mute=true"]
    );
    assert!(user(&server, 2).self_mute);
}

#[tokio::test(start_paused = true)]
async fn self_deaf_implies_self_mute_and_unmuting_clears_self_deaf() {
    // `Messages.cpp:1002-1020`.
    let server = FakeServer::new();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            self_deaf: Some(true),
            ..own_state()
        },
    )
    .await;
    assert_eq!(
        show(&w),
        ["UserState session=bob actor=bob self_mute=true self_deaf=true"]
    );
    let info = user(&server, 2);
    assert!(info.self_deaf && info.self_mute, "the server state follows the echo");

    let w = command(
        &mut peers[1],
        proto::UserState {
            self_mute: Some(false),
            ..own_state()
        },
    )
    .await;
    assert_eq!(
        show(&w),
        ["UserState session=bob actor=bob self_mute=false self_deaf=false"]
    );
    let info = user(&server, 2);
    assert!(!info.self_deaf && !info.self_mute);
}

#[tokio::test(start_paused = true)]
async fn deaf_set_by_an_administrator_implies_mute_and_unmute_clears_deaf() {
    // `Messages.cpp:1044-1072`; the permission is MuteDeafen in the target's channel (`:887-896`).
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[0],
        proto::UserState {
            deaf: Some(true),
            ..state(2)
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=admin mute=true deaf=true"]);
    assert_eq!(
        show(&window(&mut peers[1]).await),
        show(&w),
        "the target gets the same message"
    );
    assert!(user(&server, 2).deaf && user(&server, 2).mute);

    let w = command(
        &mut peers[0],
        proto::UserState {
            mute: Some(false),
            ..state(2)
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=admin mute=false deaf=false"]);
    window(&mut peers[1]).await;
    assert!(!user(&server, 2).deaf && !user(&server, 2).mute);
}

#[tokio::test(start_paused = true)]
async fn muting_another_user_without_mute_deafen_is_denied_and_nothing_changes() {
    // `Messages.cpp:887-896`: `PERM_DENIED(uSource, <target's channel>, MuteDeafen)` to the requester only.
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob", "carol"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            mute: Some(true),
            ..state(3)
        },
    )
    .await;
    assert_eq!(w.len(), 1);
    let denied = denial(&w[0]);
    assert_eq!(denied.r#type, Some(DenyType::Permission as i32));
    assert_eq!(denied.permission, Some(perm::MUTE_DEAFEN));
    assert_eq!(denied.channel_id, Some(0));
    assert_eq!(denied.session, Some(2), "the requester, not the target");
    assert!(window(&mut peers[2]).await.is_empty(), "the target hears nothing");
    assert!(!user(&server, 3).mute);
}

#[tokio::test(start_paused = true)]
async fn a_client_can_never_set_suppress() {
    // `|| msg.suppress()` in the MuteDeafen check (`Messages.cpp:893`).
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[0],
        proto::UserState {
            suppress: Some(true),
            ..state(2)
        },
    )
    .await;
    assert_eq!(denial(&w[0]).permission, Some(perm::MUTE_DEAFEN));
    assert!(!user(&server, 2).suppress);
}

#[tokio::test(start_paused = true)]
async fn nobody_but_superuser_may_act_on_superuser() {
    // `Messages.cpp:802-805`: type `SuperUser`, before anything else, even for an administrator.
    let server = admin_server().superuser_password("secret").build();
    let mut peers = join_all(&server, &["admin"]).await;
    let (root_id, client, outcome) = login_as(&server, None, "SuperUser", Some("secret")).await.unwrap();
    let mut root = Peer {
        id: root_id,
        client,
        session: outcome.session,
    };
    window(&mut peers[0]).await;
    let w = command(
        &mut peers[0],
        proto::UserState {
            mute: Some(true),
            ..state(root.session)
        },
    )
    .await;
    assert_eq!(denial(&w[0]).r#type, Some(DenyType::SuperUser as i32));
    // Not only the speak flags: a move, which the administrator may do to anybody else, is refused as well.
    let w = command(
        &mut peers[0],
        proto::UserState {
            channel_id: Some(1),
            ..state(root.session)
        },
    )
    .await;
    assert_eq!(denial(&w[0]).r#type, Some(DenyType::SuperUser as i32));
    assert_eq!(user(&server, root.session).channel_id, 0);
    // SuperUser itself passes that check but is still never muted (`:887-891`).
    let own = root.session;
    let w = command(
        &mut root,
        proto::UserState {
            mute: Some(true),
            ..state(own)
        },
    )
    .await;
    assert_eq!(denial(&w[0]).r#type, Some(DenyType::SuperUser as i32));
}

#[tokio::test(start_paused = true)]
async fn a_name_change_is_denied_as_user_name() {
    // `Messages.cpp:810-813`.
    let server = FakeServer::new();
    let mut peers = join_all(&server, &["admin"]).await;
    let w = command(
        &mut peers[0],
        proto::UserState {
            name: Some("new".into()),
            ..own_state()
        },
    )
    .await;
    assert_eq!(denial(&w[0]).r#type, Some(DenyType::UserName as i32));
    assert_eq!(user(&server, 1).name, "admin");
}

#[tokio::test(start_paused = true)]
async fn self_only_fields_on_another_user_are_ignored_and_an_unknown_target_too() {
    // `Messages.cpp:972-978` and `VICTIM_SETUP` (`:52-58`).
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[0],
        proto::UserState {
            self_mute: Some(true),
            ..state(2)
        },
    )
    .await;
    assert!(w.is_empty());
    assert!(!user(&server, 2).self_mute);
    let w = command(
        &mut peers[0],
        proto::UserState {
            mute: Some(true),
            ..state(99)
        },
    )
    .await;
    assert!(w.is_empty());
}

#[tokio::test(start_paused = true)]
async fn priority_speaker_is_cleared_when_the_user_moves() {
    // `Server.cpp:2171-2175`: the move's echo carries `priority_speaker=false`.
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[0],
        proto::UserState {
            priority_speaker: Some(true),
            ..state(2)
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=admin priority_speaker=true"]);
    window(&mut peers[1]).await;
    assert!(user(&server, 2).priority_speaker);

    let w = command(
        &mut peers[1],
        proto::UserState {
            channel_id: Some(1),
            ..own_state()
        },
    )
    .await;
    let echo = show(&w);
    assert_eq!(
        echo.last().unwrap(),
        "UserState session=bob actor=bob channel=lobby priority_speaker=false"
    );
    assert!(!user(&server, 2).priority_speaker);
}

// ---- UserState: moves ---------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn root_only_permissions_are_reported_for_the_root_alone() {
    // `ChanACL::effectivePermissions` adds Kick, Ban, Register, SelfRegister and ResetUserContent for `Write` only
    // when `chan->iId == 0`; Murmur reports 0x81f0fff for the admin at the root and 0x8000fff in a channel.
    let server = admin_server().build();
    let (id, client, outcome) = login_as(&server, None, "admin", None).await.unwrap();
    assert_eq!(outcome.permissions, Some(u64::from(perm::ALL | perm::CACHED)));
    let mut peer = Peer {
        id,
        client,
        session: outcome.session,
    };
    let w = command(
        &mut peer,
        proto::UserState {
            channel_id: Some(1),
            ..own_state()
        },
    )
    .await;
    match &w[0] {
        Message::PermissionQuery(query) => {
            assert_eq!(query.channel_id, Some(1));
            assert_eq!(query.permissions, Some(0x800_0fff));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_move_tells_the_user_its_permission_for_the_channel_before_the_echo() {
    // `userEnterChannel` ends with `sendClientPermission` for the channel and its parent, and only when the value
    // differs from what the client was told (`Server.cpp:2184-2243`); the echo follows (`Messages.cpp:1107-1112`).
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            channel_id: Some(1),
            ..own_state()
        },
    )
    .await;
    // The handshake told bob about the root; the lobby is new, its parent is not.
    assert_eq!(
        show(&w),
        [
            "PermissionQuery channel=lobby permissions=0x8000b0e",
            "UserState session=bob actor=bob channel=lobby"
        ]
    );
    match &w[0] {
        Message::PermissionQuery(query) => {
            assert_eq!(query.channel_id, Some(1));
            assert_eq!(query.permissions, Some(perm::DEFAULT_GRANT | perm::CACHED));
            assert_eq!(query.flush, None);
        }
        other => panic!("unexpected {other:?}"),
    }
    let w = command(
        &mut peers[1],
        proto::UserState {
            channel_id: Some(2),
            ..own_state()
        },
    )
    .await;
    assert_eq!(
        show(&w),
        [
            "PermissionQuery channel=deep permissions=0x8000b0e",
            "UserState session=bob actor=bob channel=deep"
        ]
    );
    // Back in a channel it was told about: no query.
    let w = command(
        &mut peers[1],
        proto::UserState {
            channel_id: Some(0),
            ..own_state()
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=bob channel=root"]);
    assert_eq!(user(&server, 2).channel_id, 0);
}

#[tokio::test(start_paused = true)]
async fn a_move_to_the_current_or_an_unknown_channel_is_silent() {
    // `Messages.cpp:821-824`.
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    assert!(
        command(
            &mut peers[1],
            proto::UserState {
                channel_id: Some(0),
                ..own_state()
            }
        )
        .await
        .is_empty()
    );
    assert!(
        command(
            &mut peers[1],
            proto::UserState {
                channel_id: Some(99),
                ..own_state()
            }
        )
        .await
        .is_empty()
    );
    assert!(
        command(
            &mut peers[0],
            proto::UserState {
                channel_id: Some(99),
                ..state(2)
            }
        )
        .await
        .is_empty()
    );
}

#[tokio::test(start_paused = true)]
async fn moving_another_user_needs_move_in_the_channel_it_leaves() {
    // `Messages.cpp:826-829`: the permission is asked in the target's current channel, for the requester.
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob", "carol"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            channel_id: Some(1),
            ..state(3)
        },
    )
    .await;
    let denied = denial(&w[0]);
    assert_eq!(
        (denied.permission, denied.channel_id, denied.session),
        (Some(perm::MOVE), Some(0), Some(2))
    );
    // With the permission the target is moved, told its permission, and the echo names the actor.
    let w = command(
        &mut peers[0],
        proto::UserState {
            channel_id: Some(1),
            ..state(3)
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=carol actor=admin channel=lobby"]);
    let w = window(&mut peers[2]).await;
    assert_eq!(
        show(&w),
        [
            "PermissionQuery channel=lobby permissions=0x8000b0e",
            "UserState session=carol actor=admin channel=lobby"
        ]
    );
    assert_eq!(user(&server, 3).channel_id, 1);
}

#[tokio::test(start_paused = true)]
async fn entering_a_channel_needs_enter_unless_the_requester_may_move() {
    // `Messages.cpp:831-837`: denied as Enter of the *target* user, in the destination channel.
    let server = FakeServer::builder()
        .channel(1, 0, "lobby")
        .permission_policy(PermissionPolicy::new(|subject, channel, bit| {
            let grant = perm::DEFAULT_GRANT | if subject.name == "admin" { perm::MOVE } else { 0 };
            let lobby_enter = bit == perm::ENTER && channel == 1 && subject.name != "admin";
            grant & bit != 0 && !lobby_enter
        }))
        .build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            channel_id: Some(1),
            ..own_state()
        },
    )
    .await;
    let denied = denial(&w[0]);
    assert_eq!(
        (denied.permission, denied.channel_id, denied.session),
        (Some(perm::ENTER), Some(1), Some(2))
    );
    assert_eq!(user(&server, 2).channel_id, 0);
    // The administrator holds Move in the lobby, so the target's missing Enter does not matter.
    let w = command(
        &mut peers[0],
        proto::UserState {
            channel_id: Some(1),
            ..state(2)
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=admin channel=lobby"]);
    assert_eq!(user(&server, 2).channel_id, 1);
}

#[tokio::test(start_paused = true)]
async fn a_full_channel_denies_the_move_unless_the_requester_may_write() {
    // `Messages.cpp:841-844` and `isChannelFull` (`Server.cpp:2559-2570`): Write in the channel exempts.
    let server = admin_server().channel_max_users(1, 1).user(10, "dave", 1).build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            channel_id: Some(1),
            ..own_state()
        },
    )
    .await;
    assert_eq!(denial(&w[0]).r#type, Some(DenyType::ChannelFull as i32));
    assert_eq!(denial(&w[0]).reason, None, "a modern client needs no text");
    let bob = peers[1].session;
    let w = command(
        &mut peers[0],
        proto::UserState {
            channel_id: Some(1),
            ..state(bob)
        },
    )
    .await;
    assert_eq!(
        w.iter()
            .map(|m| render_message(
                m,
                &Names::new()
                    .session(peers[0].session, "admin")
                    .session(bob, "bob")
                    .channel(1, "lobby")
            ))
            .collect::<Vec<_>>(),
        ["UserState session=bob actor=admin channel=lobby"]
    );
}

#[tokio::test(start_paused = true)]
async fn moving_out_of_a_temporary_channel_removes_it_by_a_posted_effect() {
    // `userEnterChannel` posts `removeTemporaryChannelIfEmpty` (`Server.cpp:2184-2187`, `:1989-1994`): inside the
    // window with `async_effects(false)`, after the next pong by default.
    for asynchronous in [false, true] {
        let server = admin_server()
            .channel(5, 0, "temp")
            .temporary(5)
            .async_effects(asynchronous)
            .build();
        let mut peers = join_all(&server, &["admin", "bob"]).await;
        command(
            &mut peers[1],
            proto::UserState {
                channel_id: Some(5),
                ..own_state()
            },
        )
        .await;
        window(&mut peers[0]).await;
        assert!(server.users().iter().any(|u| u.channel_id == 5));

        let w = command(
            &mut peers[1],
            proto::UserState {
                channel_id: Some(0),
                ..own_state()
            },
        )
        .await;
        let after = show(&w);
        let removal = "ChannelRemove channel=temp";
        if asynchronous {
            assert_eq!(after, ["UserState session=bob actor=bob channel=root"]);
            assert_eq!(show(&window(&mut peers[1]).await), [removal], "arrives after the pong");
        } else {
            assert_eq!(after, ["UserState session=bob actor=bob channel=root", removal]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn muting_in_a_temporary_channel_needs_the_permission_in_the_first_permanent_parent() {
    // `Messages.cpp:898-913`.
    let server = FakeServer::builder()
        .channel(5, 0, "temp")
        .temporary(5)
        .permission_policy(PermissionPolicy::new(|subject, channel, bit| {
            // `mod` may mute in the temporary channel only.
            (subject.name == "mod" && channel == 5 && bit == perm::MUTE_DEAFEN) || perm::DEFAULT_GRANT & bit != 0
        }))
        .build();
    let mut peers = join_all(&server, &["mod", "bob"]).await;
    command(
        &mut peers[1],
        proto::UserState {
            channel_id: Some(5),
            ..own_state()
        },
    )
    .await;
    window(&mut peers[0]).await;
    let w = command(
        &mut peers[0],
        proto::UserState {
            mute: Some(true),
            ..state(2)
        },
    )
    .await;
    assert_eq!(denial(&w[0]).r#type, Some(DenyType::TemporaryChannel as i32));
}

// ---- UserState: comments and textures -----------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_short_comment_is_inline_and_a_long_one_travels_as_a_hash() {
    // `Server::hashAssign` (`Server.cpp:2481-2487`) and the substitution at `Messages.cpp:1229-1232`.
    let server = FakeServer::new();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            comment: Some("hello".into()),
            ..own_state()
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=bob comment=\"hello\""]);
    window(&mut peers[0]).await;

    let long = "x".repeat(300);
    let w = command(
        &mut peers[1],
        proto::UserState {
            comment: Some(long.clone()),
            ..own_state()
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=bob comment_hash=<20 bytes>"]);
    assert_eq!(
        show(&window(&mut peers[0]).await),
        show(&w),
        "the others get the hash too"
    );
    assert_eq!(user(&server, 2).comment, long, "the server keeps the text");
}

#[tokio::test(start_paused = true)]
async fn a_comment_over_the_text_limit_is_denied_as_too_long() {
    // `isTextAllowed` (`Server.cpp:2497-2557`), denial at `Messages.cpp:932-935`.
    let server = FakeServer::new();
    let mut peers = join_all(&server, &["admin"]).await;
    // The client keeps the limits it learned at login and would refuse the text itself.
    server.set_text_limits(true, 20, 0);
    let w = command(
        &mut peers[0],
        proto::UserState {
            comment: Some("y".repeat(21)),
            ..own_state()
        },
    )
    .await;
    assert_eq!(denial(&w[0]).r#type, Some(DenyType::TextTooLong as i32));
    assert_eq!(user(&server, 1).comment, "");
    let w = command(
        &mut peers[0],
        proto::UserState {
            comment: Some("y".repeat(20)),
            ..own_state()
        },
    )
    .await;
    assert_eq!(w.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn another_users_comment_can_only_be_reset_and_only_with_reset_user_content() {
    // `Messages.cpp:915-930`.
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob", "carol"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            comment: Some(String::new()),
            ..state(3)
        },
    )
    .await;
    let denied = denial(&w[0]);
    assert_eq!(
        (denied.permission, denied.channel_id, denied.session),
        (Some(perm::RESET_USER_CONTENT), Some(0), Some(2))
    );
    let w = command(
        &mut peers[0],
        proto::UserState {
            comment: Some("x".into()),
            ..state(3)
        },
    )
    .await;
    assert_eq!(denial(&w[0]).r#type, Some(DenyType::TextTooLong as i32));
}

#[tokio::test(start_paused = true)]
async fn resetting_another_users_comment_clears_the_requesters_comment_instead() {
    // The quirk: `setComment(*uSource, comment)` (`Messages.cpp:1036-1037`) stores on the requester while the
    // broadcast names the target.
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob", "carol"]).await;
    command(
        &mut peers[0],
        proto::UserState {
            comment: Some("mine".into()),
            ..own_state()
        },
    )
    .await;
    command(
        &mut peers[2],
        proto::UserState {
            comment: Some("hers".into()),
            ..own_state()
        },
    )
    .await;
    for peer in &mut peers {
        window(peer).await;
    }

    let w = command(
        &mut peers[0],
        proto::UserState {
            comment: Some(String::new()),
            ..state(3)
        },
    )
    .await;
    assert_eq!(
        show(&w),
        ["UserState session=carol actor=admin comment=\"\""],
        "the echo says carol was cleared"
    );
    assert_eq!(user(&server, 1).comment, "", "but the administrator's own comment was");
    assert_eq!(user(&server, 3).comment, "hers", "and carol's is untouched");
}

#[tokio::test(start_paused = true)]
async fn the_quirk_broadcasts_the_targets_comment_hash_in_place_of_the_empty_comment() {
    // `msg.has_comment() && !pDstServerUser->qbaCommentHash.isEmpty()` looks at the target (`:1229-1232`).
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    command(
        &mut peers[1],
        proto::UserState {
            comment: Some("z".repeat(200)),
            ..own_state()
        },
    )
    .await;
    for peer in &mut peers {
        window(peer).await;
    }
    let w = command(
        &mut peers[0],
        proto::UserState {
            comment: Some(String::new()),
            ..state(2)
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=admin comment_hash=<20 bytes>"]);
    assert_eq!(user(&server, 2).comment.len(), 200);
}

#[tokio::test(start_paused = true)]
async fn textures_follow_the_same_inline_and_hash_rules_and_the_image_limit() {
    // `Messages.cpp:932-956`, `:986-998`.
    let server = FakeServer::new();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    server.set_text_limits(true, 5000, 300);
    let small = vec![7u8; 100];
    let w = command(
        &mut peers[1],
        proto::UserState {
            texture: Some(small.clone()),
            ..own_state()
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=bob texture=<100 bytes>"]);
    let big = vec![8u8; 200];
    let w = command(
        &mut peers[1],
        proto::UserState {
            texture: Some(big.clone()),
            ..own_state()
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=bob texture_hash=<20 bytes>"]);
    assert_eq!(user(&server, 2).texture, big);
    let w = command(
        &mut peers[1],
        proto::UserState {
            texture: Some(vec![0; 301]),
            ..own_state()
        },
    )
    .await;
    assert_eq!(denial(&w[0]).r#type, Some(DenyType::TextTooLong as i32));
    assert_eq!(user(&server, 2).texture, big, "a refused texture changes nothing");
}

#[tokio::test(start_paused = true)]
async fn superuser_cannot_store_a_texture_and_the_message_ends_silently() {
    // `if (!setTexture(...)) return;` (`Messages.cpp:986-991`); the store refuses ids up to 0
    // (`Server::storeTexture`, `Server.cpp:2872-2874`). The texture is assigned in memory first.
    let server = FakeServer::builder().superuser_password("secret").build();
    let (id, client, outcome) = login_as(&server, None, "SuperUser", Some("secret")).await.unwrap();
    let mut root = Peer {
        id,
        client,
        session: outcome.session,
    };
    window(&mut root).await;
    let w = command(
        &mut root,
        proto::UserState {
            texture: Some(vec![1; 10]),
            self_mute: Some(true),
            ..own_state()
        },
    )
    .await;
    assert!(
        w.is_empty(),
        "no echo, and the self_mute of the same message is not applied either"
    );
    assert_eq!(user(&server, root.session).texture, vec![1; 10]);
    assert!(!user(&server, root.session).self_mute);
    assert!(registered(&server, 0).texture.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_registered_users_comment_and_texture_are_stored_and_loaded_at_the_next_login() {
    // `Server::setComment` stores for ids above 0 (`Server.cpp:2920-2943`); `loadComment`/`loadTexture` at login.
    let server = FakeServer::builder()
        .register(Registration::new(1, "carol").password("pw"))
        .build();
    let (id, client, outcome) = login_as(&server, None, "carol", Some("pw")).await.unwrap();
    let mut carol = Peer {
        id,
        client,
        session: outcome.session,
    };
    window(&mut carol).await;
    command(
        &mut carol,
        proto::UserState {
            comment: Some("remembered".into()),
            texture: Some(vec![9; 12]),
            ..own_state()
        },
    )
    .await;
    assert_eq!(registered(&server, 1).comment, "remembered");
    assert_eq!(registered(&server, 1).texture, vec![9; 12]);
    drop(carol);
    sleep(Duration::from_secs(1)).await;

    let (_, _client, outcome) = login_as(&server, None, "carol", Some("pw")).await.unwrap();
    assert_eq!(outcome.user_states[0].comment.as_deref(), Some("remembered"));
    assert_eq!(outcome.user_states[0].texture.as_deref(), Some(&[9u8; 12][..]));
}

// ---- UserState: registration and recording ------------------------------------------------------------------

fn register_policy() -> PermissionPolicy {
    // Registered users may also move others, so that registering changes what the client has been told.
    PermissionPolicy::new(|subject, _, bit| {
        let grant = perm::DEFAULT_GRANT | perm::SELF_REGISTER;
        grant & bit != 0 || (subject.user_id.is_some() && bit == perm::MOVE)
    })
}

#[tokio::test(start_paused = true)]
async fn registering_oneself_needs_a_certificate_and_the_permission() {
    // `Messages.cpp:958-969`, `Server::registerUser` (`Server.cpp:3097-3161`).
    let server = FakeServer::builder().permission_policy(register_policy()).build();
    let mut anonymous = {
        let (id, client, outcome) = login_as(&server, None, "anon", None).await.unwrap();
        Peer {
            id,
            client,
            session: outcome.session,
        }
    };
    window(&mut anonymous).await;
    let w = command(
        &mut anonymous,
        proto::UserState {
            user_id: Some(0),
            ..own_state()
        },
    )
    .await;
    let denied = denial(&w[0]);
    assert_eq!(denied.r#type, Some(DenyType::MissingCertificate as i32));
    assert_eq!(denied.session, Some(anonymous.session));

    // Murmur's default ACL lets everybody register at the root; a server whose policy withholds it reports the cause.
    let plain = FakeServer::builder()
        .permission_policy(PermissionPolicy::new(|_, _, bit| perm::DEFAULT_GRANT & bit != 0))
        .build();
    let mut peers = join_all(&plain, &["admin"]).await;
    let w = command(
        &mut peers[0],
        proto::UserState {
            user_id: Some(0),
            ..own_state()
        },
    )
    .await;
    let denied = denial(&w[0]);
    assert_eq!(
        denied.permission,
        Some(perm::SELF_REGISTER),
        "without the permission the cause is asked first"
    );
}

#[tokio::test(start_paused = true)]
async fn registering_assigns_an_id_and_flushes_a_permission_that_changed() {
    // The echo carries the new id (`:1194-1203`); `clearACLCache` then re-sends what changed with `flush`
    // (`Server.cpp:2245-2280`).
    let server = FakeServer::builder().permission_policy(register_policy()).build();
    let (id, client, outcome) = login_as(&server, Some("c0de"), "newbie", None).await.unwrap();
    let mut peer = Peer {
        id,
        client,
        session: outcome.session,
    };
    window(&mut peer).await;
    let w = command(
        &mut peer,
        proto::UserState {
            user_id: Some(0),
            ..own_state()
        },
    )
    .await;
    assert_eq!(w.len(), 2);
    assert_eq!(
        render_message(&w[0], &Names::new()),
        format!("UserState session=#{} actor=#{} user_id=1", peer.session, peer.session)
    );
    match &w[1] {
        Message::PermissionQuery(query) => {
            assert_eq!(query.flush, Some(true));
            assert_eq!(query.channel_id, Some(0));
            assert_eq!(
                query.permissions,
                Some(perm::DEFAULT_GRANT | perm::SELF_REGISTER | perm::MOVE | perm::CACHED)
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(user(&server, peer.session).user_id, Some(1));
    let row = registered(&server, 1);
    assert_eq!(row.name, "newbie");
    assert_eq!(row.certificate.as_deref(), Some("c0de"));

    // Registered already: denied.
    let w = command(
        &mut peer,
        proto::UserState {
            user_id: Some(0),
            ..own_state()
        },
    )
    .await;
    assert_eq!(denial(&w[0]).permission, Some(perm::SELF_REGISTER));
}

#[tokio::test(start_paused = true)]
async fn recording_where_it_is_forbidden_removes_the_user() {
    // `Messages.cpp:1075-1105`: a `UserRemove` with the reason to the user, then the connection is rejected; the
    // others learn of the departure from the socket close.
    let server = FakeServer::builder().allow_recording(false).build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    peers[1]
        .client
        .send_raw(
            MessageType::UserState,
            &proto::UserState {
                recording: Some(true),
                ..own_state()
            },
        )
        .await
        .unwrap();
    match next(&mut peers[1].client).await {
        Message::UserRemove(remove) => {
            assert_eq!(remove.session, 2);
            assert_eq!(
                remove.reason.as_deref(),
                Some("Recording is not allowed on this server")
            );
            assert_eq!(remove.actor, None);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(peers[1].client.next_event().await.unwrap(), Event::Closed));
    assert_eq!(show(&window(&mut peers[0]).await), ["UserRemove session=bob"]);
    assert_eq!(server.users().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn recording_where_it_is_allowed_is_broadcast() {
    let server = FakeServer::new();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = command(
        &mut peers[1],
        proto::UserState {
            recording: Some(true),
            ..own_state()
        },
    )
    .await;
    assert_eq!(show(&w), ["UserState session=bob actor=bob recording=true"]);
    assert!(user(&server, 2).recording);
    // Unchanged: nothing to say (`:1075`).
    assert!(
        command(
            &mut peers[1],
            proto::UserState {
                recording: Some(true),
                ..own_state()
            }
        )
        .await
        .is_empty()
    );
}

// ---- UserRemove ---------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn kicking_needs_kick_or_ban_at_the_root_and_a_ban_needs_ban() {
    // `Messages.cpp:1266-1272`: the permission asked is `Ban | Kick` for a kick and `Ban` for a ban, and holding
    // any bit of it passes.
    let server = FakeServer::builder()
        .permission_policy(PermissionPolicy::new(|subject, _, bit| {
            let extra = match subject.name.as_str() {
                "warden" => perm::BAN,
                "jailer" => perm::KICK,
                _ => 0,
            };
            (perm::DEFAULT_GRANT | extra) & bit != 0
        }))
        .async_effects(false)
        .build();
    let mut peers = join_all(&server, &["bob", "warden", "jailer", "victim"]).await;
    let w = kick(
        &mut peers[0],
        proto::UserRemove {
            session: 4,
            ..Default::default()
        },
    )
    .await;
    let denied = denial(&w[0]);
    assert_eq!(
        (denied.permission, denied.channel_id, denied.session),
        (Some(perm::KICK | perm::BAN), Some(0), Some(1))
    );

    // A jailer may kick but not ban; a warden may do both (Ban satisfies the kick's `Ban | Kick`).
    let w = kick(
        &mut peers[2],
        proto::UserRemove {
            session: 4,
            ban: Some(true),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(denial(&w[0]).permission, Some(perm::BAN));
    assert_eq!(server.users().len(), 4);
    let w = kick(
        &mut peers[1],
        proto::UserRemove {
            session: 4,
            reason: Some("bye".into()),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        w.len(),
        2,
        "the kick and the socket close both land inside the window without async effects"
    );
}

#[tokio::test(start_paused = true)]
async fn a_kick_reaches_everybody_then_the_close_removes_the_user_without_an_actor() {
    // `sendAll(msg)` then `rejectConnection` (`Messages.cpp:1300-1306`); `connectionClosed` sends the
    // actor-less `UserRemove` to the others (`Server.cpp:1696-1702`).
    let server = admin_server().async_effects(false).build();
    let mut peers = join_all(&server, &["admin", "bob", "carol"]).await;
    let remove = proto::UserRemove {
        session: 2,
        reason: Some("enough".into()),
        ..Default::default()
    };
    let w = kick(&mut peers[0], remove).await;
    assert_eq!(
        show(&w),
        [
            "UserRemove session=bob actor=admin reason=\"enough\"",
            "UserRemove session=bob"
        ]
    );
    // The victim got the first and then the end of the connection; nothing more.
    match next(&mut peers[1].client).await {
        Message::UserRemove(remove) => assert_eq!((remove.session, remove.actor), (2, Some(1))),
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(peers[1].client.next_event().await.unwrap(), Event::Closed));
    assert_eq!(
        show(&window(&mut peers[2]).await),
        [
            "UserRemove session=bob actor=admin reason=\"enough\"",
            "UserRemove session=bob"
        ]
    );
    assert!(server.is_closed(peers[1].id));
    assert_eq!(server.users().iter().map(|u| u.session).collect::<Vec<_>>(), [1, 3]);
}

#[tokio::test(start_paused = true)]
async fn with_async_effects_the_second_user_remove_follows_the_pong() {
    // The socket close is an event of Murmur's loop, handled after the frames already read: the command and its
    // barrier come first (`Server.cpp:1696-1702` runs from the `disconnected` signal).
    let server = admin_server().async_effects(true).build();
    let mut peers = join_all(&server, &["admin", "bob", "carol"]).await;
    let w = kick(
        &mut peers[0],
        proto::UserRemove {
            session: 2,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        show(&w),
        ["UserRemove session=bob actor=admin"],
        "the window holds the kick only"
    );
    assert_eq!(
        show(&window(&mut peers[0]).await),
        ["UserRemove session=bob"],
        "the close follows the pong"
    );
    assert_eq!(server.users().len(), 2);
    // The bystander saw both.
    assert_eq!(
        show(&window(&mut peers[2]).await),
        ["UserRemove session=bob actor=admin", "UserRemove session=bob"]
    );
}

#[tokio::test(start_paused = true)]
async fn flush_effects_runs_what_no_pong_is_going_to_release() {
    let server = admin_server().async_effects(true).build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    peers[0]
        .client
        .send_raw(
            MessageType::UserRemove,
            &proto::UserRemove {
                session: 2,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(next(&mut peers[0].client).await, Message::UserRemove(r) if r.actor == Some(1)));
    assert_eq!(server.users().len(), 2);
    server.flush_effects();
    assert!(matches!(next(&mut peers[0].client).await, Message::UserRemove(r) if r.actor.is_none()));
    assert_eq!(server.users().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_async_effects_of_a_connection_that_closes_run_at_once() {
    let server = admin_server().async_effects(true).build();
    let mut peers = join_all(&server, &["admin", "bob", "carol"]).await;
    peers[0]
        .client
        .send_raw(
            MessageType::UserRemove,
            &proto::UserRemove {
                session: 2,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(next(&mut peers[0].client).await, Message::UserRemove(_)));
    server.drop_connection(peers[0].id).unwrap();
    sleep(Duration::from_millis(1)).await;
    // The bystander gets the kick, the actor-less removal of bob, and the departure of admin.
    assert_eq!(
        show(&window(&mut peers[2]).await),
        [
            "UserRemove session=bob actor=admin",
            "UserRemove session=bob",
            "UserRemove session=admin"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn nobody_can_kick_superuser_and_the_denial_names_the_permission() {
    // `(pDstServerUser->iId == 0) || !hasPermission(...)` is one `PERM_DENIED` (`Messages.cpp:1272-1275`), even
    // for an administrator.
    let server = admin_server().superuser_password("secret").build();
    let mut peers = join_all(&server, &["admin"]).await;
    let (_, _client, outcome) = login_as(&server, None, "SuperUser", Some("secret")).await.unwrap();
    window(&mut peers[0]).await;
    let w = kick(
        &mut peers[0],
        proto::UserRemove {
            session: outcome.session,
            ..Default::default()
        },
    )
    .await;
    let denied = denial(&w[0]);
    assert_eq!(denied.r#type, Some(DenyType::Permission as i32));
    assert_eq!(denied.permission, Some(perm::KICK | perm::BAN));
    assert_eq!(server.users().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_ban_by_address_and_certificate_refuses_the_same_client_afterwards() {
    // `Messages.cpp:1281-1306`; the address ban is checked at accept (`Server.cpp:1454-1462`), the certificate
    // ban after the `Version` (`Server.cpp:1590-1596`).
    let server = admin_server().async_effects(false).build();
    let mut admin = {
        let (id, client, outcome) = login_as(&server, None, "admin", None).await.unwrap();
        Peer {
            id,
            client,
            session: outcome.session,
        }
    };
    let (_, stream) = server.connect_from_with_certificate("bob-host", "cafe");
    let (client, outcome) =
        mumble_client::connection::Connection::from_stream(stream, &info(), &crate::selftest::credentials("bob"))
            .await
            .unwrap();
    let _bob = client;
    window(&mut admin).await;
    let w = kick(
        &mut admin,
        proto::UserRemove {
            session: outcome.session,
            ban: Some(true),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(w.len(), 2);

    // The same address is cut off at once.
    let (banned, mut stream) = server.connect_from("bob-host");
    assert!(crate::selftest::is_cut_off(&mut stream).await);
    assert!(server.is_closed(banned));
    // Another address with the same certificate gets the `Version` and is then ignored.
    let (_, stream) = server.connect_from_with_certificate("elsewhere", "cafe");
    let result =
        mumble_client::connection::Connection::from_stream(stream, &info(), &crate::selftest::credentials("bob2"))
            .await;
    assert!(result.is_err(), "the handshake never completes");
    // Others are unaffected.
    assert!(login_as(&server, None, "carol", None).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_ban_without_a_method_does_nothing() {
    // `if (!banIP && !banCertificate) return;` (`Messages.cpp:1286-1288`); a user without a certificate cannot be
    // banned by certificate.
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let w = kick(
        &mut peers[0],
        proto::UserRemove {
            session: 2,
            ban: Some(true),
            ban_ip: Some(false),
            ..Default::default()
        },
    )
    .await;
    assert!(w.is_empty(), "bob has no certificate, so the only method left is none");
    assert_eq!(server.users().len(), 2);
    let w = kick(
        &mut peers[0],
        proto::UserRemove {
            session: 2,
            ban: Some(true),
            ban_certificate: Some(false),
            ban_ip: Some(false),
            ..Default::default()
        },
    )
    .await;
    assert!(w.is_empty());
}

// ---- read-only database -------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_read_only_database_drops_user_commands_but_answers_pings() {
    // `Server.cpp:1817-1857`: `UserState` and `UserRemove` are dropped before their handlers, `Ping` passes.
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    server.set_read_only(true);
    let w = command(
        &mut peers[0],
        proto::UserState {
            self_mute: Some(true),
            ..own_state()
        },
    )
    .await;
    assert!(w.is_empty());
    assert!(!user(&server, 1).self_mute);
    let w = kick(
        &mut peers[0],
        proto::UserRemove {
            session: 2,
            ..Default::default()
        },
    )
    .await;
    assert!(w.is_empty());
    assert_eq!(server.users().len(), 2);
    assert_eq!(
        server
            .received_messages(peers[0].id)
            .iter()
            .filter(|m| matches!(m, Message::UserState(_)))
            .count(),
        1
    );

    server.set_read_only(false);
    let w = command(
        &mut peers[0],
        proto::UserState {
            self_mute: Some(true),
            ..own_state()
        },
    )
    .await;
    assert_eq!(w.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_read_only_filter_does_not_apply_to_the_version_but_it_still_costs_a_token() {
    let server = admin_server().message_limit(1, 1).build();
    let mut peers = join_all(&server, &["admin"]).await;
    server.set_read_only(true);
    // Burst 1, used by the handshake's `Version`: a second `Version` is dropped by the limiter, not the filter.
    peers[0]
        .client
        .send_raw(
            MessageType::Version,
            &proto::Version {
                release: Some("again".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    window(&mut peers[0]).await;
    assert_eq!(
        server.hello(peers[0].id).release.as_deref(),
        Some("selftest"),
        "the limited Version was dropped"
    );
    sleep(Duration::from_secs(2)).await;
    peers[0]
        .client
        .send_raw(
            MessageType::Version,
            &proto::Version {
                release: Some("later".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    window(&mut peers[0]).await;
    assert_eq!(server.hello(peers[0].id).release.as_deref(), Some("later"));
}

// ---- controls: before_frame and act_as ----------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn before_frame_puts_another_clients_action_between_two_frames() {
    // The window of bob's command also holds what admin did to him between the command and its barrier.
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let bob_conn = peers[1].id;
    let index = server.received(bob_conn).len() + 1;
    server.before_frame(bob_conn, index, |fake| {
        fake.act_as(
            1,
            Message::UserState(proto::UserState {
                mute: Some(true),
                ..state(2)
            }),
        )
        .unwrap();
    });
    let w = command(
        &mut peers[1],
        proto::UserState {
            self_mute: Some(true),
            ..own_state()
        },
    )
    .await;
    assert_eq!(
        show(&w),
        [
            "UserState session=bob actor=bob self_mute=true",
            "UserState session=bob actor=admin mute=true"
        ],
        "own echo first, then the other client's, before the pong"
    );
    // Without the hook the order is the other way round when the other client acts first.
    let index = server.received(bob_conn).len();
    server.before_frame(bob_conn, index, |fake| {
        fake.act_as(
            1,
            Message::UserState(proto::UserState {
                mute: Some(false),
                ..state(2)
            }),
        )
        .unwrap();
    });
    let w = command(
        &mut peers[1],
        proto::UserState {
            self_mute: Some(false),
            ..own_state()
        },
    )
    .await;
    assert_eq!(
        show(&w),
        [
            "UserState session=bob actor=admin mute=false deaf=false",
            "UserState session=bob actor=bob self_mute=false self_deaf=false"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_before_frame_action_runs_once() {
    let server = admin_server().build();
    let mut peers = join_all(&server, &["admin", "bob"]).await;
    let counter = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&counter);
    let index = server.received(peers[1].id).len();
    server.before_frame(peers[1].id, index, move |_| {
        seen.fetch_add(1, Ordering::Relaxed);
    });
    window(&mut peers[1]).await;
    window(&mut peers[1]).await;
    assert_eq!(counter.load(Ordering::Relaxed), 1);
}

#[tokio::test(start_paused = true)]
async fn act_as_drives_a_seeded_user_and_reports_what_it_cannot_do() {
    let server = admin_server().user(10, "dave", 0).async_effects(false).build();
    let mut peers = join_all(&server, &["admin"]).await;
    // A user without a connection acts like any other: its own state is broadcast, and the limiter does not apply.
    for n in 0..8 {
        server
            .act_as(
                10,
                Message::UserState(proto::UserState {
                    self_mute: Some(n % 2 == 0),
                    ..own_state()
                }),
            )
            .unwrap();
    }
    let w = window(&mut peers[0]).await;
    assert_eq!(w.len(), 8);
    assert!(matches!(&w[0], Message::UserState(s) if s.session == Some(10) && s.actor == Some(10)));
    assert_eq!(
        server.act_as(99, Message::UserState(own_state())),
        Err(ActError::NoSuchUser(99))
    );
    assert_eq!(
        server.act_as(10, Message::Ping(proto::Ping::default())),
        Err(ActError::Unsupported)
    );
    // The seeded user can be kicked and its removal reaches the others at once.
    let w = kick(
        &mut peers[0],
        proto::UserRemove {
            session: 10,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(w.len(), 2);
    assert_eq!(server.users().len(), 1);
}
