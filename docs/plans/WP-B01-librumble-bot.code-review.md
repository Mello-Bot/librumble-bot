> Moved from the `near` repository (`docs/plans/WP-B01-librumble-bot.code-review.md` at `b6a213c`) on 2026-12-05: plans and decisions live in the repository they are about. Paths inside the text are the original ones in `near`; ADR numbers are kept as stable names.

# WP-B01 code review (B1-B12 and CR1)

**Status:** complete. **Verdict:** approve with fixes. Nothing blocks the gate "review of B10/B12 accepted after CR1",
but the five medium findings should be fixed before near depends on the crate. M-1 and M-2 were reproduced. The minor
items can go into the same follow-up.
**Range:** `librumble-bot` `2a1e503..46539f3` (branch `claude/tender-turing-yan0p4`), 46 commits (B1-B12, the B8
budget fix, the B11 follow-up, CR1).
**Against:** plan rev. 6 (§0 owner decisions), its adversary review, ADR-0014 (with the D25 amendment),
`near/CLAUDE.md`, `LESSONS.md`, `librumble-bot/CLAUDE.md` (including the rumble code-style lessons) and the work log
`librumble-bot/docs/WP-B01.md`. Paths below are relative to `librumble-bot/crates/`.

## Commands run

All commands ran with `CARGO_BUILD_JOBS=2`, in a separate worktree at `46539f3` with its own `CARGO_TARGET_DIR`. The
B13 implementer works in the main checkout at the same time. The worktree and its target directory were removed
afterwards.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings` | clean |
| `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps -p mumble-bot -p mumble-bot-fake` | clean |
| `cargo test -p mumble-bot` | passed: 268 unit tests and 18 + 4 + 2 + 45 + 24 + 29 + 32 integration tests; the 29 conformance tests are ignored |
| `cargo test -p mumble-bot-fake` | 184 passed |
| `cargo deny check` | advisories, bans, licences and sources ok (only warnings about licence allowances that nothing uses) |

Two reproductions were added as temporary tests in the scratch worktree and never committed. Both fail at `46539f3`:

- M-1: `actor::commands::tests::review_repro_hash_changed_while_file_read` prints
  `answer = Outcome(Applied(Text("old comment")))` and `cache[new hash] = Some(..."old comment")`.
- M-2: `lifecycle::review_repro_events_closed_after_shutdown_with_handle_held`. The last event is
  `Disconnected { reason: Shutdown }`, then `recv` returns nothing for 60 virtual minutes (`Elapsed`).

## What was checked and holds

- **Correlation.** Every command and keepalive ping is numbered by one counter (`Live::next_ping_id`) and goes on the
  single control lane. A FIFO entry is pushed only after `try_send` succeeds (`actor/commands.rs:289-296`,
  `actor/live.rs:308-311`), so the FIFO matches the write order.
  - Window messages go only to the front entry (`correlate.rs:169-184`).
  - A pong for a later entry fails the skipped entries and tears the connection down. An unknown pong is ignored.
  - The writer queues `Written`/`Rejected` before it writes the barrier, on the same `Inbound` channel as the
    reader (`io/writer.rs:120-129`), so the report always comes before its pong (m-2).
  - Precedence is Rejected > Denied > Applied > NoEffect (`correlate.rs:251-273`).
  - At teardown, only the front window is finalised, and only when it holds a denial or an echo
    (`correlate.rs:222-237`).
  - The matchers follow the §3.4.3 table, including actor-less blob replies and create-by-name/parent.
- **Batches and the snapshot-before-events invariant.** A batch ends at a pong, after 64 messages, at the end of the
  connection or when the channel is empty. `publish` assigns the sequence numbers, replaces the `watch` and only then
  broadcasts (`actor/mod.rs:187-206`); the pong's command is answered after that (`live.rs:368-376`). `Connected` and
  `Disconnected` follow the same order. `event_never_ahead_of_snapshot` uses random batch boundaries and a probe
  waker; it is a real test.
- **Rate limiter.**
  - `BucketBound` implements §2.4.1 exactly: start at 1 token, anchor on the last pong of a group, groups only while
    nothing limited is in flight, floor rounding.
  - The lane classification matches Murmur's `RATELIMIT` sites: own `UserState`, channel creation, text.
  - A command cancelled inside a group is not counted. A partial group (the control lane is full) books only what was
    sent.
  - The property test runs the exact Murmur bucket with arrival-time semantics, and mutations of the bound make it
    fail (log B4).
- **Lifecycle.**
  - Backoff is 1-60 s with equal jitter, and resets after a stable connection.
  - `SlowRetry`, `Retry` and `Stop` follow §3.3.
  - Liveness is 4 unanswered keepalives, checked at the fifth tick; any pong resets the count, and barrier pongs do
    not count.
  - The handshake bound is 25 s.
  - Shutdown drains commands, the lanes and parked blob reads, then sends `Close` and aborts.
  - Dropping the last handle shuts the bot down. A drop guard publishes `Stopped` even after a panic.
  - `Bot::spawn` returns `NoRuntime` outside a runtime.
- **Secrets.**
  - `Secret` wraps `Zeroizing<String>`, has a redacted `Debug` and no `Display`.
  - `Identity` and `BotConfig` have hand-written redacting `Debug`s.
  - `CredentialsGuard` wipes the username, password and tokens on success, on error and on abort, and is tested.
  - `IdentityError` never quotes its input.
  - No error type carries a secret.
- **Panics, `unsafe`, dependencies.**
  - `unwrap_used`, `expect_used` and `panic` are denied by the workspace lints, and clippy is clean.
  - `unsafe_code` is denied.
  - The dependencies are exactly D17's. The added tokio `fs` feature is the one the plan's blob store implies.
  - No lock is held across an `.await`; clippy's `await_holding_lock` passes. The budget's critical section is
    synchronous.
- **Bounded memory in the bot.**
  - Request, inbound, lane, voice and blob-read channels are all bounded; `Inbound` also has a byte budget.
  - The broadcast reports lag.
  - Parked blob commands are capped at `lane_capacity`.
  - The in-memory blob cache is bounded by bytes, with a working LRU and compaction.
  - The users and channels caps raise a `StateError`.
- **Server-shaped trees and removals.**
  - The only walk is `check_parent`, which is iterative and capped at 1024. `children` and `users_in` are filters.
  - `ChannelRemove` reparents orphans, moves users and drops links before the removal event.
- **Blob store paths.**
  - The server directory is built from `host_port`, keeping `[a-z0-9._-]` and replacing everything else with `_`. It
    always ends in `_<port>`, so it cannot be `.` or `..` and cannot contain a separator.
  - File names are the hex of the hash.
  - The store refuses non-files and files over 16 MiB.
  - A write goes to a temporary file in the same directory and is then renamed.
- **Public surface and commit types (L5).** Test helpers stay `#[cfg(test)]`/`pub(crate)`. Public API arrives in
  `feat` commits. `test` commits touch only tests, transcripts, the conformance example and `cfg(test)` code. The work
  log is mixed into `4fffd50` (a nit). Comments are timeless. Fixtures, transcripts and the example hold no personal
  data.
- **Tests.** I found no test that asserts nothing (scripted scan of every test body). The fail-before mutations
  recorded per task are credible and specific.

## Findings

No blockers and no majors. Severity order: medium, then minor.

### M-1 (medium): a parked blob read is cached and answered under the field's current hash, not the hash it read

`mumble-bot/src/actor/commands.rs:194-215`. `blob_read` rebuilds the key from the state at the moment the read
returns:

```rust
let hash = kind.blob_field(&self.state).and_then(|field| field.hash().cloned());
if let (Some(content), Some(hash)) = (read.content, hash) {
    self.blobs.insert(hash, Arc::clone(&content));
```

The content is the file of the hash the command was parked on (`BlobRoute::Disk(hash)`, `:156-167`). Neither
`Parked` nor `BlobRead` keeps that hash.

**Failure scenario.**
1. `user_texture(bob)` is parked on hash A.
2. While the disk read runs, Bob changes his avatar, and a `UserState { texture_hash: B }` is applied.
3. The read returns A's bytes. The actor answers `Applied(A's bytes)` and stores A's bytes in the memory cache under
   B.
4. Every later `user_texture(bob)` is answered from memory with the old avatar, for as long as the entry stays in the
   LRU, across reconnects too. The disk is not poisoned (only `BlobReply` writes), so a restart heals it.

Reproduced by the temporary test above.

**Fix.**
- Carry the requested `BlobHash` in `Parked`.
- On a hit, insert the content under that hash.
- Then route again against the current state with `blob_route`. If the field still holds that hash, answer. If it
  holds another hash, park again or queue the request. If it is inline or empty, answer from the state.
- Add the reproduction as a test.

### M-2 (medium): `Events::recv` never reports `Closed` while any `Bot` handle exists

`mumble-bot/src/bot.rs:62-69` (`Shared::events: broadcast::Sender`) and `event.rs:336-340`. The latter documents
`Closed` as "The bot has stopped and every event was delivered", and `recv`'s docs say "`Closed` when the bot has
stopped".

`Shared` keeps a `broadcast::Sender` so that `subscribe` works, so the channel closes only when the actor **and**
every handle are gone. The only test of `Closed` (`tests/lifecycle.rs:966-990`) drops every handle first.

**Failure scenario.** near keeps the `Bot` in its client manager, calls `bot.shutdown().await` (or the bot stops on
`RejectPolicy::Stop` or with reconnection disabled), and its consumer task loops on `events.recv()`. The task never
ends after `Disconnected`, and nothing tells it the bot is gone. Reproduced: shutdown with a handle held, then `recv`
pends for 60 virtual minutes.

**Fix.**
- Keep a `broadcast::WeakSender` in `Shared` (tokio 1.54 has `Sender::downgrade`).
- `subscribe` upgrades it. When the upgrade fails, it returns an `Events` over a channel whose sender is already
  dropped, so the first `recv` gives `Closed`.
- Add the reproduction as a test.

### M-3 (medium): the budget slot is dated at reservation, but Murmur counts the attempt at accept, up to 30 s later

`mumble-bot/src/connect.rs:264-289` (reservation at `:277`) and `budget.rs:67-99`. `try_addresses` reserves, which records `now`, and then
gives `dial` up to `timeouts.connect` = 30 s. Murmur records the attempt when it accepts the TCP connection
(`Meta::banCheck` from `Server::newClient`). The 10 s margin of the D25 amendment assumes the accept follows the
reservation within 10 s. A SYN that is lost and retransmitted (Linux retransmits at about 1, 3, 7 and 15 s) breaks
that.

**Failure scenario.**
1. Eight attempts are reserved at t = 0. On a lossy path they are accepted at t ≈ 15 s.
2. The budget frees all eight at t = 130 s, and eight new attempts are accepted at once.
3. At t = 130 s, Murmur's inclusive 120 s window [10 s, 130 s] holds 16 attempts, more than 10. The near host is
   banned for 300 s, and every bot on that server goes down.

The fake's autoban accepts at reservation time, so `reconnect_storm_respects_attempt_budget` cannot see this.

**Fix (either).**
- (a) Re-date the slot when the TCP connect resolves, whether it succeeded or failed. `reserve` would return a
  reservation that `dial` confirms. The server's accept is never later than our connect completing, and a connect that
  times out was never accepted.
- (b) Make the default window timeframe + connect timeout + margin (160 s). This is simpler but costs throughput.

Either way, add a unit test with a delayed accept. ADR-0014 D25 needs a one-line amendment for the chosen rule.

### M-4 (medium): user content is logged through `Debug` of `CommandKind`

`CommandKind` derives `Debug` (`command.rs:319`) and carries:
- the text of `Text { message }`;
- `SetOwnComment(String)`;
- the description of `SetChannelDescription`;
- channel names;
- kick and ban reasons.

It is logged at these sites:
- `actor/commands.rs:119` (`debug!(?kind, %error, "command refused locally")`);
- `:200`, `:283`, `:292` (`"command sent"`, once per command);
- `correlate.rs:254`, at `warn`.

Plan §3.9: "Never logged: … message text, comments, descriptions (user content; lengths only)". At `debug` every
chat message near sends ends up in the logs. The `warn` site needs no debug level at all.

**Fix.** Write a `Debug` for `CommandKind` (and `Wire`, `Queued` and `Request`, which embed it) that prints the
variant, the ids and the lengths of strings. Add a test like `errors_and_debug_output_never_contain_the_password`
that formats a text command and asserts its content is absent.

### M-5 (medium): the transcripts do not record window boundaries, so the fake's window placement is not pinned to Murmur

`mumble-bot/tests/scenarios/record.rs:154-210` drops every `Ping` line ("their number follows the clock"). It then
compares each bot's message list, concatenated (`tests/transcripts.rs`).

Plan §6.1 asks for "the server→bot messages of **each window**". The correlation design rests on where a message
falls relative to the barrier pong. Several fake semantics are exactly about window placement:
- the second, actor-less `UserRemove` after a kick;
- the posted removal of an emptied temporary channel;
- `async_effects` (default off, so effects come in-window);
- the temporary-channel move-in.

A divergence there passes the transcript check. The CR1 scenarios themselves passed on Murmur, so the bot's outcomes
are verified for those 29 scenarios. The fake-only interleaving tests are the ones that rest on the unpinned
placement.

Smaller gaps of the same kind: `ServerSync` is rendered without `max_bandwidth`, and the welcome text is not rendered.

**Fix.**
- Record the bot→server direction too: the connector already wraps the stream, so tap writes as well as reads.
- Render a `-- barrier` marker at the pong of each barrier ping, that is, a `Ping` the bot sent right after a
  command frame. Barriers are deterministic, keepalives are not.
- Re-record at CR2. Until then, list this as a known limit of CR1 in the log.

### m-1 (minor): the budget is keyed by the configured host string, while Murmur counts per source address and process

`budget.rs:71`, `connect.rs:277`. Murmur's count covers every virtual server of the process. Two bots configured with
`mumble.example.org` and with its IP literal, or two virtual-server names on one Murmur, get two budgets of 8 each.
Up to 16 attempts can then land in one window and ban the host.

**Fix.** Reserve per resolved IP in `try_addresses` (`address.ip()`), keeping the host key for connectors without
addresses. Otherwise, document in the `ConnectionBudget` docs that one Murmur must always be named the same way.

### m-2 (minor): the messages between `ServerSync` and `ServerConfig` are bounded in count only

`connect.rs:35, 411-424`. `early` keeps up to 1024 messages under the 2 MiB floor frame limit, which is about 2 GiB
held during the handshake. A broken or hostile server can push that within the 25 s bound. The 16 MiB inbound budget
applies only once `Live` exists.

**Fix.** Bound `early` by `limits.inbound_bytes` as well, using `io::inbound::weight`. A server over the bound is
treated like one without a `ServerConfig`.

### m-3 (minor): blob files are not synced before the rename

`blob_store.rs:147-174`. `fs::write` + `rename` is atomic for concurrent readers, but there is no `sync_all`. After a
power loss, a renamed file can survive empty or truncated. Hashes are not verified (D10), so it is then served as a
hit, `Applied("")` or a truncated texture, for good. Temporary files left by a crash (`*.tmp-<pid>-<n>`) are never
removed.

**Fix.**
- Open the file, `write_all`, `sync_all`, then rename.
- Treat a zero-length file as a miss.
- Optionally remove stale `*.tmp-*` files when the store starts.

### m-4 (minor): `join_channel` and `send_text(CurrentChannel)` resolve the bot's identity in the handle, not in the actor

`bot.rs:234-237`, `bot.rs:351-358`. The own session comes from the status, and the current channel from the latest
snapshot. When a reconnect happens between that read and the actor's `accept`:
- the old session number is sent as a plain `move_user`;
- if the server has handed that number to someone else, which Murmur does when it reuses freed ids, the bot moves
  another user on the unlimited lane;
- otherwise the call fails with a confusing `UserNotPresent`.

The text deviation is listed in the log; the `join_channel` one is not.

**Fix.** Add `CommandKind::JoinChannel(ChannelId)` and resolve `CurrentChannel` in `accept`, both from `live.own` and
the actor's state.

### m-5 (minor): a `UserState` can leave a dangling channel id

`state/apply.rs:530-532` stores `channel_id` without checking that the channel exists. `ChannelRemove` moves users to
`new_parent.unwrap_or(ROOT)` (`:370`) even when the root is absent. A conformant Murmur never does either; this is the
same hygiene the rumble lesson asks for at removal.

**Fix.** On an unknown channel, keep the user's previous channel (or the root, for a new user) and log at `warn`, as
`parent_of_new_channel` does for channels.

### m-6 (minor): the unlimited lane can starve the limited lane

`actor/commands.rs:230-274`. `dispatch` fills the FIFO from the unlimited lane first. When that leaves no room,
`dispatch_limited` returns without a wake-up, and at every pong the unlimited lane takes the freed slot again. A caller
that keeps the unlimited lane full, for example with blob requests, delays texts and self moves without bound.

**Fix.** Reserve one FIFO slot for the limited lane when it is non-empty, or alternate which lane goes first.

### m-7 (minor): `error.rs` does not re-export every error enum

`error.rs` re-exports `CommandError`, `InvalidArgument`, `NotApplied`, `ConfigError` and `IdentityError`. `ConnectError`,
`RejectKind`, `EventsError` and `DisconnectReason` are missing, while plan §3.11 says every error enum is re-exported
there.

**Fix.** Add them.

### m-8 (minor): `ResourceLimits::validate` has no upper bounds

`config.rs:510` (`ResourceLimits::validate`) only rejects zero.
- `broadcast::channel(event_capacity)` panics above `usize::MAX >> 1` and allocates every slot up front.
- `mpsc::channel` panics above the semaphore maximum.

A configuration value can therefore panic or abort inside `Bot::spawn`, a library panic outside the lint's reach.

**Fix.** Cap `event_capacity`, `request_queue` and `lane_capacity` at sane maxima (for example 2²⁰) with
`InvalidLimit`.

### m-9 (minor, fake): the fake reads ahead through unbounded channels

`mumble-bot-fake/src/conn.rs:103` (frames) and `world.rs:731` (controls). The fake's reader drains the duplex
immediately, so no test can show a bot's writer meeting TCP back-pressure from a slow server. The crate is test-only,
but near will reuse it.

**Fix.** A bounded frames channel (for example 64), so a busy or sleeping connection pushes back on the client as
Murmur's socket would.

### Nits

- `budget.rs:251`: "the old window" describes history; say "a 120 s window".
- `4fffd50` (a `test` commit) also edits `docs/WP-B01.md`.
- The blob tests leave their directories in the system temp directory (`/tmp/mumble-bot-blob-*-<pid>-<n>`,
  `/tmp/mumble-bot-it-*`); several from earlier runs were found on the machine. Remove them at the end of each test.

## Deviations listed in the work log

| Deviation | Verdict |
| --- | --- |
| B2: `SuperUser` refused by validation, extra `ConfigError` variants | justified (WP-L02 evidence: Murmur relays no `SuperUser` voice) |
| B3: blob reply as `Change::BlobReply`; unknown parent attaches to the root; empty `links` means "not sent" | justified (see m-5 for users) |
| B4: throughput floor `0.8 × rate / (1 + rate × RTT)` | justified, folded into the plan |
| B5: `SessionId` in `DenialKind`; `own` stored in the matcher | justified (D9) |
| B6: `wire.rs`, synchronous codec helpers polled once | justified; `None` is handled as an error |
| B7: DNS bounded by the connect timeout; `hide_os`; 1024 early messages | justified; see m-2 for the byte bound |
| B8: `ConnectError::Config`, `PingFifo::has_commands`, initial `Connecting` | justified |
| B8 → fix: budget window 130 s (ADR-0014 amended) | justified, but the margin does not cover a delayed accept (M-3) |
| B10: request drain before dispatch; one capacity for both lanes; registered admin instead of `SuperUser` | justified |
| B10: `tests/correlation.rs` merged into `user_commands.rs`; `report_precedes_pong_across_batches` structural only | acceptable (the writer unit test plus the single channel prove it) |
| B12: blob reads on their own channel instead of `Inbound::BlobRead` | justified (the store outlives connections) |
| B12: `CurrentChannel` resolved in the handle | acceptable, but see m-4 |
| B12: atomicity tested only by its observable side | honest; see m-3 for crash safety |
| CR1: `MUMBLE_CONFIG_REMEMBERCHANNEL=false`; remembered channels not modelled by the fake | acceptable for B01; near must expect a registered bot to land in its last channel after a reconnect |
| CR1: harness settles 150 ms after joins | correct consequence of D9 (presence is the bot's own cache) |
| CR1: five `fix(fake)` divergences | each is backed by transcript evidence in its commit body; good |

## Recommendation

Accept the B10/B12 review gate after CR1. Before near's Mumble work package depends on the crate:
- fix M-1 to M-4, each with a fail-before test;
- either do M-5 at CR2 or record it in the log as a known limit of CR1;
- schedule the minor items with B13-B18. m-1 and m-3 are one-line design choices to confirm with the owner.
