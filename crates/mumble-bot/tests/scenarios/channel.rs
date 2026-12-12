//! Scenarios of the channel commands: each runs on any [`Backend`].

use mumble_bot::command::{ChannelLifetime, DenialKind, NoEffectReason, Outcome};
use mumble_bot::ids::{ChannelId, Permissions};

use super::{Backend, Role, TestBot, unique};
use crate::support::settle;

/// Creates a channel below the lobby for a scenario to work in.
async fn scratch<B: Backend>(backend: &B, admin: &TestBot, prefix: &str) -> ChannelId {
    let channel = admin
        .bot
        .create_channel(backend.lobby(), unique(prefix), ChannelLifetime::Permanent)
        .await
        .unwrap()
        .applied()
        .unwrap();
    channel.id
}

/// Removes what a scenario created, so a server that keeps its channels stays tidy.
async fn tidy(admin: &TestBot, channel: ChannelId) {
    let outcome = admin.bot.remove_channel(channel).await.unwrap();
    assert_eq!(outcome, Outcome::Applied(()));
}

fn expect_permission_denied(outcome: Outcome<impl std::fmt::Debug>, wanted: Permissions) {
    let Outcome::Denied(denial) = outcome else {
        panic!("expected a denial, got {outcome:?}");
    };
    let DenialKind::Permission { permission, .. } = denial.kind else {
        panic!("expected a permission denial: {denial:?}");
    };
    assert!(permission.contains(wanted), "{permission:?} lacks {wanted:?}");
}

/// A privileged bot creates a channel: `Applied` with the channel as the state holds it, seen by everybody.
pub(crate) async fn create_channel_applied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let name = unique("made");
    let channel = admin
        .bot
        .create_channel(backend.lobby(), name.clone(), ChannelLifetime::Permanent)
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(channel.name, name);
    assert_eq!(channel.parent, Some(backend.lobby()));
    assert!(!channel.temporary);
    settle().await;
    let seen = target
        .bot
        .state()
        .channel(channel.id)
        .cloned()
        .expect("the other bot sees the channel");
    assert_eq!(seen.name, name);
    assert_eq!(admin.bot.state().channel(channel.id).unwrap().name, name);
    tidy(&admin, channel.id).await;
}

/// Without `MakeChannel` the creation is denied and no channel appears.
pub(crate) async fn create_channel_denied_without_permission<B: Backend>(backend: &B) {
    let guest = backend.bot(Role::Unprivileged).await;
    let before = guest.bot.state().channels().count();
    let outcome = guest
        .bot
        .create_channel(backend.lobby(), unique("denied"), ChannelLifetime::Permanent)
        .await
        .unwrap();
    expect_permission_denied(outcome, Permissions::MAKE_CHANNEL);
    settle().await;
    assert_eq!(guest.bot.state().channels().count(), before);
}

/// W7, sequential: the second creation of a name under the same parent is `Denied(ChannelName)`.
pub(crate) async fn create_channel_with_a_taken_name_is_denied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let name = unique("twin");
    let first = admin
        .bot
        .create_channel(backend.lobby(), name.clone(), ChannelLifetime::Permanent)
        .await
        .unwrap()
        .applied()
        .unwrap();
    let second = admin
        .bot
        .create_channel(backend.lobby(), name.clone(), ChannelLifetime::Permanent)
        .await
        .unwrap();
    let Outcome::Denied(denial) = second else {
        panic!("expected a denial, got {second:?}");
    };
    assert!(matches!(denial.kind, DenialKind::ChannelName { .. }), "{denial:?}");
    assert_eq!(
        admin
            .bot
            .state()
            .children(backend.lobby())
            .filter(|channel| channel.name == name)
            .count(),
        1
    );
    tidy(&admin, first.id).await;
}

/// A temporary channel moves its creator in, within the command's window.
pub(crate) async fn temporary_channel_create_moves_the_creator_in<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let channel = admin
        .bot
        .create_channel(backend.lobby(), unique("temp"), ChannelLifetime::Temporary)
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert!(channel.temporary);
    assert_eq!(admin.own().channel, channel.id, "the creator is in the new channel");
    // Leaving an emptied temporary channel removes it.
    admin
        .bot
        .join_channel(backend.lobby())
        .await
        .unwrap()
        .applied()
        .unwrap();
    settle().await;
    settle().await;
    assert!(admin.bot.state().channel(channel.id).is_none());
}

/// A new channel takes one above the highest stored id, temporary ones included in the rule: the id of a removed
/// channel comes back only when it was the highest one, and a live channel's id is skipped.
pub(crate) async fn channel_ids_follow_the_highest_stored_id<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let first = scratch(backend, &admin, "idsa").await;
    let second = scratch(backend, &admin, "idsb").await;
    assert_eq!(second.0, first.0 + 1);
    tidy(&admin, first).await;
    let third = scratch(backend, &admin, "idsc").await;
    assert_eq!(
        third.0,
        second.0 + 1,
        "the id of the removed channel is not reused while a higher one exists"
    );
    tidy(&admin, third).await;
    let fourth = scratch(backend, &admin, "idsd").await;
    assert_eq!(fourth, third, "the highest id is free again");
    let temporary = admin
        .bot
        .create_channel(backend.lobby(), unique("idst"), ChannelLifetime::Temporary)
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(
        temporary.id.0,
        fourth.0 + 1,
        "a temporary channel takes the next id as well"
    );
    admin
        .bot
        .join_channel(backend.lobby())
        .await
        .unwrap()
        .applied()
        .unwrap();
    settle().await;
    settle().await;
    tidy(&admin, fourth).await;
    tidy(&admin, second).await;
}

/// Rename, with the new name visible in the returned channel and to others.
pub(crate) async fn rename_channel_applied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let id = scratch(backend, &admin, "rename").await;
    let name = unique("renamed");
    let channel = admin
        .bot
        .rename_channel(id, name.clone())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(channel.name, name);
    settle().await;
    assert_eq!(target.bot.state().channel(id).unwrap().name, name);
    tidy(&admin, id).await;
}

/// m-13: renaming a channel to the name it has is a name denial, not a permission problem.
pub(crate) async fn rename_to_same_name_is_denied_channel_name<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let id = scratch(backend, &admin, "same").await;
    let name = admin.bot.state().channel(id).unwrap().name.clone();
    let outcome = admin.bot.rename_channel(id, name).await.unwrap();
    let Outcome::Denied(denial) = outcome else {
        panic!("expected a denial, got {outcome:?}");
    };
    assert!(matches!(denial.kind, DenialKind::ChannelName { .. }), "{denial:?}");
    tidy(&admin, id).await;
}

/// Without `Write` the edits are denied and the channel stays as it was.
pub(crate) async fn channel_edits_denied_without_permission<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let guest = backend.bot(Role::Unprivileged).await;
    let id = scratch(backend, &admin, "guarded").await;
    settle().await;
    let name = guest.bot.state().channel(id).unwrap().name.clone();
    expect_permission_denied(
        guest.bot.rename_channel(id, unique("other")).await.unwrap(),
        Permissions::WRITE,
    );
    expect_permission_denied(
        guest
            .bot
            .set_channel_description(id, "<b>d</b>".to_owned())
            .await
            .unwrap(),
        Permissions::WRITE,
    );
    expect_permission_denied(
        guest.bot.set_channel_max_users(id, 3).await.unwrap(),
        Permissions::WRITE,
    );
    expect_permission_denied(guest.bot.remove_channel(id).await.unwrap(), Permissions::WRITE);
    settle().await;
    let channel = guest.bot.state().channel(id).cloned().expect("still there");
    assert_eq!(channel.name, name);
    assert_eq!(channel.max_users, 0);
    assert!(channel.description.is_empty());
    tidy(&admin, id).await;
}

/// Short descriptions arrive inline, long ones as a hash that `channel_description` resolves.
pub(crate) async fn channel_description_applied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let id = scratch(backend, &admin, "described").await;
    let channel = admin
        .bot
        .set_channel_description(id, "<i>short</i>".to_owned())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(channel.description.as_str(), Some("<i>short</i>"));
    let long = format!("<p>{}</p>", "y".repeat(400));
    let channel = admin
        .bot
        .set_channel_description(id, long.clone())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert!(channel.description.hash().is_some(), "{:?}", channel.description);
    settle().await;
    let text = target.bot.channel_description(id).await.unwrap().applied().unwrap();
    assert_eq!(&*text, long);
    tidy(&admin, id).await;
}

/// Moving a channel below another parent; moving it where it already is has no effect.
pub(crate) async fn move_channel_applied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let id = scratch(backend, &admin, "mover").await;
    let channel = admin
        .bot
        .move_channel(id, backend.music())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(channel.parent, Some(backend.music()));
    let outcome = admin.bot.move_channel(id, backend.music()).await.unwrap();
    assert_eq!(outcome, Outcome::NoEffect(NoEffectReason::AlreadyInState));
    tidy(&admin, id).await;
}

/// The user limit of a channel.
pub(crate) async fn channel_max_users_applied<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let id = scratch(backend, &admin, "limited").await;
    let channel = admin.bot.set_channel_max_users(id, 4).await.unwrap().applied().unwrap();
    assert_eq!(channel.max_users, 4);
    let channel = admin.bot.set_channel_max_users(id, 0).await.unwrap().applied().unwrap();
    assert_eq!(channel.max_users, 0);
    tidy(&admin, id).await;
}

/// Removing a channel removes its sub-channels too and moves the users in them to the parent.
pub(crate) async fn remove_channel_cascades_and_moves_users<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let target = backend.bot(Role::Target).await;
    let parent = scratch(backend, &admin, "outer").await;
    let child = admin
        .bot
        .create_channel(parent, unique("inner"), ChannelLifetime::Permanent)
        .await
        .unwrap()
        .applied()
        .unwrap()
        .id;
    // The target learns of the new channel through the server's broadcast before it can join it.
    settle().await;
    target.bot.join_channel(child).await.unwrap().applied().unwrap();
    let outcome = admin.bot.remove_channel(parent).await.unwrap();
    assert_eq!(outcome, Outcome::Applied(()));
    settle().await;
    let state = admin.bot.state();
    assert!(state.channel(parent).is_none() && state.channel(child).is_none());
    assert_eq!(
        target.own().channel,
        backend.lobby(),
        "the user moves to the parent of the channel that was removed"
    );
}
