//! Scripted, byte-exact server behaviour.
//!
//! The modelled server answers a client the way Murmur does. A [`Script`] replaces that model on one connection
//! for sequences the model cannot produce: a pong nobody asked for, a denial together with an echo, pongs in the
//! wrong order, a malformed protobuf, a frame cut in half. While a script runs, every incoming frame belongs to
//! it: frames that do not match the awaited step are recorded and dropped, and the model answers nothing, not
//! even pings. When the last step is done the model takes over again.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use mumble_client::message::Message;

/// One thing the server writes.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// A typed message, framed by librumble's encoder.
    Message(Box<Message>),
    /// A frame with an arbitrary type and payload, framed by librumble's `write_frame` (for payloads that are not
    /// valid protobuf, such as invalid UTF-8 inside a string field).
    Raw {
        /// The wire type id.
        type_id: u16,
        /// The payload bytes, verbatim.
        payload: Vec<u8>,
    },
    /// Bytes written as they are, header included or not (a truncated frame, a bad length).
    Bytes(Vec<u8>),
}

impl Out {
    /// A typed message.
    #[must_use]
    pub fn message(message: Message) -> Self {
        Self::Message(Box::new(message))
    }

    /// A frame with a raw payload.
    #[must_use]
    pub fn raw(type_id: impl Into<u16>, payload: impl Into<Vec<u8>>) -> Self {
        Self::Raw {
            type_id: type_id.into(),
            payload: payload.into(),
        }
    }

    /// Bytes without any framing.
    #[must_use]
    pub fn bytes(bytes: impl Into<Vec<u8>>) -> Self {
        Self::Bytes(bytes.into())
    }
}

impl From<Message> for Out {
    fn from(message: Message) -> Self {
        Self::message(message)
    }
}

/// The reaction to an awaited message.
pub(crate) type Reaction = Box<dyn FnMut(&Message) -> Vec<Out> + Send>;

/// One step of a [`Script`].
pub(crate) enum Step {
    Send(Out),
    Sleep(Duration),
    /// Waits for the next frame of the type, decodes it and writes what the reaction returns.
    Reply {
        type_id: u16,
        reaction: Reaction,
    },
    /// Closes the connection.
    Close,
}

/// An ordered list of steps run on one connection (see the module documentation).
#[derive(Default)]
pub struct Script {
    steps: VecDeque<Step>,
}

impl fmt::Debug for Script {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Script").field("steps", &self.steps.len()).finish()
    }
}

impl Script {
    /// An empty script.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes `out`.
    #[must_use]
    pub fn send(mut self, out: impl Into<Out>) -> Self {
        self.steps.push_back(Step::Send(out.into()));
        self
    }

    /// Pauses the connection (frames wait unread) for `duration`; follows the runtime clock, so paused time
    /// advances it.
    #[must_use]
    pub fn sleep(mut self, duration: Duration) -> Self {
        self.steps.push_back(Step::Sleep(duration));
        self
    }

    /// Waits for the next frame of `kind` (frames of other types are dropped), passes it decoded to `reaction`
    /// and writes everything `reaction` returns, in order. A frame of that type that does not decode is skipped.
    #[must_use]
    pub fn reply_to(
        mut self,
        kind: impl Into<u16>,
        reaction: impl FnMut(&Message) -> Vec<Out> + Send + 'static,
    ) -> Self {
        self.steps.push_back(Step::Reply {
            type_id: kind.into(),
            reaction: Box::new(reaction),
        });
        self
    }

    /// Waits for the next frame of `kind` and writes nothing for it.
    #[must_use]
    pub fn await_frame(self, kind: impl Into<u16>) -> Self {
        self.reply_to(kind, |_| Vec::new())
    }

    /// Closes the connection (the client reads end of stream).
    #[must_use]
    pub fn close(mut self) -> Self {
        self.steps.push_back(Step::Close);
        self
    }

    /// Whether the script has no step left.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub(crate) fn front(&self) -> Option<&Step> {
        self.steps.front()
    }

    pub(crate) fn front_mut(&mut self) -> Option<&mut Step> {
        self.steps.front_mut()
    }

    pub(crate) fn pop(&mut self) -> Option<Step> {
        self.steps.pop_front()
    }
}
