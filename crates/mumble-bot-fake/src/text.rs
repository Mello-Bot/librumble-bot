//! Semantics of `TextMessage`, with the text relayed byte for byte.
//!
//! Source: `Server::msgTextMessage` (`mumble@08ac9b7:src/murmur/Messages.cpp:1632-1790`). Murmur checks the
//! text through a `QString` (`u8(msg.message())`) but forwards the protobuf message it parsed, and the C++
//! runtime does not validate UTF-8 in a proto2 `string`: a text that is not valid UTF-8 reaches the recipients
//! unchanged (confirmed against a real server by the WP-L02 run). The model therefore works on the raw frame
//! payload: [`parse`] reads the five fields of `TextMessage` the way the C++ runtime does (unknown fields and
//! known fields of another wire type are dropped, a missing required `message` fails the parse) and [`encode`]
//! writes them back in field order with the `actor` set.
//!
//! The text filter hook of the RPC layer, channel listeners and the HTML filter (`changed`) are not modelled: a
//! text that passes [`is_text_allowed`] travels as it came.

use std::collections::BTreeSet;

use bytes::Bytes;
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp::permission_denied::DenyType;
use mumble_client::tcp::{Frame, MessageType};
use tokio::time::Instant;

use crate::model::is_text_allowed;
use crate::perms::perm;
use crate::users::{Ctx, deny_permission, deny_type};
use crate::world::State;

/// The text of the easter egg Murmur refuses in the root channel (`Messages.cpp:1670-1676`).
const H9K_TEXT: &[u8] = b"Open the pod bay doors, HAL.";

/// The depth limit of the C++ runtime for nested groups.
const MAX_GROUP_DEPTH: usize = 100;

/// A `TextMessage` as the server read it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct RawText {
    pub(crate) sessions: Vec<u32>,
    pub(crate) channels: Vec<u32>,
    pub(crate) trees: Vec<u32>,
    pub(crate) message: Vec<u8>,
}

/// Reads a varint; `None` at the end of the input or after more than ten bytes.
fn read_varint(buf: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        let (&byte, rest) = buf.split_first()?;
        *buf = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn take<'a>(buf: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (head, rest) = buf.split_at_checked(len)?;
    *buf = rest;
    Some(head)
}

fn take_length_delimited<'a>(buf: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = usize::try_from(read_varint(buf)?).ok()?;
    take(buf, len)
}

/// Skips the value of a field of an unknown number or of a wire type the field does not use.
fn skip(buf: &mut &[u8], number: u64, wire_type: u64, depth: usize) -> Option<()> {
    match wire_type {
        0 => {
            read_varint(buf)?;
        }
        1 => {
            take(buf, 8)?;
        }
        2 => {
            take_length_delimited(buf)?;
        }
        3 => {
            if depth >= MAX_GROUP_DEPTH {
                return None;
            }
            loop {
                let tag = read_varint(buf)?;
                let (inner_number, inner_type) = (tag >> 3, tag & 7);
                if inner_type == 4 {
                    return (inner_number == number).then_some(());
                }
                skip(buf, inner_number, inner_type, depth + 1)?;
            }
        }
        5 => {
            take(buf, 4)?;
        }
        _ => return None,
    }
    Some(())
}

fn push_u32(list: &mut Vec<u32>, value: u64) {
    // A `uint32` field keeps the low 32 bits of a longer varint.
    list.push(u32::try_from(value & 0xffff_ffff).unwrap_or(0));
}

/// Reads the payload of a `TextMessage`; `None` when the C++ runtime would fail to parse it.
pub(crate) fn parse(payload: &[u8]) -> Option<RawText> {
    let mut buf = payload;
    let mut text = RawText::default();
    let mut message = None;
    while !buf.is_empty() {
        let tag = read_varint(&mut buf)?;
        let (number, wire_type) = (tag >> 3, tag & 7);
        match (number, wire_type) {
            // Field number 0 is invalid and a group end without its start is a broken group.
            (0, _) | (_, 4) => return None,
            // `actor` is replaced by the server.
            (1, 0) => {
                read_varint(&mut buf)?;
            }
            (2..=4, 0) => {
                let value = read_varint(&mut buf)?;
                match number {
                    2 => push_u32(&mut text.sessions, value),
                    3 => push_u32(&mut text.channels, value),
                    _ => push_u32(&mut text.trees, value),
                }
            }
            // The packed form of a repeated field.
            (2..=4, 2) => {
                let mut packed = take_length_delimited(&mut buf)?;
                while !packed.is_empty() {
                    let value = read_varint(&mut packed)?;
                    match number {
                        2 => push_u32(&mut text.sessions, value),
                        3 => push_u32(&mut text.channels, value),
                        _ => push_u32(&mut text.trees, value),
                    }
                }
            }
            (5, 2) => message = Some(take_length_delimited(&mut buf)?.to_vec()),
            _ => skip(&mut buf, number, wire_type, 0)?,
        }
    }
    text.message = message?;
    Some(text)
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let low = u8::try_from(value & 0x7f).unwrap_or(0);
        value >>= 7;
        if value == 0 {
            out.push(low);
            return;
        }
        out.push(low | 0x80);
    }
}

fn put_tag(out: &mut Vec<u8>, number: u64, wire_type: u64) {
    put_varint(out, (number << 3) | wire_type);
}

/// The payload of the message the server forwards: `actor` first, then the lists and the text, in field order.
pub(crate) fn encode(actor: u32, text: &RawText) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.message.len() + 16);
    put_tag(&mut out, 1, 0);
    put_varint(&mut out, u64::from(actor));
    for (number, list) in [(2, &text.sessions), (3, &text.channels), (4, &text.trees)] {
        for value in list {
            put_tag(&mut out, number, 0);
            put_varint(&mut out, u64::from(*value));
        }
    }
    put_tag(&mut out, 5, 2);
    put_varint(&mut out, u64::try_from(text.message.len()).unwrap_or(u64::MAX));
    out.extend_from_slice(&text.message);
    out
}

/// `Server::msgTextMessage`, over the frame payload.
pub(crate) fn handle_text_message(state: &mut State, ctx: &mut Ctx, src: u32, payload: &[u8], now: Instant) {
    // A payload that does not parse never reaches the handler, so it costs no token.
    let Some(text) = parse(payload) else {
        return;
    };
    if state.rate_limited(src, now) {
        return;
    }

    // `QString::fromUtf8` replaces what is not valid UTF-8 by U+FFFD; only the length matters here.
    let decoded = String::from_utf8_lossy(&text.message);
    if !is_text_allowed(state.text_limits(), &decoded) {
        deny_type(ctx, src, DenyType::TextTooLong);
        return;
    }
    if decoded.is_empty() {
        return;
    }
    if text.channels == [0] && text.message == H9K_TEXT {
        deny_type(ctx, src, DenyType::H9k);
        return;
    }

    let mut recipients: BTreeSet<u32> = BTreeSet::new();

    // Channels the text is addressed to: one unknown channel, or one the sender may not text to, ends the
    // handling, nothing is sent.
    for id in &text.channels {
        if !state.channels.contains_key(id) {
            return;
        }
        if !state.has_permission(src, *id, perm::TEXT_MESSAGE) {
            deny_permission(ctx, src, src, *id, perm::TEXT_MESSAGE);
            return;
        }
        recipients.extend(state.users_in(*id));
    }

    // Trees: the root of a tree has to be allowed; below it, a channel without the permission is skipped together
    // with its subtree (`:1727-1763`).
    let mut queue = std::collections::VecDeque::new();
    for id in &text.trees {
        if !state.channels.contains_key(id) {
            return;
        }
        if !state.has_permission(src, *id, perm::TEXT_MESSAGE) {
            deny_permission(ctx, src, src, *id, perm::TEXT_MESSAGE);
            return;
        }
        queue.push_back(*id);
    }
    while let Some(id) = queue.pop_front() {
        if state.has_permission(src, id, perm::TEXT_MESSAGE) {
            queue.extend(
                state
                    .channels
                    .iter()
                    .filter(|(_, record)| record.parent == Some(id))
                    .map(|(child, _)| *child),
            );
            recipients.extend(state.users_in(id));
        }
    }

    // Users addressed directly: the permission is checked in the channel they are in; an unknown session is
    // skipped (`:1766-1777`).
    for session in &text.sessions {
        if let Some(user) = state.users.get(session) {
            let channel = user.channel_id;
            if !state.has_permission(src, channel, perm::TEXT_MESSAGE) {
                deny_permission(ctx, src, src, channel, perm::TEXT_MESSAGE);
                return;
            }
            recipients.insert(*session);
        }
    }

    recipients.remove(&src);
    let frame = Frame {
        type_id: MessageType::TextMessage.into(),
        payload: Bytes::from(encode(src, &text)),
    };
    for session in recipients {
        ctx.send(session, Message::Other(frame.clone()));
    }
}

#[cfg(test)]
mod tests {
    use mumble_client::mumble_proto::tcp as proto;

    use super::*;

    fn text(message: &[u8]) -> RawText {
        RawText {
            sessions: vec![2],
            channels: vec![0, 7],
            trees: vec![1],
            message: message.to_vec(),
        }
    }

    #[test]
    fn encode_then_parse_round_trips_with_invalid_utf8() {
        let original = text(&[b'h', 0xff, 0xfe]);
        let wire = encode(9, &original);
        assert_eq!(parse(&wire), Some(original.clone()));
        // The actor leads, then the lists in field order, then the text.
        assert_eq!(&wire[..2], &[0x08, 9]);
        assert!(wire.ends_with(&[b'h', 0xff, 0xfe]));
    }

    #[test]
    fn parse_and_encode_agree_with_librumble_for_a_valid_message() {
        let valid = proto::TextMessage {
            actor: Some(4),
            session: vec![1, 2],
            channel_id: vec![3],
            tree_id: vec![5],
            message: "hi".into(),
        };
        let wire = crate::wire::encode_message(&Message::TextMessage(valid.clone())).unwrap();
        let frame = crate::wire::split_frame(&wire).unwrap();
        let parsed = parse(&frame.payload).unwrap();
        assert_eq!(
            (&parsed.sessions, &parsed.channels, &parsed.trees, &parsed.message),
            (&vec![1, 2], &vec![3], &vec![5], &b"hi".to_vec())
        );
        // What the model writes is what librumble writes for the same message.
        assert_eq!(&encode(4, &parsed)[..], &frame.payload[..]);
    }

    #[test]
    fn parse_drops_unknown_fields_and_wrong_wire_types() {
        // field 9 varint, field 3 as length-delimited bytes (packed form with one entry), field 6 fixed32,
        // then the message.
        let mut wire = vec![0x48, 0x01, 0x1a, 0x01, 0x07, 0x35, 1, 2, 3, 4];
        wire.extend([0x2a, 0x01, b'x']);
        let parsed = parse(&wire).unwrap();
        assert_eq!(parsed.channels, [7]);
        assert_eq!(parsed.message, b"x");
        // A known number with a foreign wire type (the actor as bytes) is skipped, the actor never survives.
        assert_eq!(parse(&[0x0a, 0x01, 0xaa, 0x2a, 0x00]).unwrap().message, b"");
    }

    #[test]
    fn parse_skips_groups_and_rejects_broken_input() {
        // An unknown group (field 9) around a varint, then the message.
        let wire = [0x4b, 0x08, 0x07, 0x4c, 0x2a, 0x01, b'x'];
        assert_eq!(parse(&wire).unwrap().message, b"x");
        // An unbalanced group, a truncated length, a missing required message, a stray end group, tag zero.
        assert_eq!(parse(&[0x4b, 0x08, 0x07]), None);
        assert_eq!(parse(&[0x2a, 0x05, b'x']), None);
        assert_eq!(parse(&[0x08, 0x01]), None);
        assert_eq!(parse(&[0x4c]), None);
        assert_eq!(parse(&[0x00, 0x00]), None);
        assert_eq!(parse(&[]), None);
    }

    #[test]
    fn long_varints_keep_the_low_32_bits() {
        let wire = [0x18, 0xff, 0xff, 0xff, 0xff, 0x1f, 0x2a, 0x00];
        assert_eq!(parse(&wire).unwrap().channels, [u32::MAX]);
        // Ten bytes at most.
        assert_eq!(
            parse(&[0x18, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01]),
            None
        );
    }
}
