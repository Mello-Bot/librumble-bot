//! Self-tests of the channel model: `ChannelState`, `ChannelRemove` and the removal cascade, driven by raw librumble
//! connections. Each test names the upstream path whose behaviour it pins (`mumble@08ac9b7:src/murmur/`).
//!
//! Users are `admin` (session 1), `bob` (2) and `carol` (3); all connect with a certificate, because a client
//! without one and without a registration cannot create channels. `admin` holds every permission, the others the
//! default ones, unless a test installs its own policy. The tree is `lobby` (1) > `deep` (2) and `other` (3), both
//! below the root (0), as built by [`tree`].

use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::tcp::permission_denied::DenyType;
use mumble_client::tcp::MessageType;

use crate::selftest_users::{Peer, admin_policy, command, denial, window};
use crate::{ChannelInfo, FakeServer, FakeServerBuilder, PermissionPolicy, Registration, perm};

// ---- helpers ----------------------------------------------------------------------------------------------

pub(crate) fn tree() -> FakeServerBuilder {
    FakeServer::builder()
        .channel(1, 0, "lobby")
        .channel(2, 1, "deep")
        .channel(3, 0, "other")
        .permission_policy(admin_policy())
}

/// Joins with a certificate named after the user.
pub(crate) async fn join(server: &FakeServer, name: &str) -> Peer {
    let certificate = format!("cert-{name}");
    let (id, client, outcome) = crate::selftest_users::login_as(server, Some(&certificate), name, None)
        .await
        .unwrap();
    Peer {
        id,
        client,
        session: outcome.session,
    }
}

/// `admin`, `bob` and `carol`, each having read what the arrivals of the others caused.
pub(crate) async fn trio(server: &FakeServer) -> (Peer, Peer, Peer) {
    let mut admin = join(server, "admin").await;
    let mut bob = join(server, "bob").await;
    let mut carol = join(server, "carol").await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    (admin, bob, carol)
}

pub(crate) async fn channel_state(peer: &mut Peer, message: proto::ChannelState) -> Vec<Message> {
    peer.client.send_raw(MessageType::ChannelState, &message).await.unwrap();
    window(peer).await
}

async fn channel_remove(peer: &mut Peer, channel_id: u32) -> Vec<Message> {
    let message = proto::ChannelRemove { channel_id };
    peer.client
        .send_raw(MessageType::ChannelRemove, &message)
        .await
        .unwrap();
    window(peer).await
}

pub(crate) async fn enter(peer: &mut Peer, channel: u32) -> Vec<Message> {
    let message = proto::UserState {
        channel_id: Some(channel),
        ..Default::default()
    };
    command(peer, message).await
}

pub(crate) fn create(parent: u32, name: &str) -> proto::ChannelState {
    proto::ChannelState {
        parent: Some(parent),
        name: Some(name.into()),
        ..Default::default()
    }
}

pub(crate) fn edit(channel: u32) -> proto::ChannelState {
    proto::ChannelState {
        channel_id: Some(channel),
        ..Default::default()
    }
}

pub(crate) fn channel(server: &FakeServer, id: u32) -> ChannelInfo {
    server.channels().into_iter().find(|c| c.id == id).unwrap()
}

fn has_channel(server: &FakeServer, id: u32) -> bool {
    server.channels().iter().any(|c| c.id == id)
}

pub(crate) fn user_channel(server: &FakeServer, session: u32) -> u32 {
    crate::selftest_users::user(server, session).channel_id
}

fn channel_states(messages: &[Message]) -> Vec<&proto::ChannelState> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::ChannelState(state) => Some(state),
            _ => None,
        })
        .collect()
}

/// The channel moves and removals of a window, in order, as `move session->channel` and `remove channel`.
fn cascade(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::UserState(s) if s.channel_id.is_some() => Some(format!(
                "move {}->{}",
                s.session.unwrap_or_default(),
                s.channel_id.unwrap_or_default()
            )),
            Message::ChannelRemove(r) => Some(format!("remove {}", r.channel_id)),
            _ => None,
        })
        .collect()
}

pub(crate) fn assert_denied(messages: &[Message], kind: DenyType) {
    let [message] = messages else {
        panic!("expected one denial, got {messages:?}");
    };
    assert_eq!(denial(message).r#type, Some(kind as i32), "{message:?}");
}

pub(crate) fn assert_permission_denied(messages: &[Message], who: u32, channel: u32, permission: u32) {
    let [message] = messages else {
        panic!("expected one denial, got {messages:?}");
    };
    let denial = denial(message);
    assert_eq!(denial.r#type, Some(DenyType::Permission as i32), "{message:?}");
    assert_eq!(
        (denial.session, denial.channel_id, denial.permission),
        (Some(who), Some(channel), Some(permission))
    );
}

// ---- names ------------------------------------------------------------------------------------------------

#[test]
fn channel_names_must_match_the_anchored_default_pattern() {
    // `Server.cpp:494-497` anchors `[ -=\w\#\[\]\{\}\(\)\@\|]+`; `Server.cpp:2375-2383` adds the length limit.
    for valid in [
        "lobby",
        "a b",
        "x1_y",
        "#1",
        "[a]{b}(c)@d|e",
        "caf\u{e9}",
        "a/b",
        "1+1=2",
        " ",
    ] {
        assert!(super::channels::valid_channel_name(valid), "{valid:?}");
    }
    for invalid in [
        "",
        "a>b",
        "a?b",
        "a~b",
        "tab\t",
        "line\nbreak",
        "bad\u{fffd}",
        "h\u{fffd}\u{fffd}",
    ] {
        assert!(!super::channels::valid_channel_name(invalid), "{invalid:?}");
    }
    assert!(super::channels::valid_channel_name(&"a".repeat(512)));
    assert!(!super::channels::valid_channel_name(&"a".repeat(513)));
    // The length counts UTF-16 units: 257 astral characters are 514 units (and not word characters anyway).
    assert!(!super::channels::valid_channel_name(&"\u{e9}".repeat(513)));
}

// ---- creation ---------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn creating_a_channel_tells_everybody_including_the_requester() {
    // `Messages.cpp:1392-1431`: the message gets the new id and goes to all (`sendAll`).
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    let mut request = create(1, "music");
    request.position = Some(7);
    request.max_users = Some(4);
    let own = channel_state(&mut admin, request).await;
    let seen = window(&mut bob).await;
    for messages in [&own, &seen] {
        let [state] = channel_states(messages)[..] else {
            panic!("{messages:?}");
        };
        assert_eq!(
            (state.channel_id, state.parent, state.name.as_deref()),
            (Some(4), Some(1), Some("music"))
        );
        assert_eq!((state.position, state.max_users), (Some(7), Some(4)));
    }
    let created = channel(&server, 4);
    assert_eq!(
        (
            created.parent,
            created.name.as_str(),
            created.position,
            created.max_users
        ),
        (Some(1), "music", 7, 4)
    );
    assert!(!created.temporary);
}

#[tokio::test(start_paused = true)]
async fn a_channel_takes_one_above_the_highest_persistent_id() {
    // `Server::addChannel` of v1.5.939: `SELECT MAX(channel_id)+1`; the id of a removed channel comes back only when
    // it was the highest one.
    let server = tree().build();
    let (mut admin, _bob, _carol) = trio(&server).await;
    channel_state(&mut admin, create(0, "four")).await;
    channel_state(&mut admin, create(0, "five")).await;
    assert_eq!(channel_remove(&mut admin, 4).await.len(), 1);
    channel_state(&mut admin, create(0, "six")).await;
    assert_eq!(channel(&server, 6).name, "six", "4 is free but 5 is the highest");
    assert!(!has_channel(&server, 4));
    assert_eq!(channel_remove(&mut admin, 6).await.len(), 1);
    channel_state(&mut admin, create(0, "again")).await;
    assert_eq!(channel(&server, 6).name, "again", "the highest id is free again");
}

#[tokio::test(start_paused = true)]
async fn creation_needs_make_channel_in_the_parent() {
    // `Messages.cpp:1392-1400`: `PERM_DENIED(uSource, p, perm)` names the parent and the requester.
    let server = tree().build();
    let (_admin, mut bob, _carol) = trio(&server).await;
    let denied = channel_state(&mut bob, create(1, "music")).await;
    assert_permission_denied(&denied, bob.session, 1, perm::MAKE_CHANNEL);
    assert!(!server.channels().iter().any(|c| c.name == "music"));

    // A temporary channel asks for `MakeTempChannel` instead.
    let mut temporary = create(1, "temp");
    temporary.temporary = Some(true);
    let denied = channel_state(&mut bob, temporary).await;
    assert_permission_denied(&denied, bob.session, 1, perm::MAKE_TEMP_CHANNEL);
}

#[tokio::test(start_paused = true)]
async fn a_policy_can_allow_temporary_channels_only() {
    let policy = PermissionPolicy::new(|_, _, bit| (perm::DEFAULT_GRANT | perm::MAKE_TEMP_CHANNEL) & bit != 0);
    let server = tree().permission_policy(policy).build();
    let (_admin, mut bob, _carol) = trio(&server).await;
    let denied = channel_state(&mut bob, create(0, "plain")).await;
    assert_permission_denied(&denied, bob.session, 0, perm::MAKE_CHANNEL);
    let mut temporary = create(0, "temp");
    temporary.temporary = Some(true);
    let made = channel_state(&mut bob, temporary).await;
    assert!(!channel_states(&made).is_empty(), "{made:?}");
}

#[tokio::test(start_paused = true)]
async fn creation_without_a_certificate_or_registration_is_refused() {
    // `Messages.cpp:1402-1405`: `PERM_DENIED_HASH` names the requester.
    let server = tree().build();
    let (id, client, outcome) = crate::selftest::login(&server, "admin").await;
    let mut anonymous = Peer {
        id,
        client,
        session: outcome.session,
    };
    let denied = channel_state(&mut anonymous, create(0, "music")).await;
    let [message] = &denied[..] else {
        panic!("{denied:?}");
    };
    let denial = denial(message);
    assert_eq!(denial.r#type, Some(DenyType::MissingCertificate as i32));
    assert_eq!(denial.session, Some(anonymous.session));
    assert!(!has_channel(&server, 4));
}

#[tokio::test(start_paused = true)]
async fn a_registered_user_may_create_without_a_certificate() {
    let server = tree().register(Registration::new(1, "admin").password("pw")).build();
    let (id, client, outcome) = crate::selftest_users::login_as(&server, None, "admin", Some("pw"))
        .await
        .unwrap();
    let mut admin = Peer {
        id,
        client,
        session: outcome.session,
    };
    let made = channel_state(&mut admin, create(0, "music")).await;
    assert_eq!(channel_states(&made).len(), 1, "{made:?}");
}

#[tokio::test(start_paused = true)]
async fn names_are_validated_before_anything_is_created() {
    // `Messages.cpp:1357-1365`: `ChannelName` for an invalid or empty name. Every creation costs a token, so the
    // limiter is opened wide.
    let server = tree().message_limit(100, 100).build();
    let (mut admin, _bob, _carol) = trio(&server).await;
    for name in ["", "a>b", "tab\t", &"a".repeat(513)] {
        let denied = channel_state(&mut admin, create(0, name)).await;
        assert_denied(&denied, DenyType::ChannelName);
    }
    assert_eq!(server.channels().len(), 4);
    assert!(!channel_states(&channel_state(&mut admin, create(0, &"a".repeat(512))).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_sibling_name_is_refused_and_so_is_the_channel_itself() {
    // `Messages.cpp:1371-1380`: the siblings of the target parent are searched, the channel being renamed
    // included, so renaming to the current name is refused too.
    let server = tree().build();
    let (mut admin, _bob, _carol) = trio(&server).await;
    assert_denied(
        &channel_state(&mut admin, create(0, "lobby")).await,
        DenyType::ChannelName,
    );
    assert!(!channel_states(&channel_state(&mut admin, create(1, "lobby")).await).is_empty());

    let mut rename = edit(1);
    rename.name = Some("lobby".into());
    assert_denied(&channel_state(&mut admin, rename).await, DenyType::ChannelName);
    let mut rename = edit(1);
    rename.name = Some("other".into());
    assert_denied(&channel_state(&mut admin, rename).await, DenyType::ChannelName);
    let mut rename = edit(1);
    rename.name = Some("hall".into());
    assert_eq!(channel_states(&channel_state(&mut admin, rename).await).len(), 1);
    assert_eq!(channel(&server, 1).name, "hall");
}

#[tokio::test(start_paused = true)]
async fn the_nesting_limit_is_ten_levels() {
    // `Server::canNest` (`Server.cpp:2572-2577`), limit 10 (`Meta.cpp:142`): a channel may sit at level 10.
    let mut builder = FakeServer::builder().permission_policy(admin_policy());
    for level in 1..=10u32 {
        builder = builder.channel(level, level - 1, format!("level{level}"));
    }
    let server = builder.build();
    let mut admin = join(&server, "admin").await;
    window(&mut admin).await;
    let denied = channel_state(&mut admin, create(10, "too deep")).await;
    assert_denied(&denied, DenyType::NestingLimit);
    assert!(!channel_states(&channel_state(&mut admin, create(9, "fits")).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_channel_count_limit_is_a_thousand() {
    // `Messages.cpp:1384-1390`, limit 1000 counting the root (`Meta.cpp:143`).
    let mut builder = FakeServer::builder().permission_policy(admin_policy());
    for id in 1..=998u32 {
        builder = builder.channel(id, 0, format!("c{id}"));
    }
    let server = builder.build();
    let mut admin = join(&server, "admin").await;
    window(&mut admin).await;
    assert!(!channel_states(&channel_state(&mut admin, create(0, "last")).await).is_empty());
    assert_eq!(server.channels().len(), 1000);
    assert_denied(
        &channel_state(&mut admin, create(0, "one more")).await,
        DenyType::ChannelCountLimit,
    );
}

#[tokio::test(start_paused = true)]
async fn creation_without_a_parent_or_a_name_changes_nothing() {
    // `Messages.cpp:1392-1394`: neither answer nor token (the token is taken before, at `:1329`).
    let server = tree().build();
    let (mut admin, _bob, _carol) = trio(&server).await;
    let mut no_name = create(0, "x");
    no_name.name = None;
    assert!(channel_state(&mut admin, no_name).await.is_empty());
    let mut no_parent = create(0, "x");
    no_parent.parent = None;
    assert!(channel_state(&mut admin, no_parent).await.is_empty());
    assert!(
        channel_state(&mut admin, create(99, "x")).await.is_empty(),
        "unknown parent"
    );
    let mut unknown = edit(99);
    unknown.name = Some("x".into());
    assert!(channel_state(&mut admin, unknown).await.is_empty(), "unknown channel");
    assert_eq!(server.channels().len(), 4);
}

#[tokio::test(start_paused = true)]
async fn only_creation_is_rate_limited() {
    // `RATELIMIT` only in the branch without a channel id (`Messages.cpp:1328-1330`); the handshake's `Version`
    // already took one token.
    let server = tree().message_limit(1, 3).build();
    let mut admin = join(&server, "admin").await;
    window(&mut admin).await;
    assert!(!channel_states(&channel_state(&mut admin, create(0, "a")).await).is_empty());
    assert!(!channel_states(&channel_state(&mut admin, create(0, "b")).await).is_empty());
    // The third message of the burst is dropped silently, not denied.
    assert!(channel_state(&mut admin, create(0, "c")).await.is_empty());
    assert!(!server.channels().iter().any(|c| c.name == "c"));
    // Edits are not limited.
    for position in 0..5 {
        let mut edit = edit(1);
        edit.position = Some(position);
        assert_eq!(channel_states(&channel_state(&mut admin, edit).await).len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_temporary_channel_moves_its_creator_in_and_goes_when_empty() {
    // `Messages.cpp:1444-1455`; a temporary channel takes an id like any other, one above the highest persistent one
    // (`Server::addChannel` of v1.5.939).
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    let mut request = create(0, "pop-up");
    request.temporary = Some(true);
    let own = channel_state(&mut admin, request).await;
    let top = 4;
    let kinds: Vec<&str> = own
        .iter()
        .filter_map(|m| match m {
            Message::ChannelState(_) => Some("channel"),
            Message::UserState(_) => Some("user"),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, ["channel", "user"], "the channel first, then the move: {own:?}");
    let Some(Message::UserState(moved)) = own.iter().find(|m| matches!(m, Message::UserState(_))) else {
        panic!("{own:?}");
    };
    assert_eq!((moved.session, moved.channel_id), (Some(admin.session), Some(top)));
    assert!(channel(&server, top).temporary);
    assert_eq!(user_channel(&server, admin.session), top);
    assert_eq!(channel_states(&window(&mut bob).await).len(), 1);

    // A second one takes the same id once the first is gone, and a temporary channel cannot be a parent.
    enter(&mut admin, 0).await;
    assert!(!has_channel(&server, top), "left empty, the channel is removed");
    let mut next = create(0, "second");
    next.temporary = Some(true);
    channel_state(&mut admin, next).await;
    assert!(has_channel(&server, top), "the freed id is taken again");
    let under_temporary = channel_state(&mut admin, create(top, "child")).await;
    assert_denied(&under_temporary, DenyType::TemporaryChannel);
}

#[tokio::test(start_paused = true)]
async fn a_persistent_channel_skips_the_id_of_a_live_temporary_one() {
    // `Server::addChannel`: `while (qhChannels.contains(id)) ++id`, "temporary channels might complicate this".
    let server = tree().build();
    let (mut admin, _bob, _carol) = trio(&server).await;
    let mut request = create(0, "pop-up");
    request.temporary = Some(true);
    channel_state(&mut admin, request).await;
    assert!(channel(&server, 4).temporary);
    channel_state(&mut admin, create(0, "after")).await;
    assert_eq!(channel(&server, 5).name, "after", "4 holds the temporary channel");
    let mut second = create(0, "another");
    second.temporary = Some(true);
    channel_state(&mut admin, second).await;
    assert_eq!(
        channel(&server, 6).name,
        "another",
        "5 is persistent now, so the next temporary id is 6"
    );
}

#[tokio::test(start_paused = true)]
async fn the_creator_gets_write_on_the_channel_it_made() {
    // `Messages.cpp:1397-1413`: an `admin` group member (registered) or an ACL naming the certificate gives the
    // creator `Write | Traverse` on the channel, and only there.
    let policy = PermissionPolicy::new(|subject, _, bit| {
        perm::DEFAULT_GRANT & bit != 0 || (subject.name == "bob" && perm::MAKE_CHANNEL & bit != 0)
    });
    let server = tree()
        .permission_policy(policy)
        .register(Registration::new(5, "bob").password("pw"))
        .build();
    let (_admin, mut bob, mut carol) = trio_with_bob_registered(&server).await;
    channel_state(&mut bob, create(0, "mine")).await;
    let mut rename = edit(4);
    rename.name = Some("renamed".into());
    assert_eq!(channel_states(&channel_state(&mut bob, rename).await).len(), 1);
    assert_eq!(channel(&server, 4).name, "renamed");
    // Not on a channel somebody else made.
    let mut rename = edit(1);
    rename.name = Some("mine too".into());
    assert_permission_denied(&channel_state(&mut bob, rename).await, bob.session, 1, perm::WRITE);
    // Carol, who has no such ACL, cannot touch it either.
    window(&mut carol).await;
    let mut rename = edit(4);
    rename.name = Some("stolen".into());
    assert_permission_denied(&channel_state(&mut carol, rename).await, carol.session, 4, perm::WRITE);
}

async fn trio_with_bob_registered(server: &FakeServer) -> (Peer, Peer, Peer) {
    let mut admin = join(server, "admin").await;
    let (id, client, outcome) = crate::selftest_users::login_as(server, None, "bob", Some("pw"))
        .await
        .unwrap();
    let mut bob = Peer {
        id,
        client,
        session: outcome.session,
    };
    let mut carol = join(server, "carol").await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    (admin, bob, carol)
}

#[tokio::test(start_paused = true)]
async fn an_unregistered_creator_is_named_by_its_certificate() {
    let policy = PermissionPolicy::new(|subject, _, bit| {
        perm::DEFAULT_GRANT & bit != 0 || (subject.name == "bob" && perm::MAKE_CHANNEL & bit != 0)
    });
    let server = tree().permission_policy(policy).build();
    let (_admin, mut bob, _carol) = trio(&server).await;
    channel_state(&mut bob, create(0, "mine")).await;
    let mut position = edit(4);
    position.position = Some(3);
    assert_eq!(channel_states(&channel_state(&mut bob, position).await).len(), 1);
    assert_eq!(channel(&server, 4).position, 3);
    // The same user holds nothing on the lobby.
    let mut position = edit(1);
    position.position = Some(3);
    assert_permission_denied(&channel_state(&mut bob, position).await, bob.session, 1, perm::WRITE);
}

// ---- descriptions and blobs ---------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn long_descriptions_travel_as_a_hash_and_short_ones_inline() {
    // `Messages.cpp:1428-1431`, `:1595-1598` with `Server::hashAssign` (`Server.cpp:2481-2495`).
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    let mut short = create(0, "short");
    short.description = Some("hello".into());
    let made = channel_state(&mut admin, short).await;
    assert_eq!(channel_states(&made)[0].description.as_deref(), Some("hello"));
    assert_eq!(channel_states(&made)[0].description_hash, None);
    window(&mut bob).await;

    let long = "x".repeat(200);
    let mut with_hash = create(0, "long");
    with_hash.description = Some(long.clone());
    let made = channel_state(&mut admin, with_hash).await;
    let state = channel_states(&made)[0].clone();
    assert_eq!(state.description, None);
    assert_eq!(state.description_hash.as_ref().map(Vec::len), Some(20));
    assert_eq!(channel(&server, 5).description, long, "the server keeps the text");
    assert_eq!(channel_states(&window(&mut bob).await)[0].description, None);

    // An edit that sets a long description is hashed the same way.
    let mut edit_long = edit(4);
    edit_long.description = Some(long.clone());
    let echoed = channel_state(&mut admin, edit_long).await;
    assert_eq!(channel_states(&echoed)[0].description, None);
    assert!(channel_states(&echoed)[0].description_hash.is_some());
}

#[tokio::test(start_paused = true)]
async fn a_description_over_the_text_limit_is_refused() {
    // `Messages.cpp:1342-1351`: `TextTooLong`, before any permission check.
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    server.set_text_limits(false, 10, 0);
    let mut long = create(0, "long");
    long.description = Some("x".repeat(11));
    assert_denied(&channel_state(&mut admin, long).await, DenyType::TextTooLong);
    let mut edit_long = edit(1);
    edit_long.description = Some("x".repeat(11));
    assert_denied(&channel_state(&mut bob, edit_long).await, DenyType::TextTooLong);
    assert_eq!(server.channels().len(), 4);
}

// ---- edits --------------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn edits_need_write_and_are_broadcast_as_sent() {
    // `Messages.cpp:1457-1488`, `:1595-1606`: the message goes out unchanged apart from the cleared `links`.
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    let mut request = edit(1);
    request.name = Some("hall".into());
    request.position = Some(2);
    request.max_users = Some(5);
    request.links = vec![3];
    let own = channel_state(&mut admin, request.clone()).await;
    let seen = window(&mut bob).await;
    request.links.clear();
    for messages in [own, seen] {
        assert_eq!(messages, [Message::ChannelState(request.clone())]);
    }
    let hall = channel(&server, 1);
    assert_eq!((hall.name.as_str(), hall.position, hall.max_users), ("hall", 2, 5));
    assert!(hall.links.is_empty(), "the full list of a client is ignored");

    for (field, request) in [
        (
            "name",
            proto::ChannelState {
                name: Some("x".into()),
                ..edit(2)
            },
        ),
        (
            "description",
            proto::ChannelState {
                description: Some("x".into()),
                ..edit(2)
            },
        ),
        (
            "position",
            proto::ChannelState {
                position: Some(1),
                ..edit(2)
            },
        ),
        (
            "max_users",
            proto::ChannelState {
                max_users: Some(1),
                ..edit(2)
            },
        ),
    ] {
        let denied = channel_state(&mut bob, request).await;
        assert_permission_denied(&denied, bob.session, 2, perm::WRITE);
        assert_eq!(channel(&server, 2).name, "deep", "{field}");
    }
    assert_eq!(channel(&server, 2).max_users, 0);
}

#[tokio::test(start_paused = true)]
async fn the_root_cannot_be_renamed_even_by_an_administrator() {
    // `Messages.cpp:1461-1465`: `c->iId == 0`; position and description of the root may be edited.
    let server = tree().build();
    let (mut admin, _bob, _carol) = trio(&server).await;
    let mut rename = edit(0);
    rename.name = Some("renamed".into());
    assert_permission_denied(&channel_state(&mut admin, rename).await, admin.session, 0, perm::WRITE);
    let mut position = edit(0);
    position.position = Some(1);
    assert_eq!(channel_states(&channel_state(&mut admin, position).await).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn moving_a_channel_follows_the_checks_of_msg_channel_state() {
    // `Messages.cpp:1480-1520`, `:1561-1568`.
    let server = tree().channel(4, 0, "pop").temporary(4).build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    let move_to = |channel: u32, parent: u32| proto::ChannelState {
        parent: Some(parent),
        ..edit(channel)
    };
    // The same parent, and a parent below the channel itself, are ignored without a word.
    assert!(channel_state(&mut admin, move_to(2, 1)).await.is_empty());
    assert!(channel_state(&mut admin, move_to(1, 2)).await.is_empty());
    assert!(channel_state(&mut admin, move_to(1, 1)).await.is_empty());
    assert!(
        channel_state(&mut admin, move_to(0, 1)).await.is_empty(),
        "the root never moves"
    );
    // A temporary parent is refused.
    assert_denied(
        &channel_state(&mut admin, move_to(2, 4)).await,
        DenyType::TemporaryChannel,
    );
    // Without `Write` on the channel (the default grant lacks `MakeChannel` too, but the first check wins).
    assert_permission_denied(
        &channel_state(&mut bob, move_to(2, 0)).await,
        bob.session,
        2,
        perm::WRITE,
    );
    // The name is looked up among the siblings at the destination.
    let server_clash = channel_state(
        &mut admin,
        proto::ChannelState {
            name: Some("lobby".into()),
            ..move_to(2, 0)
        },
    )
    .await;
    assert_denied(&server_clash, DenyType::ChannelName);

    let moved = channel_state(&mut admin, move_to(2, 3)).await;
    assert_eq!(channel_states(&moved).len(), 1);
    assert_eq!(channel(&server, 2).parent, Some(3));
    assert_eq!(channel_states(&window(&mut bob).await).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_move_needs_make_channel_in_the_new_parent() {
    // `Messages.cpp:1499-1507`: after `Write` on the channel, `MakeChannel` (`MakeTempChannel` for a temporary
    // channel) in the destination, named with the destination as the channel of the denial.
    let policy = PermissionPolicy::new(|subject, channel, bit| {
        subject.name == "admin"
            || perm::DEFAULT_GRANT & bit != 0
            || (subject.name == "bob" && channel == 2 && perm::WRITE & bit != 0)
    });
    let server = tree().permission_policy(policy).build();
    let (_admin, mut bob, _carol) = trio(&server).await;
    let request = proto::ChannelState {
        parent: Some(3),
        ..edit(2)
    };
    assert_permission_denied(
        &channel_state(&mut bob, request).await,
        bob.session,
        3,
        perm::MAKE_CHANNEL,
    );
    assert_eq!(channel(&server, 2).parent, Some(1));
}

#[tokio::test(start_paused = true)]
async fn a_move_respects_the_nesting_limit_by_the_depth_of_the_moved_subtree() {
    // `canNest(p, c)`: the level of the destination plus the depth of the subtree (`Server.cpp:2572-2577`).
    let mut builder = FakeServer::builder().permission_policy(admin_policy());
    for level in 1..=8u32 {
        builder = builder.channel(level, level - 1, format!("level{level}"));
    }
    // A subtree of depth 2 under the root: 20 > 21 > 22.
    builder = builder.channel(20, 0, "t0").channel(21, 20, "t1").channel(22, 21, "t2");
    let server = builder.build();
    let mut admin = join(&server, "admin").await;
    window(&mut admin).await;
    let into = |parent: u32| proto::ChannelState {
        parent: Some(parent),
        ..edit(20)
    };
    // Level 8 plus depth 2 is 10, not below the limit.
    assert_denied(&channel_state(&mut admin, into(8)).await, DenyType::NestingLimit);
    // Level 7 plus depth 2 is 9.
    assert_eq!(channel_states(&channel_state(&mut admin, into(7)).await).len(), 1);
    assert_eq!(channel(&server, 20).parent, Some(7));
}

#[tokio::test(start_paused = true)]
async fn links_are_added_before_they_are_removed_and_checked_first() {
    // `Messages.cpp:1522-1557`, `:1578-1584`.
    let policy = PermissionPolicy::new(|subject, channel, bit| {
        subject.name == "admin"
            || perm::DEFAULT_GRANT & bit != 0
            || (subject.name == "bob" && channel != 3 && (perm::LINK_CHANNEL | perm::WRITE) & bit != 0)
    });
    let server = tree().permission_policy(policy).build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    let link = |channel: u32, add: &[u32], remove: &[u32]| proto::ChannelState {
        links_add: add.to_vec(),
        links_remove: remove.to_vec(),
        ..edit(channel)
    };

    let echoed = channel_state(&mut admin, link(1, &[2, 3], &[])).await;
    assert_eq!(echoed, [Message::ChannelState(link(1, &[2, 3], &[]))]);
    assert_eq!(channel(&server, 1).links, [2, 3]);
    assert_eq!(channel(&server, 3).links, [1], "links are symmetric");
    window(&mut bob).await;

    // Adding and removing the same channel in one message ends unlinked: the additions come first.
    channel_state(&mut admin, link(1, &[2], &[2])).await;
    assert_eq!(channel(&server, 1).links, [3], "added, then removed");
    channel_state(&mut admin, link(1, &[], &[3])).await;
    assert!(channel(&server, 1).links.is_empty());

    // An unknown channel anywhere in the message applies nothing and says nothing.
    assert!(channel_state(&mut admin, link(1, &[2, 99], &[])).await.is_empty());
    assert!(channel_state(&mut admin, link(1, &[2], &[99])).await.is_empty());
    assert!(channel(&server, 1).links.is_empty());

    // `LinkChannel` is needed in the edited channel and in every channel to link.
    window(&mut bob).await;
    let denied = channel_state(&mut bob, link(1, &[3], &[])).await;
    assert_permission_denied(&denied, bob.session, 3, perm::LINK_CHANNEL);
    let denied = channel_state(&mut bob, link(3, &[1], &[])).await;
    assert_permission_denied(&denied, bob.session, 3, perm::LINK_CHANNEL);
    assert!(channel(&server, 1).links.is_empty());
    assert_eq!(
        channel_states(&channel_state(&mut bob, link(1, &[2], &[])).await).len(),
        1
    );
    assert_eq!(channel(&server, 1).links, [2]);
}

// ---- removal ------------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn removing_a_channel_checks_write_and_forbids_the_root() {
    // `Messages.cpp:1613-1630`.
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    assert!(channel_remove(&mut admin, 99).await.is_empty(), "unknown channel");
    assert_permission_denied(&channel_remove(&mut bob, 3).await, bob.session, 3, perm::WRITE);
    assert_permission_denied(&channel_remove(&mut admin, 0).await, admin.session, 0, perm::WRITE);
    assert!(has_channel(&server, 3) && has_channel(&server, 0));

    let removed = channel_remove(&mut admin, 3).await;
    assert_eq!(
        removed,
        [Message::ChannelRemove(proto::ChannelRemove { channel_id: 3 })]
    );
    assert_eq!(window(&mut bob).await, removed, "everybody is told");
    assert!(!has_channel(&server, 3));
}

#[tokio::test(start_paused = true)]
async fn the_cascade_removes_children_first_and_moves_their_users_up() {
    // `Server::removeChannel` (`Server.cpp:1996-2075`): children before the parent, each with the move of its
    // users and its own `ChannelRemove`; users land in the parent of the channel that was asked for.
    let server = tree().channel(4, 2, "deeper").build();
    let (mut admin, mut bob, mut carol) = trio(&server).await;
    enter(&mut bob, 4).await;
    enter(&mut carol, 2).await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    let own = channel_remove(&mut admin, 1).await;
    assert_eq!(
        cascade(&own),
        [
            format!("move {}->0", bob.session),
            "remove 4".to_owned(),
            format!("move {}->0", carol.session),
            "remove 2".to_owned(),
            "remove 1".to_owned(),
        ]
    );
    assert_eq!(
        cascade(&window(&mut bob).await),
        cascade(&own),
        "everybody sees the same"
    );
    assert_eq!(
        server.channels().iter().map(|c| c.id).collect::<Vec<_>>(),
        [0, 3],
        "the subtree is gone"
    );
    assert_eq!(user_channel(&server, bob.session), 0);
    assert_eq!(user_channel(&server, carol.session), 0);
}

#[tokio::test(start_paused = true)]
async fn users_land_in_the_destination_when_the_removed_channel_is_a_leaf() {
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    enter(&mut bob, 2).await;
    window(&mut admin).await;
    let own = channel_remove(&mut admin, 2).await;
    assert_eq!(
        cascade(&own),
        [format!("move {}->1", bob.session), "remove 2".to_owned()]
    );
    assert_eq!(user_channel(&server, bob.session), 1);
}

#[tokio::test(start_paused = true)]
async fn the_cascade_climbs_past_a_channel_the_user_may_not_enter() {
    // `Server.cpp:2024-2029`: while the target has a parent and the user lacks `Enter` there, or the channel is
    // full, the user goes one level up.
    let policy = PermissionPolicy::new(|subject, channel, bit| {
        subject.name == "admin"
            || (perm::DEFAULT_GRANT & !perm::ENTER & bit != 0)
            || (perm::ENTER & bit != 0 && !(subject.name == "bob" && channel == 1))
    });
    let server = tree().channel(4, 2, "deeper").permission_policy(policy).build();
    let (mut admin, mut bob, mut carol) = trio(&server).await;
    // `bob` may not enter the lobby; the admin moves him in (a move needs `Move`, which the admin has).
    command(
        &mut admin,
        proto::UserState {
            session: Some(bob.session),
            channel_id: Some(4),
            ..Default::default()
        },
    )
    .await;
    enter(&mut carol, 4).await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    // Removing `deeper`'s parent `deep` sends both to `lobby`; `bob` climbs on to the root.
    let own = channel_remove(&mut admin, 2).await;
    assert_eq!(
        cascade(&own),
        [
            format!("move {}->0", bob.session),
            format!("move {}->1", carol.session),
            "remove 4".to_owned(),
            "remove 2".to_owned(),
        ]
    );
    assert_eq!(user_channel(&server, bob.session), 0);
    assert_eq!(user_channel(&server, carol.session), 1);
}

#[tokio::test(start_paused = true)]
async fn the_cascade_climbs_past_a_full_channel() {
    let server = tree().channel(4, 2, "deeper").channel_max_users(1, 1).build();
    let (mut admin, mut bob, mut carol) = trio(&server).await;
    enter(&mut carol, 1).await;
    enter(&mut bob, 4).await;
    for peer in [&mut admin, &mut bob, &mut carol] {
        window(peer).await;
    }
    // The destination `lobby` holds `carol`, its only place.
    channel_remove(&mut admin, 2).await;
    assert_eq!(user_channel(&server, bob.session), 0, "the lobby is full, so the root");
    assert_eq!(user_channel(&server, carol.session), 1);
}

#[tokio::test(start_paused = true)]
async fn a_user_who_may_write_ignores_the_limit_of_the_destination() {
    // `isChannelFull` is false for a user holding `Write` in the channel (`Server.cpp:2559-2562`).
    let server = tree().channel_max_users(1, 1).build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    enter(&mut bob, 1).await;
    enter(&mut admin, 2).await;
    for peer in [&mut admin, &mut bob] {
        window(peer).await;
    }
    channel_remove(&mut admin, 2).await;
    assert_eq!(
        user_channel(&server, admin.session),
        1,
        "the lobby is full, the administrator enters anyway"
    );
    assert_eq!(user_channel(&server, bob.session), 1);
}

#[tokio::test(start_paused = true)]
async fn links_of_a_removed_channel_vanish_without_a_message() {
    // `chan->unlink(nullptr)` (`Server.cpp:1996-2002`) touches no client.
    let server = tree().build();
    let (mut admin, mut bob, _carol) = trio(&server).await;
    channel_state(
        &mut admin,
        proto::ChannelState {
            links_add: vec![3],
            ..edit(2)
        },
    )
    .await;
    window(&mut bob).await;
    let own = channel_remove(&mut admin, 2).await;
    assert_eq!(own, [Message::ChannelRemove(proto::ChannelRemove { channel_id: 2 })]);
    assert!(channel(&server, 3).links.is_empty());
}

#[tokio::test(start_paused = true)]
async fn removal_is_dropped_by_a_read_only_server() {
    // `Server.cpp:1817-1857`: `ChannelRemove` and `ChannelState` do not pass the database filter.
    let server = tree().build();
    let (mut admin, _bob, _carol) = trio(&server).await;
    server.set_read_only(true);
    assert!(channel_remove(&mut admin, 3).await.is_empty());
    assert!(channel_state(&mut admin, create(0, "x")).await.is_empty());
    assert!(has_channel(&server, 3));
}
