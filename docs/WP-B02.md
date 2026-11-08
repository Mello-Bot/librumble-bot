# WP-B02 work log

Plan: section 9 of `docs/plans/WP-N11-mumble.md` in the `near` repository (revision 3), ADR-0023 and the ADR-0014
amendment. Task ids are the plan's. Owner decision D7 = A: the own session and the current channel are resolved in the
actor's `accept`, against the accepting connection; the handle-side command carries no session.

## B02-1 (m-4): `join_channel` and `send_text(CurrentChannel)` resolved in the actor

Commit `205153c`.

- `CommandKind::JoinChannel(ChannelId)` is what `Bot::join_channel` sends. A text to `TextTarget::CurrentChannel` is
  sent as `Recipient::CurrentChannel` (`TextTarget::resolve(current)` became `TextTarget::recipient()`).
- `CommandKind::resolve(state, own)` runs first in `Actor::accept`: `JoinChannel` becomes `MoveUser { user: own, .. }`
  of the connection's own session (`live.own`), a text to the current channel becomes a text to the channel that
  session is in, or `NotConnected` when the state holds no such user. Every later step (local checks, lane choice,
  wire message, matcher) sees only resolved commands.
- The handle no longer reads the status or a snapshot for these two methods, so it does not refuse them while the
  bot is not connected: the actor answers `NotConnected` (not connected) or the send fails with `Terminated`
  (stopped). `Bot::own_session` was removed with its last user.
- First form: the handle-side commands were variants of `CommandKind` and `Recipient`, with six dead arms in the matches
  past acceptance. The final review found that one of them let the actor test pass without the resolution; `890eaa1`
  moved them into a handle-side enum, `Requested::{JoinChannel, TextToCurrentChannel, Kind(CommandKind)}`, carried by
  `Request::Command` and turned into a `CommandKind` by `Requested::resolve` in `accept`. `CommandKind` and `Recipient`
  have no unresolved form, the arms are gone, and `TextTarget::recipient` returns `None` for `CurrentChannel`.
- Fail-before tests come in two parts, as the plan asks:
  1. the handle builds a command with no session or channel (`bot::tests`: `join_channel_carries_no_session`,
     `send_text_to_the_current_channel_sends_the_target_unresolved`, plus a status that is not `Connected` does not
     stop `join_channel`, and a fixed target is still resolved by the handle alone);
  2. `accept` resolves against the accepting connection (`actor::commands::tests`): the state gives session 1, the
     bot's number on the connection before, to bob in the root and the bot is session 5 in another channel; the
     message written moves session 5, and the text goes to the channel of session 5. `command::tests` cover
     `resolve` on its own.
- Mutation checks on a scratch copy (own target dir): the handle building `MoveUser { SessionId(1) }`, the handle
  resolving the current channel to 0, `resolve` ignoring `own`, and `resolve` reading the channel of session 1 each
  fail 1 to 3 of the new tests.

## B02-2 (m-6): the limited lane against the unlimited lane

Commits `5434c13` (first form) and `2ca3cda` (final form).

- First form (`5434c13`): the last slot of the window was left to the limited lane while it held a command. The final
  review showed that this gave the limited lane one command per window round under a saturated unlimited lane: the
  unlimited lane was filled first, so `room` was one slot every time, and text k of a queue was written after k window
  rounds (texts at [64, 104, 106], last blob at 102).
- Final form (`2ca3cda`): `dispatch` writes the limited lane first, then fills the unlimited lane up to the window less
  `kept = min(commands of the limited lane, burst, window - 1)` slots, which the limited lane can use at once.
  - A limited command that arrives when the window is full of unlimited commands waits for the answers of one window,
    not for the backlog of blob requests; the rest of its group goes out together with the answer of its first command.
    This is the guarantee, and what the README, the module comment and the `max_in_flight` documentation say.
  - The slots are kept as long as the lane is not empty, also while it waits for the bucket and while a group is in
    flight: a slot kept only while the bucket is open, or only while no group flies, is taken by the unlimited lane
    before the limited lane can use it. The tests pin both.
  - A window of one gives the slot to the limited lane first; the bucket paces that lane, so it cannot shut the other
    one out. The unlimited lane is written whenever the limited lane has nothing to send.
- Tests: in `actor::commands::tests`, around a helper that tracks the barriers and answers them: the limited lane is
  written before the unlimited lane, the unlimited lane uses every slot without a limited command or for a cancelled one,
  three texts behind a full window and a backlog of 14 blob requests go out within one window (the first at the first
  answer, the other two with the answer of the first), the slots are kept while the bucket is closed (paused clock) and
  while a group is in flight, and a window of one. `text_and_blobs::texts_are_not_starved_by_blob_misses` against the
  fake: no blob cache, no blob directory, 50 distinct hashes, 3 texts; every text is written before the last blob request.
- Mutation checks on a scratch copy (actor tests): one slot only fails 1; kept only while the bucket is open fails 3;
  kept only while no group is in flight fails 2; nothing kept fails 3; the limited lane written last fails 5.

## Dropped request at the batch limit

Commit `5b77374` (`fix(bot): never drop a request read past the batch limit`). It is outside section 9 of the plan; the
orchestrator acknowledged it as part of WP-B02.

- `live_request` (`actor/live.rs`) took up to `REQUEST_BATCH_LIMIT` (64) requests per burst, but the loop ended after the
  64th handled request with a further `try_recv`, so the request it read was dropped and its caller got
  `CommandError::Terminated` while the bot was connected. Any burst of more than 64 requests lost one request per 64.
- The loop now stops after the 64th handled request without reading another one; the rest stay in the channel for the
  next round of the event loop.
- The same pattern was looked for in the actor: the inbound loop (`handle_inbound`) handles an item before it checks its
  batch limit and reads the next one only when below it, so it is correct; the waiting and connecting states read one
  request per `select!`; the writer's close drain and the voice task read until the queue is empty. No other instance.
- Test: `text_and_blobs::a_burst_over_the_request_batch_is_answered_in_full` queues 1, 63, 64, 65, 128, 129 and 200
  commands at once (the bot's own comment is empty, so each is answered at once without a lane) and asserts that each is
  answered `NoEffect(Empty)`. With the old loop, request 64 of 65 gets `Terminated` (scratch copy with its own target).

## Gates

Run with `CARGO_BUILD_JOBS=2`, chained with `&&`, before each commit:

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot --all-targets -- -D warnings` | clean |
| `cargo test -p mumble-bot` | after the review fixes: 605 passed (412 unit, `text_and_blobs` 27); after the batch fix: 604 passed; after B02-1: 405 unit, `channel_commands` 18, `connect_loopback` 4, `identity_tls` 2, `lifecycle` 54, `text_and_blobs` 25, `transcripts` 31, `user_commands` 32, `voice` 17, `voice_udp` 4, 4 doc tests: 596 passed; after B02-2: 411 unit and `text_and_blobs` 26: 603 passed; `conformance` 0 run, 39 ignored (Murmur, owner only); 0 failed |
| `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps -p mumble-bot` | clean |

`mumble-bot-fake` is untouched; `Cargo.lock` is unchanged, so `cargo deny` was not run. The Murmur conformance tests and
the live check were not run (owner only).

## What near's WP-N11 uses

- `Bot::join_channel(channel)` and `Bot::send_text(TextTarget::CurrentChannel, html)` keep their signatures. They no
  longer fail in the handle with `NotConnected`/`Terminated` from the status: the actor answers `NotConnected` while the
  bot is not connected, and a stopped bot fails the send with `Terminated`. A command that waited across a reconnect is
  resolved on the connection that accepts it.
- `CommandKind`, `Recipient` and `TextTarget::recipient` are crate-private; the public API gained no item.
- `BotConfig::limits.max_in_flight` documents the kept slot; its default (32) is unchanged.
- `join_channel` and `send_text(CurrentChannel)` on a bot that is not connected now count in `BotStats.commands.failed`:
  the handle used to return before the outcome was counted. This is as for every other command.
- `Bot` methods other than these two are unchanged.

## Final review

`docs/WP-B02.review.md` (af21cbd): major 1 (m-6) fixed by `2ca3cda`; minor 2 (tests for the kept slot while the bucket is
closed and while a group is in flight) and minor 3 (window of one) by the same commit; minors 4 and 5 by `890eaa1`
(the handle-side enum was small and local); the nits by the commit that adds this section (the work log, the
`CLAUDE.md` mention, a handle test for `send_text(CurrentChannel)` while disconnected, folded in `890eaa1` with the
one-helper rewrite of the handle tests). Minor 6 (the ADR wording) is on the near side.
