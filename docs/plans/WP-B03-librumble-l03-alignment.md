# WP-B03 — librumble-bot: align to librumble WP-L03 (connection timeouts and keep-alive), then near

**Status:** **Accepted** by the owner on 2026-12-06, revision 3 (planner). Revision 2 answered the adversarial review
`WP-B03-librumble-l03-alignment.review.md` (`2988421`, §13) and the merge of librumble WP-L04; revision 3 records the
owner's answers to B03-1 to B03-6 ("Decisions" below) and the tasks, tests and gates that follow from them.
**Owner's go.** ADR-0050 D-10 lets the bot align to WP-L03 "only when the owner says so". The owner said, on
2026-12-05: "ci sono potenziali conflitti coi lavori in corso? altrimenti per me puoi procedere anche ora" ("are there
potential conflicts with the work in progress? Otherwise, as far as I am concerned, you can go ahead even now"). No
conflict was found, and the rumble session confirmed that nothing is in flight in librumble-bot.
**Target repositories:** `librumble-bot` (branch `claude/b03-librumble-l03`, from `main` `a299bd6`), then `near` (its own
branch, after this package's pull request is merged). librumble itself is not changed by this package (§1 non-goals).
**Upstream:** librumble `origin/main` `6132f2e` (merge of WP-L04, allocation-free voice, Mello-Bot/librumble#4), on
top of `7416705` (merge of WP-L03, Mello-Bot/librumble#3); the bot pins `d0e8e59` (root `Cargo.toml:14`). The pin
moves to `6132f2e`, one move for both packages (B03-6 B).
**Inputs:** librumble `porting/plans/WP-L03-connection-timeouts.md` (rev. 2, especially §2.3, §3.2-§3.7, §7.2) and its
review; `porting/WP-L03.md` ("Consumer checks", "Follow-ups"); `porting/decisions/ADR-0050-connection-timeouts.md`;
`docs/decisions/ADR-0014-librumble-bot.md` (D6, D23, D25 and their amendments); `docs/WP-B01.md`, `docs/WP-B02.md`;
near `docs/process/WORKFLOW.md`, `docs/process/LESSONS.md`, `docs/FOLLOW-UPS.md` (U6), `docs/decisions/0011-crate-baseline.md`,
`docs/decisions/0023-mumble.md`.

Citation conventions: `bot:` is `crates/mumble-bot/` of this repository at `a299bd6`; `lib:` is
`crates/mumble-client/` of librumble at `7416705` (the files cited under `lib:` are the same at `6132f2e`, except
`src/voice.rs`, `src/voice_crypto.rs` and `src/udp*`, which are cited with the commit); `near:` is the near repository at `6bb79e4`; `tokio:` is
`src/` of tokio 1.54.1 and `rustls:` is rustls 0.23.46, both from the cargo registry. Line numbers are of those
versions.

**Changes in revision 3:** the owner's decisions recorded ("Decisions"); the plan written for the chosen options only
(the options as presented stay in §10 as the record); B03-5 A split as stated in §3.10: the bot's internal voice hot path
is folded in (T5b, with its allocation-count tests, prototyped on a scratch copy, §12), and residual R-3 becomes the
recorded follow-up F-B03-7 because it cannot reach zero without a change of the public API; T0 is an implementer task;
the register rows follow the decisions (§11).

**Changes in revision 2** (details and evidence in §13):

- B03-1 restated on corrected facts (M-1, M-2): five panic sites, among them the budget window; which values really
  panic and where; options A, B, B', C; recommendation changed from B (refuse in `validate`) to C (saturate at every
  site with one helper, tokio's and librumble's rule).
- B03-3 restated (M-3): the inner, staged timer almost always fires first; options A, B, B-strict, C; recommendation
  changed to B (log the library's error, with its stage, before mapping it).
- §7 corrected and a decision added, B03-4 (M-4): the post-quantum key-exchange preference comes from rustls's default
  features, which librumble's manifest enables; the bot's and near's feature lines are redundant.
- The handshake deadline is no longer passed to `Connection::establish` (m-4): ADR-0050 D-7 holds as written.
- Tests added or sharpened, each with the mutant it kills (M-5, m-1, m-2, m-3, B03-1): §5.2.
- `InvalidServerName` mapped explicitly (m-5, in part); §3.8 reworded and the runtime requirement documented (m-9);
  citations fixed (m-10); the yank reason quoted (m-11).
- librumble WP-L04 merged during the revision (`6132f2e`): the pin target becomes decision B03-6 (§2.1, verified on a
  scratch copy: same lockfile effect, the bot's suite unchanged), and the use of WP-L04's `_into`/`_raw_ref` voice
  functions in the bot's hot path becomes decision B03-5.
- Records (m-6, m-7, m-8): the owner's go cited above; T0 records the decisions as an ADR-0014 amendment and opens the
  bot's register of open items; near's tasks name ADR-0023 `:110` and `:117` and run `scripts/full-test.sh --db` over
  every crate, because `bytes` moves for the whole workspace.

---

## Decisions (owner, 2026-12-06)

The owner answered B03-1 to B03-6 on 2026-12-06, through the coordinator. The answers are quoted as given, in Italian
where the owner wrote words, with a translation; the options are those of §10.

| Decision | Owner's answer | Chosen | What it means for the plan |
| --- | --- | --- | --- |
| B03-1 Durations too long for the clock | "correggi la libreria se è un difetto della libreria" ("fix the library if it is a defect of the library") | **C** | The five panic sites are code of librumble-bot, the library this plan changes; none is a librumble defect (§2.4, "Whose defect"). All five are fixed in the bot with `clock::deadline`, capped at 30 years, `Duration::MAX` meaning "never" everywhere (§3.7, T6). |
| B03-2 Timeouts or overall deadline set by near | A | **A** | No change in near or in the bot's API. |
| B03-3 Stage of a timeout | B | **B** | `dial` and `establish_with` log the library's error, with its stage, at debug level before mapping it (§3.2, §3.3, T3, T4). |
| B03-4 TLS key exchange | A | **A** | A librumble work package, done by the rumble session with the owner's go; recorded as F-B03-4 in the bot's register and in near's (T0, T10). WP-B03 does not change librumble. |
| B03-5 Allocation-free voice in the bot | "A, fallo ora se non è troppo lavoro, altrimenti dividi" ("A, do it now if it is not too much work, otherwise split it") | **A, split** | The internal hot path is folded in as T5b, with allocation-count tests: about 60 lines of production code in two files plus a test allocator, prototyped (§12). Residual R-3, the `Bytes` a delivered raw packet owns, stays: it reaches zero only through a public API change, so it is follow-up F-B03-7, not folded in (§3.10). |
| B03-6 Pin target | B | **B** | `6132f2e` (WP-L03 and WP-L04), one move in the bot and one in near (T2, T9). |
| Register of the bot | no objection | as proposed | `docs/FOLLOW-UPS.md` in this repository, created by T0 (§11). |

No question remains open for the owner: the split of B03-5 follows the owner's own rule ("altrimenti dividi"), and
F-B03-7 is a recorded follow-up with no consumer waiting for it (§3.10). The test-only `unsafe` of the counting
allocator is justified in writing as near's rule asks (§3.10) and is open to the reviewers like any other choice.

---

## 1. Goal, scope and non-goals

### Goal

The bot implements three time rules of the official Mumble client itself (ADR-0014 D23): a 30 s window for TCP connect
plus TLS per resolved address, a handshake bound of `ping_interval × (max_in_flight_pings + 1)` (25 s), and a
keep-alive ping every 5 s that ends the connection at the tick that finds four pings unanswered. librumble WP-L03 moved
those rules into `mumble-client` (ADR-0050 D-1 A). WP-B03 moves the bot's pin to WP-L03 and replaces the bot's own
copies of those rules by the library's, **with the bot's public API and its observable behaviour for every duration
the clock can hold unchanged**, then moves near's pin to the result. On the way it removes the panics on durations the
clock cannot hold (§2.4, B03-1 C) and, with the same pin, moves the bot's voice hot path onto WP-L04's
allocation-free functions (§3.10, B03-5 A).

### In scope

1. librumble-bot:
   - the decisions of this package recorded as an ADR-0014 amendment, and a register of the bot's open items (T0);
   - the librumble pin `d0e8e59` → `6132f2e` (B03-6 B), with the lockfile refresh it forces, after moving
     `pin-project-lite` off a yanked version that already fails `cargo deny check` on `main` (§3.1);
   - `dial` over `mumble_client::connect::connect_address` (§3.2);
   - `establish_with` over `Connection::establish` (§3.3);
   - the keep-alive of `Live` over `ping::KeepAlive` (§3.4);
   - the five places that add a configured duration to an instant (§2.4, §3.7, B03-1 C);
   - the voice hot path over WP-L04's `_into`/`_raw_ref` functions, with allocation-count tests (§3.10, B03-5 A);
   - the wording of review m-8 of WP-L03 about when Murmur counts an attempt (§3.6), and the runtime requirement (§3.8);
   - a work log `docs/WP-B03.md`.
2. near (§6): the `mumble-bot`/`mumble-bot-fake` rev, the lockfile, `scripts/check.sh`, FOLLOW-UPS U6 and the rows of
   this package, ADR-0011 and ADR-0023 amendments, `docs/process/BUILD.md`, a pointer to this plan, `docs/PROGRESS.md`.

### Non-goals

- **No change of the bot's public API** (types, signatures, variants, `Display` texts). This is why residual R-3 of
  WP-L04 (the owned `Bytes` of a delivered raw packet) is not in this package (§3.10, F-B03-7).
- **No change to librumble.** Whatever this package finds in librumble (B03-4) is proposed as librumble work, done by
  librumble's own session with the owner's go.
- The bot does **not** use `connect::connect_host`: it bypasses the connection budget (`lib:src/connect/dial.rs:62-68`), and
  the bot keeps its own DNS timeout, address loop, budget reservation and "next address after any error" rule (WP-L03
  §7.2 "Kept"; ADR-0050 D-9 A).
- The bot does not set librumble's overall deadline `Timeouts::deadline`, for any stage (ADR-0050 D-7: "the bot leaves
  it unset"; §3.3).
- No `biased;` in the actor's `select!` (§3.4, "Order of a pong and a tick"): out of scope, registered as F-B03-2.
- librumble's own open follow-up T8 (the `l03_check` example against a real Murmur, `porting/WP-L03.md` "Real-Murmur
  check") belongs to librumble; §5.4 suggests running it in the same Docker session as this package's conformance run.

---

## 2. Evidence

### 2.1 What the pin move brings (`git log d0e8e59..6132f2e` in librumble)

| Commits | Content | Effect on the bot |
| --- | --- | --- |
| `3f63448` | merge of WP-L01 + WP-L02 into `main`; tree identical to `d0e8e59` (`git diff d0e8e59 3f63448` is empty) | none |
| `4b34a8f`, `45a2a08`, `1027aea`, `188f1da` (DEP-01) | `mumble-proto` build dependency `protox` 0.9.1 → 0.10.0 (`crates/mumble-proto/Cargo.toml:13`); librumble's own lockfile refreshed | the bot's lockfile drops `protox` 0.9.1 and its private tree (§3.1) |
| `043a66d`, `069d364`, `906ea6b` | `CLAUDE.md`, plans and ADRs moved into librumble | none |
| `4ee1642` … `ed7165e`, merged as `7416705` (WP-L03) | `connect` module, `ping::{Liveness, KeepAlive, Tick, MAX_IN_FLIGHT_PINGS}`, `Connection::establish`, `EstablishError`; `tokio` gains `time` (normal) and `net` (through feature `rustls`); `bytes` requirement 1.12.1 → **1.12.2**; test fixture moved into `test_support` | all additive (`porting/WP-L03.md` "Breaking changes for consumers: None"); the bot compiles and passes unchanged against it (same file, "Consumer checks" (a), run against `c38e4b4`, the same library code: 605 passed, 39 ignored) |

The only non-test source changes in the range are `lib:Cargo.toml`, `src/connect.rs`, `src/connect/dial.rs`,
`src/connection.rs`, `src/handshake.rs` (module doc only), `src/lib.rs` (`pub mod connect`, test support), `src/ping.rs`,
`src/tls.rs` (tests only) and `crates/mumble-proto/Cargo.toml` (`git diff --stat d0e8e59 7416705 -- crates/`). The
TLS client configuration (`lib:src/tls.rs:70-80`) is unchanged.

**Merge commits only.** The bot and near pin merge commits on `main` by convention (near pins the bot's merge commit
`d040ac5`), so the candidates are `7416705` (WP-L03) and `6132f2e` (WP-L04), not `ed7165e` or `7a83f58` (the last
commits of each branch, same trees).

**What `7416705..6132f2e` adds (WP-L04, `git log 7416705..6132f2e`, 16 commits).** Checked after `git fetch` of
librumble, without changing its checkout:

- No manifest or lockfile change: `git diff --stat 7416705 6132f2e -- Cargo.toml Cargo.lock 'crates/*/Cargo.toml'` is
  empty. Source changes are in `mumble-client` only (`src/voice.rs`, `src/voice_crypto.rs`, `src/udp.rs`,
  `src/udp/legacy.rs`, `src/udp/borrowed.rs` added and crate-private), plus `tests/alloc_free_voice.rs`,
  `examples/l04_bench.rs`, `README.md` and librumble's documents. `mumble-crypto` is unchanged.
- **Additive.** No `pub` item is removed or changes signature (`git diff 7416705 6132f2e -- crates/mumble-client/src`:
  the only removed `fn` lines are private helpers). Added: `MAX_FRAME_SAMPLES_PER_CHANNEL`, `DecodedVoice`,
  `RawVoiceEventRef<'a>`, `VoiceSession::{encode_audio_frame_into, encode_ping_into, decode_packet_into,
  decode_packet_raw_ref, decode_tunnel_packet_into, decode_tunnel_packet_raw_ref}`,
  `VoiceCryptState::{encrypt_into, decrypt_into}` (librumble `porting/WP-L04.md`, "Breaking changes for consumers:
  None").
- **Behaviour of the functions the bot calls.** `encode_audio_frame`, `encode_ping`, `decode_packet_raw` and
  `decode_tunnel_packet_raw` (`bot:src/voice/task.rs:424, 478, 520, 678`) are reimplemented on the `_into` paths, with one
  allocation each for the owned result instead of 2-4 (ADR-0051 D-5; WP-L04 allocation table). Their results are the
  same: the encoder output is byte-identical, and the decoders equal the base implementation by verbatim oracle
  copies. The UDP and tunnel receive paths no longer use prost's `Audio`/`Ping` decoder but librumble's own borrowing
  parser, proven to accept exactly prost's inputs by differential tests (1 000 000 mutated inputs in agreement;
  ADR-0051 D-3; `porting/WP-L04.md` "Behaviour changes for consumers: None in results").
- **The bot against it.** The rumble session's report (WP-L04 "Consumer checks": unchanged bot, 605 passed, 39
  ignored) was reproduced on a scratch copy of `a299bd6` with the rev moved to `6132f2e` (§12): the lockfile effect is
  exactly that of `7416705` (§3.1), `cargo deny check` fails on the yanked `pin-project-lite` alone and passes after T1's
  update, `cargo clippy -p mumble-bot --all-targets -- -D warnings` is clean, and `cargo test -p mumble-bot` gives
  **605 passed, 39 ignored**, 0 failed.
- WP-L04's own real-Murmur check (its T9) was not run (no Docker daemon there). The bot's conformance run (§5.4)
  plays to a listener bot through Murmur and repairs UDP outages through the tunnel
  (`bot:tests/conformance.rs:687-812`), so it exercises the reimplemented encoders and raw decoders end to end. With the
  pin at `6132f2e` that run is also the bot-level interop check of WP-L04, for the bot's paths (after T5b: the `_into`
  and `_raw_ref` functions themselves).

The pin target was decision B03-6; the owner chose `6132f2e` ("Decisions").

### 2.2 The bot's copies of the rules (to be replaced)

| Rule | Where in the bot | Library replacement |
| --- | --- | --- |
| TCP connect, `mark.connected()`, `TCP_NODELAY`, TLS | `bot:src/connect.rs:242-263` (`dial`) | `lib:src/connect/dial.rs:38-51` (`connect_address`; hook after the TCP step, `:107-113`) |
| Per-address window | `bot:src/connect.rs:281` (`timeout(per_address, dial(..))` in `try_addresses`) | **kept** (WP-L03 §7.2, review M-1); the library adds its own window of the same length inside `dial` |
| Handshake bound | `bot:src/connect.rs:37-38` (`DEFAULT_MAX_IN_FLIGHT_PINGS`), `:360-370` (`handshake_bound`), `:393` (deadline), `:402-413` (`timeout_at` over `from_stream_with_options`) | `lib:src/connect.rs:122-125` (`Timeouts::handshake_bound`, same formula and 0 → 4 rule), `lib:src/connection.rs:464-490` (`Connection::establish`) |
| `ServerConfig` wait under the same deadline | `bot:src/connect.rs:416-436` | **kept** (WP-L03 §3.4: "The bot's extra wait for the first `ServerConfig` stays in the bot") |
| Keep-alive interval | `bot:src/actor/live.rs:122-124` (`interval_at(now + period, period)`, `Delay`), `:161, 171` (test constructor, without `Delay`) | `lib:src/ping.rs:154-158` (`KeepAlive::new`: same start, `Delay`, period clamped) |
| Liveness count | `bot:src/actor/live.rs:54-56` (`unanswered`), `:338-356` (`keepalive`), `:440-442` (reset in `on_pong`) | `lib:src/ping.rs:110-121` (`Liveness::on_tick`/`on_pong`: same rule, same counting point), `:167-175` |

The rules are equal (WP-L03 §2.5 table, rows "Connect window", "Handshake", "Liveness count", "Missed ticks", "Disabled
check": the library column equals the bot column). WP-L03 T7 (b) applied this alignment in a scratch copy: 2 files,
+51 −73, `cargo test -p mumble-bot` 604 passed, 39 ignored, the one missing test being the moved
`handshake_bound_is_ping_interval_times_in_flight_plus_one` (`porting/WP-L03.md` "Consumer checks" (b)).

### 2.3 The bot's public surface the change must keep

`config::Timeouts { connect, ping_interval, max_in_flight_pings, shutdown_drain }` (`bot:src/config.rs:222-247`,
`#[non_exhaustive]`, validated at `:497-507`, `ReconnectPolicy` at `:509-519`); `connect::{Connector, Transport,
TcpTlsConnector::{new, from_config}, ConnectError, RejectKind}` (`bot:src/connect.rs:49-240`); `ConnectError`'s variants
and texts (`:125-163`); `event::DisconnectReason::LivenessTimeout` (`bot:src/event.rs:230`); `budget::{ConnectionBudget,
Slot, ConnectMark}` (`bot:src/budget.rs`). The README snippets are doc tests (`CLAUDE.md` "Commands").

### 2.4 Durations the clock cannot hold (found while planning; completed by review M-1 and M-2)

`tokio::time::Instant + Duration` panics when the sum cannot be represented ("overflow when adding duration to
instant", `tokio:time/instant.rs:158-161`). Five places of the bot add a user-settable duration to an instant with `+`.
`validate` checks those durations only for zero and for order (`bot:src/config.rs:497-519`), and
`ConnectionBudget::new` checks nothing (`bot:src/budget.rs:78-86`).

| # | Site | Duration | Runs in | Consequence of the panic |
| --- | --- | --- | --- | --- |
| 1 | `bot:src/connect.rs:393` | `handshake_bound` = `ping_interval × (max_in_flight_pings + 1)`, saturating | the connect task the actor spawns (`bot:src/actor/mod.rs:318`) | after TCP and TLS have completed (so the attempt counts for Murmur and for the budget). The join error becomes `ConnectError::Handshake("the connection task failed")` (`bot:src/actor/mod.rs:262-267`). Under `Bot::connect` it is returned to the caller (`:409-420`); under `Bot::spawn` the actor retries with backoff, forever: an endless loop of real connections |
| 2 | `bot:src/budget.rs:169` (`oldest + self.window`) | the window of a `ConnectionBudget::new(max, window)`, reached once `max` attempts are dated | the connect task (reservation in `try_addresses`) | the same join-error path, before any connection is opened |
| 3 | `bot:src/actor/live.rs:333` (`begin_shutdown`) | `timeouts.shutdown_drain` | the actor task | the actor dies at `shutdown` of a connected bot: no `Disconnected` event, the handle sees a closed actor |
| 4 | `bot:src/actor/live.rs:474` (`teardown` on `Shutdown`) | `timeouts.shutdown_drain` | the actor task | the same, after the drain |
| 5 | `bot:src/actor/mod.rs:459` (`wait`) | the reconnect delay: at most `reconnect.max_delay`, jitter included (`bot:src/backoff.rs:70-90`: `base_delay` is `min(max)`, `equal_jitter` stays within the base) | the actor task | the actor dies at the first wait before a reconnect |

`bot:src/actor/live.rs:123` (`interval_at(now + ping_interval, ..)`) is a sixth site at `a299bd6`; T5 removes it
(`KeepAlive::new` clamps the period, `lib:src/ping.rs:154-158`). At `a299bd6` it is never reached with a huge
`ping_interval`, because site 1 fails first.

Not affected:

- `timeouts.connect` is used only through `tokio::time::timeout` (`bot:src/connect.rs:211, 281`), which falls back to
  a far-future deadline when the sum overflows (`tokio:time/timeout.rs:94`). `Duration::MAX` already means "no limit"
  there.
- `reconnect.reset_after` is only compared (`bot:src/backoff.rs:52`, `bot:src/actor/live.rs:486`). `Duration::MAX`
  means "never reset the backoff".
- `reconnect.initial_delay` reaches an instant only through the delay of site 5, which is at most `max_delay`.

How the runtime and the library below the bot handle the same problem: tokio limits every sleep, interval and timeout
to about 30 years from now (`safe_delay`, `tokio:time/mod.rs:87-91`, "Roughly 30 years from now. 1000 years
overflows on macOS, 100 years overflows on FreeBSD"; used at `tokio:time/sleep.rs:124` and `tokio:time/interval.rs:136,
583`, each as `Instant::now() + safe_delay(d)`). librumble limits every window to the same 30 years (`MAX_WINDOW`,
`lib:src/connect.rs:51-56`) and adds it with `+` (`:131`). Both constants are private. A duration of 30 years or more
therefore means "never" for every tokio timer and every librumble timer.

**Whose defect** (asked by the owner's answer to B03-1). All five sites are code of librumble-bot (`connect.rs`,
`budget.rs`, `actor/live.rs`, `actor/mod.rs`); each adds a duration the bot's own configuration holds to an instant the
bot took. librumble is not involved in any of them. Where librumble takes a duration it limits it before adding it
(`lib:src/connect.rs:51-56, 128-138`; `KeepAlive::new`, `lib:src/ping.rs:154-158`), and `Timeouts::handshake_bound`
saturates (`lib:src/connect.rs:122-125`). The one site that reached librumble at `a299bd6`, the keep-alive interval
(`bot:src/actor/live.rs:123`), is also the bot's own `interval_at` call, and T5 replaces it with librumble's clamped
`KeepAlive`. So every fix is in the bot, and nothing goes to the librumble side.

### 2.5 near at `6bb79e4`

- Pins `mumble-bot` and `mumble-bot-fake` at `d040ac5` (`near:Cargo.toml:39-40`); its lockfile has `mumble-client` at
  `d0e8e59`, `protox` 0.9.1 and 0.10.0, `protox-parse` 0.9.0 and 0.10.0, `logos`/`logos-codegen`/`logos-derive` 0.15.1
  and 0.16.1, `beef` 0.5.2, `bytes` 1.12.1 (`near:Cargo.lock`).
- `scripts/check.sh:74-75` asserts `protox 0.10.0` and `protox 0.9.1`; `docs/process/BUILD.md:17`, ADR-0011
  (`near:docs/decisions/0011-crate-baseline.md:105-107`) and ADR-0023 (`near:docs/decisions/0023-mumble.md:90, 110,
  117`) describe the 0.9.1 pin; FOLLOW-UPS U6 (`near:docs/FOLLOW-UPS.md:180`) tracks it.
- near builds the bot's configuration with the default `Timeouts` (`near:crates/near-mumble/src/config.rs:49-79`,
  `bot_config`: `BotConfig::new` and `with_*`, no timeout set) and the production connector
  `TcpTlsConnector::from_config` (`near:crates/near-mumble/src/lib.rs:53-54`). near is therefore not exposed to §2.4.
- near reads the bot's connection outcome through `DisconnectReason` (`LivenessTimeout` → `Reason::Timeout`,
  `near:crates/near-mumble/src/convert.rs:171-185`) and `ConnectionStatus` (`:160-163`); `Event::ConnectFailed` (with
  the bot's `ConnectError` text) is not forwarded, only logged at debug level (`near:crates/near-mumble/src/pump.rs:236-238`).
  The bot itself logs the error with `warn!(attempt, %error, ..)` (`bot:src/actor/mod.rs:426`; the first attempt of
  `Bot::connect` at `:420`).
- librumble-bot `main` also carries `dbd1b79` (rustls `prefer-post-quantum`, `Cargo.toml:15`), which near does not pin
  yet. That feature line changes nothing in either build: librumble's `mumble-client` enables rustls's default
  features, `prefer-post-quantum` among them (§7, B03-4). `git diff d040ac5 a299bd6 --stat` shows no other code change
  (the rest is documentation).

---

## 3. Design (librumble-bot)

### 3.1 Lockfile: a yanked crate first (T1), then the pin move (T2)

**`cargo deny check` fails on `main` (`a299bd6`).** The bot's lockfile holds `pin-project-lite` 0.2.17 (a dependency of
`tokio`), and every release of `pin-project-lite` before 0.2.19 (published 2026-12-02) is yanked on crates.io; `deny.toml`
sets `yanked = "deny"`. The reason is a soundness bug. The `pin-project-lite` CHANGELOG says, under 0.2.19: "This
release fixes bugs on parsing where the pin-project-lite incorrectly accepts syntaxes that pin-project rejects. The
first one allows situations that violate drop guarantee, while the others allow checks to be bypassed". Under 0.2.17
and 0.2.18 it says: "This release has been yanked due to a bug fixed in 0.2.19". Found while planning (§12):
`cargo deny check` on the lockfile of `a299bd6` reports `error[yanked]: detected yanked crate (try cargo update -p
pin-project-lite)`, before any change of this package. T1 runs `cargo update -p pin-project-lite` (0.2.17 → 0.2.19,
the version near already locks, `near:Cargo.lock`), in its own commit whose body quotes that reason, so that T2's
lockfile change can pass the gate. A patch release of an existing transitive crate, no new crate (§11).

**T2, the pin move.**

- Root `Cargo.toml:14`: `rev = "d0e8e59"` → `rev = "6132f2e"` (B03-6 B; short form, as before).
- `cargo update -p mumble-client` (the whole git source moves: `mumble-client`, `mumble-crypto`, `mumble-proto`). Its
  exact effect, observed on scratch copies for both targets (§12; identical, since `7416705..6132f2e` changes no
  manifest), confirmed by the review for `7416705`, and to be repeated in T2's commit body:
  - updated: `bytes` 1.12.1 → 1.12.2 (required by `mumble-client`'s manifest), `protox` 0.9.1 → 0.10.0, `protox-parse`
    0.9.0 → 0.10.0;
  - removed: `beef` 0.5.2, `lazy_static` 1.5.1, `logos`/`logos-codegen`/`logos-derive` 0.15.1, `rustc_version` 0.4.1,
    `semver` 1.0.28 (`logos` 0.16.1 was already locked, through `prost-reflect`);
  - added: nothing. WP-L03 adds no crate (ADR-0050 D-2 A), and the bot already enables tokio `time` and `net`
    (`bot:Cargo.toml`, `tokio` features).
- `cargo deny check` passes after T1 + T2 (§12).
- No code change in this commit: the bot compiles and passes unchanged against `7416705` (`porting/WP-L03.md`, (a))
  and against `6132f2e` (§12; `porting/WP-L04.md`, "Consumer checks" (a)).

### 3.2 `dial` over `connect_address` (T3)

```rust
// bot:src/connect.rs
use mumble_client::connect::{self as link, connect_address};

/// One TCP connection and TLS handshake, under one window of `window` (librumble's connect rule).
async fn dial(
    address: SocketAddr,
    name: ServerName<'static>,
    tls: Arc<rustls::ClientConfig>,
    mark: ConnectMark,
    window: Duration,
) -> Result<Transport, ConnectError> {
    let timeouts = link::Timeouts::default().with_connect(window);
    // Dates the budget slot at the end of the TCP step (see `budget` for how that relates to Murmur's count).
    let stream = connect_address(address, name, tls, &timeouts, move || mark.connected())
        .await
        .map_err(|error| {
            // The library names the stage that failed, the bot's error does not (B03-3 B).
            debug!(%address, %error, "TCP and TLS step failed");
            ConnectError::from_link(error)
        })?;
    Ok(Transport { stream: Box::new(stream), udp_peer: Some(address) })
}

impl ConnectError {
    /// The bot's error for an error of `connect_address`, which documents only a timeout, a TCP error and a TLS
    /// error (`lib:src/connect/dial.rs:34-37`).
    fn from_link(error: link::ConnectError) -> Self {
        match error {
            link::ConnectError::TimedOut { .. } => Self::Timeout,
            link::ConnectError::Tcp(error) => Self::Tcp(Arc::new(error)),
            link::ConnectError::Tls(error) => Self::Tls(Arc::new(error)),
            // `connect_address` takes a parsed name and does not return it; mapped as the bot's own name check in
            // `connect_host` maps it, so both paths agree (WP-L03 §7.2).
            error @ link::ConnectError::InvalidServerName(_) => {
                Self::Tls(Arc::new(io::Error::new(io::ErrorKind::InvalidInput, error)))
            }
            // `#[non_exhaustive]`; `Resolve`, `NoAddress` and `Handshake` belong to `connect_host` and `establish`.
            // The library's text is kept.
            other => Self::Tcp(Arc::new(io::Error::other(other))),
        }
    }
}
```

- `connect_host` (`bot:src/connect.rs:207-220`) is unchanged apart from passing `self.timeout` to `dial`. The DNS
  timeout, the `ServerName` check (an invalid name stays `ConnectError::Tls(InvalidInput)`, `:208-209`) and
  `try_addresses` with its outer `timeout(per_address, ..)` (`:265-297`) are unchanged.
- `from_link` is a private associated function (not a `From` impl: a public `From<mumble_client::connect::ConnectError>`
  on the bot's public error would put a librumble type into the bot's API, which ADR-0014's layering and the
  "convert at the boundary" rule of `CLAUDE.md` avoid).
- `tokio::net::TcpStream` is no longer imported by `connect.rs`.
- **Two windows of one length, and which fires** (corrected after review M-3). The outer timer of `try_addresses`
  takes its deadline when `timeout(per_address, dial(..))` is built (`tokio:time/timeout.rs:94`); the inner one when
  `dial` is first polled, microseconds later (`lib:src/connect/dial.rs:106`), with the same length. tokio rounds every
  deadline up to the next millisecond tick (`tokio:runtime/time/source.rs:17-20`), so both almost always expire in the
  same driver turn, and `Timeout::poll` polls the wrapped future before its own delay (`tokio:time/timeout.rs:211-219`):
  the inner `link::ConnectError::TimedOut { stage, .. }` comes back. Only when the two deadlines straddle a millisecond
  boundary does the outer timer win. Either way the bot reports `ConnectError::Timeout`, which carries no stage, so
  nothing observable changes (WP-L03 §7.2). What the debug logs show is B03-3.
- **Hook timing.** The library calls the hook when its TCP future completes, which includes `set_nodelay`
  (`lib:src/connect/dial.rs:45-49, 107-113`); the bot calls `mark.connected()` before `set_nodelay` at `a299bd6`
  (`bot:src/connect.rs:249-255`). The slot is therefore dated one system call later. A later date is the safe direction
  (§3.6): Murmur dates the attempt after the TCP completion. On a `set_nodelay` failure the slot is marked and the error
  is `Tcp`, as before. A TCP connect that never completes leaves the slot unmarked, dated when it is dropped, as before;
  §5.2 tests both directions (review m-2).

### 3.3 `establish_with` over `Connection::establish` (T4)

```rust
// bot:src/config.rs
impl Timeouts {
    /// librumble's time rules for these settings; the overall deadline is left unset (ADR-0050 D-7).
    pub(crate) fn to_link(&self) -> mumble_client::connect::Timeouts {
        mumble_client::connect::Timeouts::default()
            .with_connect(self.connect)
            .with_ping_interval(self.ping_interval)
            .with_max_in_flight_pings(self.max_in_flight_pings)
    }
}
```

```rust
// bot:src/connect.rs, establish_with
let Transport { stream, udp_peer } = connector.connect(&config.server, &config.connection_budget).await?;
let timeouts = config.timeouts.to_link();
// The handshake and the wait for the `ServerConfig` end together: librumble takes the same bound from its own reading
// of the clock a few microseconds later, so its handshake never ends before this deadline.
let deadline = clock::deadline(Instant::now(), timeouts.handshake_bound()); // §3.7
let (mut connection, outcome) = Connection::establish(stream, &client_info, &guard.credentials, options, &timeouts)
    .await
    .map_err(|error| {
        debug!(%error, "Mumble handshake failed"); // B03-3 B
        ConnectError::from_establish(error)
    })?;
drop(guard);
// The `ServerConfig` loop is unchanged: `timeout_at(deadline, connection.next_event())`.
```

```rust
impl ConnectError {
    fn from_establish(error: EstablishError) -> Self {
        match error {
            EstablishError::TimedOut { .. } => Self::Timeout,
            EstablishError::Handshake(HandshakeError::Rejected(reject)) => Self::Rejected {
                kind: RejectKind::from_raw(reject.r#type),
                reason: reject.reason,
            },
            // The inner error's own text; `EstablishError`'s `Display` would add a second "Mumble handshake".
            EstablishError::Handshake(HandshakeError::Message(error)) => Self::Handshake(error.to_string()),
            // `#[non_exhaustive]` (`lib:src/connection.rs:147-161`): only a variant librumble adds later lands here,
            // with the library's whole text.
            other => Self::Handshake(other.to_string()),
        }
    }
}
```

- `DEFAULT_MAX_IN_FLIGHT_PINGS` and `handshake_bound` are removed (`bot:src/connect.rs:37-38, 360-370`); the doc of
  `establish` (`:372-382`) names `Timeouts::handshake_bound` of librumble instead. The public doc of
  `config::Timeouts::ping_interval` (`bot:src/config.rs:228-229`) keeps stating the formula and gains the case the
  bot and librumble both implement: "4 when the check is disabled" (`lib:src/connect.rs:122-125`). A precision of the
  doc, not a behaviour change.
- **The deadline is not passed to `establish`** (changed after review m-4). ADR-0050 D-7 says "the bot leaves it
  unset", and a deadline that is always the earlier instant would make every handshake timeout of the library carry
  `overall: true` ("the overall deadline passed", `lib:src/connection.rs:169-171`), which B03-3 B would log. The bot
  takes its `deadline` before the call, and `Connection::establish` takes `now + bound` a few microseconds later
  (`lib:src/connect.rs:128-138`, `lib:src/connection.rs:484-489`). The two instants are the same tick in almost every
  case (tokio rounds up to the millisecond), and identical on the paused clock of the tests. When they differ, a
  handshake that completes inside those microseconds finds the bot's deadline passed and is accepted without waiting
  for the `ServerConfig`, which is what happens to a handshake that completes just before the bound
  (`a_server_without_server_config_is_accepted_at_the_bound`).
- `HandshakeError` stays exhaustive in librumble (`lib:src/handshake.rs:209-215`), so the two inner arms are complete;
  only `EstablishError` needs the `_` arm (ADR-0050, `porting/WP-L03.md` "Follow-ups").
- Credentials: `Connection::establish` takes `&Credentials` and leaves them to the caller (`lib:src/connection.rs:466-469`);
  `CredentialsGuard` keeps wiping them after the handshake, on error and on abort (`bot:src/connect.rs:299-342`); the
  four `credentials_are_zeroized_*` tests cover it unchanged.

### 3.4 The keep-alive over `ping::KeepAlive` (T5)

```rust
// bot:src/actor/live.rs
use mumble_client::ping::{KeepAlive, Tick};

pub(super) struct Live {
    // `unanswered: u32` and `keepalive: Interval` are replaced by:
    /// The keep-alive clock and the count of keep-alive pings unanswered since a pong of any ping arrived.
    keepalive: KeepAlive,
    // ...
}
// `Live::start` and `Live::detached`: `keepalive: KeepAlive::new(&config.timeouts.to_link())`.

enum LiveEvent { /* ... */ Keepalive(Tick), /* ... */ }
// select! arm:  tick = live.keepalive.tick() => LiveEvent::Keepalive(tick),
// dispatch:     LiveEvent::Keepalive(tick) => live.keepalive_tick(tick),

impl Live {
    /// One tick of the keep-alive clock: ends the connection when the server stopped answering, else pings.
    fn keepalive_tick(&mut self, tick: Tick) -> Flow {
        match tick {
            Tick::Dead { unanswered } => {
                warn!(unanswered, "the server stopped answering pings");
                Flow::Teardown(DisconnectReason::LivenessTimeout)
            }
            // Counted already: a ping the full lane cannot take still counts, a writer that does not drain is as
            // dead as a server that does not answer.
            Tick::Ping => {
                let timestamp = self.next_ping_id();
                match self.control.try_send(WriterJob::Ping { timestamp }) {
                    Ok(()) => self.fifo.push(InFlight::keepalive(timestamp, Instant::now())),
                    Err(error) => debug!(%error, "keep-alive ping not queued"),
                }
                // The voice task pings over UDP with the same clock and applies its loss rule.
                self.voice.notify(VoiceCommand::PingTick);
                Flow::Continue
            }
        }
    }
}
// `Actor::on_pong`: `live.keepalive.on_pong()` replaces `live.unanswered = 0` (`bot:src/actor/live.rs:442`), at the
// same place, before the timestamp check.
```

- **`clippy::unused_self`.** `Actor::keepalive` reads `self.config.timeouts.max_in_flight_pings` only for the limit
  (`bot:src/actor/live.rs:340`); with `KeepAlive` the limit is inside the library, so the function no longer uses
  `self` and the workspace's pedantic lints (`Cargo.toml` `[workspace.lints.clippy] pedantic`) report it. It becomes a
  method of `Live` (`keepalive_tick`), which owns every field it touches; no `#[expect]`. (WP-L03's prototype made it
  an associated function of `Actor`; a method of `Live` says the same with less indirection.)
- **The settings are read once.** At `a299bd6` the actor reads `max_in_flight_pings` from the configuration at every
  tick; after T5 `KeepAlive::new` captures it with `ping_interval` when the connection starts. The configuration of a
  running bot does not change, so the behaviour is the same; two lifecycle tests prove the actor passes both settings
  (review M-5, §5.2).
- **Tick is exhaustive** (ADR-0050 D-11): the `match` has no `_` arm, so a future verdict is a compile error here, as
  intended upstream.
- **Cancel-safety.** `KeepAlive::tick` updates the count after its only `.await` (`lib:src/ping.rs:161-170`); `select!`
  takes the branch whose future returned `Ready`, so a counted tick is always handled, and a dropped one changed
  nothing. Same guarantee as the raw `Interval::tick` gave.
- **Order of a pong and a tick.** The actor's `select!` is unbiased (`bot:src/actor/live.rs:233-246`), and a pong
  reaches it through the inbound channel (`:377-380`, `:416-420`). If the pong and the fifth tick are ready in the same
  poll, either can win, as before; librumble's example uses `biased;` with the event arm first (`lib:src/ping.rs:17-31`),
  but in the bot that would reorder all eight arms of the actor loop (requests, inbound, blob reads, voice,
  keep-alive, tasks, drain, limiter). Unchanged here; registered as F-B03-2 (§11).
- `Live::detached` (tests only) gains `MissedTickBehavior::Delay` through `KeepAlive::new`; the tests that use it do
  not tick the clock past an interval.

### 3.5 Error model (summary)

| Source | Before | After | Text |
| --- | --- | --- | --- |
| DNS timeout / error / empty | `Timeout` / `Resolve` / `NoAddress` (bot code) | unchanged (bot code) | unchanged |
| Invalid TLS server name | `Tls(InvalidInput)` (bot code, `connect_host`) | unchanged; `link::InvalidServerName`, never returned by `connect_address`, maps to the same | unchanged |
| TCP refused, unreachable, `set_nodelay` | `Tcp(io)` | `link::Tcp(io)` → `Tcp(io)` | unchanged (same `io::Error`) |
| TCP or TLS window elapsed | `Timeout` (outer timer) | `Timeout` (inner `link::TimedOut` almost always, outer timer otherwise) | unchanged |
| TLS error | `Tls(io)` | `link::Tls(io)` → `Tls(io)` | unchanged |
| Handshake bound elapsed | `Timeout` | `EstablishError::TimedOut` → `Timeout` | unchanged |
| `Reject` | `Rejected { kind, reason }` | same through `EstablishError::Handshake(Rejected)` | unchanged |
| Framing, decode, stream end in the handshake | `Handshake(e.to_string())` | same through `EstablishError::Handshake(Message(e))` | unchanged |
| A variant librumble adds later | — | `Handshake(text)` / `Tcp(io::Error::other(..))` | library text |
| Liveness | `DisconnectReason::LivenessTimeout`, `warn!(unanswered, ..)` | same | unchanged |

### 3.6 Wording: when Murmur counts an attempt (T7, review m-8 of WP-L03)

Fact (WP-L03 §3.5, from Murmur's `Server.cpp:80, 122, 1440, 1555` and `Meta.cpp:1000-1020`): Murmur counts an attempt in
`Meta::banCheck`, called from `Server::newClient` on the queued `newConnection` signal, before the TLS handshake. For a
completed connect the client's TCP completion (SYN-ACK received) comes first, then the server's accept (the final ACK
reaches it), then the queued `newClient`: Murmur's date is slightly **later** than the moment the bot marks. For an
abandoned or failed connect there is no accept after the end of the attempt. The 130 s window (Murmur's 120 s plus
10 s, ADR-0014 D25 amendment, `bot:src/budget.rs:33-40`) absorbs the lag; behaviour is unchanged.

Texts to correct (each claims the accept is "never later" than the mark, or that the mark is when Murmur counts):

| Place | At `a299bd6` | Corrected meaning |
| --- | --- | --- |
| `bot:src/budget.rs:8-13` (module doc, "When an attempt is dated") | "The server's accept is never later than that moment … so the date errs on the safe side." | The mark is the earliest moment the client knows the server has seen the connection; Murmur's own count follows a moment later (final ACK, then the queued `newClient`), so the budget's date can be slightly earlier than Murmur's, and the 10 s margin of the window covers that lag; a connect that failed or was abandoned is never counted after it ended, so dating it at its end is safe. |
| `bot:src/budget.rs:220` (`ConnectMark::connected` doc) | "Records now as the moment the server accepted the connection, at the latest." | "Records the present instant as the moment the TCP connect completed; Murmur counts the attempt a moment later (see the module docs)." |
| `bot:src/connect.rs:250` (comment on `mark.connected()`) | "The server counts the attempt when it accepts, which is never later than this." | replaced by T3 with the comment on the hook in `dial` (§3.2): "Dates the budget slot at the end of the TCP step (see `budget`)"; T7 checks it against the corrected module doc. |
| `README.md:208-209` | "A slot is dated when the TCP connect completes, because that is when Murmur counts." | "… because Murmur counts a connection as soon as it accepts it, before TLS; its count follows that moment closely, and the window's 10 s margin covers the difference." |
| `docs/decisions/ADR-0014-librumble-bot.md:186` (D25 amendment) | "the accept is never later than the completion of our connect" | not rewritten (an ADR is a record): a dated amendment below it states the correction and points here (T7). |

The reviews of WP-B01 (`docs/plans/WP-B01-librumble-bot.code-review.md:178`) are historical documents and stay as they
are.

### 3.7 Durations the clock cannot hold (T6, decision B03-1 C)

One private module names the bot's ceiling and is the only place that adds a configured duration to an instant:

```rust
// bot:src/clock.rs (`mod clock;` in `lib.rs`, private)
//! Deadlines on the tokio clock. Every deadline computed from a configured duration goes through [`deadline`].

use std::time::Duration;
use tokio::time::Instant;

/// The longest wait the bot schedules: about 30 years. A longer duration means "never", as it does for every tokio
/// timer (`safe_delay`, `tokio::time`) and every librumble timer (`MAX_WINDOW`, `mumble_client::connect`), whose
/// constants are private.
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(86_400 * 365 * 30);

/// The instant `wait` after `start`, `wait` limited to [`MAX_WAIT`].
pub(crate) fn deadline(start: Instant, wait: Duration) -> Instant {
    // Cannot overflow: 30 years after any instant of the monotonic clock is representable on every supported
    // target, which tokio relies on for every sleep (`Instant::now() + safe_delay(..)`).
    start + wait.min(MAX_WAIT)
}
```

The five sites of §2.4 call it:

| # | Site | After T6 |
| --- | --- | --- |
| 1 | `establish_with` (§3.3) | `clock::deadline(Instant::now(), timeouts.handshake_bound())` |
| 2 | `ConnectionBudget::try_reserve` (`bot:src/budget.rs:169`) | `.map(\|&oldest\| clock::deadline(oldest, self.window))` |
| 3, 4 | `begin_shutdown`, `teardown` (`bot:src/actor/live.rs:333, 474`) | `clock::deadline(Instant::now(), self.config.timeouts.shutdown_drain)` |
| 5 | `Actor::wait` (`bot:src/actor/mod.rs:459`) | `clock::deadline(Instant::now(), delay)` |

- **Meaning.** A duration of 30 years or more behaves as "never" (no keep-alive, wait for the drain until it ends, never
  free a budget slot, wait before the next attempt until shutdown), as `timeouts.connect` already does through tokio
  (§2.4). `validate` and `ConfigError` are unchanged; no value that is accepted at `a299bd6` is refused.
- **The handshake product** (review M-2, point 5): `ping_interval × (max_in_flight_pings + 1)` can exceed any single
  ceiling. The bot's deadline is limited to 30 years by `deadline`, and librumble limits its own bound to 30 years
  (`lib:src/connect.rs:130`), so the handshake and the `ServerConfig` wait still end at one instant.
- **Budget.** With the window limited, a full budget waits on `sleep_until(oldest + 30 years)` or a change, which is
  the existing `Err(Some(free_at))` branch (`bot:src/budget.rs:136-142`). Review M-1's alternative (`checked_add`,
  `None` into the `Err(None)` branch) behaves the same; the helper keeps one rule for all five sites.
- **Observable value.** `ConnectionStatus::Waiting { retry_at }` (`bot:src/bot.rs:49`) holds an instant 30 years
  ahead for a "never" delay, where `a299bd6` panics.
- **Why the bot keeps its own constant.** tokio's `safe_delay` and librumble's `MAX_WINDOW` are private. Asking
  librumble to export its constant would add a librumble public item for one number. The three values do not need to
  be equal: each one only has to be representable, and "30 years or more means never" holds for each of them. The doc of
  `MAX_WAIT` names both. Recorded in the ADR-0014 amendment (T0).


### 3.8 Concurrency, ownership, cancellation

Unchanged. Nothing is spawned or shared by the alignment: `connect_address` and `Connection::establish` run inside the
connect future the actor already owns (and aborts on shutdown); `KeepAlive` is owned by `Live`, which the actor task
owns, as the `Interval` and the counter were. Both library futures are documented "not resumable" (dropping them drops
the half-built connection, `lib:src/connect/dial.rs:31-32`, `lib:src/connection.rs:469-471`), which is what the
bot's abort of a connect needs; the credentials guard is dropped with the future as before. `clock::deadline` is a pure
function.

**Runtime requirement** (reworded after review m-9). The library's timers and sockets need a runtime with the time and
I/O drivers enabled, as the bot's own timers and sockets already do. `Bot::spawn` checks only that a runtime is
running (`ConfigError::NoRuntime`, `Handle::try_current()`, `bot:src/bot.rs:147`); a runtime built without
`enable_time()`/`enable_io()` passes that check and panics at the first timer, at `a299bd6` too. tokio offers no public
way to ask a `Handle` which drivers it has, so the check cannot be completed; T7 states the requirement in the docs of
`Bot::spawn`, `Bot::connect` and the crate (`#[tokio::main]` and `Builder::enable_all()` both satisfy it).

### 3.9 Public API diff

None for `mumble-bot` and `mumble-bot-fake` (types, signatures, variants, texts). Internal items removed:
`DEFAULT_MAX_IN_FLIGHT_PINGS`, `handshake_bound` (both private/`pub(crate)`), `Live::unanswered`, `Actor::keepalive`.
Internal items added: `Timeouts::to_link` (`pub(crate)`), `ConnectError::from_link`/`from_establish` (private),
`Live::keepalive_tick` (private), the private module `clock` (B03-1 C). Doc changes of public items:
`Timeouts::ping_interval` (the 0 → 4 case), `Bot::spawn`/`Bot::connect`/crate doc (runtime requirement), `budget`
(wording of §3.6). Behaviour change of public functions: durations that panic at `a299bd6` mean "never" (B03-1 C).
T5b (§3.10) adds private items only: the field `VoiceTask::datagram_out`, `RawSink::deliver_ref` and
`RawSink::deliver_audio`; `RawSink::deliver` becomes `#[cfg(test)]`; the test-only module `test_alloc`.

### 3.10 The voice hot path over WP-L04's functions (T5b, decision B03-5 A) and how it is split

**Size, judged on a prototype** (§12). Applied to a scratch copy at `6132f2e`, the change is 2 production files, +51 −13
(`voice/task.rs` +19 −11, `voice/receive.rs` +32 −2), in line with WP-L04's own consumer check (+58 −13). There is
also a test-only allocator module of 66 lines and four allocation tests of about 140 lines. The whole `mumble-bot` suite
passes (609 passed, 39 ignored) and clippy with `-D warnings` is clean. That is one implementer session, so by the
owner's rule ("fallo ora se non è troppo lavoro") it is folded in as T5b.

**What T5b changes** (all private):

| Place | At `a299bd6` | After T5b |
| --- | --- | --- |
| UDP audio send, `VoiceTask::send` (`bot:src/voice/task.rs:678`) | `encode_audio_frame` returns an owned datagram | `datagram_out.clear()`, then `encode_audio_frame_into(.., &mut self.datagram_out)` and `try_send(&self.datagram_out)` |
| UDP ping, `VoiceTask::ping_tick` (`:424`) | `encode_ping` | `encode_ping_into` into the same `datagram_out` |
| UDP receive, `VoiceTask::datagram` (`:478`) | `decode_packet_raw` (owned event) | `decode_packet_raw_ref`; the borrow of the session ends before `publish_crypt` |
| Tunnel receive, `VoiceTask::tunnel` (`:520`) | `decode_tunnel_packet_raw` | `decode_tunnel_packet_raw_ref` (borrows the tunnel packet) |
| Raw delivery, `RawSink` (`bot:src/voice/receive.rs:129-168`) | `deliver(RawVoiceEvent)` moves the parsed `Vec` into the `Bytes` | `deliver_ref(RawVoiceEventRef)` checks the sender, and only then copies the Opus payload into the packet's `Bytes`; `deliver` and `deliver_ref` share `deliver_audio`; `deliver` becomes `#[cfg(test)]` (its unit tests keep it) |

`datagram_out: BytesMut` is created with `MAX_UDP_PACKET_SIZE` of capacity, next to the tunnel's `out`, and is reused
for every UDP datagram. The tunnel send path is unchanged: it already encodes into a reused buffer
(`encode_tunnel_audio_frame_into`, `:689-694`). The results are unchanged: WP-L04's functions give the same bytes and
events as the owned ones (§2.1), and the bot's voice tests (`voice/task.rs` tests, `tests/voice.rs`,
`tests/voice_udp.rs`) prove the bot's side.

**The split: R-3 is not folded in.** After T5b, the one allocation left on the receive path is the `Bytes` of a raw
packet delivered to the application (`VoicePacket::opus`, `bot:src/voice/receive.rs:32-43`, public), WP-L04's residual
R-3. It happens only with `VoiceReceive::Raw` and a known sender. Raw receive is off by default (`bot:src/config.rs:119-122`,
ADR-0014 D14), and near never turns it on (no use in `near:crates/near-mumble/src`). No internal change makes it zero:

- the consumer owns each packet for as long as it wants. A packet that borrows a buffer the bot reuses would have to
  give it back, which is a change of the public type (`VoicePacket`) or of the queue (`VoicePackets`), for example a
  pooled buffer or a `recv_into`;
- carving the packets out of a larger `BytesMut` (the tunnel send's pattern) keeps `VoicePacket` as it is, but it
  only lowers the count to one allocation per block of packets, and a consumer that holds one packet keeps the whole
  block alive. That is a memory-retention trade-off for the application, which the owner should see before it ships.

So T5b takes the internal hot path to zero, and R-3 is recorded as follow-up F-B03-7 (bot register), with both routes
and their costs. It is put to the owner when a consumer of raw receive needs it: the only user of
`VoiceReceive::Raw` is the bot's own conformance oracle. The allocation test `a_delivered_raw_packet_costs_its_own_buffer_only`
pins the count at exactly one per delivered packet, so a later change sees the residual move.

**The allocation-count tests** (the proof WP-B01's D13 lacked). A counting `#[global_allocator]` in a test-only
module `src/test_alloc.rs`, the pattern of librumble's `tests/alloc_free_voice.rs` (ADR-0051 D-8), std only, no
dependency. It counts the allocations and reallocations made on the current thread while a closure runs
(`allocations_in(|| ..) -> u64`); the thread-local flag and counter are `const`-initialised, so counting never
allocates. librumble puts its allocator in an integration-test binary of its own. The bot cannot: the voice task is
private, and its hot-path methods are reachable only from the crate's unit tests. So the allocator is in the
unit-test binary, behind `#[cfg(test)]`, where every unit test runs with it; for the tests that do not count, its
cost is one thread-local read per allocation. The tests run the voice task's synchronous methods
(`send`, `ping_tick`, `datagram`, `tunnel`) on the test thread, over a real loopback UDP socket, because the in-memory
datagram path of the tests copies every datagram.

**`unsafe` in a test module, justified in writing.** `GlobalAlloc` is an `unsafe` trait, so the module carries
`#![expect(unsafe_code, reason = "GlobalAlloc is an unsafe trait; each method forwards its caller's arguments to System
unchanged")]` against the workspace's `unsafe_code = "deny"` (`Cargo.toml:25`). Each `unsafe` block has the `// SAFETY:`
comment `undocumented_unsafe_blocks` requires (`Cargo.toml:46`). This is the written justification near's
`CLAUDE.md` asks for ("no `unsafe` without a written justification"). Production code stays free of `unsafe`, and
the lint still refuses it everywhere else. The alternative without `unsafe` in the bot is a counting-allocator crate as
a dev-dependency (for example `dhat` or `stats_alloc`), which is a dependency decision for the owner and only
moves the same `unsafe` into another crate. Not proposed.

---

## 4. Behaviour changes, one by one

| # | Aspect | Before (`a299bd6`) | After | Observable? | Proved by |
| --- | --- | --- | --- | --- | --- |
| 1 | First keep-alive tick | `ping_interval` after `Live::start` | same (`KeepAlive::new`) | no | `keepalive_every_five_seconds` (`bot:tests/lifecycle.rs:509-519`) |
| 2 | Missed ticks | `Delay` | `Delay` (ADR-0050 D-4) | no | `missed_keepalive_ticks_are_delayed` (§5.2: tells `Delay` from `Skip` and `Burst`) |
| 3 | Counting point, reset, barriers | count at tick before queueing; any pong resets; barriers uncounted | same (`Liveness`) | no | `four_unanswered_keepalives_disconnect_at_fifth_tick` (`:521-545`), `any_pong_resets_in_flight_count` (`:547-583`), `barrier_pings_do_not_count_towards_liveness` (`:1202-1235`) |
| 4 | `max_in_flight_pings` and `ping_interval` reach the keep-alive | read at every tick | captured by `KeepAlive::new`; `0` never dead, still pings; other limits end the connection at their tick | no | `a_disabled_liveness_check_never_disconnects`, `a_custom_in_flight_limit_ends_the_connection_at_its_tick` (§5.2, review M-5); `link_timeouts_follow_the_bot_settings` for the handshake bound |
| 5 | Zero `ping_interval` | refused by `validate` | refused; the library would clamp to 1 ms | no | `bot:src/config.rs:728-735` (existing) |
| 6 | Durations of 30 years or more (§2.4) | panic at five sites | B03-1 C: "never", like `connect` | yes, a panic becomes a working bot | the B03-1 tests of §5.2 |
| 7 | Connect window | 30 s per address over TCP + TLS (outer timer) | same length, inner and outer timer, the inner almost always first | no (debug lines only, §3.2, B03-3) | `a_peer_that_never_answers_tls_times_out` (`bot:tests/connect_loopback.rs:129-147`), `blackholed_first_address_falls_back_to_next_after_connect_timeout` |
| 8 | Budget slot date | before `set_nodelay`; unmarked when TCP never completes | after `set_nodelay` (µs later, safe direction); unmarked when TCP never completes | no | `every_connection_reserves_an_attempt_in_the_budget` (`connect_loopback.rs:149-171`), `dial_marks_the_slot_when_tcp_completes`, `dial_does_not_mark_when_the_tcp_connect_never_completes` (§5.2) |
| 9 | Attempts per connect, retries, ban rule | one TCP connection per resolved address per attempt; each reserved in the budget (8 per 130 s per IP); reconnect policy of ADR-0014 D6 | same: `connect_address` opens exactly one connection and never retries (`lib:src/connect/dial.rs:31`) | no | `budget_counts_every_address_attempt`, `the_budget_is_per_address_and_the_slot_is_dated_at_the_tcp_connect`, `the_attempt_timeout_does_not_include_the_wait_for_the_budget` (`bot:src/connect.rs:597-654`); conformance `reconnect_storm_respects_attempt_budget` |
| 10 | Address advance | next address after any error, including TLS | same (the bot's loop; the library's D-8 rule applies to `connect_host` only) | no | `addresses_are_tried_in_order_and_the_first_success_wins`, `the_error_of_the_last_address_is_returned` |
| 11 | Handshake bound | 25 s, shared with the `ServerConfig` wait | same instant (§3.3: the bot's deadline, not passed to the library) | no | `a_silent_server_hits_the_handshake_bound` (`bot:src/connect.rs:804-812`), `a_server_without_server_config_is_accepted_at_the_bound` sharpened (§5.2, review m-3) |
| 12 | Error variants and texts | §3.5 | same | no | `rejection_message_names_kind_and_reason`, `a_reject_is_returned_with_kind_and_reason`, `the_handshake_runs_under_the_floor_frame_limit`, `connection_refused_is_a_tcp_error`; `link_errors_map_to_the_bot_errors`, `establish_errors_map_to_the_bot_errors` (§5.2) |
| 13 | Dependency graph | `protox` 0.9.1 tree, `bytes` 1.12.1, `pin-project-lite` 0.2.17 (yanked) | `protox` 0.10.0, `bytes` 1.12.2, `pin-project-lite` 0.2.19, seven crates fewer (§3.1) | build only | `cargo deny check` |
| 14 | Debug logs of a failed attempt | the bot's error text | also the library's error with its stage (B03-3 B) | logs only | review of the log lines (no test asserts log text) |
| 15 | Allocations of the voice hot path | 2-4 per UDP datagram sent or received (one per packet after the pin move alone) | 0 per UDP datagram sent or received and per tunnel packet received; exactly one per raw packet delivered to the application (R-3) | memory and CPU only; the bytes on the wire and the events are the same | the five allocation tests of §5.2; the voice suites |

---

## 5. Tests (librumble-bot)

### 5.1 Existing tests

- **Pass unchanged** (checked one by one by WP-L03 T7 (b), `porting/WP-L03.md`, and again by the prototype of §12):
  the six `try_addresses` tests (`bot:src/connect.rs:524-654`), `a_silent_server_hits_the_handshake_bound`,
  `four_unanswered_keepalives_disconnect_at_fifth_tick`, `keepalive_every_five_seconds`,
  `barrier_pings_do_not_count_towards_liveness`, and the rest of the crate (604 plus the added ones, 39 ignored).
- **Removed:** `handshake_bound_is_ping_interval_times_in_flight_plus_one` (`bot:src/connect.rs:656-670`): the function is
  gone. Its three assertions move to `link_timeouts_follow_the_bot_settings`, so the bot still asserts the formula its
  public doc promises (`bot:src/config.rs:228-229`), through `to_link().handshake_bound()`.
- **Sharpened:** `a_server_without_server_config_is_accepted_at_the_bound` (`bot:src/connect.rs:815-840`), see below.

### 5.2 Added and sharpened tests, with the mutant each one kills

The lifecycle tests use `connect_fake` (`bot:tests/lifecycle.rs:61-71`) with a configuration hook in the style of
`bot:tests/user_commands.rs:524-531` (`config.with_timeouts(..)`), on the paused clock.

| Test | Task, module | Asserts | Kills (each mutant run on a scratch copy, LESSONS L9, L10, L18; result in the commit body) |
| --- | --- | --- | --- |
| `link_timeouts_follow_the_bot_settings` | T4, `config` (unit) | `to_link()` carries `connect`, `ping_interval`, `max_in_flight_pings`, no deadline; `handshake_bound()` is 25 s by default, 25 s with 0 pings, 4 s for 2 s × (1 + 1) | `to_link` dropping or swapping a field; a `to_link` that sets a deadline |
| `link_errors_map_to_the_bot_errors` | T3, `connect` (unit) | `from_link`: `TimedOut` → `Timeout`; `Tcp(ConnectionRefused)` → `Tcp` with the same kind and text; `Tls` → `Tls`; `InvalidServerName` → `Tls` of kind `InvalidInput`; `NoAddress` (a variant `connect_address` never returns) → `Tcp` whose text is the library's | swapped `Tcp`/`Tls` arms; `InvalidServerName` falling into the `_` arm |
| `establish_errors_map_to_the_bot_errors` | T4, `connect` (unit) | `from_establish`: `TimedOut` → `Timeout`; `Rejected` keeps kind and reason; `Message(e)` → `Handshake(e.to_string())`, the text without a second "Mumble handshake" | `Message` mapped through the outer `Display` (double prefix); `Rejected` mapped to `Handshake` |
| `dial_marks_the_slot_when_tcp_completes` | T3, `connect` (unit, loopback, real clock) | a loopback listener that accepts and never speaks TLS; `dial` with a 200 ms window returns `Timeout`, and the `ConnectMark` holds an instant no later than that return (a `#[cfg(test)] pub(crate) fn connected_at()` on `ConnectMark`) | a `dial` that does not pass the hook (slot never marked) |
| `dial_does_not_mark_when_the_tcp_connect_never_completes` | T3, `connect` (unit, loopback, real clock, `#[cfg(target_os = "linux")]`) | a `tokio::net::TcpSocket` listener with `listen(0)` whose one queued connection is held and never accepted, so Linux drops further SYNs; `dial` with a 300 ms window returns `Timeout` and `connected_at()` is `None` (review m-2) | a slot marked before the TCP connect completes (at reservation, or by calling the hook before `connect_address`), the direction the budget doc forbids (`bot:src/budget.rs:9-13`) |
| `missed_keepalive_ticks_are_delayed` | T5, `tests/lifecycle.rs` | after `connected`, `tokio::time::advance(22 s)` in one step: exactly one keep-alive ping more; then `advance(4.9 s)`: no ping; then `advance(0.1 s)`: one ping (review m-1) | `MissedTickBehavior::Burst` (four pings at 22 s) and `Skip` (a ping at 25 s, inside the 4.9 s) in the bot's `Live`; ADR-0050 D-4 chose `Delay` |
| `a_disabled_liveness_check_never_disconnects` | T5, `tests/lifecycle.rs` | `max_in_flight_pings = 0`, `stall_pings`, 60 s: no `Disconnected`, and one ping every 5 s (12) | `KeepAlive::new` built without `max_in_flight_pings` (default 4: disconnect at 25 s); a hard-coded limit of 4 (review M-5) |
| `a_custom_in_flight_limit_ends_the_connection_at_its_tick` | T5, `tests/lifecycle.rs` | `max_in_flight_pings = 2`, `ping_interval = 2 s`, `stall_pings`: `LivenessTimeout` after exactly 6 s, two pings sent | the limit dropped (10 s), `ping_interval` dropped (15 s), a hard-coded limit (review M-5) |
| `a_server_without_server_config_is_accepted_at_the_bound` (sharpened) | T4, `connect` (unit) | the handshake is held 10 s (`sleep(10 s)` instead of `settle()` before the `ServerSync` push); `establish` returns at **exactly** 25 s after it was called, not `<= 25 s` after the push (review m-3) | a `ServerConfig` loop that takes a fresh `Instant::now() + bound` after the handshake (returns at 35 s) |
| `the_longest_wait_saturates` | T6, `clock` (unit) | `deadline(now, 5 s) == now + 5 s`; `deadline(now, MAX_WAIT) == now + MAX_WAIT`; `deadline(now, Duration::MAX) == now + MAX_WAIT` | `deadline` without `.min` (panics); a different ceiling |
| `a_budget_window_beyond_the_clock_does_not_panic` | T6, `budget` (unit, paused clock) | `ConnectionBudget::new(1, Duration::MAX)`; one slot reserved and dropped (dated); a second `reserve` under `timeout(1 h)` elapses, no panic (review M-1) | site 2 reverted to `oldest + self.window`. Fails at `a299bd6` (panic at `budget.rs:169`) |
| `a_handshake_bound_beyond_the_clock_does_not_panic` | T6, `connect` (unit) | `establish` against the fake with `ping_interval = Duration::MAX` (`establish` is crate-internal, no `validate`) returns `Ok` | site 1 reverted. Fails at `a299bd6` (panic at `connect.rs:393`) |
| `a_ping_interval_beyond_the_clock_means_no_keepalive` | T6, `tests/lifecycle.rs` | a bot with `ping_interval = Duration::MAX` connects (`Bot::connect` returns `Ok`), and no keep-alive ping is sent in one hour | site 1 reverted (the connect fails with "the connection task failed"). Fails at `a299bd6` |
| `a_shutdown_drain_beyond_the_clock_does_not_panic` | T6, `tests/lifecycle.rs` | a connected bot with `shutdown_drain = Duration::MAX`; `shutdown()` returns and `Disconnected { reason: Shutdown }` is published | site 3 or site 4 reverted (the shutdown passes both in order). Fails at `a299bd6` (actor panic at `live.rs:333`) |
| `a_reconnect_delay_beyond_the_clock_does_not_panic` | T6, `tests/lifecycle.rs` | `Bot::spawn` with `initial_delay = max_delay = Duration::MAX` against a connector that refuses: `ConnectionStatus::Waiting` is published, then `shutdown()` returns | site 5 reverted. Fails at `a299bd6` (actor panic at `mod.rs:459`) |
| `the_udp_send_path_allocates_nothing` | T5b, `voice::task` (unit, loopback UDP) | after a warm-up, 50 audio frames (`send`) and 50 pings (`ping_tick`) allocate 0 times; the server's socket receives the 100 datagrams | the owned `encode_ping` (50 allocations, prototype) or `encode_audio_frame`; a `datagram_out` that grows instead of being reused |
| `the_udp_receive_path_allocates_nothing` | T5b, `voice::task` (unit, loopback UDP) | receive off; 100 server datagrams (audio and pings), encrypted by a peer `VoiceCryptState` and fed to `datagram`: 0 allocations, and every one counted good by the crypt state | the owned `decode_packet_raw` (50, prototype) |
| `raw_receive_from_an_unknown_sender_allocates_nothing` | T5b, `voice::task` (unit) | raw receive on, the sender not in the snapshot: 0 allocations for the same 100 datagrams | a payload copied before the sender check (50, prototype); the owned decoder |
| `a_delivered_raw_packet_costs_its_own_buffer_only` | T5b, `voice::task` (unit) | raw receive on, a known sender, the queue drained between batches: exactly one allocation per delivered audio packet (100 for 100), the `Bytes` of R-3 | an added copy or allocation on the delivery path; it also pins R-3, so F-B03-7's later change shows here |
| `tunnel_receive_allocates_only_for_a_delivered_packet` | T5b, `voice::task` (unit) | `tunnel` with plaintext audio packets: 0 allocations for an unknown sender, exactly one per packet for a known one | the owned `decode_tunnel_packet_raw` |


The first four T5b tests ran on the prototype of §12 and passed. Each of the three prototype mutants named in their rows failed at least one of them, with 50 allocations where 0 were expected. The fifth is specified, not yet prototyped. The fail-before evidence of the T6 tests goes into their commit bodies (LESSONS L8), produced on a scratch copy
(LESSONS L9, L10, L18). The listen-queue test depends on Linux's handling of a full accept queue (SYNs dropped while
`tcp_abort_on_overflow` is 0, its default): checked on the planning machine (§12); the test fails with a message
naming that setting when the precondition does not hold, it never passes silently.

### 5.3 Gates (every task)

One `&&`-chained command (LESSONS L12), `CARGO_BUILD_JOBS=2`:

`cargo fmt --check && cargo clippy -p mumble-bot --all-targets -- -D warnings && cargo clippy -p mumble-bot-fake --all-targets -- -D warnings && RUSTDOCFLAGS='-D warnings' cargo doc --no-deps && cargo test -p mumble-bot && cargo test -p mumble-bot-fake`

plus `cargo deny check` in T1 and T2 (the only lockfile changes). The whole `mumble-bot` suite runs before every commit
of T2-T7 (T5b included), since each changes shared behaviour, public docs or the dependency graph (LESSONS L6, L14);
the README doc tests are part of it. The allocation tests of T5b are ordinary unit tests: they run in that suite, in
the debug profile, with no flag and no `--release` (the prototype's did, §12).

### 5.4 Murmur conformance (owner or reviewer only, Docker)

The suite of `README.md` "Conformance tests against Murmur" against the pinned `mumble-server` image, on a loopback
port, never a live server: `conformance_setup`, then the suite with `--skip reconnect_storm_without_a_budget_is_banned`,
then, on a restarted container, the control alone. What it proves for this package: real TCP + TLS through
`connect_address` (every test), the handshake under `Connection::establish` (`handshake_burst`), and the budget dated
by the library's hook against Murmur's real autoban (`reconnect_storm_respects_attempt_budget`: no refusal, at most 8
connections in any 120 s; the control proves the storm can be banned). About 25 minutes plus the control. A full
keep-alive teardown against Murmur is not in the suite; librumble's `l03_check dead` step (`porting/WP-L03.md`, T8)
checks it at the library level and can run in the same Docker session (librumble's follow-up, recorded there).

---

## 6. near (consumer section, after the bot's pull request is merged)

### 6.1 Changes

- `Cargo.toml:39-40`: both revs → the full hash of WP-B03's merge commit on librumble-bot `main` (placeholder
  `<WP-B03 merge>` until merged). `cargo update -p mumble-bot -p mumble-bot-fake` (the git source moves, and with it
  `mumble-client` to the pin of B03-6).
- Lockfile effect, observed on a scratch copy of near with the bot prototype patched in (§12), to be repeated in the
  commit body: `mumble-client`/`mumble-crypto`/`mumble-proto` at the pin of B03-6; **removed** `protox` 0.9.1, `protox-parse`
  0.9.0, `logos`/`logos-codegen`/`logos-derive` 0.15.1, `beef` 0.5.2 (their only users in near's lockfile are that
  tree); **kept** `rustc_version` 0.4.1, `semver` 1.0.28 and `lazy_static` (other users in near); **moved** `bytes`
  1.12.1 → 1.12.2 for the whole workspace (librumble's manifest requires it; near's own requirement is `1.11.1`,
  `near:Cargo.toml:21`). No new crate. near already locks `pin-project-lite` 0.2.19.
- `scripts/check.sh:75`: the `assert_pin protox 0.9.1` line goes, in the same commit as the lockfile (the gate would
  fail on the lockfile without it).
- `docs/process/BUILD.md:17`: the sentence about protox 0.9.1 goes.
- ADR-0011: a dated amendment ("librumble-bot WP-B03") saying `mumble-bot` no longer brings `protox` 0.9.1,
  `protox-parse` 0.9.0, `logos` 0.15.1 (+ codegen, derive) or `beef`; `scripts/check.sh` asserts `protox` 0.10.0 only.
- ADR-0023 (`near:docs/decisions/0023-mumble.md`): a dated amendment covering its three lines on the subject: the
  dependency row (`:90`, "rev of WP-B02"), the negative consequence "A second `protox` and `logos` compile at build
  time" (`:110`), which no longer holds, and the "To revisit" item "librumble's move to `protox` 0.10.0" (`:117`),
  which is done (review m-6).
- `docs/FOLLOW-UPS.md`: U6 moves to "Closed" with the near commit that drops the pin; rows (status *upstream*) for the
  items of this package that concern near: the TLS key-exchange follow-up of B03-4 (near's crypto-agility depends on
  it), and any other F-B03 item the owner wants tracked there (§11).
- `docs/plans/WP-B03-librumble-l03-alignment.md`: a pointer to this plan, as near keeps for WP-B01.
- `docs/PROGRESS.md`: plan, decisions, merge and pin milestones (orchestrator).
- Not changed: `near:docs/analysis/mumble-bot-layer.md:93` ("No driver" for librumble's `ping`). The analysis
  describes the librumble commit named in its sources table; the ADRs and this plan carry the later facts (review
  m-6).

### 6.2 What does not change in near

- **near-mumble code and texts: no change.** The bot's error variants, `Display` texts, `DisconnectReason` and status
  are unchanged (§3.5), so `convert.rs`, `pump.rs` and the platform events carry the same values; near's logs see the
  same bot texts. Only the bot's debug lines differ (§3.2, B03-3). T5b changes only the bot's internal voice paths;
  near keeps raw receive off and sends the same bytes. Checked on the scratch copy (§12):
  `cargo check -p near-mumble --all-targets` and `cargo test -p near-mumble` pass unchanged against the bot prototype.
- **near's `Timeouts`: none set** (B03-2 A). near keeps the official client's defaults, which WP-L03
  implements in one place. near is not exposed to §2.4 (defaults only).
- `rustls`: no change in near's build (§2.5, §7).

### 6.3 Tests and gates (near)

- `scripts/check.sh --deny near-mumble near` (fmt, clippy, rustdoc, the pins without 0.9.1, `cargo deny`).
- `cargo test -p near-mumble` (all its binaries: unit, `fake`, `stack`, against `mumble-bot-fake`; `conformance` stays
  ignored).
- **`scripts/full-test.sh --db` over every crate before the pull request** (review m-7). `WORKFLOW.md` ("Pull requests
  and merges") requires that run before any pull request. This lockfile change also needs it on its own account:
  `bytes` 1.12.1 → 1.12.2 moves for every crate of near. The `bytes` CHANGELOG for 1.12.2 lists behaviour fixes on I/O
  paths: sign extension in `try_get_int`, `Bytes` truncation, the buffer order of `Chain::chunks_vectored`. hyper,
  tonic and axum use them in near-api, near-mps and near. Its process test
  `a_mumble_instance_is_created_started_and_stopped_over_rest` (`near:crates/near/tests/process.rs:4907-4914`) starts a
  real bot against a closed loopback port, so the refused TCP connect goes through `connect_address` (§3.5, "TCP
  refused"); the `SuperUser` fixture (`:4821-4831`) fails on configuration before any connection. No API answer changes,
  so L17's database rule is met by the same run.
- `crates/near-mumble/tests/conformance.rs` (owner only, `near:docs/process/CONFORMANCE.md`): optional for this
  package; it adds nothing the bot's conformance run does not already cover, but it is OR2 in near's register.

---

## 7. Crypto-agility (near `WORKFLOW.md`, "Crypto-agility")

Corrected after review M-4, checked with `cargo tree -e features -i rustls` on a scratch copy of the bot (§12).

| Primitive | Where it is chosen | Touched by WP-B03? | Replacement path and its cost |
| --- | --- | --- | --- |
| TLS 1.2/1.3 of the control channel, provider aws-lc-rs, protocol versions and cipher suites | one place: `lib:src/tls.rs:72-80` (`config_builder`: `aws_lc_rs::default_provider()`, `with_safe_default_protocol_versions()`) | no: `connect_address` takes the caller's `Arc<rustls::ClientConfig>` (`lib:src/connect/dial.rs:38-44`), the same object `dial` passes at `a299bd6` (`bot:src/connect.rs:193-200, 256`) | a code change in librumble's `config_builder`; no configuration reaches it from the bot or near. No data stored |
| TLS key exchange: X25519MLKEM768 (hybrid ML-KEM, FIPS 203; `draft-ietf-tls-ecdhe-mlkem`) first, then X25519, secp256r1, secp384r1 | rustls's compiled-in `DEFAULT_KX_GROUPS` of the aws-lc-rs provider (`rustls:src/crypto/aws_lc_rs/mod.rs:254-262`): the feature `prefer-post-quantum` puts the hybrid group first, without it the group is offered last. The feature is on because `mumble-client` depends on `rustls` with its default features (`lib:Cargo.toml:15`, no `default-features = false`; rustls's defaults are `aws_lc_rs, logging, prefer-post-quantum, std, tls12`). The bot's explicit line (`Cargo.toml:15`, `dbd1b79`) and near's (`near:Cargo.toml:53`) are redundant | no | **not one line**: Cargo unifies features per build, so the preference is a build-wide, compile-time switch that any crate can turn on and none can turn off; removing the bot's or near's line changes nothing on the wire. A real replacement is a runtime list: rustls takes the key-exchange groups, in preference order, from `CryptoProvider::kx_groups` (`rustls:src/crypto/mod.rs:194-201`), passed to `ClientConfig::builder_with_provider`. That is librumble work (B03-4) |
| Server certificate check | `lib:src/tls.rs` `AcceptAnyServerCert` (Mumble servers are self-signed; signature schemes from the provider) | no | as the first row |
| Client certificate (identity) key and signature | `Identity` (`bot:src/identity.rs:88`), keys made by near (`rcgen`, near ADR-0011) | no | the PEM carries the key type; unchanged |
| Voice: OCB2-AES128 | `mumble-crypto`, imposed by the Mumble protocol (`CryptSetup`) | no (`git diff d0e8e59 6132f2e -- crates/mumble-crypto` is empty; WP-L04 changes how `mumble-client`'s `voice_crypto.rs` fills its buffers, `encrypt_into`/`decrypt_into` and zeroed plaintext on a failed tag, not the primitive) | protocol-bound; outside the bot's choice |

WP-B03 hard-wires nothing that was configurable before: it moves timers, not cryptography, and keeps the TLS
configuration a parameter. The pin move changes no cryptographic crate version in the bot (`rustls` and `aws-lc-rs`
are locked as before; `bytes` and `protox` are not cryptographic). But near's rule asks more than that: one named place
and a closed set configured on the server (`near:docs/process/WORKFLOW.md:30-45`, RFC 7696). The TLS provider, the
protocol versions and the key-exchange groups of the Mumble control channel are compile-time choices of librumble,
partly decided by rustls's default features. Commit `11d206f` says "the workspace turns the defaults off, so the
feature is named explicitly", which misses that `mumble-client` turns them back on. B03-4 asks the owner how to close
that gap. WP-B03 does not change librumble (§1).

---

## 8. Tasks

Every task: one logical change, one Conventional Commit, staged by explicit path, pushed at once (LESSONS L4, L8), gate
of §5.3 green before the commit (docs-only tasks: rustdoc and the README doc tests when they touch those, else none).
librumble-bot tasks run on `claude/b03-librumble-l03`; near tasks on a near branch of their own (LESSONS L13). The tasks
of one repository are sequential: T1 and T2 both rewrite `Cargo.lock`, T3-T7 all touch `connect.rs` or need T2's pin,
and the near tasks wait for the bot's merge. T0 touches only documents and compiles nothing, so it may run alongside T1.

| Task | Commit | Files | Tests and checks |
| --- | --- | --- | --- |
| **T0** (implementer, first) | `docs(decisions): record the WP-B03 decisions in ADR-0014` | `docs/decisions/ADR-0014-librumble-bot.md` (a dated amendment, "2026-12-06, WP-B03": the owner's answers to B03-1 to B03-6 as quoted in "Decisions", with the chosen options; D23, the time rules are librumble's from WP-B03 on, ADR-0050 D-1 A, and the bot leaves `Timeouts::deadline` unset, D-7; durations of 30 years or more mean "never", and why the bot keeps its own `MAX_WAIT`; D13, the UDP voice path no longer allocates per packet, the copy of a delivered raw packet stays as R-3; the owner's go of 2026-12-05), `docs/FOLLOW-UPS.md` (created: the bot's register of open items in the columns and status legend of near's register, with the rows of §11: F-B03-2, F-B03-4, F-B03-7) | none (docs); the rows checked against §11 |
| **T1** | `build(deps): move pin-project-lite off its yanked 0.2.17` (the body quotes the CHANGELOG reason, §3.1) | `Cargo.lock` | `cargo deny check` (fails before, passes after: the body records both); whole suites of `mumble-bot` and `mumble-bot-fake` |
| **T2** | `build(deps): move librumble to 6132f2e (WP-L03 and WP-L04)`; the body lists the lockfile changes of §3.1 and WP-L04's additive surface (§2.1) | `Cargo.toml`, `Cargo.lock` | §5.3 gate with unchanged code; `cargo deny check`; `cargo test -p mumble-bot`: 605 passed, 39 ignored, as observed (§12) |
| **T3** | `refactor(connect): dial through librumble's connect_address` | `crates/mumble-bot/src/connect.rs` (and its tests), `src/budget.rs` (`#[cfg(test)] connected_at`) | `link_errors_map_to_the_bot_errors`, `dial_marks_the_slot_when_tcp_completes`, `dial_does_not_mark_when_the_tcp_connect_never_completes` (with their mutants); whole `mumble-bot` suite (`connect_loopback.rs` included) |
| **T4** | `refactor(connect): bound the handshake with Connection::establish` | `src/connect.rs`, `src/config.rs` (`to_link`, the doc of `ping_interval`) | `link_timeouts_follow_the_bot_settings`, `establish_errors_map_to_the_bot_errors`, the sharpened `a_server_without_server_config_is_accepted_at_the_bound` (with their mutants); removed `handshake_bound_is_ping_interval_times_in_flight_plus_one`; whole suite |
| **T5** | `refactor(actor): drive the keep-alive with librumble's KeepAlive` | `src/actor/live.rs`, `tests/lifecycle.rs` | `missed_keepalive_ticks_are_delayed` (mutants `Skip`, `Burst`), `a_disabled_liveness_check_never_disconnects`, `a_custom_in_flight_limit_ends_the_connection_at_its_tick` (mutants of §5.2); whole suite (§4 rows 1-4) |
| **T5b** | `perf(voice): encode and decode voice into reused buffers` | `src/voice/task.rs`, `src/voice/receive.rs` (and their tests), `src/test_alloc.rs` (created, test-only), `src/lib.rs` (`#[cfg(test)] mod test_alloc`) | the five allocation tests of §5.2 with their mutants; whole suite (the voice tests prove the results unchanged) |
| **T6** | `fix: treat durations beyond the clock as never instead of panicking` | `src/clock.rs` (created), `src/lib.rs` (`mod clock`), `src/connect.rs`, `src/budget.rs`, `src/actor/live.rs`, `src/actor/mod.rs`, `tests/lifecycle.rs` | the six B03-1 tests of §5.2 (fail-before at `a299bd6` in the body); whole suite |
| **T7** | `docs: date the budget slot as Murmur counts and state the runtime requirement` | `src/budget.rs`, `src/connect.rs` (comment), `src/bot.rs` and `src/lib.rs` (docs of the runtime requirement, §3.8), `README.md`, `docs/decisions/ADR-0014-librumble-bot.md` (the D25 correction of §3.6) | gate (rustdoc, README doc tests) |
| **T8** | `docs: add the WP-B03 work log` | `docs/WP-B03.md`, `CLAUDE.md` (names the log and the register), `docs/FOLLOW-UPS.md` (rows opened or closed by the package as built), this plan ("As built") | none; then the conformance run of §5.4 (owner or reviewer), recorded in the log |
| — | review, pull request, merge (orchestrator) | | |
| **T9** | near: `build(deps): move mumble-bot to librumble-bot WP-B03` | `Cargo.toml`, `Cargo.lock`, `scripts/check.sh` | §6.3, including `scripts/full-test.sh --db` over every crate before the pull request |
| **T10** | near: `docs: record the protox 0.10 pin and close U6` | `docs/decisions/0011-crate-baseline.md`, `docs/decisions/0023-mumble.md` (`:90`, `:110`, `:117`), `docs/process/BUILD.md`, `docs/FOLLOW-UPS.md` (U6 closed, the rows of §6.1), `docs/plans/WP-B03-librumble-l03-alignment.md` (pointer) | none (docs) |
| **T11** | near: `docs(progress): …` (orchestrator; also at the decisions, as WORKFLOW "Records" asks) | `docs/PROGRESS.md` | none |

Each of T3-T6 and T5b is about one implementer session; T0-T2 and T7-T11 are short. The scratch prototype of §12 is T3-T5's
shape and passed the whole suite, so the risk of the refactors is low.

---

## 9. Risks

| Risk | Mitigation |
| --- | --- |
| The lockfile refresh moves more than §3.1 lists | the list was observed (§12) and reproduced by the review; T2 repeats it in the body; any crate beyond it stops T2 and is reported (a dependency change is the owner's) |
| Another crate is yanked or gets an advisory between planning and T1 | T1 and T2 run `cargo deny check`; a new finding stops the task and is reported, never silenced in `deny.toml` |
| A future `EstablishError`/`link::ConnectError` variant is mapped silently | `_` arms keep the library text; the variants are `#[non_exhaustive]` by librumble's design (ADR-0050 D-6); a variant that needs its own bot error is a bot API change, decided at that pin move |
| `Tick` gains a variant | compile error by design (D-11); handled at the next pin move |
| Double connect window hides a stage | the inner timer almost always wins (§3.2); B03-3 decides what the logs show |
| A future deadline computed with `+` from a configured duration | the module doc of `clock` states the rule; the reviewer of every package checks it (the same exposure as a field forgotten in `validate` under B or B') |
| A real-clock loopback test is flaky | `dial_marks_the_slot_when_tcp_completes` uses a 200 ms window and asserts only the order, like the existing `a_peer_that_never_answers_tls_times_out`; the listen-queue test is Linux-only and fails loudly on a kernel that completes the connect (§5.2) |
| near's `bytes` moves for every crate | patch release within the semver range; `cargo deny`; `full-test.sh --db` over every crate (§6.3) |
| Ban during the conformance run | the README procedure (container restart between processes, control last and alone) |

---

## 10. Decisions: the options as presented to the owner, and the answers

The text of each decision is revision 2's, kept as the record of what the owner chose from; the answer heads each one
("Decisions" at the top quotes them with their consequences).

### B03-1 — Durations too long for the clock

**Decided 2026-12-06: C.** Owner: "correggi la libreria se è un difetto della libreria". The defect is the bot's own (§2.4, "Whose defect"), so all five sites are fixed in the bot (T6).

**Context.** The bot computes deadlines by adding a configured duration to an instant with `+`, which panics when the
sum cannot be represented (§2.4). Five sites do so with a duration that validation does not bound:

| Site | Setting | What a too-long value does at `a299bd6` |
| --- | --- | --- |
| handshake deadline (`bot:src/connect.rs:393`) | `ping_interval × (max_in_flight_pings + 1)` | the connect task panics after TCP and TLS. `Bot::connect` returns "the connection task failed"; `Bot::spawn` retries forever, each attempt a real connection counted by Murmur and the budget |
| budget window (`bot:src/budget.rs:169`) | `ConnectionBudget::new(max, window)`, outside `validate` | the connect task panics at the reservation once the budget is full: the same retry loop, without connections |
| shutdown drain (`bot:src/actor/live.rs:333, 474`) | `shutdown_drain` | the actor panics at `shutdown`; no `Disconnected` event |
| reconnect wait (`bot:src/actor/mod.rs:459`) | `reconnect.max_delay` (and `initial_delay`, which is at most `max_delay`) | the actor panics at the first wait |

Two settings never panic and already mean "never" with `Duration::MAX`: `timeouts.connect` (tokio's `timeout` uses a
far-future deadline, `tokio:time/timeout.rs:94`) and `reconnect.reset_after` (only compared). The keep-alive interval
is fixed by T5 (librumble clamps). tokio treats any sleep of 30 years or more as 30 years (`tokio:time/mod.rs:87-91`), and
librumble does the same for its windows (`lib:src/connect.rs:51-56`); both constants are private. librumble's rule is
that validating user input is the application's job. near uses the default durations and is not exposed. No standard
governs this; the established practice is the saturation of the runtime and of the library below the bot.

**Options.**

- **A — Only the lines WP-B03 rewrites.** The handshake deadline saturates (`clock::deadline`), the keep-alive is
  fixed by `KeepAlive`. The budget, shutdown and reconnect sites stay as they are, registered as F-B03-3. No public
  behaviour change, smallest diff; leaves four known panics, two of them able to kill the actor.
- **B — One ceiling in `validate` for every duration.** `BotConfig::validate` refuses `connect`, `ping_interval`,
  `shutdown_drain`, `initial_delay`, `max_delay`, `reset_after` and the handshake product above a named `MAX_DURATION`
  (30 years) with `ConfigError::InvalidTimeout(<setting>)`, whose doc gains "or longer than the clock can wait". It
  cannot reach the budget: `ConnectionBudget::new` returns `Arc<Self>` and is infallible, so making it fallible is a
  breaking change, and site 2 still needs a local fix (saturation or `checked_add`). It refuses two values that are
  harmless and meaningful at `a299bd6` (`connect = MAX`, "no limit"; `reset_after = MAX`, "never reset"): a user who set
  them gets `InvalidTimeout` at the upgrade, with no crash behind it. Uniform rule, but two mechanisms (validation plus
  saturation for the budget). In `ReconnectPolicy::validate` (`bot:src/config.rs:509-519`) the order check
  `max_delay < initial_delay` comes first, so a too-long `initial_delay` with a smaller `max_delay` is reported as
  `reconnect.max_delay`; the test sets the other field consistently in each case.
- **B' — Refuse only the durations that reach an instant.** As B, limited to `ping_interval` and the handshake product,
  `shutdown_drain` and `max_delay` (which also bounds `initial_delay`), each with its reason; `connect` and
  `reset_after` keep meaning "never". The budget site still needs the local fix. Still refuses `ping_interval = MAX` ("no
  keep-alive") and `shutdown_drain = MAX` ("wait for every command"), which are meaningful settings of the same kind.
- **C — Saturate at every site (recommended).** One private helper, `clock::deadline(start, wait) = start +
  wait.min(MAX_WAIT)` with `MAX_WAIT` = 30 years (§3.7), at the five sites; `validate` unchanged. Every duration of
  30 years or more means "never", which is what `connect` and `reset_after` already mean with `Duration::MAX`, what
  every tokio timer does, and what librumble does. No value is refused that `a299bd6` accepts; values that panicked
  work. `ConnectionStatus::Waiting { retry_at }` shows an instant 30 years ahead for a "never" delay. A future site that
  adds with `+` reintroduces a panic; the helper's module doc and the review guard it, as a field forgotten in
  `validate` would be guarded under B.

**Recommendation: C.** It is the only option that is complete over the five sites without an API change. B and B' need
the same saturation for the budget anyway, and then carry two mechanisms. It gives `Duration::MAX` one meaning,
"never", across all the bot's durations, where B and B' would make that value valid for some fields and invalid for
others. And it follows the established practice of the runtime the bot runs on (tokio's `safe_delay`) and of the library
under it (librumble's `MAX_WINDOW`), instead of a mechanism of the bot's own. Cost: one small module, five one-line
changes and six tests (T6).

### B03-2 — Should near set its own timeouts or an overall connect deadline?

**Decided 2026-12-06: A.**

**Context.** near builds `BotConfig` with the default `Timeouts` (§2.5). WP-L03 offers an optional overall deadline
(`Timeouts::deadline`, ADR-0050 D-7 B) that rumble uses to keep a "connected or failed within 30 s" promise; the bot's
`config::Timeouts` does not expose it, and the bot leaves it unset (D-7; §3.3). Without it the worst case of one
connection attempt is DNS 30 s + 30 s per resolved address + 25 s handshake (WP-L03 §3.6: 55 s for one address, 85-90 s
for two). near reconnects automatically (ADR-0014 D6) and reports `connecting` meanwhile.

- **A — No change (recommended).** near keeps the official client's defaults. No API change anywhere.
- **B — An overall connect deadline in the bot, set by near.** A public field added to the bot's `Timeouts`
  (non-breaking: `#[non_exhaustive]`), honoured by `connect_host`/`dial`/`establish_with`, and a value chosen by near.
  Gains a bounded attempt time; costs a bot API addition and a near setting with no user need behind it (no user waits
  on a single attempt: near's status is "connecting" across attempts).
- **C — near sets other values** (for example a shorter `connect`). Diverges from the official client's rules, which
  the project chose (ADR-0014 D23); no evidence of a need.

**Recommendation: A.**

### B03-3 — Stage of a timeout in the bot's errors and logs

**Decided 2026-12-06: B.**

**Context.** librumble reports which stage failed or timed out (`ConnectStage`: resolution, TCP connect, TLS
handshake, Mumble handshake; `lib:src/connect.rs:160-183`; texts such as "TLS handshake timed out: no answer within
30s", `:237-241`). The bot's `ConnectError::Timeout` carries no stage, and its text "the server did not answer in
time" reaches the bot's `warn!` (`bot:src/actor/mod.rs:426`) and near's debug log (§2.5). The bot keeps its outer
per-address window over `dial` (WP-L03 §7.2), of the same length as the library's. The inner, staged timer almost
always fires first. Both deadlines round up to the same millisecond tick, and `Timeout::poll` polls the inner future
first. The outer one wins only when the two deadlines, microseconds apart, straddle a millisecond boundary (§3.2).
Nobody reads a stage yet: near does not forward `ConnectFailed` (`near:crates/near-mumble/src/pump.rs:236-238`).

**Options.**

- **A — Unchanged.** No stage anywhere; the debug lines of the bot show its own error text. Zero cost.
- **B — Log the library's error before mapping it (recommended).** `dial` and `establish_with` log the library's
  error at debug level, with its stage, before `from_link`/`from_establish` (§3.2, §3.3). No API change; two log
  lines. With the deadline no longer passed to `establish` (§3.3), the logged texts are truthful (`overall: false`). In
  the rare case where the outer timer wins, the existing "connection attempt timed out" debug line of `try_addresses`
  appears without a stage: true, just less precise.
- **B-strict — B, plus an outer window 1 ms longer.** Production passes `per_address + 1 ms` to `try_addresses`;
  the test seam `try_addresses(.., per_address, ..)` is unchanged, so the six address-loop tests stay as they are.
  Nothing yields between the creation of the outer timer and the first poll of the inner one, so the inner timer wins
  unless the thread is descheduled for more than a millisecond between those two statements: almost always, still not
  a guarantee. Costs a second constant whose only purpose is the order of two timers.
- **C — Stage in the public error.** For example `ConnectError::Timeout` becomes `TimedOut { stage }` with the bot's own
  stage enum, built on B-strict. A breaking change of the bot's API (a major version) and of its texts, which near would
  pick up at its next pin move. The address-loop tests do not need rewriting.

**Recommendation: B.** It gives an operator the stage in the common case for two debug lines and no API change, and
everything it logs is true. B-strict buys only the microsecond case, without making it certain. C belongs to the day near
shows connection errors to users, when the bot's error type has a consumer for the stage.

### B03-4 — Who chooses the TLS key exchange of the Mumble control channel?

**Decided 2026-12-06: A.** The librumble package is done by the rumble session with the owner's go; F-B03-4 in the bot's register and in near's.

**Context.** The control channel's key-exchange groups are rustls's compiled-in defaults for the aws-lc-rs provider
(`rustls:src/crypto/aws_lc_rs/mod.rs:254-262`): X25519MLKEM768 (the hybrid of X25519 and ML-KEM-768, FIPS 203;
`draft-ietf-tls-ecdhe-mlkem`), X25519, secp256r1, secp384r1. The hybrid group comes first only because the rustls feature
`prefer-post-quantum` is on; without it, it comes last. The feature is on because librumble's `mumble-client` depends
on `rustls` with default features (`lib:Cargo.toml:15`); `cargo tree -e features -i rustls` on the bot shows it
enabled through `rustls feature "default"` from `mumble-client` (§12). The bot's own line (`Cargo.toml:15`) and near's
(`near:Cargo.toml:53`) therefore change nothing, and because Cargo unifies features per build, the choice is a
compile-time switch that any crate in the binary can turn on and none can turn off. The provider and protocol versions
are also fixed in code (`lib:src/tls.rs:72-80`). near's crypto-agility rule (`near:docs/process/WORKFLOW.md:30-45`;
RFC 7696, BCP 201) asks for every cryptographic choice, the TLS key exchange named among them, to be in one place and
chosen from a closed set configured on the server. In TLS 1.3 the client's preference order decides which key share it
sends first (RFC 8446 §4.2.7, §4.2.8). rustls provides the runtime mechanism: the groups, in preference order, are the
`kx_groups` of the `CryptoProvider` given to `ClientConfig::builder_with_provider` (`rustls:src/crypto/mod.rs:194-201`).
WP-B03 makes this neither better nor worse, and it does not change librumble.

**Options.**

- **A — A librumble work package, owned by librumble's session with the owner's go (recommended).** librumble sets
  `default-features = false` on `rustls` and `tokio-rustls` with the features it needs, and its TLS configuration takes
  the key-exchange groups (and, if wanted, the provider) as a parameter. The value comes from a closed librumble enum,
  and its default is the order of `a299bd6`: X25519MLKEM768 first, then X25519, secp256r1, secp384r1. A later bot
  package exposes the choice in `BotConfig` (additive), and near a configuration value. No wire change at the default.
  Cost: a librumble package and an additive API in librumble and the bot; until then the gap stays registered (bot and
  near registers). The bot's and near's feature lines stay: they state the intent and take effect once librumble drops
  its defaults.
- **B — Fold it into WP-B03.** WP-B03 waits for that librumble package, moves the pin a second time and adds the bot
  API. Mixes two logical changes in one package and delays the alignment, which closes near's U6, for an unrelated
  change.
- **C — Record only.** §7 is corrected and the gap is registered; nothing changes. The preference stays a build-wide
  default that only a librumble code change can replace, against near's rule.

**Recommendation: A.** It closes the gap where the choice is made (librumble's TLS configuration), with the mechanism
rustls itself provides, and keeps WP-B03 one logical change. near's register gets the row (§6.1), so the owner sees it
until it is closed.

### B03-5 — Should the bot's voice hot path use WP-L04's allocation-free functions, and when?

**Decided 2026-12-06: A, split.** Owner: "A, fallo ora se non è troppo lavoro, altrimenti dividi". The internal hot path is folded in as T5b; R-3 becomes follow-up F-B03-7 because it needs a public API change (§3.10). The recommendation below (B) was not taken.

**Context.** librumble WP-L04 (`6132f2e`, ADR-0051) adds `_into` encoders and decoders that write into the caller's
buffers (`encode_audio_frame_into`, `encode_ping_into`, `decode_packet_into`, `decode_tunnel_packet_into`,
`VoiceCryptState::encrypt_into`/`decrypt_into`) and `_raw_ref` decoders that borrow instead of copying
(`decode_packet_raw_ref`, `decode_tunnel_packet_raw_ref`), each with zero allocations per packet. The bot's voice task
calls the owned versions per packet (`bot:src/voice/task.rs:424, 478, 520, 678`). At `d0e8e59` those cost 2-4
allocations each; ADR-0014 D13 and review m-10 of WP-B01 accepted the UDP encoder's three per frame as a residual,
because they cost little next to the Opus encode (0.11-0.16 ms per frame, measured by that review) and removing them
needed an `encrypt_into` that librumble lacked (`docs/plans/WP-B01-librumble-bot.md:1012-1020, 1772`). The bot's
`CLAUDE.md` asks to "reuse scratch buffers in hot paths". With the pin at `6132f2e` (B03-6 B) the owned versions drop
to **one** allocation per packet with no bot change (ADR-0051 D-5). WP-L04's consumer check aligned the bot on a
scratch copy: 2 files (`voice/receive.rs`, `voice/task.rs`), +58 −13, 605 passed, 39 ignored, no library change needed.
It closes D13's residual and m-10 except R-3, the owned `Bytes` of a delivered raw packet, which is the bot's public
API (`porting/WP-L04.md`, "Consumer checks" (b), "Residuals", "Follow-ups"). ADR-0051, like ADR-0050 D-10, leaves the
bot's alignment to the owner. Needs B03-6 B (the functions do not exist at `7416705`).

**Options.**

- **A — Fold it into WP-B03.** One more task after T5 (T5b, `perf(voice): encode and decode voice into reused
  buffers`, `src/voice/task.rs`, `src/voice/receive.rs` and their tests), following WP-L04's prototype: a reused
  `datagram_out: BytesMut` of `MAX_UDP_PACKET_SIZE` for `encode_audio_frame_into`/`encode_ping_into`; the `_raw_ref`
  decoders on the UDP and tunnel receive paths, with `RawSink::deliver_ref` checking the sender before it copies the
  Opus payload; `RawSink::deliver` becomes test-only. One pull request, one near pin move. Costs: a second logical
  change (voice) in a package about connection timers, so a wider review; the proof that the bot's hot path allocates
  nothing needs a counting-allocator test of the bot's own (std only, as librumble's, ADR-0051 D-8) or is left to
  librumble's tests and the bot's existing results; an ADR-0014 D13 amendment.
- **B — A bot package of its own right after WP-B03 (recommended).** WP-B04 plans the same change with its own plan,
  review and pull request, on the pin WP-B03 already moved: no second librumble pin move. It can prove the bot's
  hot path with a counting test, decide R-3 (the owned `Bytes` of the public raw-receive API, which an allocation-free
  path would change and so is an API question), measure the gain against D13's numbers, and amend D13. Costs: one more
  pipeline round and, for near, one more rev move of `mumble-bot` with no lockfile effect beyond the git source.
- **C — Not at all.** The residual stays accepted (D13). Under B03-6 B the bot already drops to one allocation per
  packet for free; the remaining one per packet is negligible next to the Opus encode and decode. Leaves the bot
  short of its own hot-path rule, and short of what its library offers.

**Recommendation: B.** The change is small and proven on a scratch copy, so it should not wait long. But it is a
separate logical change from WP-B03, in a different part of the bot (the voice task, not the connection), with a
question of its own that touches the public API (R-3) and a proof the bot does not have yet (an allocation count).
Folding it in (A) would mix that into a timer package; the same reason as B03-4 B. Choosing B03-6 B makes B cost
no second pin move. Under C the rule of `CLAUDE.md` stays broken in a place where the fix is ready.

### B03-6 — Pin target: `7416705` (WP-L03) or `6132f2e` (WP-L03 and WP-L04)?

**Decided 2026-12-06: B,** `6132f2e`.

**Context.** WP-L04 merged into librumble `main` as `6132f2e` on top of `7416705` while this plan was under review.
Verified (§2.1, §12): `7416705..6132f2e` changes no manifest and no lockfile entry; it is additive (no public item
removed or changed); the functions the bot calls give the same results, byte-identical encoders and decoders equal to
the base by oracle tests and by 1 000 000 differential cases against prost; and the unchanged bot at `6132f2e` gives
the same lockfile effect, `cargo deny` result, clean clippy and **605 passed, 39 ignored**. WP-L04's own real-Murmur
check was not run; the bot's conformance run (§5.4) covers the bot's voice paths through Murmur.

**Options.**

- **A — `7416705`, WP-L03 only.** The plan's scope as reviewed. WP-L04 then needs a second pin move later, with its own
  near move.
- **B — `6132f2e`, both (recommended).** One pin move in the bot and one in near for both librumble packages, with the
  same lockfile effect. The bot's voice calls drop from 2-4 allocations per packet to one without a bot change. Brings
  WP-L04's reimplemented voice paths into the bot in this package. Their proof is librumble's (oracle and
  differential tests); at the bot level it is the unchanged suite and the conformance run of §5.4, which then also
  stands in for WP-L04's missing real-Murmur check as far as the bot's paths go. B03-5 A or B becomes possible
  without another move.

**Recommendation: B.** The project pins merge commits on `main`, and `6132f2e` is librumble's `main`. It costs nothing
more in this package (same lockfile, same results), saves a second move in two repositories, and gives the bot WP-L04's
reduction for free. The reimplemented voice paths are the main added risk. librumble proved them against its base
implementation, and the bot proves them again with its own suite and the Murmur conformance run, which runs anyway.

---

## 11. Choices made without asking (following WP-L03 and established practice)

- **`pin-project-lite` 0.2.17 → 0.2.19 in its own commit** (T1, §3.1): every earlier release is yanked for a soundness
  bug, `deny.toml` denies yanked crates, and near already locks 0.2.19; a patch release of a crate the lockfile already
  holds, not a new dependency. If the owner prefers to hear about every lockfile move first, T1 waits for that answer.
- **Keep `try_addresses` and its outer window, the DNS timeout, the budget per address and "next address after any
  error"** (WP-L03 §7.2 "Kept", ADR-0050 D-9 A, WP-L03 review M-1).
- **Do not pass the bot's handshake deadline to `Connection::establish`** (§3.3): ADR-0050 D-7 as written, and
  truthful `overall` flags.
- **`_` arms keep the library's text** (§3.2, §3.3) instead of inventing a bot text for an unknown error;
  `InvalidServerName` is mapped like the bot's own name check.
- **`Actor::keepalive` becomes `Live::keepalive_tick`** rather than an associated function or an `#[expect]` (§3.4).
- **Corrected wording only for m-8 of WP-L03** (§3.6), behaviour unchanged (ADR-0050 Consequences: "its budget
  documentation wording is corrected in its next WP").
- **The runtime requirement is documented, not checked** (§3.8): tokio has no public query of a handle's drivers.
- **A register in this repository.** librumble-bot's decisions live here (`CLAUDE.md`, "Plans and decisions about this
  library live in this repository"), so its open items do too: T0 creates `docs/FOLLOW-UPS.md` with the columns and
  status legend of near's register. Items that concern near also get a row in near's register (the one register of
  near's open items, `near:docs/process/WORKFLOW.md:116-123`), with status *upstream*, as U6 had. Alternative: near's
  register only, as for WP-B01 and WP-B02 before the documents moved (DOC-04). The owner did not object (2026-12-06).
- **The counting allocator's test-only `unsafe`** (§3.10), justified in writing, rather than a dev-dependency.
- **Follow-ups**: the rows T0 opens in the bot's register (`docs/FOLLOW-UPS.md`), near rows marked:
  - F-B03-2 (*open*): the actor's `select!` is unbiased, so a pong and the fifth keep-alive tick ready in the same
    poll can be handled in either order (§3.4). The window is one poll at the 25th second of silence; a dedicated look
    at the actor loop's arm order, if ever wanted, is its own package.
  - F-B03-4 (*upstream*; also a row in near's register, status *upstream*): the librumble work package for a
    configurable closed set of TLS key-exchange groups (and provider), with `default-features = false` on `rustls` and
    `tokio-rustls`, done by the rumble session with the owner's go (B03-4 A); then the bot's additive API and near's
    configuration value.
  - F-B03-7 (*owner*, to be asked when a consumer of raw receive needs it): residual R-3, the `Bytes` each delivered
    raw packet owns (§3.10). Zero needs a public API change (a pooled buffer returned by the consumer, or a
    `recv_into`); block carving keeps the API but trades memory retention. No consumer in near.
  - Not opened, because of the owner's answers: F-B03-1 (a second pin move for WP-L04; B03-6 B), F-B03-3 (the panic
    sites left by B03-1 A; C was chosen), F-B03-5 (no stage in the logs; B03-3 B), F-B03-6 (a separate voice package;
    B03-5 A).

---

## 12. Verification done while planning

On scratch copies outside the repositories (own `CARGO_TARGET_DIR`, `CARGO_BUILD_JOBS=2`, deleted afterwards; nothing
committed or pushed).

Revision 1, 2026-12-05:

| Step | Result |
| --- | --- |
| `cargo deny check` on the bot's lockfile of `a299bd6` (and after T2's update alone) | **fails**: `error[yanked]` for `pin-project-lite` 0.2.17 (§3.1) |
| `cargo update -p mumble-client` after the rev edit (T2) | the lockfile changes listed in §3.1, nothing else |
| `cargo update -p pin-project-lite` (T1), then `cargo deny check` | 0.2.17 → 0.2.19; `advisories ok, bans ok, licenses ok, sources ok` |
| Prototype of §3.2-§3.4 (`dial`, `establish_with`, `Live::keepalive_tick`, `Timeouts::to_link`): 3 files, +92 −91 | `cargo clippy -p mumble-bot --all-targets -- -D warnings` clean (no `unused_self`: the tick handler is a method of `Live`); `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` clean |
| `cargo test -p mumble-bot` on the prototype | **604 passed, 39 ignored** (conformance), 0 failed: the 605 of `main` minus the removed `handshake_bound_is_…` |
| `from_link(NoAddress)` (an arm `connect_address` never takes) | `Tcp` with the text "cannot connect to the server: the host name resolved to no address"; the library error is `Send + Sync`, so `io::Error::other` takes it |
| `establish` with `ping_interval = Duration::MAX` on the prototype | **panics**: "overflow when adding duration to instant" (`tokio:time/instant.rs:161`), §2.4, B03-1 |
| A draft of the missed-tick test (advance 22 s in one step, then 5 s) | passes on the prototype; review m-1 showed it cannot tell `Delay` from `Skip`, hence the 4.9 s/0.1 s split of §5.2 |
| near at `6bb79e4` with the bot prototype patched in (`[patch]` to the scratch path), `cargo update -p mumble-bot -p mumble-bot-fake` | the lockfile changes listed in §6.1, nothing else |
| `cargo check -p near-mumble --all-targets`, `cargo test -p near-mumble` (`NEAR_TEST_REDIS=skip`) on that copy | pass with no change to near: 226 passed, 2 ignored |

Revision 2, 2026-12-06 (one compile: the bot unchanged against `6132f2e`):

| Step | Result |
| --- | --- |
| `cargo tree -e features -i rustls --offline` on a scratch clone of the bot at `a299bd6` | `rustls feature "default"` (with `prefer-post-quantum` and `logging`) is enabled by `mumble-client`; `lib:Cargo.toml:15` has no `default-features = false` (review M-4 confirmed) |
| tokio 1.54.1 sources | `timeout` uses a far-future deadline on overflow (`time/timeout.rs:94`); `Timeout::poll` polls the inner future first (`:211-219`); deadlines round up to the millisecond (`runtime/time/source.rs:17-20`); `safe_delay` (`time/mod.rs:87-91`) and its uses (`time/sleep.rs:124`, `time/interval.rs:136, 583`); `Instant + Duration` panics (`time/instant.rs:158-161`) |
| The bot at `a299bd6` | the five sites of §2.4; `reset_after` only compared; the reconnect delay at most `max_delay` (`backoff.rs:70-90`); the join error and the `Bot::connect` path (`actor/mod.rs:262-267, 409-420`); no actor test uses a non-default `max_in_flight_pings` (review M-5 confirmed) |
| A listen queue of 0 on the planning machine's Linux kernel (`tcp_abort_on_overflow` 0, `tcp_syncookies` 1), one connection queued and held, then a further connect with a 0.5 s timeout | the further connect times out, 3 runs out of 3 (basis of `dial_does_not_mark_when_the_tcp_connect_never_completes`) |
| librumble fetched (`git fetch origin main`, checkout untouched): `origin/main` = `6132f2e` | `7416705..6132f2e` is WP-L04 (16 commits); no `Cargo.toml`/`Cargo.lock` change; no removed or changed `pub` item in `mumble-client/src` (§2.1); `porting/WP-L04.md` and ADR-0051 read (consumer checks, residuals, D-3, D-5) |
| Scratch clone of the bot at `a299bd6`, rev → `6132f2e`, `cargo update -p mumble-client` | the same lockfile changes as for `7416705` (§3.1), nothing else |
| `cargo deny check` on it, then `cargo update -p pin-project-lite` and `cargo deny check` | fails on the yanked `pin-project-lite` 0.2.17 only; after the update `advisories ok, bans ok, licenses ok, sources ok` |
| `cargo clippy -p mumble-bot --all-targets -- -D warnings`, `cargo test -p mumble-bot` on it (own `CARGO_TARGET_DIR`, `CARGO_BUILD_JOBS=2`), bot code unchanged | clippy clean; **605 passed, 39 ignored**, 0 failed |
| `pin-project-lite` 0.2.19 and `bytes` 1.12.2 CHANGELOGs (cargo registry) | the yank reason quoted in §3.1; the 1.12.2 fixes named in §6.3 |
| librumble `7416705` | `MAX_WINDOW` private (`connect.rs:51`); the `ConnectError` and `EstablishError` texts (`connect.rs:237-241`, `connection.rs:163-174`); ADR-0050 D-7 and D-10 texts |

Revision 3, 2026-12-06 (a scratch clone at `a299bd6`, rev → `6132f2e`, `pin-project-lite` 0.2.19; own
`CARGO_TARGET_DIR`, `CARGO_BUILD_JOBS=2`; deleted afterwards):

| Step | Result |
| --- | --- |
| Prototype of T5b (§3.10): `datagram_out` with `encode_audio_frame_into`/`encode_ping_into`, `decode_packet_raw_ref`, `decode_tunnel_packet_raw_ref`, `RawSink::deliver_ref` with the shared `deliver_audio`, `deliver` test-only; `src/test_alloc.rs` with `#![expect(unsafe_code, reason = ..)]` and `// SAFETY:` comments | production diff +51 −13 in 2 files; `cargo clippy -p mumble-bot --all-targets -- -D warnings` clean (the `expect` is fulfilled, `undocumented_unsafe_blocks` satisfied) |
| `cargo test -p mumble-bot` on it | **609 passed, 39 ignored**, 0 failed: the 605 plus four allocation tests |
| The four allocation tests | send path 0; receive path (receive off) 0; raw receive, unknown sender 0; raw receive, known sender exactly 100 for 100 audio packets (R-3) |
| Mutant: `ping_tick` through the owned `encode_ping` | `the_udp_send_path_allocates_nothing` fails, 50 against 0 |
| Mutant: `deliver_ref` copies the payload before the sender check | `raw_receive_from_an_unknown_sender_allocates_nothing` fails, 50 against 0 |
| Mutant: `datagram` through the owned `decode_packet_raw` | `the_udp_receive_path_allocates_nothing` and the unknown-sender test fail, 50 against 0 each |
| Whose defect, for B03-1 (§2.4) | the five sites are in the bot's `connect.rs`, `budget.rs`, `actor/live.rs`, `actor/mod.rs`; librumble limits or saturates every duration it takes |

Not run: the Murmur conformance suite (owner or reviewer, §5.4), near's `near` suite (T9 runs it), `cargo deny` on near
(T9), the mutants of §5.2 other than the three above (each task runs its own), the tunnel allocation test (specified
only).

---

## 13. Response to the review (`WP-B03-librumble-l03-alignment.review.md`, `2988421`)

Each claim was checked against the sources before it was accepted (§12, revision 2).

| Finding | Answer | Evidence | Where in revision 2 |
| --- | --- | --- | --- |
| **M-1** — the budget window panics too; B is not complete | **Accepted.** `oldest + self.window` at `bot:src/budget.rs:169`; `ConnectionBudget::new` validates nothing (`:78-86`); the reservation runs in the connect task (`bot:src/actor/mod.rs:318`), whose panic becomes "the connection task failed" (`:262-267`) and a retry. B as written left it, so it was not complete | read at `a299bd6` | §2.4 site 2; §3.7; B03-1 (all options state it; B and B' need a local fix for it); test `a_budget_window_beyond_the_clock_does_not_panic` |
| **M-2** — the premise of B03-1 is partly wrong | **Accepted, all five points.** (1) `connect` never panics (`tokio:time/timeout.rs:94`); (2) `reset_after` is only compared (`bot:src/backoff.rs:52`, `bot:src/actor/live.rs:486`); (3) the handshake panic is in the connect task: under `Bot::spawn` an endless loop of real connections, under `Bot::connect` an error to the caller (`bot:src/actor/mod.rs:409-420`); the actor itself panics only at sites 3-5; (4) librumble's `MAX_WINDOW` is private (`lib:src/connect.rs:51`); (5) the handshake product can exceed a per-field ceiling. Options restated as A, B, B', C; the `ReconnectPolicy::validate` check order is stated under B. Recommendation changed to C, which avoids the refusals of point 1 and 2, needs no exported constant (point 4, the reason recorded in §3.7 and T0) and keeps the one instant of point 5 (both sides limit to 30 years) | §12 rev. 2 | §2.4; §3.7; B03-1 |
| **M-3** — B03-3 overstates the cost of naming the stage | **Accepted.** Deadlines round up to the millisecond, the inner future is polled first, so the inner, staged error almost always comes back; the outer wins only across a millisecond boundary. B no longer needs the deadline trick; B-strict and C described as the review proposes, with the precision that B-strict's 1 ms is not a guarantee under preemption. Recommendation changed from A to B | `tokio:runtime/time/source.rs:17-20`, `tokio:time/timeout.rs:211-219` | §3.2 "Two windows"; B03-3 |
| **M-4** — the key-exchange choice is not where §7 said | **Accepted.** `cargo tree -e features -i rustls` confirms `prefer-post-quantum` through `mumble-client`'s default features. The bot's and near's lines are redundant; the preference is a build-wide compile-time switch. §7 corrected; decision B03-4 added (recommended: a librumble package, owned there); the follow-up is registered in both registers. WP-B03 does not change librumble | §12 rev. 2; `rustls:src/crypto/aws_lc_rs/mod.rs:254-262` | §2.5; §7; B03-4; F-B03-4; §6.1 |
| **M-5** — the keep-alive settings are not tested in the actor | **Accepted.** No actor test uses a non-default `max_in_flight_pings`. The two tests proposed are added to T5, with the mutants they kill | grep of `crates/mumble-bot/{src,tests}` | §3.4; §4 row 4; §5.2; T5 |
| **m-1** — the missed-tick test cannot tell `Delay` from `Skip` | **Accepted.** 4.9 s then 0.1 s; `Skip` and `Burst` named as mutants. Renamed `missed_keepalive_ticks_are_delayed` (it proves more than "not burst") | `tokio:time/interval.rs:330-356` | §5.2; T5 |
| **m-2** — the mark test cannot kill the mark-at-reservation mutant | **Accepted.** A second test with a full accept queue (`listen(0)` plus one held connection), Linux-only, checked on the planning machine; it fails loudly when the kernel does not drop the SYN | §12 rev. 2 | §3.2 "Hook timing"; §5.2; §9; T3 |
| **m-3** — the shared deadline is not tested | **Accepted.** The test holds the handshake 10 s and asserts exactly 25 s from the call; it kills the fresh-deadline mutant (35 s) | `bot:src/connect.rs:518-520` (`settle` is 10 ms), `:815-840` | §5.1; §5.2; T4 |
| **m-4** — passing the deadline departs from ADR-0050 D-7 | **Accepted, first alternative.** The deadline is taken before the call and not passed; D-7 holds as written, `overall` stays truthful, and the paused-clock tests see the same instant | `lib:src/connection.rs:169-171, 484-489` | §1 non-goals; §3.3; §11 |
| **m-5** — the `_` arms | **Partly accepted.** `InvalidServerName` is mapped explicitly to `Tls(InvalidInput)`, as the bot's own check does, and tested. **Rebutted** for the double prefix: the known variants already avoid it (`Handshake(Message(e))` uses `e`'s text; `HandshakeError` is exhaustive, `lib:src/handshake.rs:209-215`, so both inner variants are matched), and the `_` arm of `from_establish` receives only a variant librumble has not written yet. Its text is unknown, so no prefix can be stripped reliably, and the library's whole text is the only information there is. A doubled stage name in a text that appears only after a librumble change is cosmetic, and the next pin move reviews that variant anyway (§9) | `lib:src/connection.rs:147-174` | §3.2; §3.3; §3.5; §5.2 |
| **m-6** — stale documents | **Accepted** for near ADR-0023 `:110` and `:117` (T10) and bot ADR-0014 D23 (T0 amendment). **Not changed:** `near:docs/analysis/mumble-bot-layer.md:93`, an analysis of the librumble commit named in its sources table; the ADRs carry the later facts | read at `6bb79e4` and `a299bd6` | §6.1; T0; T10 |
| **m-7** — near's gates are too narrow | **Accepted.** T9 runs `scripts/full-test.sh --db` over every crate before the pull request, as `WORKFLOW.md` requires, and because `bytes` 1.12.2 changes I/O-path behaviour for every crate | `near:docs/process/WORKFLOW.md:96-101`; `bytes` CHANGELOG | §6.3; T9 |
| **m-8** — no recording task, no owner's go, no register | **Accepted.** The owner's go is quoted in the header; T0 records B03-1 to B03-6, D23 and the D-7 scope as an ADR-0014 amendment and creates the bot's register; near's register gets the rows that concern near (B03-4's follow-up) | ADR-0050 D-10; `near:docs/process/WORKFLOW.md:116-123` | header; §11; T0; T8; T10 |
| **m-9** — §3.8 overstates the runtime check | **Accepted.** Reworded; T7 documents the requirement (time and I/O drivers). Checking it is not possible: tokio has no public query of a handle's drivers | `bot:src/bot.rs:147` | §3.8; T7 |
| **m-10** — citation drift | **Accepted.** `bot:src/config.rs:497-519` (497-507 and 509-519), `bot:src/connect.rs:804-812`, `near:crates/near-mumble/src/config.rs:49-79` | read at the pinned commits | §2.3; §2.4; §2.5; §4 |
| **m-11** — the yank reason | **Accepted.** Quoted from the CHANGELOG in §3.1 and required in T1's body | `pin-project-lite` CHANGELOG, 0.2.17-0.2.19 | §3.1; §11; T1 |

Nothing in "Checked and sound" needed an answer.

### 13.1 Input during the revision: librumble WP-L04 merged (`6132f2e`)

The claims passed on with that news were checked independently before use (§2.1, §12):

| Claim | Checked | Result |
| --- | --- | --- |
| WP-L04 is merged on librumble `main` as `6132f2e` (Mello-Bot/librumble#4), on top of `7416705` | `git fetch origin main`; `git log 7416705..origin/main` | confirmed: `origin/main` = `6132f2ea06733456066b8ff39e8aeac30ff2b6c2`, 16 commits above `7416705` |
| No `Cargo.toml` or `Cargo.lock` change between them | `git diff --stat` over the manifests and the lockfile | confirmed: empty |
| Additive only; the voice functions keep their signatures, one allocation instead of 3-5 | `git diff 7416705 6132f2e -- crates/mumble-client/src`, `porting/WP-L04.md` | confirmed: no `pub` item removed or changed; owned versions reimplemented with one allocation each (2-4 at the base, per WP-L04's table, for the functions the bot calls) |
| librumble-bot `main` builds and tests unchanged against it (605 passed, 39 ignored) | scratch copy at `a299bd6` with the rev moved | confirmed: clippy clean, 605 passed, 39 ignored; same lockfile effect and `cargo deny` result as `7416705` |
| The optional bot alignment is described in `porting/WP-L04.md` "Follow-ups" (2 files, +58 −13) | read | confirmed; "Consumer checks" (b) describes the prototype |

Consequences: decision B03-6 (pin target, decided B, `6132f2e`) and decision B03-5 (adopting the `_into`/`_raw_ref`
functions, decided A with the split of §3.10), §2.1, §3.1, §7 (voice row), T2, T5b, F-B03-7.

---

## 14. As built (2026-12-06)

T0 to T8 are done on `claude/b03-librumble-l03`; the work log `docs/WP-B03.md` has each task with its commit, its tests,
the mutants killed and the deviations (none of them changes behaviour, the public API or a decision). The bot's suite
is 625 passed, 39 ignored (605 on `main`; the code review's two fixes are in the work log), `mumble-bot-fake` 186. The register `docs/FOLLOW-UPS.md` holds F-B03-2,
F-B03-4 and F-B03-7 as planned; no row is opened or closed beyond them. T9 to T11 (near) and the Murmur conformance run
(section 5.4) remain.
