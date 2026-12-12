//! The one channel into the actor and its byte budget.
//!
//! The reader's messages and the writer's reports share a single channel, so a command's `Written` or `Rejected`
//! report always reaches the actor before the pong of its barrier ping: the writer enqueues the report before it
//! writes the barrier, and the reader can only enqueue that pong afterwards.
use std::fmt;
use std::sync::Arc;

use mumble_client::limits::OutgoingMessage;
use mumble_client::message::Message;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::{ReaderEnd, WriterEnd};
use crate::command::LimitRejection;

/// An item for the actor, from the reader or the writer of the current connection.
///
/// `Debug` does not print a server message: it can carry user content.
pub(crate) enum Inbound {
    /// A message of the server. The permit returns the message's bytes to the budget when it is dropped.
    Message {
        message: Box<Message>,
        permit: OwnedSemaphorePermit,
    },
    /// The writer put the command whose barrier ping carries `id` on the connection.
    Written { id: u64 },
    /// The writer refused the command whose barrier ping carries `id`; the barrier was sent all the same.
    Rejected { id: u64, error: LimitRejection },
    /// The reader ended; nothing follows from it.
    ReaderEnded(ReaderEnd),
    /// The writer ended; nothing follows from it.
    WriterEnded(WriterEnd),
}

impl fmt::Debug for Inbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message { .. } => f.write_str("Message { .. }"),
            Self::Written { id } => f.debug_struct("Written").field("id", id).finish(),
            Self::Rejected { id, error } => f
                .debug_struct("Rejected")
                .field("id", id)
                .field("error", error)
                .finish(),
            Self::ReaderEnded(end) => f.debug_tuple("ReaderEnded").field(end).finish(),
            Self::WriterEnded(end) => f.debug_tuple("WriterEnded").field(end).finish(),
        }
    }
}

/// Bounds the bytes of decoded messages that wait for the actor.
///
/// Every queued message holds permits for its encoded size; the reader waits for permits before it queues, so a
/// hostile server cannot make the bot hold more than the budget plus one frame, whatever the queue's item capacity.
#[derive(Debug, Clone)]
pub(crate) struct ByteBudget {
    semaphore: Arc<Semaphore>,
    capacity: u32,
}

impl ByteBudget {
    /// A budget of `bytes` (at least 1, at most `u32::MAX`).
    pub(crate) fn new(bytes: usize) -> Self {
        let capacity = u32::try_from(bytes).unwrap_or(u32::MAX).max(1);
        Self {
            semaphore: Arc::new(Semaphore::new(capacity as usize)),
            capacity,
        }
    }

    /// Bytes not held by a queued message.
    #[cfg_attr(not(test), expect(dead_code, reason = "observed by tests"))]
    pub(crate) fn available(&self) -> usize {
        self.semaphore.available_permits()
    }

    /// Waits for `size` bytes (a message above the budget takes the whole budget).
    pub(crate) async fn acquire(&self, size: usize) -> OwnedSemaphorePermit {
        let wanted = u32::try_from(size).unwrap_or(u32::MAX).clamp(1, self.capacity);
        // The semaphore is never closed. Should that change, the reader would wait forever, which is
        // the safe direction: it stops reading instead of queueing without a bound.
        match Arc::clone(&self.semaphore).acquire_many_owned(wanted).await {
            Ok(permit) => permit,
            Err(_) => std::future::pending().await,
        }
    }
}

/// The encoded size of a message, used as its weight in the budget.
pub(crate) fn weight(message: &Message) -> usize {
    fn len<M: OutgoingMessage>(m: &M) -> usize {
        m.encoded_len()
    }
    match message {
        Message::Version(m) => len(m),
        Message::UdpTunnel(b) => b.len(),
        Message::Authenticate(m) => len(m),
        Message::Ping(m) => len(m),
        Message::Reject(m) => len(m),
        Message::ServerSync(m) => len(m),
        Message::ChannelRemove(m) => len(m),
        Message::ChannelState(m) => len(m),
        Message::UserRemove(m) => len(m),
        Message::UserState(m) => len(m),
        Message::BanList(m) => len(m),
        Message::TextMessage(m) => len(m),
        Message::PermissionDenied(m) => len(m),
        Message::Acl(m) => len(m),
        Message::QueryUsers(m) => len(m),
        Message::CryptSetup(m) => len(m.as_proto()),
        Message::ContextActionModify(m) => len(m),
        Message::ContextAction(m) => len(m),
        Message::UserList(m) => len(m),
        Message::VoiceTarget(m) => len(m),
        Message::PermissionQuery(m) => len(m),
        Message::CodecVersion(m) => len(m),
        Message::UserStats(m) => len(m),
        Message::RequestBlob(m) => len(m),
        Message::ServerConfig(m) => len(m),
        Message::SuggestConfig(m) => len(m),
        Message::PluginDataTransmission(m) => len(m),
        Message::Other(frame) => frame.payload.len(),
    }
}
