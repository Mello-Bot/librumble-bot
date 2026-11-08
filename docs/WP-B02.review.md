# WP-B02 final review

Range `b76a6a6..5b77374` on `claude/wp-b02-actor-resolution` (205153c, 5434c13, b82a545, 5b77374). Specifications:
§9 of `near/docs/plans/WP-N11-mumble.md` rev. 3 with D7 = A, the ADR-0023 draft, the ADR-0014 amendment (2026-11-08),
this repository's `CLAUDE.md` and near's `LESSONS.md` (L1-L14; the file has no L15).

**Verdict: not merge-ready.** m-4 is closed and the batch-limit fix is correct, but B02-2 does not meet the plan's
acceptance criterion for m-6 (finding 1, major): under a saturated unlimited lane only one limited command is in
flight per window round, so the second and later queued texts still wait for the blob requests to run out. The
README and a test comment state the opposite. No blocker.

## Findings

### 1. Major: the kept slot sends the limited lane one command per window round; texts after the first still wait behind the blob requests

Evidence:

- `crates/mumble-bot/src/actor/commands.rs:263-273`: `dispatch` fills the unlimited lane to `max_in_flight - kept`
  first, then `dispatch_limited` sizes the group with `room = max_in_flight - fifo.len()` (`:284`). With the unlimited
  lane saturated, `room` is exactly 1 every time, so every limited group has one command. While that group is in
  flight (`bound.in_flight() > 0`, `:278`) nothing else from the limited lane is sent; its pong comes after the pongs of
  the ~31 unlimited windows written before it, and each of those pongs refills the unlimited lane up to
  `max_in_flight - 1`. Text *k* of a queue is therefore written after *k* full window rounds, not within "the
  bucket's schedule plus one round trip" (plan §9, B02-2), although the bucket (burst 5) allows all of them at once.
- Reproduction (scratch copy of HEAD, own target dir): a copy of `texts_are_not_starved_by_blob_misses`
  (`crates/mumble-bot/tests/text_and_blobs.rs:483`) that asserts the position of **every** text instead of the first
  one fails: `texts at [64, 104, 106], last blob at 102, total 108`. Texts 2 and 3 are written after the last of the
  50 blob requests, exactly as before the fix.
- The test only checks the first text (`text_and_blobs.rs:525-543`), while its doc comment (`:480-481`) says "Texts
  queued behind a lane full of blob misses are sent after one round trip, not after the blob requests ran out".
  `README.md:107-108` says "a lane of blob requests cannot hold texts back for longer than one answer"; the module
  comment `commands.rs:11-14` says the same for "a command". Both are true for the first limited command only.
- Impact on near: WP-N11 splits a long message into up to 4 parts and allows up to 10 texts per call (plan §6.4, D5);
  under blob load (a plugin reading comments or textures of many users) parts 2-4 each wait one window of blob
  answers, i.e. up to 31 texture replies per part.

Fix (either, the first is smaller):

- Dispatch the limited lane **before** the unlimited fill, then compute `kept` and fill the unlimited lane. Checked
  on the scratch copy: the reviewer test above passes, and `channel_commands`, `lifecycle`, `text_and_blobs`,
  `transcripts` and `user_commands` stay green; two actor tests that pin the write order
  (`the_limited_lane_keeps_a_slot_against_a_lane_of_blob_requests` expects `[blob, blob, blob, user]`,
  `a_window_of_one_has_no_slot_to_keep` expects `[blob]`) need their expected order updated. It also gives the limited
  lane the slot first for `max_in_flight = 1` (finding 3).
- Or keep `min(limited.len(), bucket burst, max_in_flight - 1)` slots instead of one, so a whole sendable group fits
  when the previous group's pong arrives.

Either way, extend `texts_are_not_starved_by_blob_misses` to assert that every queued text (no more than the burst)
is written before the last blob request, and correct the README, the module comment and the test comment. If the
owner prefers one limited command per round, the plan's criterion and the three texts must say so instead.

### 2. Minor: the rule "keep the slot also while the lane waits for the bucket" is not pinned by any test

Evidence: `docs/WP-B02.md:41-43` justifies keeping the slot while the limited lane waits for the bucket ("a slot that
is only kept at the instant the bucket opens would be taken by the unlimited lane a moment earlier"). On the scratch
copy, the mutation that keeps the slot only when the bucket is open and no group is in flight

```rust
let kept = usize::from(
    max_in_flight > 1
        && !live.lanes.limited.is_empty()
        && live.bound.in_flight() == 0
        && live.bound.available(Instant::now()) > 0,
);
```

passes all 411 unit tests, `lifecycle`, `user_commands` and the implementer's tests in `text_and_blobs` (only the
reviewer test of finding 1 fails, for another reason). The weaker mutation `&& live.bound.in_flight() == 0` survives
as well; it is in fact equivalent for the limited lane (the group's pong frees its own slots), so keeping the slot
while a group is in flight only idles one slot of the window.

Fix: add an actor test in `commands.rs`: exhaust the bucket with five self-mutes and their pongs, queue a sixth and
enough blob requests to fill the window, advance the paused clock to `limiter_wake` and dispatch: the sixth must be
written at once, without a blob pong. Optionally keep the slot only when no limited group is in flight (`kept` also
requires `live.bound.in_flight() == 0`), which gives the unlimited lane its 32nd slot back while the group flies.

### 3. Minor: m-6 stays open for `max_in_flight = 1`

Evidence: `commands.rs:265-266` keeps nothing for a window of one, so the unlimited lane refills the only slot on
every pong before `dispatch_limited` runs, and a text waits until the blob requests run out, without bound.
`config.rs:268-270` documents it ("gives the slot to the other lane") and the test `a_window_of_one_has_no_slot_to_keep`
pins it, but the ADR-0014 amendment promises "blob requests can no longer delay texts ... without bound" with no
exception.

Fix: the first fix of finding 1 (limited lane first) closes it, since the limited lane is itself paced by the bucket
and cannot shut the other lane out; otherwise state the exception in the ADR-0014 amendment.

### 4. Minor: the actor test for `JoinChannel` passes without the resolution it claims to prove

Evidence: `join_channel_moves_the_own_session_of_the_accepting_connection` (`commands.rs:874-889`) passes when
`accept` does not call `resolve` at all (scratch mutation: `kind.resolve(&self.state, live.own)` replaced by
`Ok(kind)`), because the "unreachable" arm `CommandKind::JoinChannel(channel) => Wire::UserState { ..user_state(own) }`
(`command.rs:641-644`) builds the same wire message from `live.own`. The mutation is caught only by the fake-server
tests through the matcher (`join_channel_moves_the_bot`, `self_move_is_limited_other_move_is_not`, the transcripts),
whose `observe_user_state` has no `JoinChannel` arm (`command.rs:792-803`), so the command would end `NoEffect`. The
two text tests and `resolve`'s unit tests do catch their mutations.

Fix: in that test also assert the window's matcher (or answer the window with an echo and expect
`Applied`), or assert on `kind` before dispatch through a helper. Better still, see finding 5.

### 5. Minor: unresolved commands share the type of resolved ones

Evidence: `CommandKind::JoinChannel` and `Recipient::CurrentChannel` need six defensive arms that are dead after
`accept` (`command.rs:575, 583, 611, 641-644, 709`; `correlate.rs:295, 317, 350`), and "nothing past acceptance sees
it" (`command.rs:239-240`) is a comment, not a type. None of the arms panics, and a stray unresolved text would end
`TargetGone` (`correlate.rs:317`), so this is not a defect today, but a future command added to the handle-side form
compiles into every downstream match.

Fix: carry a handle-side enum in `Request::Command` (for example `Requested::{JoinChannel(ChannelId),
TextToCurrentChannel(String), Kind(CommandKind)}`) and turn it into `CommandKind` in `accept`; the dead arms and
`Recipient::CurrentChannel` disappear and the compiler enforces the invariant (CLAUDE.md goal 3).

### 6. Minor: the ADR wording differs from the rule implemented

Evidence: the ADR-0014 amendment and ADR-0023 [D7] in near say the slot is reserved "when it has a sendable group";
the code (and the orchestrator's D7 brief, and `docs/WP-B02.md:41-43`) keeps it whenever the limited lane holds a
non-cancelled command, including while it waits for the bucket or for an in-flight group.

Fix: align the near ADR text with the rule finally kept after finding 1 (near repository, WP-N11 branch).

### 7. Nit: small documentation and test points

- `docs/WP-B02.md:57`: "Commit: see the log" can name `5b77374` now that it exists.
- `CLAUDE.md` still names only `docs/WP-B01.md` as the work log and `WP-B01-librumble-bot.md` as the plan; add WP-B02
  and §9 of the WP-N11 plan.
- `bot.rs:726-747` duplicates `handle_without_actor` with another status; give the helper a status parameter. No
  handle test covers `send_text(CurrentChannel)` with a status other than `Connected`, and
  `commands_when_disconnected_fail_fast` (`tests/lifecycle.rs:1074`) does not call `send_text`.
- Behaviour change not recorded in the work log: `join_channel` and `send_text(CurrentChannel)` on a disconnected bot
  now count in `BotStats.commands.failed` (the handle used to return before `count`). It is consistent with every
  other command; mention it under "What near's WP-N11 uses".
- The batch-limit fix (5b77374) is outside plan §9; it is a separate, well-described commit, so it only needs the
  orchestrator's acknowledgement in the plan or PROGRESS.

## Checked and found sound

**m-4 (B02-1) is closed.**

- The handle sends `CommandKind::JoinChannel(channel)` (`bot.rs:262`) and `Recipient::CurrentChannel`
  (`bot.rs:380`, `command.rs:229-235`); `Bot::own_session` is gone and no other handle method reads the status or a
  snapshot to build a command (grep of `own_user`, `ConnectionStatus::Connected` in `bot.rs`: only `wait_connected`).
- `accept` resolves first (`commands.rs:124-131`), after the closing check, against `self.state` and `live.own`.
  Both come from the same handshake outcome (`actor/mod.rs:344-360` and `Live::start(.., SessionId(outcome.session))`),
  so a request that waited in the channel across a reconnect is resolved on the connection that reads it. Commands in
  the lanes, parked on a blob read or in flight never cross a connection: `teardown` fails them
  (`live.rs:479-481`). `blob_read` re-enqueues only kinds that passed `accept`. No other place builds a `CommandKind`
  inside the actor.
- Outcomes: in `Waiting`/`Connecting`, `idle_request` answers `NotConnected` (`actor/mod.rs:281-284`); during the
  shutdown drain `accept` answers `Terminated` (`commands.rs:120-123`); after the actor ends, the send fails or the
  reply is dropped, both mapped to `Terminated` (`bot.rs:484-491`). This matches every other command and the
  documented "fail fast" contract (`bot.rs:55`), and `commands_when_disconnected_fail_fast` covers `join_channel`
  while connecting. Removing the handle-side check is sound: the handle's view was the cause of m-4, and the request
  channel is bounded, so a call can wait for capacity but is always answered by the actor's view at acceptance.
- A text to the current channel with no own user in the state answers `NotConnected`, as the handle did; an empty
  text to the current channel still answers `NotConnected` before `InvalidArgument`, as before.
- `is_limited` of the resolved `MoveUser { own }` is true, so the bot's own move stays on the limited lane.

**Batch-limit fix.** `live_request` (`live.rs:291-326`) handles at most 64 requests and never reads a 65th; a
`Disconnected` read becomes `None` and is handled on the next iteration or the next round. Every other loop was
checked: `handle_inbound` (`live.rs:364-411`) counts and tests the limit before `try_recv`, and breaks on a ping
without reading further; `step_waiting`/`step_connecting` read one request per `select!` and hand it to
`idle_request` on every branch; the writer's close drain (`io/writer.rs:140`) reads `VoiceJob`, which has the single
variant `Tunnel`, until empty; the voice task's `try_recv` (`voice/task.rs:609`) reads one frame per tick into
`active.head`; `mumble-bot-fake`'s `drain_controls` (`conn.rs:218`) reads until empty and handles each item. No other
instance.

**Reservation rule otherwise.** `max_in_flight` is validated `>= 1` (`config.rs:543`), so `max_in_flight - kept`
cannot underflow; cancelled heads are skipped before `kept` is computed (`commands.rs:264`), and a later cancellation
releases the slot at the next dispatch, which the pong of any command in flight triggers. With the rate limit
disabled the limited lane stays empty and nothing is kept. No deadlock: the limited lane always has `room >= 1` or
waits for a pong of a command in flight; the unlimited lane always keeps `max_in_flight - 1 >= 1` slots for
`max_in_flight >= 2`.

**Fail-before of my own** (scratch `git archive` of HEAD, own `CARGO_TARGET_DIR`, `set -euo pipefail`, path guard,
deleted afterwards):

| Mutation | Result |
| --- | --- |
| handle builds `MoveUser { own from status }` again | `join_channel_carries_no_session`, `the_handle_does_not_decide_on_connectivity_for_join_channel` fail |
| `accept` skips `resolve` | 2 actor text tests fail; 14 fake-server tests in 4 binaries fail; the actor `JoinChannel` test passes (finding 4) |
| slot never kept (`kept = 0`) | 2 actor tests and `texts_are_not_starved_by_blob_misses` fail |
| slot kept only when no group is in flight | every implementer test passes (finding 2) |
| slot kept only when the bucket is open | every implementer test passes (finding 2) |
| batch loop reads before checking the limit | `a_burst_over_the_request_batch_is_answered_in_full` fails |
| reviewer test "every text before the last blob" at HEAD | fails: texts at 64, 104, 106, last blob at 102 (finding 1) |
| candidate fix "limited lane first" | reviewer test passes; integration binaries green; 2 order-pinning actor tests need updating |

**Rules.** No `unsafe`, no `unwrap`/`expect`/`panic` outside tests, no new dependency (`Cargo.lock` unchanged), no
lock across `.await`, no unbounded channel, no blocking call. Comments are timeless (the "now"/"no longer" hits are in
the work log and commit bodies, which describe history). No personal data (`mumble.example.org`, `alice`, `bob`).
Commit messages are Conventional Commits with fail-before evidence and the trailers; `fix(bot)` is right since the
public API is unchanged (L5). The public API gained no item.

## Commands run

All with `CARGO_BUILD_JOBS=2`, one build at a time, in the worktree:

```bash
set -o pipefail && cargo fmt --check && cargo clippy -p mumble-bot --all-targets -- -D warnings \
  && timeout 1200 cargo test -p mumble-bot && RUSTDOCFLAGS='-D warnings' cargo doc --no-deps
```

Result: exit 0. fmt clean; clippy clean; tests 604 passed, 0 failed (411 unit, `channel_commands` 18,
`connect_loopback` 4, `identity_tls` 2, `lifecycle` 54, `text_and_blobs` 27, `transcripts` 31, `user_commands` 32,
`voice` 17, `voice_udp` 4, README doc tests 4), `conformance` 39 ignored (not run); rustdoc without warnings. The
Murmur conformance tests and the live examples were not run.
