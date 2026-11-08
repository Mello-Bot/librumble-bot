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

## Re-check

Range `af21cbd..36254d6`: 890eaa1 (`Requested`), 2ca3cda (limited lane first, kept slots sized to the group), 36254d6
(docs).

**Verdict: merge-ready.** Major 1 and minors 2-5 are closed and the nits of finding 7 are handled. Minor 6 (ADR
wording) is still open on the near side. The points below are nits and do not block the merge.

### Status of the findings

| # | Status | Evidence |
| --- | --- | --- |
| 1 (major) | **Closed** | `commands.rs:267-279`: `dispatch_limited` runs first, then the unlimited lane stops `kept = min(limited.len(), burst, max_in_flight - 1)` short of the window. Batch case: `texts_are_not_starved_by_blob_misses` asserts that every text (3 of 3) is written before the last blob request. Late case (texts arriving at a full window): `texts_queued_behind_a_full_window_wait_for_one_window_not_for_the_backlog` writes the first text at the first answer and the other two together at that text's answer, while 8 or more blob requests are still queued. |
| 2 | Closed | `the_slot_is_kept_while_the_bucket_is_closed` and `the_slots_are_kept_while_a_group_is_in_flight` kill the two mutants that survived before (table below). |
| 3 | Closed | `max_in_flight = 1`: the limited lane gets the slot first (`a_window_of_one_gives_the_limited_lane_the_slot_first`); the bucket paces it, so the unlimited lane still runs (backlog test below). |
| 4, 5 | Closed | `Request::Command` carries `Requested::{JoinChannel, TextToCurrentChannel, Kind}` (`command.rs:333-390`); `CommandKind` and `Recipient` have no unresolved form and the six dead arms are gone. Bypassing `resolve` in `accept` no longer compiles (E0308, below). `Requested`'s `Debug` prints only the length of a text, and a test pins it. |
| 6 | Open (near) | The ADR-0014 amendment and ADR-0023 [D7] still say "when it has a sendable group"; the rule is now "the limited lane first, and up to `min(commands, burst, window - 1)` slots kept while it holds commands". |
| 7 | Done | Work log names `5b77374`; `CLAUDE.md` names WP-B02; one handle helper takes a status and covers `send_text(CurrentChannel)` in `Connecting` and `Waiting`; the failed-command counting is recorded. I cannot verify the work log's statement that the orchestrator acknowledged the batch fix: the orchestrator should confirm it in the plan or in PROGRESS. |

**Against the plan's criterion** ("each text within the bucket's schedule plus one round trip"): texts that fit the
bucket and are queued together leave as one group as soon as a slot is free; the blob backlog no longer counts. A text
that arrives while a limited group is in flight waits for that group's pong: that is D4's one-group-in-flight rule,
which applies just as much without blob load. That pong can still queue behind at most one window of unlimited answers
already in flight (FIFO pongs), so the residual delay is bounded by the window, never by the backlog. This meets the
criterion as the plan means it (the module comment `commands.rs:11-17` and `README.md:105-109` state exactly this).

### Starvation and deadlock with small windows (point 2 of the brief)

`kept <= max_in_flight - 1`, so `max_in_flight - kept >= 1` and nothing underflows; `burst >= 1` is validated
(`config.rs:529`). I added a reviewer test on a scratch copy: 20 self-mutes and 20 blob requests queued at once, a
paused clock, then a loop that answers the oldest command or sleeps to `limiter_wake`, failing on a state with nothing
in flight and no wake-up. I ran it for (window, burst) = (1,5), (2,5), (3,5), (6,5), (32,5), (2,1), (6,1). Every case
drains all 40 commands without a deadlock. With burst 5, the first 4 texts go out (the handshake's `Version` takes one
token), then all 20 blob requests run at pong speed while the bucket is closed, then the paced texts follow. With
burst 1, all blob requests go first. The unlimited lane is never starved.

Nit (throughput, not correctness): while the limited lane has a backlog longer than the bucket allows, `kept` stays
at `min(burst, window - 1)` even while the bucket is closed. The unlimited lane then has `window - kept` slots: 27 of
32 by default, but 1 of 6 with `max_in_flight = 6`. `config.rs:268-272` documents it. Removing the burst cap
(`kept = min(len, window - 1)`) survives every test; a test with a limited backlog longer than the burst would pin
the cap.

### Mutations of my own

Scratch `git archive` of 36254d6 with its own `CARGO_TARGET_DIR`, `set -euo pipefail` and a path guard; I deleted
the copy and its target afterwards. "Actor" means `actor::commands::tests`.

| Mutation | Result |
| --- | --- |
| `kept` = one slot while the lane is not empty | 1 actor test fails (`the_slots_are_kept_while_a_group_is_in_flight`) |
| `kept = 0` | 3 actor tests fail; `texts_are_not_starved_by_blob_misses` passes, because everything arrives in one batch and the limited lane goes first, as the implementer says |
| `kept` only while no group is in flight | 2 actor tests fail |
| `kept` only while the bucket is open and no group flies | 3 actor tests fail |
| `kept` without the burst cap | nothing fails (nit above) |
| limited lane dispatched last, kept rule unchanged | 4 actor tests fail (the work log says 5; its mutant probably differs, e.g. without `skip_cancelled_limited`); the fake-server test passes |
| `accept` takes the `Requested` as a `CommandKind` without `resolve` | does not compile (E0308) |
| `resolve` moves a session other than `own` | `join_channel_moves_the_own_session_of_the_accepting_connection` and the `resolve` unit test fail; the actor test now pins the resolution (finding 4) |

### Nits

- `README.md:107` is 149 characters and the comment at the top of `the_slot_is_kept_while_the_bucket_is_closed`
  (`commands.rs`) is 154. Both are wider than the 120 of `rustfmt.toml`, which does not wrap comments; ce42575 wrapped
  the last such README line.
- The actor tests named after texts (`texts_queued_behind_a_full_window_...`, the comments "text A/B/C") use
  self-mutes: both are limited commands, so the behaviour is the same, but the names could say "limited commands".
- `docs/WP-B02.md`: the mutation count for "limited lane written last" (5) differs from mine (4), see above.

### Gate

`CARGO_BUILD_JOBS=2`, `set -o pipefail`, one command chained with `&&`: `cargo fmt --check && cargo clippy -p
mumble-bot --all-targets -- -D warnings && timeout 1200 cargo test -p mumble-bot && RUSTDOCFLAGS='-D warnings' cargo
doc --no-deps`. Exit 0: 605 passed, 0 failed (412 unit, `channel_commands` 18, `connect_loopback` 4, `identity_tls`
2, `lifecycle` 54, `text_and_blobs` 27, `transcripts` 31, `user_commands` 32, `voice` 17, `voice_udp` 4, README doc
tests 4); `conformance` 39 ignored (not run); clippy and rustdoc clean. No new dependency, `unsafe` or `unwrap`
outside tests; comments are timeless; there is no personal data.
