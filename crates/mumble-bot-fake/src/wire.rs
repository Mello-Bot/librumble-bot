//! Framing helpers over librumble's public framing and message codecs.
//!
//! The fake never writes its own header or protobuf encoder: frames go through [`tcp::write_frame`] and typed
//! messages through [`message::write_message`] / [`message::read_message`]. Those are `async fn`s that complete
//! without suspending when the transport is a byte vector or a slice, so they are polled once here and the helpers
//! stay synchronous.

use std::future::Future;
use std::io;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use bytes::Bytes;
use mumble_client::message::{self, Message, MessageError};
use mumble_client::tcp::{self, Frame, FramingError, MessageType};

/// Length of a frame header: a 16-bit type and a 32-bit payload length.
pub(crate) const HEADER_LEN: usize = 6;

/// Polls `future` once; `None` if it is not ready.
fn ready<F: Future>(future: F) -> Option<F::Output> {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut cx) {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

/// The wire bytes of one frame (header and payload); `None` if the payload exceeds the protocol maximum.
pub(crate) fn frame_bytes(type_id: u16, payload: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    ready(tcp::write_frame(&mut out, type_id, payload))?.ok()?;
    Some(out)
}

/// Splits wire bytes produced by [`frame_bytes`] back into a [`Frame`].
pub(crate) fn split_frame(wire: &[u8]) -> Option<Frame> {
    let header = wire.get(..HEADER_LEN)?;
    let type_id = u16::from_be_bytes([*header.first()?, *header.get(1)?]);
    Some(Frame {
        type_id,
        payload: Bytes::copy_from_slice(wire.get(HEADER_LEN..)?),
    })
}

/// The wire bytes of `message`; `None` if its payload exceeds the protocol maximum.
pub(crate) fn encode_message(message: &Message) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    macro_rules! typed {
        ($variant:ident, $inner:expr) => {
            ready(message::write_message(&mut out, MessageType::$variant, $inner))?.ok()?
        };
    }
    match message {
        Message::Version(m) => typed!(Version, m),
        Message::UdpTunnel(payload) => return frame_bytes(MessageType::UdpTunnel.into(), payload),
        Message::Authenticate(m) => typed!(Authenticate, m),
        Message::Ping(m) => typed!(Ping, m),
        Message::Reject(m) => typed!(Reject, m),
        Message::ServerSync(m) => typed!(ServerSync, m),
        Message::ChannelRemove(m) => typed!(ChannelRemove, m),
        Message::ChannelState(m) => typed!(ChannelState, m),
        Message::UserRemove(m) => typed!(UserRemove, m),
        Message::UserState(m) => typed!(UserState, m),
        Message::BanList(m) => typed!(BanList, m),
        Message::TextMessage(m) => typed!(TextMessage, m),
        Message::PermissionDenied(m) => typed!(PermissionDenied, m),
        Message::Acl(m) => typed!(Acl, m),
        Message::QueryUsers(m) => typed!(QueryUsers, m),
        Message::CryptSetup(m) => typed!(CryptSetup, m.as_proto()),
        Message::ContextActionModify(m) => typed!(ContextActionModify, m),
        Message::ContextAction(m) => typed!(ContextAction, m),
        Message::UserList(m) => typed!(UserList, m),
        Message::VoiceTarget(m) => typed!(VoiceTarget, m),
        Message::PermissionQuery(m) => typed!(PermissionQuery, m),
        Message::CodecVersion(m) => typed!(CodecVersion, m),
        Message::UserStats(m) => typed!(UserStats, m),
        Message::RequestBlob(m) => typed!(RequestBlob, m),
        Message::ServerConfig(m) => typed!(ServerConfig, m),
        Message::SuggestConfig(m) => typed!(SuggestConfig, m),
        Message::PluginDataTransmission(m) => typed!(PluginDataTransmission, m),
        Message::Other(frame) => return frame_bytes(frame.type_id, &frame.payload),
    }
    Some(out)
}

/// Decodes one frame the way librumble's connection does (strict, then repaired).
pub(crate) fn decode_frame(frame: &Frame) -> Result<Message, MessageError> {
    let unexpected = || MessageError::Framing(FramingError::Io(io::ErrorKind::UnexpectedEof.into()));
    let wire = frame_bytes(frame.type_id, &frame.payload).ok_or_else(unexpected)?;
    let mut slice: &[u8] = &wire;
    ready(message::read_message(&mut slice)).unwrap_or_else(|| Err(unexpected()))
}

#[cfg(test)]
mod tests {
    use mumble_client::mumble_proto::tcp as proto;

    use super::*;

    #[test]
    fn typed_message_round_trips_through_frame_bytes() {
        let ping = Message::Ping(proto::Ping {
            timestamp: Some(42),
            ..Default::default()
        });
        let wire = encode_message(&ping).unwrap();
        let frame = split_frame(&wire).unwrap();
        assert_eq!(frame.type_id, u16::from(MessageType::Ping));
        assert_eq!(decode_frame(&frame).unwrap(), ping);
    }

    #[test]
    fn tunnel_and_unknown_frames_keep_their_bytes() {
        let tunnel = Message::UdpTunnel(Bytes::from_static(&[1, 2, 3]));
        let frame = split_frame(&encode_message(&tunnel).unwrap()).unwrap();
        assert_eq!((frame.type_id, &frame.payload[..]), (1, &[1u8, 2, 3][..]));
        assert_eq!(decode_frame(&frame).unwrap(), tunnel);

        let other = Message::Other(Frame {
            type_id: 999,
            payload: Bytes::from_static(b"xyz"),
        });
        let frame = split_frame(&encode_message(&other).unwrap()).unwrap();
        assert_eq!(decode_frame(&frame).unwrap(), other);
    }

    #[test]
    fn malformed_payload_is_a_decode_error() {
        let frame = Frame {
            type_id: MessageType::TextMessage.into(),
            payload: Bytes::from_static(&[0xff, 0xff, 0xff]),
        };
        assert!(decode_frame(&frame).is_err());
    }

    #[test]
    fn oversized_payload_is_refused() {
        let payload = vec![0u8; tcp::PROTOCOL_MAX_PAYLOAD_LEN as usize + 1];
        assert!(frame_bytes(1, &payload).is_none());
    }
}
