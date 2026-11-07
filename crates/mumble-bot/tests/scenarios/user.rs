//! Scenarios of the user commands: each runs on any [`Backend`].

use mumble_bot::command::{DenialKind, NoEffectReason, Outcome};
use mumble_bot::event::{DisconnectReason, Event};
use mumble_bot::ids::Permissions;

use super::{Backend, Role};
use crate::support::{disconnected, event_where, settle};

/// A privileged bot moves another user: `Applied` with the user after the move, seen by the target as well.
pub(crate) async fn move_user_applied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let user = admin
        .bot
        .move_user(target.session, backend.music())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(user.session, target.session);
    assert_eq!(user.channel, backend.music());
    settle().await;
    assert_eq!(target.own().channel, backend.music());
    assert_eq!(admin.user(target.session).unwrap().channel, backend.music());
}

/// W1: the denial names the permission and the requester, and the target stays where it is.
pub(crate) async fn move_user_denied_without_permission<B: Backend>(backend: &B) {
    let guest = backend.bot(Role::Unprivileged).await;
    let target = backend.bot(Role::Target).await;
    let before = target.own().channel;
    let outcome = guest.bot.move_user(target.session, backend.music()).await.unwrap();
    let Outcome::Denied(denial) = outcome else {
        panic!("expected a denial, got {outcome:?}");
    };
    let DenialKind::Permission {
        permission, subject, ..
    } = denial.kind
    else {
        panic!("expected a permission denial: {denial:?}");
    };
    assert!(permission.contains(Permissions::MOVE), "{permission:?}");
    assert_eq!(subject, Some(guest.session), "the denial names the requester");
    settle().await;
    assert_eq!(target.own().channel, before);
}

/// A move to the channel the user is in is `NoEffect(AlreadyInState)`, diagnosed after the barrier.
pub(crate) async fn move_user_already_there_is_no_effect<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let here = target.own().channel;
    let outcome = admin.bot.move_user(target.session, here).await.unwrap();
    assert_eq!(outcome, Outcome::NoEffect(NoEffectReason::AlreadyInState));
}

/// `join_channel` moves the bot itself.
pub(crate) async fn join_channel_moves_the_bot<B: Backend>(backend: &B) {
    let mut target = backend.bot(Role::Target).await;
    let user = target
        .bot
        .join_channel(backend.music())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(user.channel, backend.music());
    assert_eq!(target.own().channel, backend.music());
    let music = backend.music();
    let moved = event_where(
        &mut target.events,
        move |event| matches!(event, Event::UserUpdated { user, .. } if user.channel == music),
    )
    .await;
    assert!(moved.seq > 0);
}

/// Mute and deafen of another user, and their reversal.
pub(crate) async fn mute_and_deaf_applied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let user = admin
        .bot
        .set_mute(target.session, true)
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert!(user.mute);
    let user = admin
        .bot
        .set_deaf(target.session, true)
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert!(user.deaf);
    settle().await;
    assert!(target.own().deaf);
    let user = admin
        .bot
        .set_deaf(target.session, false)
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert!(!user.deaf);
    let user = admin
        .bot
        .set_mute(target.session, false)
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert!(!user.mute);
}

/// Without the permission, mute and deafen are denied and change nothing.
pub(crate) async fn mute_and_deaf_denied_without_permission<B: Backend>(backend: &B) {
    let guest = backend.bot(Role::Unprivileged).await;
    let target = backend.bot(Role::Target).await;
    for outcome in [
        guest.bot.set_mute(target.session, true).await.unwrap(),
        guest.bot.set_deaf(target.session, true).await.unwrap(),
    ] {
        let Outcome::Denied(denial) = outcome else {
            panic!("expected a denial, got {outcome:?}");
        };
        assert!(
            matches!(denial.kind, DenialKind::Permission { permission, .. } if permission.contains(Permissions::MUTE_DEAFEN)),
            "{denial:?}"
        );
    }
    settle().await;
    assert!(!target.own().mute && !target.own().deaf);
}

/// Self mute and self deafen; deafening oneself also mutes oneself.
pub(crate) async fn self_mute_and_deaf_applied<B: Backend>(backend: &B) {
    let target = backend.bot(Role::Target).await;
    let user = target.bot.set_self_mute(true).await.unwrap().applied().unwrap();
    assert!(user.self_mute && !user.self_deaf);
    let user = target.bot.set_self_deaf(true).await.unwrap().applied().unwrap();
    assert!(user.self_deaf && user.self_mute);
    let user = target.bot.set_self_deaf(false).await.unwrap().applied().unwrap();
    assert!(!user.self_deaf);
    let user = target.bot.set_self_mute(false).await.unwrap().applied().unwrap();
    assert!(!user.self_mute);
}

/// The bot's own comment: short (inline), long (a hash in the state) and reset.
pub(crate) async fn own_comment_applied<B: Backend>(backend: &B) {
    let target = backend.bot(Role::Target).await;
    let user = target
        .bot
        .set_own_comment("<b>hello</b>".to_owned())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(user.comment.as_str(), Some("<b>hello</b>"));
    let long = "x".repeat(300);
    let user = target.bot.set_own_comment(long).await.unwrap().applied().unwrap();
    assert!(
        user.comment.hash().is_some(),
        "a long comment arrives as a hash: {:?}",
        user.comment
    );
    let user = target
        .bot
        .set_own_comment(String::new())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert!(user.comment.is_empty(), "{:?}", user.comment);
}

/// A kick removes the user; the kicked bot learns who did it.
pub(crate) async fn kick_applied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let mut target = backend.bot(Role::Target).await;
    let outcome = admin
        .bot
        .kick(target.session, Some("because".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome, Outcome::Applied(()));
    let ended = disconnected(&mut target.events).await;
    let Event::Disconnected { reason, .. } = &ended.event else {
        panic!("{ended:?}");
    };
    let DisconnectReason::Kicked { actor, reason, ban } = reason else {
        panic!("expected a kick: {reason:?}");
    };
    assert_eq!(*actor, Some(admin.session));
    assert_eq!(reason.as_deref(), Some("because"));
    assert!(!ban);
    settle().await;
    assert!(admin.user(target.session).is_none());
}

/// A ban is a kick with the ban flag.
pub(crate) async fn ban_applied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let mut target = backend.bot(Role::Target).await;
    let outcome = admin.bot.ban(target.session, None).await.unwrap();
    assert_eq!(outcome, Outcome::Applied(()));
    let ended = disconnected(&mut target.events).await;
    let Event::Disconnected { reason, .. } = &ended.event else {
        panic!("{ended:?}");
    };
    assert!(
        matches!(reason, DisconnectReason::Kicked { ban: true, .. }),
        "{reason:?}"
    );
}

/// Kick and ban without the permission are denied and the target stays.
pub(crate) async fn kick_and_ban_denied_without_permission<B: Backend>(backend: &B) {
    let guest = backend.bot(Role::Unprivileged).await;
    let target = backend.bot(Role::Target).await;
    for outcome in [
        guest.bot.kick(target.session, None).await.unwrap(),
        guest.bot.ban(target.session, None).await.unwrap(),
    ] {
        let Outcome::Denied(denial) = outcome else {
            panic!("expected a denial, got {outcome:?}");
        };
        assert!(matches!(denial.kind, DenialKind::Permission { .. }), "{denial:?}");
    }
    settle().await;
    assert!(guest.user(target.session).is_some());
}
