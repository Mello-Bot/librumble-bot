//! Semantics of `ChannelState` and `ChannelRemove`, including the removal cascade.
//!
//! Like the handlers of [`crate::users`], the functions here are synchronous over the locked world and append
//! to a [`Ctx`]. Sources, all `mumble@08ac9b7:src/murmur/`: `Server::msgChannelState` (`Messages.cpp:1315-1611`),
//! `Server::msgChannelRemove` (`:1613-1630`), `Server::removeChannel` (`Server.cpp:1996-2075`),
//! `Server::createNewChannel` (`Server.cpp:3255-3281`), `Server::canNest` (`Server.cpp:2572-2577`),
//! `Server::validateChannelName` (`Server.cpp:2375-2383`) with the anchoring of `Server.cpp:494-497`, and, from
//! `mumble@08ac9b7:src/`, `Channel::link`/`unlink`/`getLevel`/`getDepth` (`Channel.cpp`).
//!
//! Choices where the sources are silent or not among the fetched files:
//!
//! - Channel ids: a channel, persistent or temporary, gets one above the highest persistent id, skipping the ids live
//!   channels use (`Server::addChannel` of Murmur v1.5.939, `ServerDB.cpp:1818-1832`, which is what the pinned
//!   image runs; the development source, `createNewChannel`, allocates temporary ids downwards from `i32::MAX`, which the image
//!   does not do).
//! - Children are visited in id order, users in session order. Murmur keeps insertion order (`qlChannels`,
//!   `qlUsers`), which differs when a channel was moved or an id was reused; only the order of the messages of
//!   one cascade can differ.
//! - The nesting limit (10) and the channel count limit (1000) are Murmur's defaults (`Meta.cpp:142-143`) and not
//!   configurable. The reason text that old clients get with those denials is not sent: every client is treated
//!   as a modern one.
//! - Channel listeners and the whisper-target caches of removed channels are not modelled.
//! - A description that is not valid UTF-8 reaches the model already repaired (librumble's decoding), so the
//!   broadcast carries the repaired text; texts addressed to users are relayed byte for byte by [`crate::text`].

use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::tcp::permission_denied::DenyType;
use tokio::time::Instant;

use crate::model::{ChannelRecord, Owner, is_text_allowed, utf16_len};
use crate::perms::perm;
use crate::users::{Ctx, clear_acl_cache, deny_missing_certificate, deny_permission, deny_type, entered};
use crate::world::State;

/// `iChannelNestingLimit` (`Meta.cpp:142`).
const NESTING_LIMIT: usize = 10;

/// `iChannelCountLimit` (`Meta.cpp:143`).
const COUNT_LIMIT: usize = 1000;

/// The longest channel name, in UTF-16 units (`Server.cpp:2376-2378`).
const MAX_NAME_UNITS: usize = 512;

/// Depth cap for walks over the channel tree (the tree comes from the test, but the cap costs nothing).
const MAX_WALK: usize = 1024;

/// `Server::validateChannelName` with Murmur's default pattern `[ -=\w\#\[\]\{\}\(\)\@\|]+` (`Meta.cpp:146`).
///
/// The pattern is anchored when the server is initialised (`QRegularExpression::anchoredPattern`,
/// `Server.cpp:494-497`), so every character has to be allowed and the name cannot be empty. A character that is
/// not valid UTF-8 reached the server as U+FFFD, which is not a word character, so such a name is refused.
pub(crate) fn valid_channel_name(name: &str) -> bool {
    utf16_len(name) <= MAX_NAME_UNITS
        && !name.is_empty()
        && name.chars().all(|c| {
            (' '..='=').contains(&c)
                || c.is_alphanumeric()
                || c == '_'
                || matches!(c, '#' | '[' | ']' | '{' | '}' | '(' | ')' | '@' | '|')
        })
}

impl State {
    /// The children of a channel, in id order.
    fn children(&self, channel: u32) -> Vec<u32> {
        self.channels
            .iter()
            .filter(|(_, record)| record.parent == Some(channel))
            .map(|(id, _)| *id)
            .collect()
    }

    /// `Channel::getLevel`: the number of ancestors.
    fn level(&self, channel: u32) -> usize {
        let mut level = 0;
        let mut at = channel;
        while let Some(parent) = self.channels.get(&at).and_then(|record| record.parent)
            && level < MAX_WALK
        {
            at = parent;
            level += 1;
        }
        level
    }

    /// `Channel::getDepth`: the number of levels below the channel.
    fn depth(&self, channel: u32) -> usize {
        let mut depth = 0;
        let mut frontier = vec![channel];
        while depth < MAX_WALK {
            frontier = frontier.into_iter().flat_map(|id| self.children(id)).collect();
            if frontier.is_empty() {
                break;
            }
            depth += 1;
        }
        depth
    }

    /// Whether `ancestor` is `channel` or one of its ancestors.
    fn is_ancestor_or_self(&self, ancestor: u32, channel: u32) -> bool {
        let mut at = Some(channel);
        let mut steps = 0;
        while let Some(id) = at {
            if id == ancestor {
                return true;
            }
            steps += 1;
            if steps > MAX_WALK {
                return false;
            }
            at = self.channels.get(&id).and_then(|record| record.parent);
        }
        false
    }

    /// The sessions in a channel, in session order.
    pub(crate) fn users_in(&self, channel: u32) -> Vec<u32> {
        self.users
            .iter()
            .filter(|(_, user)| user.channel_id == channel)
            .map(|(session, _)| *session)
            .collect()
    }

    fn link(&mut self, first: u32, second: u32) {
        if let Some(record) = self.channels.get_mut(&first) {
            record.links.insert(second);
        }
        if let Some(record) = self.channels.get_mut(&second) {
            record.links.insert(first);
        }
    }

    fn unlink(&mut self, first: u32, second: u32) {
        if let Some(record) = self.channels.get_mut(&first) {
            record.links.remove(&second);
        }
        if let Some(record) = self.channels.get_mut(&second) {
            record.links.remove(&first);
        }
    }

    /// The id of the next channel, persistent or temporary alike (`Server::addChannel` of Murmur v1.5.939):
    /// one above the highest id the database holds, which are the persistent channels, and then upwards past every
    /// id a live channel uses. The id of a removed channel is only reused when it was the highest.
    fn next_channel_id(&self) -> Option<u32> {
        let highest = self
            .channels
            .iter()
            .filter(|(_, record)| !record.temporary)
            .map(|(id, _)| *id)
            .max()
            .unwrap_or(0);
        (highest.checked_add(1)?..=u32::MAX).find(|id| !self.channels.contains_key(id))
    }
}

/// The description of a broadcast: a description that has a hash travels as the hash (`Messages.cpp:1428-1431`,
/// `:1595-1598`).
fn description_as_hash(msg: &mut proto::ChannelState, hash: Option<&Vec<u8>>) {
    if let Some(hash) = hash {
        msg.description = None;
        msg.description_hash = Some(hash.clone());
    }
}

/// `Server::msgChannelState`.
pub(crate) fn handle_channel_state(
    state: &mut State,
    ctx: &mut Ctx,
    src: u32,
    mut msg: proto::ChannelState,
    now: Instant,
) {
    // An id means an existing channel; without one the message creates a channel and costs a token (`:1321-1329`).
    let existing = msg.channel_id;
    if let Some(id) = existing {
        if !state.channels.contains_key(&id) {
            return;
        }
    } else if state.rate_limited(src, now) {
        return;
    }

    // The parent has to exist (`:1332-1336`).
    let parent = msg.parent;
    if let Some(id) = parent
        && !state.channels.contains_key(&id)
    {
        return;
    }

    // `clear_links` removes the full list only; `links_add` and `links_remove` travel on (`:1338`).
    msg.links.clear();

    if let Some(description) = &msg.description
        && !is_text_allowed(state.text_limits(), description)
    {
        deny_type(ctx, src, DenyType::TextTooLong);
        return;
    }

    if let Some(name) = &msg.name {
        if !valid_channel_name(name) {
            deny_type(ctx, src, DenyType::ChannelName);
            return;
        }
        // The siblings of the target parent, the channel itself included, may not carry the name (`:1371-1380`).
        let siblings_of = parent.or_else(|| {
            existing
                .filter(|id| *id != 0)
                .and_then(|id| state.channels.get(&id))
                .and_then(|record| record.parent)
        });
        if let Some(under) = siblings_of
            && state
                .children(under)
                .iter()
                .any(|sibling| state.channels.get(sibling).is_some_and(|record| record.name == *name))
        {
            deny_type(ctx, src, DenyType::ChannelName);
            return;
        }
    }

    if let Some(new_parent) = parent
        && state.level(new_parent) + existing.map_or(0, |id| state.depth(id)) >= NESTING_LIMIT
    {
        deny_type(ctx, src, DenyType::NestingLimit);
        return;
    }

    match existing {
        None => create_channel(state, ctx, src, msg),
        Some(id) => edit_channel(state, ctx, src, id, msg),
    }
}

/// The creation branch of `msgChannelState` (`:1392-1456`).
fn create_channel(state: &mut State, ctx: &mut Ctx, src: u32, mut msg: proto::ChannelState) {
    let (Some(parent), Some(name)) = (msg.parent, msg.name.clone()) else {
        return;
    };
    if state.channels.len() >= COUNT_LIMIT {
        deny_type(ctx, src, DenyType::ChannelCountLimit);
        return;
    }
    let temporary = msg.temporary == Some(true);
    let needed = if temporary {
        perm::MAKE_TEMP_CHANNEL
    } else {
        perm::MAKE_CHANNEL
    };
    if !state.has_permission(src, parent, needed) {
        deny_permission(ctx, src, src, parent, needed);
        return;
    }
    let (user_id, certificate) = state
        .users
        .get(&src)
        .map_or((None, None), |user| (user.user_id, user.certificate.clone()));
    if user_id.is_none() && certificate.is_none() {
        deny_missing_certificate(ctx, src, src);
        return;
    }
    if state.channels.get(&parent).is_some_and(|record| record.temporary) {
        deny_type(ctx, src, DenyType::TemporaryChannel);
        return;
    }

    let Some(id) = state.next_channel_id() else {
        return;
    };
    let mut record = ChannelRecord::new(Some(parent), name);
    record.temporary = temporary;
    record.position = msg.position.unwrap_or(0);
    record.max_users = msg.max_users.unwrap_or(0);
    if let Some(description) = &msg.description {
        record.set_description(description);
    }
    let description_hash = record.description_hash.clone();
    state.channels.insert(id, record);

    // The creator is put in the `admin` group of the channel when registered; a creator that still lacks `Write`
    // gets an ACL naming its certificate, and every permission cache is cleared (`:1397-1413`).
    if let Some(registered) = user_id {
        set_owner(state, id, Owner::Registered(registered));
    } else if let Some(hash) = certificate
        && !state.has_permission(src, id, perm::WRITE)
    {
        set_owner(state, id, Owner::Certificate(hash));
        let sessions: Vec<u32> = state.users.keys().copied().collect();
        for session in sessions {
            clear_acl_cache(state, ctx, session);
        }
    }

    msg.channel_id = Some(id);
    description_as_hash(&mut msg, description_hash.as_ref());
    ctx.all(Message::ChannelState(msg));

    if temporary {
        // The creator of a temporary channel is moved into it (`:1444-1455`).
        let Some(old) = state.users.get(&src).map(|user| user.channel_id) else {
            return;
        };
        if let Some(user) = state.users.get_mut(&src) {
            user.channel_id = id;
        }
        let mut mpus = proto::UserState {
            session: Some(src),
            channel_id: Some(id),
            ..Default::default()
        };
        entered(state, ctx, src, Some(old), id, &mut mpus);
        ctx.all(Message::UserState(mpus));
    }
}

fn set_owner(state: &mut State, channel: u32, owner: Owner) {
    if let Some(record) = state.channels.get_mut(&channel) {
        record.owner = Some(owner);
    }
}

/// The branch of `msgChannelState` for an existing channel (`:1457-1610`).
#[expect(
    clippy::too_many_lines,
    reason = "the function follows msgChannelState step by step so that each step can be compared with its source line"
)]
fn edit_channel(state: &mut State, ctx: &mut Ctx, src: u32, id: u32, mut msg: proto::ChannelState) {
    let write = |state: &State| state.has_permission(src, id, perm::WRITE);

    // `PERM_DENIED(uSource, c, Write)` for the name, the description and the position; the root cannot be
    // renamed (`:1461-1478`).
    if msg.name.is_some() && (!write(state) || id == 0) {
        deny_permission(ctx, src, src, id, perm::WRITE);
        return;
    }
    if (msg.description.is_some() || msg.position.is_some()) && !write(state) {
        deny_permission(ctx, src, src, id, perm::WRITE);
        return;
    }

    let old_parent = state.channels.get(&id).and_then(|record| record.parent);
    let temporary = state.channels.get(&id).is_some_and(|record| record.temporary);
    if let Some(parent) = msg.parent {
        // The same parent, or a parent below the channel itself, is ignored; a temporary parent is refused.
        if Some(parent) == old_parent || state.is_ancestor_or_self(id, parent) {
            return;
        }
        if state.channels.get(&parent).is_some_and(|record| record.temporary) {
            deny_type(ctx, src, DenyType::TemporaryChannel);
            return;
        }
        if !write(state) {
            deny_permission(ctx, src, src, id, perm::WRITE);
            return;
        }
        let needed = if temporary {
            perm::MAKE_TEMP_CHANNEL
        } else {
            perm::MAKE_CHANNEL
        };
        if !state.has_permission(src, parent, needed) {
            deny_permission(ctx, src, src, parent, needed);
            return;
        }
        let name = msg
            .name
            .clone()
            .or_else(|| state.channels.get(&id).map(|record| record.name.clone()));
        let taken = name.is_some_and(|name| {
            state
                .children(parent)
                .iter()
                .any(|sibling| state.channels.get(sibling).is_some_and(|record| record.name == name))
        });
        if taken {
            deny_type(ctx, src, DenyType::ChannelName);
            return;
        }
    }

    let mut add = Vec::new();
    let mut remove = Vec::new();
    if !msg.links_add.is_empty() || !msg.links_remove.is_empty() {
        if !state.has_permission(src, id, perm::LINK_CHANNEL) {
            deny_permission(ctx, src, src, id, perm::LINK_CHANNEL);
            return;
        }
        for link in &msg.links_remove {
            if !state.channels.contains_key(link) {
                return;
            }
            remove.push(*link);
        }
        for link in &msg.links_add {
            if !state.channels.contains_key(link) {
                return;
            }
            if !state.has_permission(src, *link, perm::LINK_CHANNEL) {
                deny_permission(ctx, src, src, *link, perm::LINK_CHANNEL);
                return;
            }
            add.push(*link);
        }
    }

    if msg.max_users.is_some() && !write(state) {
        deny_permission(ctx, src, src, id, perm::WRITE);
        return;
    }

    // ---- permission checks done; act (`:1559`) ----
    if let Some(parent) = msg.parent
        && let Some(record) = state.channels.get_mut(&id)
    {
        record.parent = Some(parent);
    }
    if let Some(record) = state.channels.get_mut(&id) {
        if let Some(name) = &msg.name {
            name.clone_into(&mut record.name);
        }
        if let Some(description) = &msg.description {
            record.set_description(description);
        }
        if let Some(position) = msg.position {
            record.position = position;
        }
        if let Some(max_users) = msg.max_users {
            record.max_users = max_users;
        }
    }
    // Links are added before they are removed (`:1578-1584`).
    for link in add {
        state.link(id, link);
    }
    for link in remove {
        state.unlink(id, link);
    }

    if msg.description.is_some() {
        let hash = state
            .channels
            .get(&id)
            .and_then(|record| record.description_hash.clone());
        description_as_hash(&mut msg, hash.as_ref());
    }
    ctx.all(Message::ChannelState(msg));
}

/// `Server::msgChannelRemove`.
pub(crate) fn handle_channel_remove(state: &mut State, ctx: &mut Ctx, src: u32, msg: proto::ChannelRemove) {
    let id = msg.channel_id;
    if !state.channels.contains_key(&id) {
        return;
    }
    if !state.has_permission(src, id, perm::WRITE) || id == 0 {
        deny_permission(ctx, src, src, id, perm::WRITE);
        return;
    }
    remove_channel(state, ctx, id);
}

/// `Server::removeChannel`: the channel and everything below it go, children before their parent. The users of a
/// removed channel move to the parent of the channel that was asked for, or to the nearest ancestor of it they may
/// enter and that is not full. Every channel gets its own `ChannelRemove` after the moves of its users; the links
/// of a removed channel are dropped without a message.
pub(crate) fn remove_channel(state: &mut State, ctx: &mut Ctx, id: u32) {
    let Some(destination) = state.channels.get(&id).and_then(|record| record.parent) else {
        return;
    };

    // Children first (`Server.cpp:2007-2009`): the order of the recursion, written as a loop.
    let mut order = Vec::new();
    let mut stack = vec![(id, false)];
    while let Some((channel, expanded)) = stack.pop() {
        if expanded {
            order.push(channel);
        } else {
            stack.push((channel, true));
            stack.extend(state.children(channel).into_iter().rev().map(|child| (child, false)));
        }
    }

    for channel in order {
        let links: Vec<u32> = state
            .channels
            .get(&channel)
            .map(|record| record.links.iter().copied().collect())
            .unwrap_or_default();
        for link in links {
            state.unlink(channel, link);
        }

        for session in state.users_in(channel) {
            let mut target = destination;
            let mut steps = 0;
            while state
                .channels
                .get(&target)
                .is_some_and(|record| record.parent.is_some())
                && (!state.has_permission(session, target, perm::ENTER) || state.is_channel_full(target, Some(session)))
                && steps < MAX_WALK
            {
                target = state
                    .channels
                    .get(&target)
                    .and_then(|record| record.parent)
                    .unwrap_or(0);
                steps += 1;
            }
            if let Some(user) = state.users.get_mut(&session) {
                user.channel_id = target;
            }
            let mut mpus = proto::UserState {
                session: Some(session),
                channel_id: Some(target),
                ..Default::default()
            };
            entered(state, ctx, session, Some(channel), target, &mut mpus);
            ctx.all(Message::UserState(mpus));
        }

        ctx.all(Message::ChannelRemove(proto::ChannelRemove { channel_id: channel }));
        state.channels.remove(&channel);
    }
}
