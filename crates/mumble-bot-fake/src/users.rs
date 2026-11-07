//! User semantics: `UserState`, `UserRemove`, departures and the effects they post.
//!
//! A handler is a synchronous function over the locked world. It never writes: it appends to a [`Ctx`] the
//! messages to deliver (in order), the users to disconnect and the effects Murmur posts to its event loop, and
//! [`finish`] applies them. The connection task of the sender processes one frame at a time and the deliveries
//! land on the recipients' control channels before it reads the next, which is the order property the bot's
//! correlation relies on.
//!
//! Sources, all `mumble@08ac9b7:src/murmur/`: `Server::msgUserState` (`Messages.cpp:790-1245`),
//! `Server::msgUserRemove` (`:1258-1308`), `Server::userEnterChannel` (`Server.cpp:2152-2192`),
//! `Server::sendClientPermission` and the permission-cache functions (`Server.cpp:2204-2335`),
//! `Server::connectionClosed` (`Server.cpp:1667-1759`), `Server::removeTemporaryChannelIfEmpty`
//! (`Server.cpp:1989-1994`), `Server::registerUser` (`Server.cpp:3097-3161`), `Server::setComment`
//! (`Server.cpp:2920-2943`).
//!
//! Not modelled: channel listeners (`listening_*` fields are dropped, so a message that only changes listeners
//! has no effect), temporary access tokens, the texture compression of 600x60x4 bytes images, e-mail based
//! authentication, clients older than 1.2.2 (every client is treated as a modern one: the requester gets the echo
//! and the others get the message with hashes in place of long blobs).

use std::collections::VecDeque;

use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;
use mumble_client::mumble_proto::tcp::permission_denied::DenyType;
use tokio::time::Instant;

use crate::model::{TextLimits, is_text_allowed, valid_user_name};
use crate::perms::perm;
use crate::script::Out;
use crate::world::{ConnId, Control, Phase, State};

/// The reason Murmur gives a client that starts recording on a server that forbids it (`Messages.cpp:1088`).
const RECORDING_REASON: &str = "Recording is not allowed on this server";

/// Depth cap for walks up the channel tree (the tree comes from the test, but the cap costs nothing).
const MAX_WALK: usize = 1024;

/// Who receives a message. Only authenticated connections are recipients (`sendAll`/`sendExcept` skip the rest).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum To {
    Session(u32),
    All,
    AllExcept(u32),
}

/// Something Murmur posts to its event loop (`QCoreApplication::postEvent`): it runs after the handler that posted
/// it, not inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Effect {
    /// The socket of a user whose connection was rejected closes: `Server::connectionClosed` removes the user and
    /// sends the actor-less `UserRemove`.
    Closed { session: u32 },
    /// `Server::removeTemporaryChannelIfEmpty`.
    RemoveTempIfEmpty { channel: u32 },
}

/// An effect waiting for the next pong of the connection whose frame posted it (see
/// [`crate::FakeServer::async_effects`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Posted {
    pub(crate) owner: ConnId,
    pub(crate) effect: Effect,
}

/// A ban made by `UserRemove { ban }` (`m_bans`): an address and/or a certificate hash; permanent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServerBan {
    pub(crate) address: Option<String>,
    pub(crate) certificate: Option<String>,
}

/// What a handler wants done; see the module documentation.
#[derive(Debug, Default)]
pub(crate) struct Ctx {
    deliveries: Vec<(To, Message)>,
    effects: Vec<Effect>,
    kills: Vec<u32>,
}

impl Ctx {
    pub(crate) fn send(&mut self, session: u32, message: impl Into<Message>) {
        self.deliveries.push((To::Session(session), message.into()));
    }

    pub(crate) fn all(&mut self, message: impl Into<Message>) {
        self.deliveries.push((To::All, message.into()));
    }

    pub(crate) fn except(&mut self, session: u32, message: impl Into<Message>) {
        self.deliveries.push((To::AllExcept(session), message.into()));
    }

    fn post(&mut self, effect: Effect) {
        self.effects.push(effect);
    }

    fn kill(&mut self, session: u32) {
        self.kills.push(session);
    }

    /// The messages addressed to `session`, taken out of the context (the handshake writes them itself, in its
    /// burst, instead of through the control channel).
    pub(crate) fn take_for(&mut self, session: u32) -> Vec<Message> {
        let mut taken = Vec::new();
        self.deliveries.retain_mut(|(to, message)| {
            if *to == To::Session(session) {
                taken.push(message.clone());
                false
            } else {
                true
            }
        });
        taken
    }
}

/// Applies a context: deliveries first, in order, then the disconnections, then the effects (run now, or queued
/// for the owner's next pong when [`State::async_effects`] is on and the owner is alive).
pub(crate) fn finish(state: &mut State, ctx: Ctx, owner: Option<ConnId>) {
    let Ctx {
        deliveries,
        effects,
        kills,
    } = ctx;
    for (to, message) in &deliveries {
        state.deliver(*to, message);
    }
    for session in kills {
        state.kill(session);
    }
    for effect in effects {
        let deferred = owner
            .filter(|id| state.async_effects && state.conns.get(id).is_some_and(|entry| entry.phase == Phase::Live));
        match deferred {
            Some(owner) => state.posted.push_back(Posted { owner, effect }),
            None => run_effect(state, effect),
        }
    }
}

fn run_effect(state: &mut State, effect: Effect) {
    let mut ctx = Ctx::default();
    match effect {
        Effect::Closed { session } => connection_closed(state, &mut ctx, session),
        Effect::RemoveTempIfEmpty { channel } => remove_temp_if_empty(state, &mut ctx, channel),
    }
    finish(state, ctx, None);
}

/// Runs the queued effects of `owner` (all of them for `None`), in the order they were posted.
pub(crate) fn run_posted(state: &mut State, owner: Option<ConnId>) {
    let (due, kept): (VecDeque<Posted>, VecDeque<Posted>) = std::mem::take(&mut state.posted)
        .into_iter()
        .partition(|posted| owner.is_none_or(|id| posted.owner == id));
    state.posted = kept;
    for posted in due {
        run_effect(state, posted.effect);
    }
}

impl State {
    fn deliver(&self, to: To, message: &Message) {
        for entry in self.conns.values().filter(|entry| entry.phase == Phase::Live) {
            let hit = match to {
                To::Session(session) => entry.session == Some(session),
                To::All => true,
                To::AllExcept(session) => entry.session != Some(session),
            };
            if hit {
                let _ = entry.control.send(Control::Send(Out::message(message.clone())));
            }
        }
    }

    /// `ServerUser::rejectConnection`: the connection takes no more frames and is closed after what is already
    /// queued for it. The user stays in the world until the [`Effect::Closed`] of its socket runs.
    fn kill(&mut self, session: u32) {
        let conn = self.users.get(&session).and_then(|user| user.conn);
        if let Some(entry) = conn.and_then(|conn| self.conns.get_mut(&conn)) {
            entry.phase = Phase::Closed;
            let _ = entry.control.send(Control::Drop);
        }
    }

    /// Whether the message of `session` at `now` is dropped by its connection's leaky bucket. A user without a
    /// connection (seeded by the builder) is never limited.
    pub(crate) fn rate_limited(&mut self, session: u32, now: Instant) -> bool {
        let conn = self.users.get(&session).and_then(|user| user.conn);
        conn.and_then(|conn| self.conns.get_mut(&conn))
            .is_some_and(|entry| entry.bucket.ratelimit(now))
    }

    fn channel_of(&self, session: u32) -> u32 {
        self.users.get(&session).map_or(0, |user| user.channel_id)
    }

    fn user_id_of(&self, session: u32) -> Option<u32> {
        self.users.get(&session).and_then(|user| user.user_id)
    }

    fn text_limits(&self) -> TextLimits {
        TextLimits {
            allow_html: self.config.allow_html,
            message_length: self.config.message_length,
            image_message_length: self.config.image_message_length,
        }
    }

    /// `Server::isChannelFull` (`Server.cpp:2559-2570`).
    pub(crate) fn is_channel_full(&self, channel: u32, user: Option<u32>) -> bool {
        if user.is_some_and(|session| self.has_permission(session, channel, perm::WRITE)) {
            return false;
        }
        let Some(record) = self.channels.get(&channel) else {
            return false;
        };
        if record.max_users != 0 {
            let present = self.users.values().filter(|user| user.channel_id == channel).count();
            return present >= usize::try_from(record.max_users).unwrap_or(usize::MAX);
        }
        false
    }
}

/// `PERM_DENIED` (`Messages.cpp:60-69`): the permission, the channel, the user who lacks it, to the requester.
fn deny_permission(ctx: &mut Ctx, requester: u32, who: u32, channel: u32, permission: u32) {
    ctx.send(
        requester,
        Message::PermissionDenied(proto::PermissionDenied {
            permission: Some(permission),
            channel_id: Some(channel),
            session: Some(who),
            r#type: Some(DenyType::Permission as i32),
            ..Default::default()
        }),
    );
}

/// `PERM_DENIED_TYPE` (`Messages.cpp:71-76`) and `PERM_DENIED_FALLBACK` for a client that is new enough not to
/// need the text.
fn deny_type(ctx: &mut Ctx, requester: u32, kind: DenyType) {
    ctx.send(
        requester,
        Message::PermissionDenied(proto::PermissionDenied {
            r#type: Some(kind as i32),
            ..Default::default()
        }),
    );
}

/// `PERM_DENIED_HASH` (`Messages.cpp:88-95`).
fn deny_missing_certificate(ctx: &mut Ctx, requester: u32, user: u32) {
    ctx.send(
        requester,
        Message::PermissionDenied(proto::PermissionDenied {
            r#type: Some(DenyType::MissingCertificate as i32),
            session: Some(user),
            ..Default::default()
        }),
    );
}

/// `Server::msgUserState`.
///
/// `src` is the session of the sender; the message may name another user in `session`. Everything the server
/// does is appended to `ctx`.
#[expect(
    clippy::too_many_lines,
    reason = "the function follows msgUserState step by step so that each step can be compared with its source line"
)]
pub(crate) fn handle_user_state(state: &mut State, ctx: &mut Ctx, src: u32, mut msg: proto::UserState, now: Instant) {
    // VICTIM_SETUP (`Messages.cpp:52-58`): an unknown target ends the handling without a word.
    let dst = msg.session.unwrap_or(src);
    if !state.users.contains_key(&dst) || !state.users.contains_key(&src) {
        return;
    }

    // Nobody but SuperUser itself may act on SuperUser (`:799-803`).
    if state.user_id_of(dst) == Some(0) && state.user_id_of(src) != Some(0) {
        deny_type(ctx, src, DenyType::SuperUser);
        return;
    }
    msg.session = Some(dst);
    msg.actor = Some(src);

    if msg.name.is_some() {
        deny_type(ctx, src, DenyType::UserName);
        return;
    }

    // `RATELIMIT` only for the sender's own state (`:816-818`); the rest of the checks follow.
    if src == dst && state.rate_limited(src, now) {
        return;
    }

    if let Some(target) = msg.channel_id {
        let dst_channel = state.channel_of(dst);
        if !state.channels.contains_key(&target) || target == dst_channel {
            return;
        }
        if src != dst && !state.has_permission(src, dst_channel, perm::MOVE) {
            deny_permission(ctx, src, src, dst_channel, perm::MOVE);
            return;
        }
        if !state.has_permission(src, target, perm::MOVE) && !state.has_permission(dst, target, perm::ENTER) {
            deny_permission(ctx, src, dst, target, perm::ENTER);
            return;
        }
        if state.is_channel_full(target, Some(src)) {
            deny_type(ctx, src, DenyType::ChannelFull);
            return;
        }
    }

    let speak_state =
        msg.mute.is_some() || msg.deaf.is_some() || msg.suppress.is_some() || msg.priority_speaker.is_some();
    if speak_state {
        let dst_channel = state.channel_of(dst);
        if state.user_id_of(dst) == Some(0) {
            deny_type(ctx, src, DenyType::SuperUser);
            return;
        }
        // `msg.suppress()` is false when absent: a client may never set suppress.
        if !state.has_permission(src, dst_channel, perm::MUTE_DEAFEN) || msg.suppress.unwrap_or(false) {
            deny_permission(ctx, src, src, dst_channel, perm::MUTE_DEAFEN);
            return;
        }
    }

    if msg.mute.is_some() || msg.deaf.is_some() || msg.suppress.is_some() {
        // In a temporary channel the permission is checked in the first channel that is not temporary (`:898-913`).
        let mut channel = Some(state.channel_of(dst));
        let mut steps = 0;
        while let Some(id) = channel
            && state.channels.get(&id).is_some_and(|c| c.temporary)
            && steps < MAX_WALK
        {
            channel = state.channels.get(&id).and_then(|c| c.parent);
            steps += 1;
        }
        let in_temporary = state.channels.get(&state.channel_of(dst)).is_some_and(|c| c.temporary);
        if in_temporary && channel.is_none_or(|id| !state.has_permission(src, id, perm::MUTE_DEAFEN)) {
            deny_type(ctx, src, DenyType::TemporaryChannel);
            return;
        }
    }

    let mut new_comment = None;
    if let Some(text) = &msg.comment {
        if src != dst {
            if !state.has_permission(src, 0, perm::RESET_USER_CONTENT) {
                deny_permission(ctx, src, src, 0, perm::RESET_USER_CONTENT);
                return;
            }
            // A comment on another user can only be reset (`:918-930`).
            if !text.is_empty() {
                deny_type(ctx, src, DenyType::TextTooLong);
                return;
            }
        }
        if !is_text_allowed(state.text_limits(), text) {
            deny_type(ctx, src, DenyType::TextTooLong);
            return;
        }
        new_comment = Some(text.clone());
    }

    if let Some(texture) = &msg.texture {
        let limit = usize::try_from(state.config.image_message_length).unwrap_or(usize::MAX);
        if limit > 0 && texture.len() > limit {
            deny_type(ctx, src, DenyType::TextTooLong);
            return;
        }
        if src != dst {
            if !state.has_permission(src, 0, perm::RESET_USER_CONTENT) {
                deny_permission(ctx, src, src, 0, perm::RESET_USER_CONTENT);
                return;
            }
            if !texture.is_empty() {
                deny_type(ctx, src, DenyType::TextTooLong);
                return;
            }
        }
    }

    if msg.user_id.is_some() {
        let needed = if src == dst {
            perm::SELF_REGISTER
        } else {
            perm::REGISTER
        };
        if state.user_id_of(dst).is_some() || !state.has_permission(src, 0, needed) {
            deny_permission(ctx, src, src, 0, needed);
            return;
        }
        if state.users.get(&dst).is_some_and(|user| user.certificate.is_none()) {
            deny_missing_certificate(ctx, src, dst);
            return;
        }
    }

    // Self-targeting fields are silently ignored for another user (`:972-978`).
    if dst != src
        && (msg.self_deaf.is_some()
            || msg.self_mute.is_some()
            || msg.plugin_context.is_some()
            || msg.plugin_identity.is_some()
            || msg.recording.is_some()
            || !msg.listening_channel_add.is_empty()
            || !msg.listening_channel_remove.is_empty())
    {
        return;
    }
    // Listeners are not modelled.
    msg.listening_channel_add.clear();
    msg.listening_channel_remove.clear();

    // ---- permission checks done; act (`:980`) ----
    let mut broadcast = false;

    if let Some(texture) = msg.texture.clone() {
        let user_id = state.user_id_of(dst);
        if let Some(user) = state.users.get_mut(&dst) {
            user.set_texture(&texture);
        }
        if let Some(id) = user_id {
            // A registered user's texture is stored; the store refuses id 0 and the handler returns without a
            // word (`:989-991`, `Server::storeTexture`, `Server.cpp:2872-2874`).
            match state.registered.get_mut(&id).filter(|_| id > 0) {
                Some(row) => row.texture = texture,
                None => return,
            }
        }
        broadcast = true;
    }

    // Order as in the source: self_deaf first, so a `self_deaf` implies `self_mute` before that field is read.
    if let Some(deaf) = msg.self_deaf {
        if let Some(user) = state.users.get_mut(&dst) {
            user.self_deaf = deaf;
        }
        if deaf {
            msg.self_mute = Some(true);
        }
        broadcast = true;
    }
    if let Some(mute) = msg.self_mute {
        if let Some(user) = state.users.get_mut(&dst) {
            user.self_mute = mute;
            if !mute {
                user.self_deaf = false;
            }
        }
        if !mute {
            msg.self_deaf = Some(false);
        }
        broadcast = true;
    }
    // Plugin fields are kept by the server and never forwarded.
    msg.plugin_context = None;
    msg.plugin_identity = None;

    // The quirk: the comment is stored on the sender (`setComment(*uSource, comment)`, `:1036-1037`), while the
    // broadcast names the target. For a self comment both are the same user.
    if let Some(text) = new_comment {
        set_comment(state, src, &text);
        broadcast = true;
    }

    if speak_state {
        if let Some(user) = state.users.get_mut(&dst) {
            if let Some(deaf) = msg.deaf {
                user.deaf = deaf;
                if deaf {
                    msg.mute = Some(true);
                }
            }
            if let Some(mute) = msg.mute {
                user.mute = mute;
                if !mute {
                    msg.deaf = Some(false);
                    user.deaf = false;
                }
            }
            if let Some(suppress) = msg.suppress {
                user.suppress = suppress;
            }
            if let Some(priority) = msg.priority_speaker {
                user.priority_speaker = priority;
            }
        }
        broadcast = true;
    }

    if let Some(recording) = msg.recording
        && state.users.get(&dst).is_some_and(|user| user.recording != recording)
    {
        if let Some(user) = state.users.get_mut(&dst) {
            user.recording = recording;
        }
        if recording && !state.config.allow_recording {
            // The user is removed with a reason and the rest of its message is not processed (`:1085-1093`).
            ctx.send(
                src,
                Message::UserRemove(proto::UserRemove {
                    session: src,
                    reason: Some(RECORDING_REASON.to_owned()),
                    ..Default::default()
                }),
            );
            ctx.kill(src);
            ctx.post(Effect::Closed { session: src });
            return;
        }
        broadcast = true;
    }

    if let Some(target) = msg.channel_id {
        enter_channel(state, ctx, dst, target, &mut msg);
        broadcast = true;
    }

    let mut acl_changed = false;
    if msg.user_id.is_some() {
        match register_user(state, dst) {
            Some(id) => {
                msg.user_id = Some(id);
                acl_changed = true;
            }
            None => msg.user_id = None,
        }
        broadcast = true;
    }

    if broadcast {
        // Long blobs travel as their hash, the hash of the *target* (`:1225-1232`).
        if let Some(user) = state.users.get(&dst) {
            if msg.texture.is_some()
                && let Some(hash) = &user.texture_hash
            {
                msg.texture = None;
                msg.texture_hash = Some(hash.clone());
            }
            if msg.comment.is_some()
                && let Some(hash) = &user.comment_hash
            {
                msg.comment = None;
                msg.comment_hash = Some(hash.clone());
            }
        }
        ctx.send(src, Message::UserState(msg.clone()));
        ctx.except(src, Message::UserState(msg));
        if acl_changed {
            clear_acl_cache(state, ctx, dst);
        }
    }
}

/// `Server::setComment`: the comment and its hash are assigned in memory; a registered user's (id above 0) is
/// stored too.
fn set_comment(state: &mut State, session: u32, text: &str) {
    let Some(user) = state.users.get_mut(&session) else {
        return;
    };
    user.set_comment(text);
    if let Some(id) = user.user_id.filter(|id| *id > 0)
        && let Some(row) = state.registered.get_mut(&id)
    {
        text.clone_into(&mut row.comment);
    }
}

/// `Server::registerUser(ServerUser &)`: the user gets the next free id, or `None` when the name is empty,
/// invalid or already registered.
fn register_user(state: &mut State, session: u32) -> Option<u32> {
    let user = state.users.get(&session)?;
    let name = user.name.clone();
    let certificate = user.certificate.clone();
    if name.is_empty() || !valid_user_name(&name) {
        return None;
    }
    let lowered = name.to_lowercase();
    if state.registered.values().any(|row| row.name.to_lowercase() == lowered) {
        return None;
    }
    let id = state
        .registered
        .keys()
        .next_back()
        .map_or(1, |highest| highest.saturating_add(1))
        .max(1);
    state.registered.insert(
        id,
        crate::model::Registered {
            id,
            name,
            password: None,
            certificate,
            comment: String::new(),
            texture: Vec::new(),
        },
    );
    if let Some(user) = state.users.get_mut(&session) {
        user.user_id = Some(id);
    }
    Some(id)
}

/// `Server::msgUserRemove`.
pub(crate) fn handle_user_remove(state: &mut State, ctx: &mut Ctx, src: u32, mut msg: proto::UserRemove) {
    let dst = msg.session;
    if !state.users.contains_key(&dst) || !state.users.contains_key(&src) {
        return;
    }
    msg.actor = Some(src);

    let ban = msg.ban == Some(true);
    let needed = if ban { perm::BAN } else { perm::BAN | perm::KICK };
    if state.user_id_of(dst) == Some(0) || !state.has_permission(src, 0, needed) {
        deny_permission(ctx, src, src, 0, needed);
        return;
    }

    if ban {
        // Before Mumble 1.6 a ban meant certificate and address; each method is on unless switched off.
        let by_certificate = msg.ban_certificate.unwrap_or(true);
        let by_address = msg.ban_ip.unwrap_or(true);
        let certificate = state.users.get(&dst).and_then(|user| user.certificate.clone());
        let by_certificate = by_certificate && certificate.is_some();
        if !by_address && !by_certificate {
            return;
        }
        let address = state
            .users
            .get(&dst)
            .and_then(|user| user.conn)
            .and_then(|conn| state.conns.get(&conn))
            .map(|entry| entry.address.clone());
        state.server_bans.push(ServerBan {
            address: address.filter(|_| by_address),
            certificate: certificate.filter(|_| by_certificate),
        });
    }

    ctx.all(Message::UserRemove(msg));
    ctx.kill(dst);
    ctx.post(Effect::Closed { session: dst });
}

/// `Server::connectionClosed`: removes the user and tells the others, without actor or reason; an emptied
/// temporary channel is removed by a posted effect.
pub(crate) fn connection_closed(state: &mut State, ctx: &mut Ctx, session: u32) {
    let Some(user) = state.users.remove(&session) else {
        return;
    };
    if let Some(entry) = user.conn.and_then(|conn| state.conns.get_mut(&conn)) {
        entry.session = None;
        entry.phase = Phase::Closed;
    }
    ctx.except(
        session,
        Message::UserRemove(proto::UserRemove {
            session,
            ..Default::default()
        }),
    );
    leave_channel(state, ctx, user.channel_id);
}

/// Posts the removal of `channel` if it is temporary and empty (`Server.cpp:1742-1745`, `:2184-2187`).
fn leave_channel(state: &State, ctx: &mut Ctx, channel: u32) {
    let temporary = state.channels.get(&channel).is_some_and(|c| c.temporary);
    if temporary && !state.users.values().any(|user| user.channel_id == channel) {
        ctx.post(Effect::RemoveTempIfEmpty { channel });
    }
}

/// `Server::removeTemporaryChannelIfEmpty` for a channel without children (Murmur does not let a temporary
/// channel have any): the channel goes and everybody is told. The general removal with its cascade is the channel
/// model's.
fn remove_temp_if_empty(state: &mut State, ctx: &mut Ctx, channel: u32) {
    let removable = state.channels.get(&channel).is_some_and(|c| c.temporary)
        && !state.users.values().any(|user| user.channel_id == channel)
        && !state.channels.values().any(|c| c.parent == Some(channel));
    if !removable {
        return;
    }
    state.channels.remove(&channel);
    for other in state.channels.values_mut() {
        other.links.remove(&channel);
    }
    ctx.all(Message::ChannelRemove(proto::ChannelRemove { channel_id: channel }));
}

/// `Server::userEnterChannel` (`Server.cpp:2152-2192`) for a user that is moved.
fn enter_channel(state: &mut State, ctx: &mut Ctx, session: u32, channel: u32, mpus: &mut proto::UserState) {
    let Some(user) = state.users.get_mut(&session) else {
        return;
    };
    if user.channel_id == channel {
        return;
    }
    let old = user.channel_id;
    user.channel_id = channel;
    entered(state, ctx, session, Some(old), channel, mpus);
}

/// The part of `userEnterChannel` after the user is in the channel: the suppress mirror, the priority speaker
/// reset, the permission cache, the posted removal of an emptied temporary channel and the permission the client
/// is told about for the channel and its parent. The handshake calls it for a user that has no old channel.
pub(crate) fn entered(
    state: &mut State,
    ctx: &mut Ctx,
    session: u32,
    old: Option<u32>,
    channel: u32,
    mpus: &mut proto::UserState,
) {
    let may_speak = state.has_permission(session, channel, perm::SPEAK);
    if let Some(user) = state.users.get_mut(&session) {
        // A user who may speak and is suppressed, or the reverse, flips (`Server.cpp:2162-2168`).
        if may_speak == user.suppress {
            user.suppress = !may_speak;
            mpus.suppress = Some(user.suppress);
        }
        if user.priority_speaker {
            user.priority_speaker = false;
            mpus.priority_speaker = Some(false);
        }
    }
    clear_acl_cache(state, ctx, session);
    if let Some(old) = old {
        leave_channel(state, ctx, old);
    }
    send_client_permission(state, ctx, session, channel, false);
    if let Some(parent) = state.channels.get(&channel).and_then(|c| c.parent) {
        send_client_permission(state, ctx, session, parent, false);
    }
}

/// `Server::sendClientPermission` (`Server.cpp:2204-2243`): the client is told the permission it holds in
/// `channel` when it asked or when it differs from what it was last told. `SuperUser` is never told.
fn send_client_permission(state: &mut State, ctx: &mut Ctx, session: u32, channel: u32, explicitly_requested: bool) {
    let Some(subject) = state.subject(session) else {
        return;
    };
    if subject.user_id == Some(0) {
        return;
    }
    let granted = state.effective_permissions(&subject, channel);
    let Some(user) = state.users.get_mut(&session) else {
        return;
    };
    if explicitly_requested {
        user.last_permission_check = Some(channel);
    }
    let sent = user.permission_sent.get(&channel).copied().unwrap_or(0);
    if explicitly_requested || sent != granted {
        user.permission_sent.insert(channel, granted);
        ctx.send(
            session,
            Message::PermissionQuery(proto::PermissionQuery {
                channel_id: Some(channel),
                permissions: Some(granted),
                flush: None,
            }),
        );
    }
}

/// `Server::clearACLCache(user)` (`Server.cpp:2282-2335`) with `flushClientPermissionCache`
/// (`Server.cpp:2245-2280`): when what the client was told no longer matches (or it was told about twenty
/// channels), it gets one flushing `PermissionQuery` for the channel it last asked about (or its own); then the
/// suppress flag is mirrored from the permission to speak and broadcast when it changes.
pub(crate) fn clear_acl_cache(state: &mut State, ctx: &mut Ctx, session: u32) {
    let Some(subject) = state.subject(session) else {
        return;
    };
    let Some(user) = state.users.get(&session) else {
        return;
    };
    let mut matches = user.permission_sent.len() < 20;
    for (channel, sent) in &user.permission_sent {
        if !matches {
            break;
        }
        matches = state.channels.contains_key(channel) && state.effective_permissions(&subject, *channel) == *sent;
    }
    if !matches {
        let remembered = user.last_permission_check.filter(|id| state.channels.contains_key(id));
        let channel = remembered.unwrap_or(user.channel_id);
        let granted = state.effective_permissions(&subject, channel);
        if let Some(user) = state.users.get_mut(&session) {
            user.permission_sent.clear();
            user.last_permission_check = Some(channel);
            user.permission_sent.insert(channel, granted);
        }
        if subject.user_id != Some(0) {
            ctx.send(
                session,
                Message::PermissionQuery(proto::PermissionQuery {
                    channel_id: Some(channel),
                    permissions: Some(granted),
                    flush: Some(true),
                }),
            );
        }
    }

    let channel = state.channel_of(session);
    let may_speak = state.subject_has_permission(&subject, channel, perm::SPEAK);
    if let Some(user) = state.users.get_mut(&session)
        && may_speak == user.suppress
    {
        user.suppress = !may_speak;
        ctx.all(Message::UserState(proto::UserState {
            session: Some(session),
            suppress: Some(user.suppress),
            ..Default::default()
        }));
    }
}

/// Removes a connection that ended on its own (the socket closed, the task stopped): `connectionClosed` for a
/// user that is still in the world.
pub(crate) fn depart(state: &mut State, id: ConnId) {
    // What the connection posted is not going to be followed by a pong.
    run_posted(state, Some(id));
    let Some(session) = state.conns.get(&id).and_then(|entry| entry.session) else {
        if let Some(entry) = state.conns.get_mut(&id) {
            entry.phase = Phase::Closed;
        }
        return;
    };
    // A kicked user's removal is a posted effect that has not run yet: it removes the user itself.
    let pending = state
        .posted
        .iter()
        .any(|posted| posted.effect == Effect::Closed { session });
    if let Some(entry) = state.conns.get_mut(&id) {
        entry.phase = Phase::Closed;
    }
    if pending {
        return;
    }
    let mut ctx = Ctx::default();
    connection_closed(state, &mut ctx, session);
    finish(state, ctx, None);
}
