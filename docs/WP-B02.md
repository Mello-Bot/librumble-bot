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
- The unresolved variants have arms in the exhaustive matches (`targets`, `is_limited`, `wire`, `applied_payload`,
  `diagnose`, `recipient_present`) so that nothing panics; none of them is reached after `accept`.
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

## B02-2 (m-6): one slot kept for the limited lane

Commit `5434c13`.

- `Actor::dispatch` leaves the last slot of `limits.max_in_flight` to the limited lane while that lane holds a command
  whose caller still waits. Without that, every slot a pong freed was refilled from the unlimited lane before the
  limited lane was looked at, and texts waited until the blob requests ran out.
- The slot is kept for as long as the limited lane is not empty, also while it waits for the bucket, not only when a
  group is sendable at that moment: a slot that is only kept at the instant the bucket opens would be taken by the
  unlimited lane a moment earlier. A command that arrives when the window is already full of unlimited commands waits
  for one answer (the plan's "bucket schedule plus one round trip"), then takes the kept slot.
- A window of one slot has nothing to keep: `max_in_flight = 1` is unchanged, so the unlimited lane is not shut out.
- Tests: six in `actor::commands::tests` (the slot is kept against blob requests, not kept without a limited command
  nor for a cancelled one, the freed slot goes to the limited lane, the unlimited lane refills once the limited lane is
  empty, a window of one) and `text_and_blobs::texts_are_not_starved_by_blob_misses` against the fake: no blob cache,
  no blob directory, 50 distinct hashes (so `route_blob` cannot answer locally), 3 texts queued behind them; the first
  text is written before the last blob request.
- Mutation checks on a scratch copy: the slot never kept fails 2 actor tests and the fake-server test; the slot always
  kept fails 4 actor tests.
- `BotConfig::limits.max_in_flight` and the README document the kept slot.

## Found, not fixed

- `actor/live.rs` `live_request` takes up to `REQUEST_BATCH_LIMIT` (64) requests in one burst; the request read by the
  last `try_recv` of the loop is dropped without being handled, so its caller gets `CommandError::Terminated` while the
  bot is connected. It showed up when a test queued 103 commands at once. It is outside WP-B02's task list; the
  fake-server test stays under 64 requests. A fix handles `next` after the loop (or loops until empty).

## Gates

Run with `CARGO_BUILD_JOBS=2`, chained with `&&`, before each commit:

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot --all-targets -- -D warnings` | clean |
| `cargo test -p mumble-bot` | after B02-1: 405 unit, `channel_commands` 18, `connect_loopback` 4, `identity_tls` 2, `lifecycle` 54, `text_and_blobs` 25, `transcripts` 31, `user_commands` 32, `voice` 17, `voice_udp` 4, 4 doc tests: 596 passed; after B02-2: 411 unit and `text_and_blobs` 26: 603 passed; `conformance` 0 run, 39 ignored (Murmur, owner only); 0 failed |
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
