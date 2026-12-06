# WP-B03 — adversarial review

**Plan reviewed:** `docs/plans/WP-B03-librumble-l03-alignment.md`, revision 1, commit `47c34ae` (branch
`claude/b03-librumble-l03`).
**Sources read:** librumble-bot at `47c34ae` (`crates/mumble-bot/src/{connect,config,budget,backoff,bot}.rs`,
`src/actor/{mod,live}.rs`, `tests/{lifecycle,connect_loopback,voice_udp}.rs`, `README.md`, `deny.toml`, ADR-0014);
librumble `origin/main` `7416705` read with `git show` (`crates/mumble-client/src/{connect,connect/dial,connection,ping,
handshake,tls,message,tcp,lib}.rs`, `Cargo.toml`, `porting/plans/WP-L03-connection-timeouts.md` and its review,
`porting/WP-L03.md`, `porting/decisions/ADR-0050-connection-timeouts.md`); near `main` `6bb79e4` (`Cargo.toml`,
`Cargo.lock`, `scripts/check.sh`, `deny.toml`, `crates/near-mumble/src/{config,lib,convert,pump}.rs`,
`crates/near/tests/process.rs`, `docs/FOLLOW-UPS.md`, ADR-0011, ADR-0013, ADR-0023, `docs/process/{WORKFLOW,LESSONS,BUILD}.md`,
`docs/analysis/mumble-bot-layer.md`); tokio 1.54.1, rustls 0.23.46, bytes 1.12.2 and pin-project-lite 0.2.19 from the
cargo registry.
**Reproduced on a scratch clone** (own directory, nothing built, deleted afterwards): the rev edit and
`cargo update -p mumble-client`, `cargo deny check` before and after `cargo update -p pin-project-lite`.

Citation conventions as in the plan: `bot:` is `crates/mumble-bot/`, `lib:` is librumble's `crates/mumble-client/` at
`7416705`, `near:` is near at `6bb79e4`.

**Verdict:** no blocker. Five major findings: two change owner decision B03-1 (its premise and its completeness), one
changes B03-3 (the options are not described fairly), one corrects the crypto-agility section, one is a test that the
behaviour table claims but does not have. Eleven minor findings.

---

## Major

### M-1 — B03-1 B is not complete: `ConnectionBudget::new` with a long window panics too

**Claim (§2.4, §3.7, §10 B03-1):** the panic sites are `connect.rs:393`, `live.rs:123, 333, 474` and `actor/mod.rs:459`;
option B "is the formally complete fix" by refusing long durations of `Timeouts` and `ReconnectPolicy` in
`BotConfig::validate`.

**Evidence:** `bot:src/budget.rs:169` computes `oldest + self.window` with `+`. The window comes from the public
constructor `ConnectionBudget::new(max_attempts, window: Duration)` (`bot:src/budget.rs:79-86`), which validates
nothing, and the budget reaches the bot through `BotConfig::with_connection_budget`, which `validate` does not look at.
`try_reserve` runs in `reserve_address`, inside the connect task the actor spawns (`bot:src/actor/mod.rs:318`).

**Failure scenario:** an application wants "at most 8 attempts, ever" against a server with a strict ban policy and
writes `ConnectionBudget::new(8, Duration::MAX)`. The ninth reservation computes `oldest + Duration::MAX` and panics
("overflow when adding duration to instant"). The actor turns the panic into
`ConnectError::Handshake("the connection task failed")` (`bot:src/actor/mod.rs:262-267`) and retries with backoff,
forever, each attempt panicking again. Under option B as written this still happens, so B is not the "formally
complete" fix it is presented as (WORKFLOW standing rule: a hole in the stated conditions is a finding).

**Resolution:** add the site to §2.4 and to B03-1. The natural fix is local and needs no validation:
`attempts.dated.front().and_then(|&oldest| oldest.checked_add(self.window))`, where `None` falls into the existing
`Err(None)` branch (wait for a change only). Add a unit test in `budget` (`new(1, Duration::MAX)`, two reservations,
the second waits without panicking; fails before at `a299bd6`). Then state the B03-1 options over all five sites.

### M-2 — B03-1's premise is partly wrong, so the owner would decide on inaccurate facts

**Claims (§2.4, §10 B03-1 B):** "`validate` refuses values it accepted (all of which panic at `a299bd6`)"; the panic
"panics the actor task at the first connection"; the ceiling is "equal to librumble's documented ceiling".

**Evidence:**
1. `timeouts.connect` never panics at `a299bd6`: it is used only by `tokio::time::timeout` (`bot:src/connect.rs:211,
   281`), which falls back to a far-future sleep when `Instant::now().checked_add(duration)` is `None`
   (tokio 1.54.1 `src/time/timeout.rs:94`). The plan says so itself in §2.4 ("The connect window is not affected").
2. `reconnect.reset_after` never reaches an `Instant`: it is only compared (`bot:src/backoff.rs:52`,
   `bot:src/actor/live.rs:486`). `Duration::MAX` there means "never reset the backoff", a legitimate setting.
3. The handshake deadline (`connect.rs:393`) is computed in the spawned connect task, not in the actor: the panic
   becomes a failed attempt and a retry (`bot:src/actor/mod.rs:262-267`), after the TCP and TLS steps have completed.
   So the observable failure is an endless loop of real connections (each one counted by Murmur and by the budget),
   each ending in a panic message, not a dead actor. The actor itself panics only at `live.rs:333, 474` (shutdown) and
   `mod.rs:459` (reconnect wait).
4. librumble's ceiling `MAX_WINDOW` is private (`lib:src/connect.rs:51`, `const`, not `pub`). The bot would copy the
   literal `86_400 * 365 * 30`, a second definition of the same number that can drift.
5. Even with every field at or below the ceiling, `handshake_bound = ping_interval × (max_in_flight_pings + 1)` can be
   up to `MAX_DURATION × 2³²`; librumble clamps its own bound to 30 years (`lib:src/connect.rs:130`) while the bot's
   deadline does not, so the "one instant" of §3.3 no longer holds there. No panic on the supported targets (the sum
   fits `Instant`), but the plan's invariant has an unstated exception.

**Failure scenario:** the owner accepts B believing every refused value was a crash. A user who set
`reset_after = Duration::MAX` (never reset) or `connect = Duration::MAX` (no per-address limit) gets
`InvalidTimeout` at the next upgrade, a behaviour change with no crash behind it, in a `fix` commit.

**Resolution:** restate B03-1 with the facts above, and offer the options fairly:
- B as written (refuse every duration over one ceiling: uniform, but refuses two harmless "never" values);
- B' (refuse only the durations that feed an instant: `ping_interval`, `shutdown_drain`, `initial_delay`, `max_delay`,
  plus the budget window of M-1, and the handshake product, with the reason on each);
- C (saturate at each site) as before.
Ask librumble to export its ceiling (or record why the bot keeps its own constant). If B or B' is chosen, the
`ConfigError::InvalidTimeout` doc change and the order of checks in `ReconnectPolicy::validate` (a too-long
`initial_delay` is reported as `reconnect.max_delay` today because `max_delay < initial_delay` is checked first,
`bot:src/config.rs:509-519`) must be stated, and the test `durations_beyond_the_clock_are_refused` must set the other
field consistently for each case.

### M-3 — B03-3: the options overstate the cost of naming the stage

**Claim (§3.2, §10 B03-3):** "With the outer per-address window kept, the library's stage is not reliably the error
that comes back"; option B "would pass the outer deadline as librumble's overall deadline, which then reports every
timeout as `overall: true`"; option C "needs the outer window removed or aligned … which rewrites the address-loop
tests".

**Evidence:** the outer `timeout` is created when `try_addresses` builds it, the inner one a few microseconds later
when `dial` is first polled (`lib:src/connect/dial.rs:106`). tokio rounds every deadline up to the next millisecond
tick (`src/runtime/time/source.rs:17-20`), so both timers almost always fire in the same driver turn, and
`Timeout::poll` polls the wrapped future before its own delay (`src/time/timeout.rs:211-219`): the inner
`ConnectError::TimedOut { stage, .. }` comes back. Only when the two deadlines straddle a millisecond boundary (a gap of
microseconds in one millisecond) does the outer one win. WP-L03's review M-1, which the plan follows for keeping the
outer window, says the same: "the inner one fires first and the stage is exact"
(`porting/plans/WP-L03-connection-timeouts.review.md`, M-1 resolution).

**Failure scenario:** the owner rejects B because it is described as needing a misleading `overall: true` trick, when
a zero-cost variant exists. Or the owner rejects C as a test rewrite when it is not one.

**Resolution:** rewrite B03-3's options:
- B: `dial` logs the library error (with its stage) before mapping it; no deadline needed; the rare outer-timer case
  logs "timed out" without a stage. Or B-strict: production passes `per_address + 1 ms` as the outer window (the test
  seam `try_addresses(…, per_address, …)` is unchanged, the six address-loop tests are untouched), so the inner,
  staged timer always wins.
- C: the same construction, plus the public error change; the address-loop tests do not need rewriting.
Keep A as the recommendation if the owner wants, but on a fair comparison.

### M-4 — Crypto-agility section: the TLS key-exchange choice is not where the plan says, and is not replaceable by one line

**Claim (§7, row "TLS key exchange"):** chosen by "the `prefer-post-quantum` feature in the bot's workspace `rustls`
entry (`Cargo.toml:15`) and in near's"; "removing or replacing the group is one feature line".

**Evidence:** librumble's `mumble-client` depends on `rustls = { version = "0.23.46", optional = true }` and
`tokio-rustls = { …, optional = true }` **with default features** (`lib:Cargo.toml`, unchanged by WP-L03). rustls
0.23.46's default features are `aws_lc_rs, logging, prefer-post-quantum, std, tls12`. `cargo tree -e features -i
rustls` on the bot shows `prefer-post-quantum` enabled through `rustls feature "default"` from `mumble-client`. The
bot's `default-features = false` is therefore ineffective, and its explicit feature (`dbd1b79`/`11d206f`, whose own
message says the default already includes it) changes nothing. Removing the bot's line, or near's, leaves the
preference on; the choice is spread over three manifests and is compile-time only. near's standing rule
(`WORKFLOW.md`, crypto-agility 1 and "agility is … configured on the server") asks for one place and a configured
closed set; the TLS provider and versions are likewise fixed in `lib:src/tls.rs:72-79`.

**Failure scenario:** a future decision to drop or replace the hybrid group (an ML-KEM issue, a FIPS profile) edits
the bot's and near's feature lines as §7 says, ships, and nothing changes on the wire.

**Resolution:** correct the row: the group preference comes from rustls's default features enabled by librumble's
manifest (and redundantly by the bot and near). WP-B03 does not make it worse, so it is not a blocker here, but the
plan must state the cost of a real replacement and register a follow-up for the owner: librumble sets
`default-features = false` on `rustls`/`tokio-rustls` with the features it needs, and the key-exchange groups (and
provider) become a parameter of `config_builder` chosen from a closed set, so the bot and near can configure them.

### M-5 — The keep-alive settings are not tested where they are used

**Claim (§4 row 4):** `max_in_flight_pings = 0` (never dead, still pings) is unchanged, "proved by" the new
`link_timeouts_follow_the_bot_settings` and librumble's tests.

**Evidence:** that test checks `Timeouts::to_link()` only. After T5, `Live::start` builds `KeepAlive::new(&…)`; no
test of the actor uses a non-default `max_in_flight_pings` (grep over `crates/mumble-bot/{src,tests}`: only
`config.rs` and `connect.rs`, which T4 removes), and only `tests/voice_udp.rs:103-107` changes `ping_interval`, for
voice. At `a299bd6` the actor read `self.config.timeouts.max_in_flight_pings` at every tick; after T5 it is captured
once inside `KeepAlive`.

**Mutants no listed test kills:** `KeepAlive::new(&link::Timeouts::default().with_ping_interval(p))` (drops
`max_in_flight_pings`); `KeepAlive::new(&config.timeouts.to_link().with_max_in_flight_pings(4))`. With either, a bot
configured with the check disabled is torn down after 25 s of silence (for example a server paused for maintenance),
against the documented `0 disables the check` (`bot:src/config.rs:231`).

**Resolution:** add two tests to `tests/lifecycle.rs` on the paused clock, in T5:
`a_disabled_liveness_check_never_disconnects` (`max_in_flight_pings = 0`, `stall_pings`, 60 s: still connected and
still pinging every interval) and `a_custom_in_flight_limit_ends_the_connection_at_its_tick` (`max_in_flight_pings =
2`, `ping_interval = 2 s`: `LivenessTimeout` after exactly 6 s, two pings). Point row 4 at them.

---

## Minor

### m-1 — `missed_keepalive_ticks_are_delayed_not_burst` does not tell `Delay` from `Skip`

§5.2 asserts "after `advance(22 s)` … exactly one keep-alive ping more … the next ping 5 s later". With
`MissedTickBehavior::Skip` the late tick also fires once, and the next one comes at 25 s, 3 s later
(tokio `src/time/interval.rs:335-356`); a single `advance(5 s)` then sees one ping under both behaviours. ADR-0050 D-4
chose `Delay`. **Resolution:** after the late ping, advance 4.9 s and assert no ping, then 0.1 s and assert one; name
`Skip` and `Burst` in the T5 mutation check.

### m-2 — `dial_marks_the_slot_when_tcp_completes` cannot kill the unsafe mutant

The test asserts that the mark was set before the timeout. A mutant that marks before the connect (at reservation,
the direction the budget doc forbids because a lost SYN delays Murmur's count, `bot:src/budget.rs:9-13`) passes it: on
loopback the TCP connect completes within microseconds. Only a TCP step that never completes tells the two apart
(the slot must then be unmarked and dated at drop). **Resolution:** add a case where the TCP connect does not complete
within the window (for example a listener whose accept queue is full, so the SYN is dropped, if it proves stable on
the CI kernel), asserting `connected_at()` is `None`; or record that this mutant is covered only by review.

### m-3 — The shared deadline of the handshake and the `ServerConfig` wait is not tested

§3.3 passes the bot's deadline to `Connection::establish` so that both waits share one instant. A mutant that gives
the `ServerConfig` loop a fresh `Instant::now() + bound` survives `a_server_without_server_config_is_accepted_at_the_bound`,
which measures from the `ServerSync` push and asserts only `<= 25 s` (`bot:src/connect.rs:815-840`). **Resolution:**
measure from the call of `establish` in that test and assert that it returns at exactly 25 s (paused clock).

### m-4 — Passing `Timeouts::deadline` to `establish` departs from ADR-0050 D-7's text and mislabels the library error

ADR-0050 D-7 (accepted) says "the bot leaves it unset". The plan sets it for the handshake (§1 non-goals, §11). It is
behaviourally harmless, but because the bot's deadline is always the earlier instant, every handshake timeout of the
library carries `overall: true` ("the overall deadline passed", `lib:src/connection.rs:169-171`), which becomes visible
as soon as anyone logs the library error (B03-3 B). **Resolution:** either do not pass it (take
`deadline = Instant::now() + bound` before the call and use it for the `ServerConfig` loop; the library's own bound
ends microseconds later, and the loop then returns at once) or keep it and record in the ADR-0014 amendment of T7 that
D-7's "unset" covers the connect stages only, with the `overall` caveat.

### m-5 — The `_` arms: a double prefix and a mapping that differs from WP-L03 §7.2

`from_establish`'s `_` arm uses `other.to_string()`, which starts with "Mumble handshake …"
(`lib:src/connection.rs:163-174`), so the bot shows "the Mumble handshake failed: Mumble handshake failed: …" — the
double prefix the plan avoids for the known arm. `from_link`'s `_` arm maps every other variant to `Tcp`, while
WP-L03 §7.2 maps `InvalidServerName` to `Tls(InvalidInput)` "as today" (the bot's own name check,
`bot:src/connect.rs:209-210`). Neither arm is reachable today, so the cost is only consistency. **Resolution:** strip
the stage prefix by matching `EstablishError::Handshake(e)` first and using `e`'s text, and map
`link::ConnectError::InvalidServerName(_)` explicitly to `Tls(InvalidInput)`, keeping `_ → Tcp` only for truly unknown
variants; or say why not.

### m-6 — Documents left stale by T7 and T10

- near `docs/decisions/0023-mumble.md:110` ("A second `protox` and `logos` compile at build time", Negative) and `:117`
  ("librumble's move to `protox` 0.10.0", To revisit) become false after T9; §6.1 names only `:90`.
- librumble-bot ADR-0014 D23 (`docs/decisions/ADR-0014-librumble-bot.md:44-50`) describes the time rules as the bot's;
  after T3-T5 they are librumble's (ADR-0050). T7's amendment covers D25 only.
- near `docs/analysis/mumble-bot-layer.md:93` says librumble's `ping` module has "No driver"; it is an analysis
  snapshot, so at most a dated note.

**Resolution:** add the two ADR-0023 lines to T10 and a D23 amendment to T7 (and decide on the analysis note).

### m-7 — near's gates are narrower than the pull-request rule and than the lockfile change

§6.3 runs `scripts/full-test.sh --db near-mumble near`. The lockfile change moves `bytes` 1.12.1 → 1.12.2 for every
crate of near, and 1.12.2 changes I/O-path behaviour (`Chain::chunks_vectored` buffer order, `Bytes` truncation,
`try_get_int` sign extension, `bytes` `CHANGELOG.md`), which hyper, tonic and axum use in near-api, near-mps and near.
`WORKFLOW.md` ("Pull requests and merges") requires the full run of every crate before the pull request anyway.
**Resolution:** state in §6.3 that T9's pull request runs `scripts/full-test.sh --db` over every crate, and why.

### m-8 — Owner decisions and follow-ups have no recording task

- WORKFLOW §3: "Accepted decisions become ADRs … and are linked from the plan." No task records B03-1/2/3 (and the
  scope note of m-4) as an ADR-0014 amendment.
- ADR-0050 D-10 and `porting/WP-L03.md` say the bot aligns "only when the owner says so"; the plan does not cite that
  instruction.
- F-B03-1/2/3 are kept only in `docs/WP-B03.md`; librumble-bot has no register, and near's `docs/FOLLOW-UPS.md` is
  "the one register" (WORKFLOW "Records"). The follow-up of M-4 concerns near's crypto-agility. **Resolution:** add the
  ADR amendment to T7 or T8, cite the owner's go-ahead, and decide where the bot's open items are registered (near's
  register, with rows for F-B03-2 and the M-4 follow-up at least).

### m-9 — §3.8 overstates the runtime check

"The new timed items need the time and I/O drivers, which the bot's runtime has (`Bot::spawn` refuses to run outside a
runtime, `ConfigError::NoRuntime`)". `NoRuntime` checks only `Handle::try_current()` (`bot:src/bot.rs:147`); a runtime
built without `enable_time()`/`enable_io()` passes it and panics at the first timer. This predates WP-B03 (the bot
already uses timers). **Resolution:** reword (the bot requires a runtime with time and I/O enabled, as documented) or
register a follow-up.

### m-10 — Citation drift

`bot:src/config.rs:497-517` (`validate` of `Timeouts` and `ReconnectPolicy`) is `:497-519`;
`a_silent_server_hits_the_handshake_bound` is `bot:src/connect.rs:804-812`, not `:803-812`;
`near:crates/near-mumble/src/config.rs:47-78` (`bot_config`) starts at `:49`. The rest of the `lib:`, `bot:` and
`near:` citations checked (see "Checked and sound") are right.

### m-11 — T1's commit body should carry the reason for the yank

`pin-project-lite` 0.2.17 and 0.2.18 were yanked for a soundness bug (a parsing hole that accepted code violating the
drop guarantee, fixed in 0.2.19; `pin-project-lite` `CHANGELOG.md`, "0.2.19"). That is a stronger reason for T1 than
"`cargo deny` fails", and it is the evidence the owner needs if T1 waits for an answer (§11). **Resolution:** quote it
in the plan and in T1's body.

---

## Checked and sound

- **Lockfile of T2.** Reproduced: the rev edit and `cargo update -p mumble-client` update `bytes` 1.12.1 → 1.12.2,
  `protox` 0.9.1 → 0.10.0, `protox-parse` 0.9.0 → 0.10.0, remove `beef`, `lazy_static`, `logos`/`logos-codegen`/
  `logos-derive` 0.15.1, `rustc_version`, `semver`, and move the three git crates; nothing is added.
- **`cargo deny check`.** Reproduced: fails on the pin move alone with `error[yanked]` for `pin-project-lite` 0.2.17;
  after `cargo update -p pin-project-lite` (0.2.17 → 0.2.19) `advisories ok, bans ok, licenses ok, sources ok`. The
  index confirms every release up to 0.2.18 is yanked. 0.2.19 has no dependency and `rust-version` 1.37.
- **near's lockfile claims.** `cargo tree -i` on near at `6bb79e4`: `beef`, `logos` 0.15.1 and `protox` 0.9.1 have no
  user outside the `mumble-proto` tree; `lazy_static` (`sharded-slab`, `symphonia*`), `rustc_version` and `semver`
  (`sentry-contexts`) stay. near already locks `pin-project-lite` 0.2.19; near's `deny.toml` has no `skip` entry to
  clean up. `scripts/check.sh:74-75` are the two `protox` pins.
- **Range of the pin move.** `git diff d0e8e59 3f63448` is empty; the only manifest changes are tokio `time`, `rustls`
  → `tokio/net`, `bytes` 1.12.2 and `protox` 0.10.0; `handshake.rs` changes in its module doc only; `tls.rs` only in
  tests; `git diff d040ac5 a299bd6` in the bot is documentation plus the `rustls` feature line.
- **Library semantics the plan relies on.** `connect_address` opens one connection, never retries, applies one window
  to TCP + TLS, calls the hook once when the TCP step completes (success or failure, `set_nodelay` included), never on
  timeout (`lib:src/connect/dial.rs:21-51, 94-118`); `Connection::establish` uses `min(now + bound, deadline)` and
  clamps (`lib:src/connect.rs:128-138`, `lib:src/connection.rs:477-490`); `handshake_bound` keeps the 0 → 4 rule;
  `KeepAlive::new` clamps the period, uses `Delay` and first ticks one period after creation; `Liveness` counts at the
  tick and resets on any pong (`lib:src/ping.rs:101-186`).
- **Error mapping completeness.** `HandshakeError` is exhaustive (`lib:src/handshake.rs:209-215`), `EstablishError`
  and `link::ConnectError` are `#[non_exhaustive]`, `Tick` is exhaustive (D-11). The library error is `Send + Sync`,
  so `io::Error::other` takes it. The unit tests of §5.2 can build every variant they name without a new
  dev-dependency (`MessageError::Framing(FramingError::Io(..))` avoids `prost`).
- **Cancel-safety.** `KeepAlive::tick` updates the count after its only `.await`, in the same poll that returns
  `Ready`; the `select!` borrows of `live` are disjoint fields of a `Box<Live>`, as with the raw `Interval`.
- **Order of a pong and a tick.** Unbiased `select!` before and after; F-B03-2 is a fair follow-up.
- **Budget interplay.** Reservation before the outer window (`the_attempt_timeout_does_not_include_the_wait_for_the_budget`
  unchanged); the later mark (after `set_nodelay`) is the safe direction against Murmur's count; m-8 of WP-L03 is
  correctly described (Murmur's count follows the client's completion), and the 10 s margin covers it.
- **Public API.** No type, signature, variant or text of `mumble-bot` changes under A of B03-3; `from_link` is
  private, so no librumble type enters the bot's API.
- **near consumer.** `near-mumble` uses default `Timeouts` and `TcpTlsConnector::from_config`; `LivenessTimeout` →
  `Reason::Timeout`; `ConnectFailed` is only logged; the process test reaches a refused loopback connect. near's
  `rustls` features are unchanged by the pin move.
- **Task order.** T1-T8 are correctly sequential (shared `Cargo.lock` and `connect.rs`); no parallelism is claimed.
- **No new dependency** in the bot or near; the musl build is unaffected (no native dependency added).
