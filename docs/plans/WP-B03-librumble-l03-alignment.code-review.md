# WP-B03 code review: librumble-bot aligned to librumble WP-L03 and WP-L04

**Reviewer:** reviewer agent, 2026-12-06.
**Range:** `e9dd90a..2c01335` (T0 to T8) on branch `claude/b03-librumble-l03`, on top of the plan commits
`47c34ae..6aec7cd`; compared with `main` `a299bd6`.
**Checked against:** the plan `WP-B03-librumble-l03-alignment.md` (revision 3, accepted 2026-12-06, "Decisions" and §14
"As built"), its adversarial review `WP-B03-librumble-l03-alignment.review.md`, the work log `docs/WP-B03.md`, the two
ADR-0014 amendments of 2026-12-06, `docs/FOLLOW-UPS.md`; librumble at `6132f2e` (read with `git show`, checkout not
touched): `mumble-client` `src/connect.rs`, `src/connect/dial.rs`, `src/connection.rs`, `src/ping.rs`, `src/voice.rs`,
`tests/alloc_free_voice.rs`; the rules of this repository's `CLAUDE.md`, near's `CLAUDE.md`, `LESSONS.md`,
`WORKFLOW.md` (crypto-agility) and the `near-rust-conventions` skill.

## Verdict

**0 blockers, 0 majors, 3 minors, 4 nits.** The alignment is faithful to the plan and to ADR-0050/ADR-0051: the time
rules, the error mapping, the budget hook and the keep-alive behave as at `a299bd6` for every duration the clock can
hold; the five panic sites are gone; the voice hot path allocates nothing on the paths the plan names; the public API is
unchanged; the lockfile moves exactly as the plan lists; every gate is green. The test-only `unsafe` is confined and
justified.

**Mergeable** once the three minors are fixed or accepted (each is a few lines; none changes the public API or a
decision), and after the Murmur conformance run of plan §5.4, which T8 names as the step before the pull request and
which this review did not run (brief: no server connections). Two minors (m-1, m-2) were reproduced on a scratch copy;
the probes are quoted below so the implementer can turn them into tests.

## Commands run

All with `CARGO_TARGET_DIR=/home/user/librumble-bot-target`, `CARGO_BUILD_JOBS=2`, at `2c01335`.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings` | clean |
| `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` | clean |
| `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok` (warnings only: duplicate `hashbrown`/`syn`, unmatched licence allowances) |
| `cargo test -p mumble-bot` | **623 passed, 39 ignored** (conformance), 0 failed: unit 424, `channel_commands` 18, `connect_loopback` 4, `identity_tls` 2, `lifecycle` 60, `text_and_blobs` 27, `transcripts` 31, `user_commands` 32, `voice` 17, `voice_udp` 4, README doc tests 4; matches the work log |
| `cargo test -p mumble-bot-fake` | **186 passed** |
| `git diff a299bd6..2c01335 -- Cargo.lock` (package lines) | exactly plan §3.1: `bytes` 1.12.1 → 1.12.2, `protox`/`protox-parse` → 0.10.0, `pin-project-lite` 0.2.17 → 0.2.19, the three git crates → `6132f2e`; removed `beef`, `lazy_static`, `logos`/`logos-codegen`/`logos-derive` 0.15.1, `rustc_version`, `semver`; nothing added |
| Probes on a scratch copy (`git archive` of `2c01335`, own target dir, deleted afterwards) | m-1 and m-2 reproduced, see below |

`cargo public-api` is not installed; the public API was compared by reading the diff (see "Checked and sound").
Not run, as briefed: the Murmur conformance suite and any connection to a server.

## Findings

### Blockers

None.

### Majors

None.

### Minors

#### m-1 — A budget window of 30 years or more busy-loops once the limited deadline passes

**Where:** `crates/mumble-bot/src/budget.rs:165` and `:176` (commit `f0f207f`, T6); `ConnectionBudget::new` at
`:83-90` stores the window unchanged.

**Defect.** T6 limits the instant a waiter sleeps until (`clock::deadline(oldest, self.window)`, at most 30 years),
but the pruning just above it still compares with the unlimited window
(`now.saturating_duration_since(start) >= self.window`). With a window of 30 years or more, once the limited deadline
has passed the oldest attempt is never pruned, `try_reserve` returns `Err(Some(free_at))` with `free_at` in the past,
`sleep_until(free_at)` is ready at once, and `reserve_key` loops without waiting. The clock module promises that such a
duration "means never" (`clock.rs:11-13`); here it means "wait 30 years, then spin". The other four sites are
consistent: after their limited deadline they act once (drain elapsed, next attempt).

**Reproduced** (scratch copy, unit test in `budget.rs`, paused clock run on its own thread with a 10 s real-time
watchdog):

```rust
let budget = ConnectionBudget::new(1, window);
drop(budget.reserve("h").await);
let waited = tokio::time::timeout(wait, budget.reserve("h")).await;
```

| `window` | `wait` (virtual) | Result |
| --- | --- | --- |
| `Duration::MAX` | 1 h | returns (the committed test's case) |
| `Duration::MAX` | 31 years | **never returns**: the task stays runnable, so the paused clock never reaches the timeout |
| 20 years | 31 years | returns (control) |

**Scenario.** In production it needs 30 years of uptime, so the impact is low; but a paused-clock test that waits past
the ceiling hangs instead of failing, and on a real runtime the loop would hold a worker at 100 % with the budget's
mutex taken on every turn.

**Fix.** Limit the window once, where it enters: `window: window.min(clock::MAX_WAIT)` in `ConnectionBudget::new`
(the pruning and the deadline then agree, and after 30 years the slot frees like every other "never" of the bot). Keep
the `clock::deadline` call at `:176` (it is still the one rule). Add the second probe row above as a test
(`a_budget_window_beyond_the_clock_waits_without_spinning`, paused clock, `timeout` of 31 years returns).

#### m-2 — A raw packet dropped on a full or closed queue still allocates, against the module doc

**Where:** `crates/mumble-bot/src/voice/receive.rs:13-15` (module doc) and `:180-197` (`deliver_audio`), commit
`4aa2e08` (T5b).

**Defect.** The module doc says "A packet that is not delivered costs no allocation". `deliver_audio` copies the payload
(`Bytes::copy_from_slice`, `:184`) after the sender check but **before** `try_send` (`:188`), so a packet from a known
sender that meets a full queue (`Delivery::Dropped`) or a dropped consumer (`Delivery::NoConsumer`) is allocated and
freed at once. That is exactly the load case: a consumer that falls behind makes every further packet cost an
allocation and a free on the voice task.

**Reproduced** (scratch copy, a sixth test next to the T5b ones, same `alloc_rig(true)`, queue of 128 never drained):
260 datagrams fill the queue (128 delivered), then 100 more (50 audio of `KNOWN`, 50 pings) are fed under
`allocations_in`: **50 allocations** where the module doc implies 0.

Not a regression against `a299bd6` (the owned decoder allocated for those packets too), and the plan's tests do not
claim this case; the defect is the doc's claim, and the missed zero is cheap to reach.

**Fix.** Reserve the queue slot before copying:

```rust
match self.packets.try_reserve() {
    Ok(permit) => {
        permit.send(VoicePacket { sender, frame_number, opus: Bytes::copy_from_slice(opus_data), is_terminator, context });
        self.counters.add_voice_packet_received();
        Delivery::Queued
    }
    Err(mpsc::error::TrySendError::Full(())) => { self.counters.add_voice_packet_dropped(); Delivery::Dropped }
    Err(mpsc::error::TrySendError::Closed(())) => Delivery::NoConsumer,
}
```

The counters and `Delivery` values stay as they are. Add the probe as
`a_raw_packet_dropped_on_a_full_queue_allocates_nothing` (0 for the 50 dropped audio packets, and the dropped counter
moves by 50). If the implementer prefers not to change the code, correct the module doc to "a packet that is not
queued (unknown sender) costs no allocation; a packet dropped on a full queue costs its copy".

#### m-3 — The public docs do not state that 30 years or more means "never"

**Where:** `crates/mumble-bot/src/config.rs:173-181` (`ReconnectPolicy::initial_delay`, `max_delay`), `:225-237`
(`Timeouts::ping_interval`, `shutdown_drain`), `crates/mumble-bot/src/budget.rs:80-83` (`ConnectionBudget::new`),
`crates/mumble-bot/src/bot.rs:44-50` (`ConnectionStatus::Waiting::retry_at`); commit `f0f207f`.

**Defect.** Plan §4 row 6 lists B03-1 C as the one observable behaviour change ("a panic becomes a working bot"), and
the ADR-0014 amendment records the rule, but no rustdoc of the public items says it. A library user who sets
`shutdown_drain = Duration::MAX` or `max_delay = Duration::MAX` cannot learn from the API docs that it means "wait
without limit", nor that `retry_at` then reads about 30 years ahead. Plan §3.9 did not list these docs, so this is a
gap of the plan carried into the code, not a deviation.

**Fix.** One sentence on `Timeouts` (struct doc) and `ReconnectPolicy` (struct doc): "A duration of 30 years or more
means no limit (`Duration::MAX` included), as for tokio's timers"; the same clause on `ConnectionBudget::new`
("a window of 30 years or more never frees a dated attempt"); and on `retry_at`: "about 30 years ahead when the delay
means never". A `docs:` commit; no test needed beyond rustdoc.

### Nits

- **n-1 — Lines over the 120-column wrap.** `crates/mumble-bot/src/connect.rs:399` (a 166-character doc line, commit
  `f718aa5`; rustfmt does not wrap comments), `README.md:210` (`f411c22`), `CLAUDE.md:24` (`2c01335`). Rewrap.
- **n-2 — Timeless wording.** `crates/mumble-bot/src/clock.rs:5`: "A new place that adds a configured duration …";
  "Any place that adds …" says the same without "new" (near `CLAUDE.md`, timeless comments).
- **n-3 — The counting allocator can, in theory, unwind.** `crates/mumble-bot/src/test_alloc.rs:32`:
  `count.get() + 1` is overflow-checked in the test profile, and a `GlobalAlloc` method must not unwind. Unreachable
  in practice (2^64 allocations) and copied from librumble's precedent; `count.get().wrapping_add(1)` makes the SAFETY
  comment of `:37-38` ("the bookkeeping … neither allocate[s] nor ha[s] destructors") also true for panics. Optional.
- **n-4 — T1's commit body names the wrong count** ("mumble-bot-fake (18 passed)", `eb530df`). Already recorded in
  the work log; pushed history stays as it is. Nothing to do.

## Checked and sound

- **Plan conformance.** Every task T0-T8 matches its row in plan §8 (files, commit type and subject, tests). The 20
  tests of plan §5.2 exist with the names and assertions the plan gives; the counts in the commit bodies (605, 608,
  609, 612, 617, 623) add up task by task. The deviations listed in the work log are details, and each holds on reading
  (the `from_hours` spelling with the value pinned at 946 080 000 s; the warm-up past two 32-slot blocks of tokio's
  mpsc; receive tests writing into `udp.rx`).
- **Public API.** No `pub` item added, removed or changed in `mumble-bot` or `mumble-bot-fake`: the diff's only
  visibility lines are `pub(crate)`/`pub(super)` items (`to_link`, `clock::{MAX_WAIT, deadline}`, `deliver_ref`,
  `#[cfg(test)] connected_at`, `allocations_in`, test fixtures). `ConnectError`'s variants and `Display` texts,
  `DisconnectReason`, `ConnectionStatus` are untouched; `Transport::stream` holds the same `TlsStream<TcpStream>`.
  Doc changes of public items are those of plan §3.9.
- **Connect window and stages.** `dial` passes `window` (the connector's `timeout`) to `connect_address`, inside the
  unchanged outer `timeout(per_address, ..)` of `try_addresses`; DNS timeout, `ServerName` check and "next address
  after any error" stay the bot's. `link::Timeouts` built in `dial` and by `to_link` never set `deadline` (ADR-0050 D-7;
  asserted by `link_timeouts_follow_the_bot_settings`). The library errors are logged at debug level before mapping
  (B03-3 B); `from_link`/`from_establish` map every documented variant as plan §3.5 says, `InvalidServerName` like the
  bot's own name check, and the `_` arms keep the library text.
- **Handshake bound.** `establish_with` takes its deadline from `to_link().handshake_bound()` (same formula and 0 → 4
  rule as the removed `handshake_bound`, `lib:src/connect.rs:122-125`) before calling `Connection::establish`, whose
  own deadline is taken later from the same bound, so the handshake never ends before the bot's deadline and the
  `ServerConfig` wait ends at it. `a_server_without_server_config_is_accepted_at_the_bound` (exactly 25 s with the
  handshake held 10 s) proves the shared instant. Credentials stay in `CredentialsGuard`, dropped after the handshake.
- **Budget and Murmur's ban rule.** The hook `move || mark.connected()` runs once when the TCP future completes,
  success or failure, `set_nodelay` included, and not when the window fires first (`lib:src/connect/dial.rs:367-374`):
  the slot is dated one system call later than at `a299bd6`, the safe direction. One reservation per address and per
  attempt, `connect_address` opens one connection and never retries, so the attempt count Murmur sees is unchanged.
  Both directions are tested (`dial_marks_the_slot_when_tcp_completes`, the Linux listen-queue test). The corrected
  wording (budget module doc, `ConnectMark::connected`, README, ADR-0014 amendment) matches Murmur's order of events.
- **Keep-alive.** `KeepAlive::new` gives the same first tick (`now + ping_interval`), `Delay` on missed ticks and the
  same counting point; `on_pong` replaces the reset at the same place, before the timestamp check; `Tick` is matched
  without a wildcard (D-11). Cancel-safety in the unbiased `select!`: `KeepAlive::tick` updates the count in the poll
  that returns `Ready`, after its only `.await`, so a tick is counted only when its arm is taken. The three lifecycle
  tests separate `Delay` from `Skip` and `Burst` and prove both settings reach the actor (review M-5).
- **The five `clock::deadline` sites.** Handshake deadline (`connect.rs`), budget wake-up (`budget.rs:176`, see m-1
  for its companion comparison), both shutdown deadlines (`actor/live.rs`), reconnect wait (`actor/mod.rs`). A search
  of the production code for `Instant` arithmetic finds no other configured duration added with `+` (the remaining
  `Instant::now() + RECV_ERROR_BACKOFF` adds a constant). Each site has a fail-before test, and the mutants of the work
  log kill each site separately.
- **Raw voice delivery and the sender check.** `deliver_ref` checks the sender against the published snapshot before
  any copy; the borrow of the session's plaintext ends inside the `match` of `datagram`, before `publish_crypt`; the
  tunnel path borrows the packet. `datagram_out` is cleared before each `_into` call, which appends (WP-L04 docs), and
  is never split, so it does not regrow. Unknown-sender packets cost 0 allocations; delivered ones exactly one (R-3,
  F-B03-7). The allocation tests assert both the count and a result (datagrams received by the server socket, `good`
  crypt counter, deliveries), so a test cannot pass by doing nothing.
- **Test-only `unsafe`.** Only in `src/test_alloc.rs`, compiled only under `#[cfg(test)] mod test_alloc;`
  (`lib.rs:43-44`), so neither the library nor the integration-test binaries carry the global allocator. The module's
  `#![expect(unsafe_code, reason = ..)]` is fulfilled; the `unsafe impl` and each of its four blocks carry a
  `// SAFETY:` comment, and `undocumented_unsafe_blocks = "deny"` holds. No other `unsafe` in the workspace. The code
  is librumble's precedent (`MIT OR Apache-2.0`, named in the module doc). See n-3 for the one caveat.
- **Concurrency.** Nothing spawned or shared is added; no lock held across `.await`, no unbounded channel, no blocking
  call in async production code. The library futures run inside the connect task the actor already aborts.
- **Crypto-agility.** No cryptographic choice moves: `connect_address` receives the same `Arc<rustls::ClientConfig>`
  as `dial` passed before; `rustls`, `aws-lc-rs` and `mumble-crypto` are unchanged in the lockfile. The key-exchange
  gap stays registered as F-B03-4.
- **Records.** ADR-0014 carries the decisions and the D25 correction as dated amendments; `docs/FOLLOW-UPS.md` has
  F-B03-2, F-B03-4, F-B03-7 with the plan's statuses; `CLAUDE.md` names the log and the register; plan §14 matches the
  branch. No personal data, no host names beyond `localhost`/loopback, no credentials. Commit subjects are
  Conventional Commits, one logical change each, with the attribution trailers.

## What needs code changes

m-1 (`budget.rs`: limit the window in `new`, plus a test), m-2 (`voice/receive.rs`: `try_reserve` before the copy,
plus a test, or a corrected doc), m-3 (rustdoc of four public items). The nits are optional.

## Owner decisions

None needed for the findings. Before merging, the plan's own gate remains: the Murmur conformance run of §5.4 (owner
or reviewer, Docker, loopback), which also stands in for WP-L04's missing real-Murmur check on the bot's voice paths.

## Re-check of the fixes (2026-12-06)

**Range:** `7819cfe..e969cf6`: `41f64e7` (m-1), `16a0c4d` (m-2), `396ac89` (m-3, n-1, n-2, n-3), `e969cf6` (work log).

### Verdict

m-1, m-2, n-1 (for the lines named), n-2 and n-3 are closed; n-4 needed nothing. m-3 is closed for `Timeouts`,
`ConnectionBudget::new` and `retry_at`, but the `ReconnectPolicy` sentence is not accurate (r-1). The fixes add no
behaviour change beyond the two the findings asked for, and no public signature changes. One minor (r-1) and one nit
(r-2) remain; both are wording. **Mergeable** once r-1 is corrected, and still after the Murmur conformance run of
plan §5.4, which waits for the owner.

### Commands run

At `e969cf6`, `CARGO_TARGET_DIR=/home/user/librumble-bot-target`, `CARGO_BUILD_JOBS=2`.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings` | clean |
| `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` | clean |
| `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok` (no lockfile change in the range) |
| `cargo test -p mumble-bot` | **625 passed, 39 ignored**, 0 failed (unit 426, the other binaries as before) |
| `cargo test -p mumble-bot-fake` | **186 passed** |
| Fail-before, scratch copy of `e969cf6` (own target dir, deleted afterwards) with `ConnectionBudget::new` storing `window` unlimited and `16a0c4d`'s `receive.rs` change reversed | `a_window_of_thirty_years_or_more_ends_after_thirty_years` fails ("the budget spun instead of waiting: Timeout" after the 10 s watchdog); `raw_packets_dropped_on_a_full_queue_allocate_nothing` fails (left 50, right 0); `a_budget_window_beyond_the_clock_does_not_panic` still passes, as expected. The evidence of both commit bodies holds. |

### Each fix

- **m-1 (`41f64e7`), closed.** `ConnectionBudget::new` stores `window.min(clock::MAX_WAIT)` (`budget.rs:88`), so the
  pruning (`:167`) and the wake-up instant (`:178`) use one window; `unlimited()` keeps its zero window and never
  reaches either. The test runs a paused-clock runtime on its own thread under a 10 s real-time watchdog, waits 31
  years and asserts the slot is granted: it fails on the unfixed tree (above) and cannot hang the suite. The doc of
  `new` says what the code does ("limited to about 30 years, after which a slot frees"). Nothing new introduced: the
  window is read nowhere else.
- **m-2 (`16a0c4d`), closed.** `deliver_audio` takes a permit with `try_reserve` before `Bytes::copy_from_slice`
  (`receive.rs:181-198`); `Full` counts a drop and returns `Dropped`, `Closed` returns `NoConsumer`, success counts a
  receipt and returns `Queued`, as before. No `.await` between the permit and `send`, so the permit is never held
  across a yield. The counters stay proved by the existing tests
  (`a_consumer_that_does_not_read_gets_drops_and_the_task_keeps_going`: received 2, dropped 3; the `Delivery` tests of
  `receive.rs`). The added test asserts 0 allocations for 50 dropped audio packets, 128 delivered and 360 decrypted;
  it fails on the unfixed tree. The module doc ("A packet that is not delivered costs no allocation") is true again.
- **m-3 (`396ac89`, with the `ConnectionBudget::new` sentence in `41f64e7`), partly closed.**
  - `Timeouts` (`config.rs:225-226`): "a duration of 30 years or more … means 'no limit' for every setting". Accurate:
    `connect` (tokio's far-future timeout, librumble's 30-year window), `ping_interval` (no keep-alive ping and a
    handshake bound of 30 years), `shutdown_drain` (30 years per step). Acceptable.
  - `ConnectionStatus::Waiting::retry_at` (`bot.rs:48-49`): accurate.
  - `ConnectionBudget::new`: accurate (see m-1).
  - `ReconnectPolicy` (`config.rs:171-172`): see r-1.
- **n-1, n-2, n-3, closed.** `connect.rs:399-400`, `README.md:210-213` and `CLAUDE.md:24-25` are wrapped; "Any place"
  in `clock.rs:5`; `wrapping_add` in `test_alloc.rs:32`, which makes the SAFETY comment's no-unwind premise hold.
- **Work log (`e969cf6`).** The "Code review fixes" section matches the commits, and it corrects the counts the two fix
  bodies got wrong (626 and 627 stated; 624 and 625 real, which this re-check confirms for the end state).

### Remaining findings

#### r-1 (minor) — The `ReconnectPolicy` sentence promises a wait the bot does not do

**Where:** `crates/mumble-bot/src/config.rs:172`, commit `396ac89`: "A delay of 30 years or more, `Duration::MAX`
included, means "no limit": the bot waits until it is shut down."

**Defect.** Two inaccuracies:

1. **The wait ends after about 30 years.** `Actor::wait` sleeps until `clock::deadline(now, delay)`
   (`actor/mod.rs:460`), and `step_waiting` starts the next attempt when that instant passes (`Idle::Due`,
   `actor/mod.rs:243-249`). So the bot waits about 30 years and then retries; it does not wait "until it is shut
   down". The same commit says it right for `retry_at` ("reads about 30 years ahead") and for the budget ("after which
   a slot frees"), so the three public docs of one rule disagree.
2. **"A delay" is the drawn delay, not a field.** `initial_delay` and `max_delay` are the struct's fields, but the
   wait is drawn from `[d/2, d]` with `d = min(initial × 2ⁿ, max_delay)` (`backoff.rs:1-5, 70-90`; `RejectPolicy::SlowRetry`
   draws from `[max_delay/2, max_delay]`). A reader who sets `max_delay` to 40 years gets waits of 20 to 40 years, some
   of them finite and below the ceiling. Only `max_delay` of 60 years or more (in practice `Duration::MAX`) makes every
   wait reach the ceiling. `reset_after`, also a field of the struct, is not a delay at all (`Duration::MAX` means
   "never reset the backoff").

**Fix.** For example: "A retry delay is drawn between half and all of `min(initial_delay × 2ⁿ, max_delay)`. A delay of
30 years or more is waited as about 30 years, so a `max_delay` of `Duration::MAX` means in practice no further attempt
until the bot is shut down; a `reset_after` of `Duration::MAX` never resets the delays." A `docs:` commit; rustdoc only.

#### r-2 (nit) — Long lines reintroduced in the records

`docs/WP-B03.md:123` (`mumble-bot`: 625 passed …, 143 columns) and `docs/plans/WP-B03-librumble-l03-alignment.md:1267`
(§14, 169 columns), both from `e969cf6`, plus three bullets of the work log's "Code review fixes" at 121-122 columns.
Rewrap at 120 when r-1 is fixed.

### Owner decisions

None. The Murmur conformance run of plan §5.4 stays the owner's gate before the merge.
