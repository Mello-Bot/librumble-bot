//! Task helpers shared by the actor and the voice source.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::task::{JoinError, JoinHandle};

/// A spawned task that is aborted when this handle is dropped.
///
/// Dropping a bare [`JoinHandle`] detaches the task; this wrapper ties its life to its owner, so that a task owned by a
/// value that is dropped (an actor that ended, or panicked) does not outlive it. It is a future that resolves to the
/// task's result, like the handle it holds.
#[derive(Debug)]
pub(crate) struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> AbortOnDrop<T> {
    /// Takes ownership of the task of `handle`.
    pub(crate) fn new(handle: JoinHandle<T>) -> Self {
        Self(handle)
    }

    /// Aborts the task now; awaiting the handle then yields a cancelled [`JoinError`].
    pub(crate) fn abort(&self) {
        self.0.abort();
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl<T> Future for AbortOnDrop<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // `JoinHandle` is `Unpin`, so the wrapper is too.
        Pin::new(&mut self.0).poll(cx)
    }
}
