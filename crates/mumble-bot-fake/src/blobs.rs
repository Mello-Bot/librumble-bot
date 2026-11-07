//! Semantics of `RequestBlob`.
//!
//! Source: `Server::msgRequestBlob` (`mumble@08ac9b7:src/murmur/Messages.cpp:2495-2538`). Texts and textures that
//! were too long to travel inline (see [`crate::model::BLOB_INLINE_LIMIT`]) are fetched with this message. Every id
//! is answered once however often it is listed, in ascending order, and only when there is something to send: an
//! unknown id, or a channel or user whose blob is empty, gets no reply at all. The request is neither rate limited
//! nor treated as activity of the user (`MSG_SETUP_NO_UNIDLE`).
//!
//! The replies are separate messages: first one `ChannelState` per description, then one `UserState` per texture,
//! then one `UserState` per comment. They carry the whole blob, never a hash.

use std::collections::BTreeSet;

use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp as proto;

use crate::users::Ctx;
use crate::world::State;

/// `Server::msgRequestBlob`.
pub(crate) fn handle_request_blob(state: &State, ctx: &mut Ctx, src: u32, msg: &proto::RequestBlob) {
    let textures: BTreeSet<u32> = msg.session_texture.iter().copied().collect();
    let comments: BTreeSet<u32> = msg.session_comment.iter().copied().collect();
    let descriptions: BTreeSet<u32> = msg.channel_description.iter().copied().collect();

    for id in descriptions {
        if let Some(channel) = state
            .channels
            .get(&id)
            .filter(|channel| !channel.description.is_empty())
        {
            ctx.send(
                src,
                Message::ChannelState(proto::ChannelState {
                    channel_id: Some(id),
                    description: Some(channel.description.clone()),
                    ..Default::default()
                }),
            );
        }
    }
    for session in textures {
        if let Some(user) = state.users.get(&session).filter(|user| !user.texture.is_empty()) {
            ctx.send(
                src,
                Message::UserState(proto::UserState {
                    session: Some(session),
                    texture: Some(user.texture.clone()),
                    ..Default::default()
                }),
            );
        }
    }
    for session in comments {
        if let Some(user) = state.users.get(&session).filter(|user| !user.comment.is_empty()) {
            ctx.send(
                src,
                Message::UserState(proto::UserState {
                    session: Some(session),
                    comment: Some(user.comment.clone()),
                    ..Default::default()
                }),
            );
        }
    }
}
