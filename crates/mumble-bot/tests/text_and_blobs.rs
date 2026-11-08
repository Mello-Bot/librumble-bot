#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]
//! Texts and blobs against the fake server: every scenario of `scenarios::{text, blob}` on the fake, plus what only
//! the fake can show (what is sent, local refusals, silent drops, the caches and the on-disk store).

mod scenarios;
mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use bytes::Bytes;
use mumble_bot::command::{CommandError, DenialKind, NoEffectReason, Outcome, TextOutcome, TextTarget};
use mumble_bot::event::Event;
use mumble_bot::ids::{ChannelId, Permissions, SessionId};
use mumble_bot_fake::{PermissionPolicy, perm};
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp::{UserRemove, UserState};
use scenarios::{ADMIN_PREFIX, Backend, FakeBackend, Role, TestBot, blob, text};
use support::{event_where, settle};
use tokio::time::{sleep, timeout};

macro_rules! on_the_fake {
    ($module:ident: $($name:ident),* $(,)?) => {
        $(
            #[tokio::test(start_paused = true)]
            async fn $name() {
                $module::$name(&FakeBackend::new()).await;
            }
        )*
    };
}

on_the_fake!(text:
    text_to_a_user_is_received,
    text_to_channels_reaches_their_users,
    text_burst_of_20_all_delivered,
    texts_refused_locally,
    invalid_utf8_text_does_not_disconnect,
);
on_the_fake!(blob: user_comment_is_read_inline_fetched_and_empty);

// ---- helpers ------------------------------------------------------------------------------------------------

/// A comment, texture or description long enough to be announced as a hash.
fn long_text(fill: char) -> String {
    format!("<p>{}</p>", fill.to_string().repeat(300))
}

fn blob_requests(backend: &FakeBackend, bot: &TestBot) -> usize {
    backend
        .server
        .received_messages(bot.conn.unwrap())
        .iter()
        .filter(|message| matches!(message, Message::RequestBlob(_)))
        .count()
}

fn texts_sent(backend: &FakeBackend, bot: &TestBot) -> Vec<String> {
    backend
        .server
        .received_messages(bot.conn.unwrap())
        .into_iter()
        .filter_map(|message| match message {
            Message::TextMessage(text) => Some(text.message),
            _ => None,
        })
        .collect()
}

/// A fake with a user `bob` (session 7) in the lobby holding a long comment, a long texture, and a lobby with a
/// long description.
fn with_blobs() -> FakeBackend {
    FakeBackend::with(|builder| {
        builder
            .user(7, "bob", 1)
            .user_comment(7, &long_text('c'))
            .user_texture(7, &[7_u8; 200])
            .channel_description(1, &long_text('d'))
    })
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mumble-bot-it-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // The directory may never have been created.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The file the store keeps `hash_hex` in for a server `host:port`.
fn stored_file(dir: &Path, host: &str, port: u16, hash_hex: &str) -> PathBuf {
    dir.join(format!("{host}_{port}")).join(&hash_hex[..2]).join(hash_hex)
}

async fn wait_for_file(path: &Path) {
    for _ in 0..1000 {
        if path.is_file() {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("{} was not written", path.display());
}

// ---- texts --------------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn over_limit_text_is_rejected_locally() {
    let backend = FakeBackend::with(|builder| builder.text_limits(false, 40, 0));
    let admin = backend.bot(Role::Privileged).await;
    let error = admin
        .bot
        .send_text(TextTarget::Channel(backend.lobby()), "x".repeat(41))
        .await
        .unwrap_err();
    assert!(matches!(error, CommandError::Rejected(_)), "{error:?}");
    assert!(texts_sent(&backend, &admin).is_empty(), "nothing was sent");
    // At the limit it goes out.
    let outcome = admin
        .bot
        .send_text(TextTarget::Channel(backend.lobby()), "x".repeat(40))
        .await
        .unwrap();
    assert_eq!(outcome, TextOutcome::NotRefused);
    assert_eq!(texts_sent(&backend, &admin).len(), 1);
    assert_eq!(admin.bot.stats().commands.failed, 1);
}

#[tokio::test(start_paused = true)]
async fn empty_text_is_invalid_argument() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    let error = admin
        .bot
        .send_text(TextTarget::User(admin.session), String::new())
        .await
        .unwrap_err();
    assert!(matches!(error, CommandError::InvalidArgument(_)), "{error:?}");
    assert!(texts_sent(&backend, &admin).is_empty());
}

#[tokio::test(start_paused = true)]
async fn text_to_current_channel_resolves_own_channel() {
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    admin
        .bot
        .join_channel(backend.music())
        .await
        .unwrap()
        .applied()
        .unwrap();
    settle().await;
    let outcome = admin
        .bot
        .send_text(TextTarget::CurrentChannel, "here".to_owned())
        .await
        .unwrap();
    assert_eq!(outcome, TextOutcome::NotRefused);
    let sent = backend
        .server
        .received_messages(admin.conn.unwrap())
        .into_iter()
        .find_map(|message| match message {
            Message::TextMessage(text) => Some(text),
            _ => None,
        })
        .expect("a text was sent");
    assert_eq!(sent.channel_id, [backend.music().0]);
    assert!(sent.session.is_empty() && sent.tree_id.is_empty());
}

#[tokio::test(start_paused = true)]
async fn text_to_a_tree_reaches_the_sub_channels() {
    let backend = FakeBackend::with(|builder| builder.channel(3, 1, "Deep"));
    let admin = backend.bot(Role::Privileged).await;
    let mut deep = backend.bot(Role::Target).await;
    deep.bot.join_channel(ChannelId(3)).await.unwrap().applied().unwrap();
    settle().await;
    let outcome = admin
        .bot
        .send_text(TextTarget::Tree(backend.lobby()), "to all".to_owned())
        .await
        .unwrap();
    assert_eq!(outcome, TextOutcome::NotRefused);
    let envelope = event_where(&mut deep.events, |event| matches!(event, Event::TextMessage(_))).await;
    let Event::TextMessage(received) = &envelope.event else {
        panic!("{envelope:?}");
    };
    assert_eq!(received.html, "to all");
    assert_eq!(received.trees, [backend.lobby()]);
}

#[tokio::test(start_paused = true)]
async fn w8_text_denial_is_reported() {
    // The policy takes `TextMessage` away from names that start with "mute".
    let backend = FakeBackend::with(|builder| {
        builder.permission_policy(PermissionPolicy::new(|subject, _, bit| {
            if subject.name.starts_with("mute") {
                perm::DEFAULT_GRANT & !perm::TEXT_MESSAGE & bit != 0
            } else {
                scenarios::admin_policy().allows(subject, 0, bit)
            }
        }))
    });
    let silenced = backend.bot_with("mute1", |config| config).await;
    let outcome = silenced
        .bot
        .send_text(TextTarget::Channel(backend.lobby()), "hello".to_owned())
        .await
        .unwrap();
    let TextOutcome::Denied(denial) = outcome else {
        panic!("expected a denial, got {outcome:?}");
    };
    let DenialKind::Permission {
        permission, subject, ..
    } = denial.kind
    else {
        panic!("expected a permission denial: {denial:?}");
    };
    assert!(permission.contains(Permissions::TEXT_MESSAGE));
    assert_eq!(subject, Some(silenced.session));
    assert_eq!(silenced.bot.stats().commands.denied, 1);
}

#[tokio::test(start_paused = true)]
async fn w8_server_side_text_too_long_is_reported() {
    // The server's limit shrinks without the bot being told, so its own check lets the text through.
    let backend = FakeBackend::new();
    let admin = backend.bot(Role::Privileged).await;
    backend.server.set_text_limits(true, 20, 0);
    let outcome = admin
        .bot
        .send_text(
            TextTarget::Channel(backend.lobby()),
            "<b>this text is longer than twenty</b>".to_owned(),
        )
        .await
        .unwrap();
    let TextOutcome::Denied(denial) = outcome else {
        panic!("expected a denial, got {outcome:?}");
    };
    assert_eq!(denial.kind, DenialKind::TextTooLong);
}

#[tokio::test(start_paused = true)]
async fn text_rate_limited_drop_is_indistinguishable() {
    // The server's bucket is smaller than the bot's configuration: the drops are silent and the bot cannot tell.
    let backend = FakeBackend::with(|builder| builder.message_limit(1, 2));
    let sender = backend.bot(Role::Privileged).await;
    let mut receiver = backend.bot(Role::Target).await;
    let sends: Vec<_> = (0..5)
        .map(|number| {
            let bot = sender.bot.clone();
            let session = receiver.session;
            tokio::spawn(async move { bot.send_text(TextTarget::User(session), format!("t{number}")).await })
        })
        .collect();
    for send in sends {
        assert_eq!(send.await.unwrap().unwrap(), TextOutcome::NotRefused);
    }
    settle().await;
    let mut delivered = 0;
    while timeout(
        Duration::from_millis(100),
        event_where(&mut receiver.events, |event| matches!(event, Event::TextMessage(_))),
    )
    .await
    .is_ok()
    {
        delivered += 1;
    }
    assert!(delivered < 5, "the server dropped some: {delivered}");
    assert!(delivered >= 1);
}

#[tokio::test(start_paused = true)]
async fn text_to_departed_session_is_target_gone() {
    let backend = FakeBackend::with(|builder| builder.user(7, "bob", 1).user(8, format!("{ADMIN_PREFIX}-mod"), 1));
    let admin = backend.bot(Role::Privileged).await;
    let conn = admin.conn.unwrap();
    let index = backend.server.received(conn).len();
    backend.server.before_frame(conn, index, |server| {
        server
            .act_as(
                8,
                Message::UserRemove(UserRemove {
                    session: 7,
                    ..UserRemove::default()
                }),
            )
            .unwrap();
    });
    let outcome = admin
        .bot
        .send_text(TextTarget::User(SessionId(7)), "gone".to_owned())
        .await
        .unwrap();
    assert_eq!(outcome, TextOutcome::TargetGone);
}

// ---- blobs --------------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn inline_comment_needs_no_request() {
    let backend = FakeBackend::with(|builder| {
        builder
            .user(7, "bob", 1)
            .user_comment(7, "<b>hi</b>")
            .user_texture(7, &[1, 2, 3])
            .channel_description(1, "<i>lobby</i>")
    });
    let admin = backend.bot(Role::Privileged).await;
    let comment = admin.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(&*comment, "<b>hi</b>");
    let texture = admin.bot.user_texture(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(texture, Bytes::from_static(&[1, 2, 3]));
    let description = admin
        .bot
        .channel_description(backend.lobby())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(&*description, "<i>lobby</i>");
    assert_eq!(
        blob_requests(&backend, &admin),
        0,
        "inline content is in the state already"
    );
    assert_eq!(admin.bot.stats().commands.applied, 3);
}

#[tokio::test(start_paused = true)]
async fn an_absent_blob_is_empty_and_an_absent_target_is_refused() {
    let backend = FakeBackend::with(|builder| builder.user(7, "bob", 1));
    let admin = backend.bot(Role::Privileged).await;
    assert_eq!(
        admin.bot.user_comment(SessionId(7)).await.unwrap(),
        Outcome::NoEffect(NoEffectReason::Empty)
    );
    assert_eq!(
        admin.bot.user_texture(SessionId(7)).await.unwrap(),
        Outcome::NoEffect(NoEffectReason::Empty)
    );
    assert_eq!(
        admin.bot.channel_description(backend.music()).await.unwrap(),
        Outcome::NoEffect(NoEffectReason::Empty)
    );
    assert_eq!(blob_requests(&backend, &admin), 0);
    assert_eq!(
        admin.bot.user_comment(SessionId(99)).await.unwrap_err(),
        CommandError::UserNotPresent(SessionId(99))
    );
    assert_eq!(
        admin.bot.channel_description(ChannelId(99)).await.unwrap_err(),
        CommandError::ChannelNotPresent(ChannelId(99))
    );
}

#[tokio::test(start_paused = true)]
async fn cached_blob_needs_no_request() {
    let backend = with_blobs();
    let admin = backend.bot(Role::Privileged).await;
    let long = long_text('c');
    let first = admin.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(&*first, long);
    assert_eq!(blob_requests(&backend, &admin), 1);
    let second = admin.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(&*second, long);
    assert_eq!(
        blob_requests(&backend, &admin),
        1,
        "the second read came from the cache"
    );

    let texture = admin.bot.user_texture(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(texture, Bytes::from(vec![7_u8; 200]));
    let again = admin.bot.user_texture(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(again, texture);
    let description = admin
        .bot
        .channel_description(backend.lobby())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(&*description, long_text('d'));
    let again = admin
        .bot
        .channel_description(backend.lobby())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(again, description);
    assert_eq!(blob_requests(&backend, &admin), 3, "one request per distinct blob");
}

#[tokio::test(start_paused = true)]
async fn the_cache_survives_a_reconnect() {
    let backend = with_blobs();
    let admin = backend.bot(Role::Privileged).await;
    admin.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    let conn = admin.conn.unwrap();
    backend.server.drop_connection(conn).unwrap();
    admin.bot.wait_connected().await.unwrap();
    // `wait_connected` may still see the old status: wait for the new connection to be live.
    loop {
        settle().await;
        if backend.connector.last() != Some(conn) {
            break;
        }
    }
    admin.bot.wait_connected().await.unwrap();
    let new_conn = backend.connector.last().unwrap();
    let text = admin.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(&*text, long_text('c'));
    let again = backend
        .server
        .received_messages(new_conn)
        .iter()
        .filter(|message| matches!(message, Message::RequestBlob(_)))
        .count();
    assert_eq!(again, 0, "the bot's cache outlives the connection");
}

#[tokio::test(start_paused = true)]
async fn an_evicted_blob_is_requested_again() {
    let backend = FakeBackend::with(|builder| {
        builder
            .user(7, "bob", 1)
            .user(8, "carol", 1)
            .user_comment(7, &long_text('a'))
            .user_comment(8, &long_text('b'))
    });
    // The cache holds one of the two comments (about 310 bytes each).
    let admin = backend
        .bot_with("admin0", |mut config| {
            config.limits.blob_cache_bytes = 400;
            config.with_password(scenarios::ADMIN_PASSWORD)
        })
        .await;
    for session in [7, 8, 7] {
        admin
            .bot
            .user_comment(SessionId(session))
            .await
            .unwrap()
            .applied()
            .unwrap();
    }
    assert_eq!(
        blob_requests(&backend, &admin),
        3,
        "the first comment was evicted by the second"
    );
    admin.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(blob_requests(&backend, &admin), 3, "and the third read is cached again");
}

/// Texts queued with a lane full of blob misses are all written before the backlog of blob requests, not after it.
/// The bot has no blob cache and no blob directory, so every comment is a request to the server.
#[tokio::test(start_paused = true)]
async fn texts_are_not_starved_by_blob_misses() {
    // More than the window of 32, and with the texts fewer than the 64 requests the actor takes in one burst.
    const BLOBS: u32 = 50;
    const FIRST: u32 = 100;
    let backend = FakeBackend::with(|builder| {
        let mut builder = builder.max_users(BLOBS * 2 + 10);
        for number in 0..BLOBS {
            builder = builder
                .user(FIRST + number, format!("user{number}"), 1)
                .user_comment(FIRST + number, &format!("<p>{}{number}</p>", "x".repeat(300)));
        }
        builder
    });
    let admin = backend
        .bot_with("admin0", |mut config| {
            config.limits.blob_cache_bytes = 0;
            config.with_password(scenarios::ADMIN_PASSWORD)
        })
        .await;
    let blobs: Vec<_> = (0..BLOBS)
        .map(|number| {
            let bot = admin.bot.clone();
            tokio::spawn(async move { bot.user_comment(SessionId(FIRST + number)).await })
        })
        .collect();
    let texts: Vec<_> = (0..3)
        .map(|number| {
            let bot = admin.bot.clone();
            tokio::spawn(async move {
                bot.send_text(TextTarget::User(SessionId(FIRST)), format!("text {number}"))
                    .await
            })
        })
        .collect();
    for text in texts {
        let outcome = timeout(Duration::from_secs(10), text).await.unwrap().unwrap().unwrap();
        assert_eq!(outcome, TextOutcome::NotRefused);
    }
    for blob in blobs {
        blob.await.unwrap().unwrap().applied().unwrap();
    }
    let received = backend.server.received_messages(admin.conn.unwrap());
    let texts: Vec<usize> = received
        .iter()
        .enumerate()
        .filter(|(_, message)| matches!(message, Message::TextMessage(_)))
        .map(|(index, _)| index)
        .collect();
    let last_blob = received
        .iter()
        .rposition(|message| matches!(message, Message::RequestBlob(_)))
        .expect("blobs were requested");
    assert_eq!(
        received
            .iter()
            .filter(|message| matches!(message, Message::RequestBlob(_)))
            .count(),
        BLOBS as usize,
        "every comment was a miss"
    );
    assert_eq!(texts.len(), 3, "every text was written");
    assert!(
        texts.iter().all(|index| *index < last_blob),
        "every text ({texts:?}) was written before the last blob request (message {last_blob})"
    );
}

/// A burst larger than the actor's batch of requests is answered in full: the request that follows the last one of a
/// batch stays queued for the next round instead of being dropped (which answers its caller `Terminated`). The
/// comment of the bot itself is empty, so each command is answered at once without a lane or the server.
#[tokio::test(start_paused = true)]
async fn a_burst_over_the_request_batch_is_answered_in_full() {
    for burst in [1_usize, 63, 64, 65, 128, 129, 200] {
        let backend = FakeBackend::new();
        let admin = backend.bot(Role::Privileged).await;
        let calls: Vec<_> = (0..burst)
            .map(|_| {
                let bot = admin.bot.clone();
                let own = admin.session;
                tokio::spawn(async move { bot.user_comment(own).await })
            })
            .collect();
        for (index, call) in calls.into_iter().enumerate() {
            let outcome = timeout(Duration::from_secs(10), call)
                .await
                .unwrap()
                .unwrap()
                .unwrap_or_else(|error| panic!("request {index} of {burst} failed: {error:?}"));
            assert_eq!(
                outcome,
                Outcome::NoEffect(NoEffectReason::Empty),
                "request {index} of {burst}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn w9_blob_of_departed_user_is_target_gone() {
    let backend = with_blobs();
    let backend_admin = backend.bot(Role::Privileged).await;
    let conn = backend_admin.conn.unwrap();
    let helper = backend.bot_with("admin-mod", |config| config).await;
    let helper_session = helper.session.0;
    let index = backend.server.received(conn).len();
    backend.server.before_frame(conn, index, move |server| {
        server
            .act_as(
                helper_session,
                Message::UserRemove(UserRemove {
                    session: 7,
                    ..UserRemove::default()
                }),
            )
            .unwrap();
        // The socket close is handled after the next pong; here the user has to be gone before the request.
        server.flush_effects();
    });
    let outcome = backend_admin.bot.user_comment(SessionId(7)).await.unwrap();
    assert_eq!(outcome, Outcome::NoEffect(NoEffectReason::TargetGone));
}

#[tokio::test(start_paused = true)]
async fn w9_empty_blob_is_empty() {
    // The comment is cleared right before the request is processed, so the server has nothing to send.
    let backend = with_blobs();
    let admin = backend.bot(Role::Privileged).await;
    let conn = admin.conn.unwrap();
    let index = backend.server.received(conn).len();
    backend.server.before_frame(conn, index, |server| {
        server
            .act_as(
                7,
                Message::UserState(UserState {
                    session: Some(7),
                    comment: Some(String::new()),
                    ..UserState::default()
                }),
            )
            .unwrap();
    });
    let outcome = admin.bot.user_comment(SessionId(7)).await.unwrap();
    assert_eq!(outcome, Outcome::NoEffect(NoEffectReason::Empty));
}

#[tokio::test]
async fn no_blob_dir_keeps_memory_only() {
    let backend = with_blobs();
    let admin = backend.bot(Role::Privileged).await;
    admin.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    admin.bot.shutdown().await;
    // A bot without a directory fetches again.
    let other = backend.bot(Role::Privileged).await;
    other.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(blob_requests(&backend, &other), 1);
    assert_eq!(other.bot.stats().blob_writes_dropped, 0);
}

#[tokio::test]
async fn blob_on_disk_is_not_requested_after_restart() {
    let dir = TempDir::new();
    let backend = with_blobs();
    let first = backend
        .bot_with("reader1", |config| config.with_blob_dir(dir.path()))
        .await;
    let comment = first.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    let texture = first.bot.user_texture(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(blob_requests(&backend, &first), 2);
    let comment_hash = first.user(SessionId(7)).unwrap().comment.hash().unwrap().to_hex();
    let file = stored_file(dir.path(), "mumble.example.org", 64738, &comment_hash);
    wait_for_file(&file).await;
    assert_eq!(std::fs::read(&file).unwrap(), comment.as_bytes());
    let texture_hash = first.user(SessionId(7)).unwrap().texture.hash().unwrap().to_hex();
    wait_for_file(&stored_file(dir.path(), "mumble.example.org", 64738, &texture_hash)).await;
    first.bot.shutdown().await;

    // A restarted bot reads both from the disk, then from memory: the file may even disappear.
    let second = backend
        .bot_with("reader2", |config| config.with_blob_dir(dir.path()))
        .await;
    let again = second.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(again, comment);
    assert_eq!(
        second.bot.user_texture(SessionId(7)).await.unwrap().applied().unwrap(),
        texture
    );
    assert_eq!(
        blob_requests(&backend, &second),
        0,
        "known blobs are never requested again"
    );
    std::fs::remove_dir_all(dir.path()).unwrap();
    let cached = second.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(cached, comment);
    assert_eq!(
        blob_requests(&backend, &second),
        0,
        "the disk hit filled the memory cache"
    );
}

#[tokio::test]
async fn blobs_of_another_server_are_not_used() {
    let dir = TempDir::new();
    let backend = with_blobs();
    let first = backend
        .bot_with("reader1", |config| config.with_blob_dir(dir.path()))
        .await;
    first.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    let hash = first.user(SessionId(7)).unwrap().comment.hash().unwrap().to_hex();
    wait_for_file(&stored_file(dir.path(), "mumble.example.org", 64738, &hash)).await;

    // The same hash on a server with another name is a different entry: it has to be fetched.
    let other = backend
        .bot_with("reader2", |mut config| {
            config.server.host = "other.example.org".to_owned();
            config.with_blob_dir(dir.path())
        })
        .await;
    other.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(blob_requests(&backend, &other), 1);
    wait_for_file(&stored_file(dir.path(), "other.example.org", 64738, &hash)).await;
}

#[tokio::test]
async fn an_unreadable_cache_file_is_fetched_again() {
    let dir = TempDir::new();
    let backend = with_blobs();
    let probe = backend.bot_with("probe", |config| config).await;
    let hash = probe.user(SessionId(7)).unwrap().comment.hash().unwrap().to_hex();
    // A directory where the file belongs: reading it fails.
    std::fs::create_dir_all(stored_file(dir.path(), "mumble.example.org", 64738, &hash)).unwrap();
    let reader = backend
        .bot_with("reader", |config| config.with_blob_dir(dir.path()))
        .await;
    let text = reader.bot.user_comment(SessionId(7)).await.unwrap().applied().unwrap();
    assert_eq!(&*text, long_text('c'));
    assert_eq!(
        blob_requests(&backend, &reader),
        1,
        "a file that cannot be read is a miss"
    );
}
