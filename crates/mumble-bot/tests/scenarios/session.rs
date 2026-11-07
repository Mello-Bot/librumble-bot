//! Scenarios of the session itself: each runs on any [`Backend`].

use super::{Backend, Role};
use crate::support::settle;

/// A privileged, an unprivileged and a plain bot connect one after the other; their transcripts hold the whole
/// burst, handshake included: the order of the messages, the permissions of each role, the channel tree and the
/// join of every later bot as the earlier ones see it.
pub(crate) async fn handshake_burst<B: Backend>(backend: &B) {
    let admin = backend.bot(Role::Privileged).await;
    let guest = backend.bot(Role::Unprivileged).await;
    let target = backend.bot(Role::Target).await;
    settle().await;
    for (bot, others) in [
        (&admin, [&guest, &target]),
        (&guest, [&admin, &target]),
        (&target, [&admin, &guest]),
    ] {
        for other in others {
            assert!(bot.user(other.session).is_some(), "{} sees {}", bot.name, other.name);
        }
    }
}
