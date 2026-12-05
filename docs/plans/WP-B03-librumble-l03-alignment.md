# WP-B03 — librumble-bot: align to librumble WP-L03 (connection timeouts and keep-alive), then near

**Status:** Draft, revision 1 (planner). Not reviewed; no owner decision taken yet.
**Target repositories:** `librumble-bot` (branch `claude/b03-librumble-l03`, from `main` `a299bd6`), then `near` (its own
branch, after this package's pull request is merged).
**Upstream:** librumble `origin/main` `7416705` (merge of WP-L03, Mello-Bot/librumble#3); the bot pins `d0e8e59`
(root `Cargo.toml:14`).
**Inputs:** librumble `porting/plans/WP-L03-connection-timeouts.md` (rev. 2, especially §2.3, §3.2-§3.7, §7.2) and its
review; `porting/WP-L03.md` ("Consumer checks", "Follow-ups"); `porting/decisions/ADR-0050-connection-timeouts.md`;
`docs/decisions/ADR-0014-librumble-bot.md` (D6, D23, D25 and their amendments); `docs/WP-B01.md`, `docs/WP-B02.md`;
near `docs/process/WORKFLOW.md`, `docs/process/LESSONS.md`, `docs/FOLLOW-UPS.md` (U6), `docs/decisions/0011-crate-baseline.md`,
`docs/decisions/0023-mumble.md`.

Citation conventions: `bot:` is `crates/mumble-bot/` of this repository at `a299bd6`; `lib:` is
`crates/mumble-client/` of librumble at `7416705`; `near:` is the near repository at `6bb79e4`. Line numbers are of
those commits.

---

## 1. Goal, scope and non-goals

### Goal

The bot implements three time rules of the official Mumble client itself (ADR-0014 D23): a 30 s window for TCP connect
plus TLS per resolved address, a handshake bound of `ping_interval × (max_in_flight_pings + 1)` (25 s), and a
keep-alive ping every 5 s that ends the connection at the tick that finds four pings unanswered. librumble WP-L03 moved
those rules into `mumble-client` (ADR-0050 D-1 A). WP-B03 moves the bot's pin to WP-L03 and replaces the bot's own
copies of those rules by the library's, **with the bot's public API and observable behaviour unchanged**, then moves
near's pin to the result.

### In scope

1. librumble-bot:
   - the librumble pin `d0e8e59` → `7416705`, with the lockfile refresh it forces, after moving `pin-project-lite` off
     a yanked version that already fails `cargo deny check` on `main` (§3.1);
   - `dial` over `mumble_client::connect::connect_address` (§3.2);
   - `establish_with` over `Connection::establish` (§3.3);
   - the keep-alive of `Live` over `ping::KeepAlive` (§3.4);
   - the wording of review m-8 of WP-L03 about when Murmur counts an attempt (§3.6);
   - durations too long for the clock, which panic the actor at `a299bd6` (§3.7, decision B03-1);
   - a work log `docs/WP-B03.md`.
2. near (§6): the `mumble-bot`/`mumble-bot-fake` rev, the lockfile, `scripts/check.sh`, FOLLOW-UPS U6, ADR-0011 and
   ADR-0023 amendments, `docs/process/BUILD.md`, a pointer to this plan, `docs/PROGRESS.md`.

### Non-goals

- **No change of the bot's public API** (types, signatures, variants, `Display` texts). Where an option would change
  it, it is a decision for the owner (B03-3) and is not the recommendation.
- The bot does **not** use `connect::connect_host`: it bypasses the connection budget (`lib:src/connect/dial.rs:62-68`), and
  the bot keeps its own DNS timeout, address loop, budget reservation and "next address after any error" rule (WP-L03
  §7.2 "Kept"; ADR-0050 D-9 A).
- The bot does not set librumble's overall deadline `Timeouts::deadline` for the connect stage (ADR-0050 D-7: "the bot
  leaves it unset"); it uses it only to carry its own handshake deadline (§3.3).
- No `biased;` in the actor's `select!` (§3.4, "Order of a pong and a tick"): out of scope, recorded as a follow-up.
- WP-L04 (allocation-free voice, librumble branch `claude/festive-fermat-82mikw`, a draft): out of scope. It is
  additive and will be a later pin move of its own.
- librumble's own open follow-up T8 (the `l03_check` example against a real Murmur, `porting/WP-L03.md` "Real-Murmur
  check") belongs to librumble; §5.4 suggests running it in the same Docker session as this package's conformance run.

---

## 2. Evidence

### 2.1 What the pin move brings (`git log d0e8e59..7416705` in librumble)

| Commits | Content | Effect on the bot |
| --- | --- | --- |
| `3f63448` | merge of WP-L01 + WP-L02 into `main`; tree identical to `d0e8e59` (`git diff d0e8e59 3f63448` is empty) | none |
| `4b34a8f`, `45a2a08`, `1027aea`, `188f1da` (DEP-01) | `mumble-proto` build dependency `protox` 0.9.1 → 0.10.0 (`crates/mumble-proto/Cargo.toml:13`); librumble's own lockfile refreshed | the bot's lockfile drops `protox` 0.9.1 and its private tree (§3.1) |
| `043a66d`, `069d364`, `906ea6b` | `CLAUDE.md`, plans and ADRs moved into librumble | none |
| `4ee1642` … `ed7165e`, merged as `7416705` (WP-L03) | `connect` module, `ping::{Liveness, KeepAlive, Tick, MAX_IN_FLIGHT_PINGS}`, `Connection::establish`, `EstablishError`; `tokio` gains `time` (normal) and `net` (through feature `rustls`); `bytes` requirement 1.12.1 → **1.12.2**; test fixture moved into `test_support` | all additive (`porting/WP-L03.md` "Breaking changes for consumers: None"); the bot compiles and passes unchanged against it (same file, "Consumer checks" (a), run against `c38e4b4`, the same library code: 605 passed, 39 ignored) |

The only non-test source changes in the range are `lib:Cargo.toml`, `src/connect.rs`, `src/connect/dial.rs`,
`src/connection.rs`, `src/handshake.rs` (module doc only), `src/lib.rs` (`pub mod connect`, test support), `src/ping.rs`,
`src/tls.rs` (tests only) and `crates/mumble-proto/Cargo.toml` (`git diff --stat d0e8e59 7416705 -- crates/`). The
TLS client configuration (`lib:src/tls.rs:70-112`) is unchanged.

**Why `7416705` and not `ed7165e`** (the last WP-L03 commit, same tree): `7416705` is the merge commit on librumble's
`main`, which is what the bot and near pin by convention (near pins the bot's merge commit `d040ac5`). Not a later
commit: nothing else is on librumble's `main`, and WP-L04 is unmerged.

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
`#[non_exhaustive]`, validated at `:497-507`); `connect::{Connector, Transport, TcpTlsConnector::{new, from_config},
ConnectError, RejectKind}` (`bot:src/connect.rs:49-240`); `ConnectError`'s variants and texts (`:125-163`);
`event::DisconnectReason::LivenessTimeout` (`bot:src/event.rs:230`); `budget::{ConnectionBudget, Slot, ConnectMark}`
(`bot:src/budget.rs`). The README snippets are doc tests (`CLAUDE.md` "Commands").

### 2.4 Panics on durations the clock cannot hold (found while planning)

`tokio::time::Instant + Duration` panics when the sum cannot be represented (it adds `std::time::Instant`s, whose `Add`
is documented to panic in that case). The bot computes such sums from configuration values that `validate` only checks
for zero (`bot:src/config.rs:497-517`):

| Site | Value | Reached when |
| --- | --- | --- |
| `bot:src/connect.rs:393` | `handshake_bound` = `ping_interval × (max_in_flight_pings + 1)` (saturating) | every connection attempt |
| `bot:src/actor/live.rs:123` (and `:171`, tests) | `ping_interval` | every connection |
| `bot:src/actor/live.rs:333, 474` | `shutdown_drain` | every shutdown of a connected bot |
| `bot:src/actor/mod.rs:459` | the reconnect delay, at most `reconnect.max_delay` with jitter (`bot:src/backoff.rs:37-47`) | every wait before an attempt |

So `ping_interval = Duration::MAX` (a plausible way to say "never") passes `validate` and panics the actor task at the
first connection. The connect window is not affected: `tokio::time::timeout` handles an unrepresentable deadline, and
the library clamps every window to about 30 years (`lib:src/connect.rs:22-27, 47-56`). The alignment removes the
`live.rs:123` site by itself (the library clamps the period); §3.7 and B03-1 cover the others.

### 2.5 near at `6bb79e4`

- Pins `mumble-bot` and `mumble-bot-fake` at `d040ac5` (`near:Cargo.toml:39-40`); its lockfile has `mumble-client` at
  `d0e8e59`, `protox` 0.9.1 and 0.10.0, `protox-parse` 0.9.0 and 0.10.0, `logos`/`logos-codegen`/`logos-derive` 0.15.1
  and 0.16.1, `beef` 0.5.2, `bytes` 1.12.1 (`near:Cargo.lock`).
- `scripts/check.sh:74-75` asserts `protox 0.10.0` and `protox 0.9.1`; `docs/process/BUILD.md:17`, ADR-0011
  (`near:docs/decisions/0011-crate-baseline.md:105-107`) and ADR-0023 (`near:docs/decisions/0023-mumble.md:90`) describe
  the 0.9.1 pin; FOLLOW-UPS U6 (`near:docs/FOLLOW-UPS.md:180`) tracks it.
- near builds the bot's configuration with the default `Timeouts` (`near:crates/near-mumble/src/config.rs:47-78`,
  `BotConfig::new` and `with_*`, no timeout set) and the production connector `TcpTlsConnector::from_config`
  (`near:crates/near-mumble/src/lib.rs:53-54`).
- near reads the bot's connection outcome through `DisconnectReason` (`LivenessTimeout` → `Reason::Timeout`,
  `near:crates/near-mumble/src/convert.rs:171-185`) and `ConnectionStatus` (`:160-163`); `Event::ConnectFailed` (with
  the bot's `ConnectError` text) is not forwarded, only logged at debug level (`near:crates/near-mumble/src/pump.rs:236-238`).
  The bot itself logs the error with `warn!(attempt, %error, ..)` (`bot:src/actor/mod.rs:420, 426`).
- librumble-bot `main` also carries `dbd1b79` (rustls `prefer-post-quantum`, `Cargo.toml:15`), which near does not pin
  yet. near's own `rustls` entry already enables that feature (`near:Cargo.toml:53`), and Cargo unifies features per
  package, so near's build of `rustls` is the same before and after; `git diff d040ac5 a299bd6 --stat` shows no other
  code change (the rest is documentation).

---

## 3. Design (librumble-bot)

### 3.1 Lockfile: a yanked crate first (T1), then the pin move (T2)

**`cargo deny check` fails on `main` (`a299bd6`).** The bot's lockfile holds `pin-project-lite` 0.2.17 (a dependency of
`tokio`), and every release of `pin-project-lite` before 0.2.19 (published 2026-12-02) is yanked on crates.io; `deny.toml`
sets `yanked = "deny"`. Found while planning (§12): `cargo deny check` on the lockfile of `a299bd6` reports
`error[yanked]: detected yanked crate (try cargo update -p pin-project-lite)`, before any change of this package. T1
runs `cargo update -p pin-project-lite` (0.2.17 → 0.2.19, the version near already locks, `near:Cargo.lock`), in its
own commit, so that T2's lockfile change can pass the gate. A patch release of an existing transitive crate, no new
crate (§11).

**T2, the pin move.**

- Root `Cargo.toml:14`: `rev = "d0e8e59"` → `rev = "7416705"` (short form, as before).
- `cargo update -p mumble-client` (the whole git source moves: `mumble-client`, `mumble-crypto`, `mumble-proto`). Its
  exact effect, observed on a scratch copy (§12) and to be repeated in T2's commit body:
  - updated: `bytes` 1.12.1 → 1.12.2 (required by `mumble-client`'s manifest), `protox` 0.9.1 → 0.10.0, `protox-parse`
    0.9.0 → 0.10.0;
  - removed: `beef` 0.5.2, `lazy_static` 1.5.1, `logos`/`logos-codegen`/`logos-derive` 0.15.1, `rustc_version` 0.4.1,
    `semver` 1.0.28 (`logos` 0.16.1 was already locked, through `prost-reflect`);
  - added: nothing. WP-L03 adds no crate (ADR-0050 D-2 A), and the bot already enables tokio `time` and `net`
    (`bot:Cargo.toml`, `tokio` features).
- `cargo deny check` passes after T1 + T2 (§12).
- No code change in this commit: the bot compiles and passes unchanged against `7416705` (`porting/WP-L03.md`, (a)).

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
        .map_err(ConnectError::from_link)?;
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
            // `#[non_exhaustive]`; the other variants belong to `connect_host` and `establish`. The text is kept.
            other => Self::Tcp(Arc::new(io::Error::other(other))),
        }
    }
}
```

- `connect_host` (`bot:src/connect.rs:208-221`) is unchanged apart from passing `self.timeout` to `dial`. The DNS
  timeout, the `ServerName` check (an invalid name stays `ConnectError::Tls(InvalidInput)`, `:209-210`) and
  `try_addresses` with its outer `timeout(per_address, ..)` (`:265-297`) are unchanged.
- `from_link` is a private associated function (not a `From` impl: a public `From<mumble_client::connect::ConnectError>`
  on the bot's public error would put a librumble type into the bot's API, which ADR-0014's layering and the
  "convert at the boundary" rule of `CLAUDE.md` avoid).
- `tokio::net::TcpStream` is no longer imported by `connect.rs`.
- **Two windows of one length.** The outer timer of `try_addresses` is created when `timeout(per_address, dial(..))`
  is built; the inner one when `dial` is first polled, microseconds later, with the same length. Whichever fires,
  the bot reports `ConnectError::Timeout`, which carries no stage, so nothing observable changes (WP-L03 §7.2). Only
  the debug line of `try_addresses` differs: "connection attempt timed out" (outer) or "connection attempt failed" with
  the text "the server did not answer in time" (inner).
- **Hook timing.** The library calls the hook when its TCP future completes, which includes `set_nodelay`
  (`lib:src/connect/dial.rs:45-49, 107-113`); the bot calls `mark.connected()` before `set_nodelay` at `a299bd6`
  (`bot:src/connect.rs:249-255`). The slot is therefore dated one system call later. A later date is the safe direction
  (§3.6): Murmur dates the attempt after the TCP completion. On a `set_nodelay` failure the slot is marked and the error
  is `Tcp`, as before.

### 3.3 `establish_with` over `Connection::establish` (T4)

```rust
// bot:src/config.rs
impl Timeouts {
    /// librumble's time rules for these settings; the overall deadline is left unset.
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
// One instant bounds the handshake and the wait for the `ServerConfig`.
let deadline = Instant::now() + timeouts.handshake_bound();          // see §3.7: `checked_add` after T6
let timeouts = timeouts.with_deadline(deadline);
let (mut connection, outcome) =
    Connection::establish(stream, &client_info, &guard.credentials, options, &timeouts)
        .await
        .map_err(ConnectError::from_establish)?;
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
            // The inner error's own text; `EstablishError`'s `Display` would add a second prefix.
            EstablishError::Handshake(HandshakeError::Message(error)) => Self::Handshake(error.to_string()),
            // `#[non_exhaustive]` (`lib:src/connection.rs:147-161`).
            other => Self::Handshake(other.to_string()),
        }
    }
}
```

- `DEFAULT_MAX_IN_FLIGHT_PINGS` and `handshake_bound` are removed (`bot:src/connect.rs:37-38, 360-370`); the doc of
  `establish` (`:372-382`) names `Timeouts::handshake_bound` of librumble instead. The public doc of
  `config::Timeouts::ping_interval` (`bot:src/config.rs:228-229`) keeps stating the formula; it is still true.
- **Why the deadline is passed to `establish`.** `Connection::establish` computes `min(now + bound, deadline)`
  (`lib:src/connect.rs:128-138`, `lib:src/connection.rs:484-489`). Passing the bot's own `deadline` makes the
  handshake and the `ServerConfig` wait share one instant, as before (`bot:src/connect.rs:393, 403, 422`). Without it,
  the handshake would end a few microseconds after the bot's `deadline`, and the two waits would no longer be one
  bound. The `overall` flag of `EstablishError::TimedOut` is then true whenever the bot's deadline is the earlier
  instant; the bot ignores the flag.
- `HandshakeError` stays exhaustive in librumble (`lib:src/handshake.rs`), so the two inner arms are complete; only
  `EstablishError` needs the `_` arm (ADR-0050, `porting/WP-L03.md` "Follow-ups").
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
- **Tick is exhaustive** (ADR-0050 D-11): the `match` has no `_` arm, so a future verdict is a compile error here, as
  intended upstream.
- **Cancel-safety.** `KeepAlive::tick` updates the count after its only `.await` (`lib:src/ping.rs:161-170`); `select!`
  takes the branch whose future returned `Ready`, so a counted tick is always handled, and a dropped one changed
  nothing. Same guarantee as the raw `Interval::tick` gave.
- **Order of a pong and a tick.** The actor's `select!` is unbiased (`bot:src/actor/live.rs:233-246`), and a pong
  reaches it through the inbound channel (`:377-380`, `:416-420`). If the pong and the fifth tick are ready in the same
  poll, either can win, as before; librumble's example uses `biased;` with the event arm first (`lib:src/ping.rs:17-31`),
  but in the bot that would reorder all eight arms of the actor loop (requests, inbound, blob reads, voice,
  keep-alive, tasks, drain, limiter). Unchanged here; recorded as follow-up F-B03-2 (§11).
- `Live::detached` (tests only) gains `MissedTickBehavior::Delay` through `KeepAlive::new`; the tests that use it do
  not tick the clock past an interval.

### 3.5 Error model (summary)

| Source | Before | After | Text |
| --- | --- | --- | --- |
| DNS timeout / error / empty | `Timeout` / `Resolve` / `NoAddress` (bot code) | unchanged (bot code) | unchanged |
| TCP refused, unreachable, `set_nodelay` | `Tcp(io)` | `link::Tcp(io)` → `Tcp(io)` | unchanged (same `io::Error`) |
| TCP or TLS window elapsed | `Timeout` (outer timer) | `Timeout` (outer timer, or inner `link::TimedOut`) | unchanged |
| TLS error | `Tls(io)` | `link::Tls(io)` → `Tls(io)` | unchanged |
| Handshake bound elapsed | `Timeout` | `EstablishError::TimedOut` → `Timeout` | unchanged |
| `Reject` | `Rejected { kind, reason }` | same through `EstablishError::Handshake(Rejected)` | unchanged |
| Framing, decode, stream end in the handshake | `Handshake(e.to_string())` | same through `EstablishError::Handshake(Message(e))` | unchanged |
| Future `EstablishError` / `link::ConnectError` variants | — | `Handshake(text)` / `Tcp(io::Error::other(..))` | library text |
| Liveness | `DisconnectReason::LivenessTimeout`, `warn!(unanswered, ..)` | same | unchanged |

### 3.6 Wording: when Murmur counts an attempt (T7, review m-8 of WP-L03)

Fact (WP-L03 §3.5, from Murmur's `Server.cpp:80, 122, 1440, 1555` and `Meta.cpp:1000-1020`): Murmur counts an attempt in
`Meta::banCheck`, called from `Server::newClient` on the queued `newConnection` signal, before the TLS handshake. For a
completed connect the client's TCP completion (SYN-ACK received) comes first, then the server's accept (the final ACK
reaches it), then the queued `newClient`: Murmur's date is slightly **later** than the moment the bot marks. For an
abandoned or failed connect there is no accept after the end of the attempt. The 130 s window (Murmur's 120 s plus
10 s, ADR-0014 D25 amendment, `bot:src/budget.rs:33-40`) absorbs the lag; behaviour is unchanged.

Texts to correct (each claims the accept is "never later" than the mark, or that the mark is when Murmur counts):

| Place | Now | Corrected meaning |
| --- | --- | --- |
| `bot:src/budget.rs:8-13` (module doc, "When an attempt is dated") | "The server's accept is never later than that moment … so the date errs on the safe side." | The mark is the earliest moment the client knows the server has seen the connection; Murmur's own count follows a moment later (final ACK, then the queued `newClient`), so the budget's date can be slightly earlier than Murmur's, and the 10 s margin of the window covers that lag; a connect that failed or was abandoned is never counted after it ended, so dating it at its end is safe. |
| `bot:src/budget.rs:220` (`ConnectMark::connected` doc) | "Records now as the moment the server accepted the connection, at the latest." | "Records now as the moment the TCP connect completed; Murmur counts the attempt a moment later (see the module docs)." |
| `bot:src/connect.rs:250` (comment on `mark.connected()`) | "The server counts the attempt when it accepts, which is never later than this." | replaced by T3 with the comment on the hook in `dial` (§3.2): "Dates the budget slot at the end of the TCP step (see `budget`)"; T7 checks it against the corrected module doc. |
| `README.md:208-209` | "A slot is dated when the TCP connect completes, because that is when Murmur counts." | "… because Murmur counts a connection as soon as it accepts it, before TLS; its count follows that moment closely, and the window's 10 s margin covers the difference." |
| `docs/decisions/ADR-0014-librumble-bot.md:186` (D25 amendment) | "the accept is never later than the completion of our connect" | not rewritten (an ADR is a record): a dated amendment below it states the correction and points here. |

The reviews of WP-B01 (`docs/plans/WP-B01-librumble-bot.code-review.md:178`) are historical documents and stay as they
are.

### 3.7 Durations the clock cannot hold (T6, decision B03-1)

After T3-T5, the remaining panic sites are `connect.rs:393` (rewritten by T4 as `Instant::now() +
timeouts.handshake_bound()`), `live.rs:333, 474` and `actor/mod.rs:459` (§2.4). The panic is confirmed: on the scratch
prototype (§12), `establish` with `ping_interval = Duration::MAX` panics with "overflow when adding duration to instant"
(tokio `src/time/instant.rs:161`). The bot already refuses capacities that would panic later rather than panicking
(`bot:src/config.rs:551-552`, test `spawn_with_a_huge_capacity_returns_an_error_instead_of_panicking`, `:810-818`). Under
the recommended option B03-1 B:

- `BotConfig::validate` refuses any duration of `Timeouts` (`connect`, `ping_interval`, `shutdown_drain`) and
  `ReconnectPolicy` (`initial_delay`, `max_delay`, `reset_after`) longer than `MAX_DURATION`, a named constant in
  `bot:src/config.rs` equal to librumble's documented ceiling (about 30 years, `lib:src/connect.rs:24-27, 50-51`), with
  the existing `ConfigError::InvalidTimeout(<setting>)` (its doc, "zero or inconsistent", gains "or too long"). No new
  variant; `ConfigError` is `#[non_exhaustive]` anyway.
- `establish_with` computes the deadline with `Instant::now().checked_add(bound)`; on `None` (unreachable for a
  validated configuration, but `establish` must not panic and the crate forbids `expect`) it passes no deadline (the
  library clamps its own bound) and waits for the `ServerConfig` without a bound. One `match`, no panic.
- The other sites stay `+`: a validated configuration cannot overflow them (30 years from any monotonic instant is far
  inside `Instant`'s range), and every bot is started through `Bot::start`, which validates first
  (`bot:src/bot.rs:142-148`).

### 3.8 Concurrency, ownership, cancellation

Unchanged. Nothing is spawned or shared by the alignment: `connect_address` and `Connection::establish` run inside the
connect future the actor already owns (and aborts on shutdown); `KeepAlive` is owned by `Live`, which the actor task
owns, as the `Interval` and the counter were. Both library futures are documented "not resumable" (dropping them drops
the half-built connection, `lib:src/connect/dial.rs:31-32`, `lib:src/connection.rs:469-471`), which is what the
bot's abort of a connect needs; the credentials guard is dropped with the future as before. The new timed items need the
time and I/O drivers, which the bot's runtime has (`Bot::spawn` refuses to run outside a runtime, `ConfigError::NoRuntime`).

### 3.9 Public API diff

None for `mumble-bot` and `mumble-bot-fake`. Internal items removed: `DEFAULT_MAX_IN_FLIGHT_PINGS`,
`handshake_bound` (both private/`pub(crate)`), `Live::unanswered`, `Actor::keepalive`. Internal items added:
`Timeouts::to_link` (`pub(crate)`), `ConnectError::from_link`/`from_establish` (private), `Live::keepalive_tick`
(private), `MAX_DURATION` (private, B03-1 B). Under B03-1 B, `BotConfig::validate` refuses more values: a behaviour
change of a public function, stated in B03-1.

---

## 4. Behaviour changes, one by one

| # | Aspect | Before (`a299bd6`) | After | Observable? | Proved by |
| --- | --- | --- | --- | --- | --- |
| 1 | First keep-alive tick | `ping_interval` after `Live::start` | same (`KeepAlive::new`) | no | `keepalive_every_five_seconds` (`bot:tests/lifecycle.rs:509-519`) |
| 2 | Missed ticks | `Delay` | `Delay` (ADR-0050 D-4) | no | new `missed_keepalive_ticks_are_delayed_not_burst` (§5.2) |
| 3 | Counting point, reset, barriers | count at tick before queueing; any pong resets; barriers uncounted | same (`Liveness`) | no | `four_unanswered_keepalives_disconnect_at_fifth_tick` (`:521-545`), `any_pong_resets_in_flight_count` (`:547-583`), `barrier_pings_do_not_count_towards_liveness` (`:1202-1235`) |
| 4 | `max_in_flight_pings = 0` | never dead, still pings; handshake bound uses 4 | same | no | new `link_timeouts_follow_the_bot_settings` (§5.2), library tests |
| 5 | Zero `ping_interval` | refused by `validate` | refused; the library would clamp to 1 ms | no | `bot:src/config.rs:728-735` (existing) |
| 6 | Huge durations | panic (§2.4) | B03-1 B: refused by `validate`; never a panic | yes (B03-1) | new tests (§5.2) |
| 7 | Connect window | 30 s per address over TCP + TLS (outer timer) | same length, inner and outer timer | no (debug line only, §3.2) | `a_peer_that_never_answers_tls_times_out` (`bot:tests/connect_loopback.rs:129-147`), `blackholed_first_address_falls_back_to_next_after_connect_timeout` |
| 8 | Budget slot date | before `set_nodelay` | after `set_nodelay` (µs later, safe direction) | no | `every_connection_reserves_an_attempt_in_the_budget` (`connect_loopback.rs:149-171`), new `dial_marks_the_slot_when_tcp_completes` (§5.2) |
| 9 | Attempts per connect, retries, ban rule | one TCP connection per resolved address per attempt; each reserved in the budget (8 per 130 s per IP); reconnect policy of ADR-0014 D6 | same: `connect_address` opens exactly one connection and never retries (`lib:src/connect/dial.rs:31`) | no | `budget_counts_every_address_attempt`, `the_budget_is_per_address_and_the_slot_is_dated_at_the_tcp_connect`, `the_attempt_timeout_does_not_include_the_wait_for_the_budget` (`bot:src/connect.rs:597-654`); conformance `reconnect_storm_respects_attempt_budget` |
| 10 | Address advance | next address after any error, including TLS | same (the bot's loop; the library's D-8 rule applies to `connect_host` only) | no | `addresses_are_tried_in_order_and_the_first_success_wins`, `the_error_of_the_last_address_is_returned` |
| 11 | Handshake bound | 25 s, shared with the `ServerConfig` wait | same instant | no | `a_silent_server_hits_the_handshake_bound` (`bot:src/connect.rs:803-812`), `a_server_without_server_config_is_accepted_at_the_bound` |
| 12 | Error variants and texts | §3.5 | same | no | `rejection_message_names_kind_and_reason`, `a_reject_is_returned_with_kind_and_reason`, `the_handshake_runs_under_the_floor_frame_limit`, `connection_refused_is_a_tcp_error`; new `link_errors_map_to_the_bot_errors` (§5.2) |
| 13 | Dependency graph | `protox` 0.9.1 tree, `bytes` 1.12.1, `pin-project-lite` 0.2.17 (yanked) | `protox` 0.10.0, `bytes` 1.12.2, `pin-project-lite` 0.2.19, seven crates fewer (§3.1) | build only | `cargo deny check` |

---

## 5. Tests (librumble-bot)

### 5.1 Existing tests

- **Pass unchanged** (checked one by one by WP-L03 T7 (b), `porting/WP-L03.md`, and again by the prototype of §12): the six `try_addresses` tests
  (`bot:src/connect.rs:524-654`), `a_silent_server_hits_the_handshake_bound`, `four_unanswered_keepalives_disconnect_at_fifth_tick`,
  `keepalive_every_five_seconds`, `barrier_pings_do_not_count_towards_liveness`, and the rest of the crate (604 + the
  new ones, 39 ignored).
- **Removed:** `handshake_bound_is_ping_interval_times_in_flight_plus_one` (`bot:src/connect.rs:656-670`): the function is
  gone. Its three assertions move to the new `link_timeouts_follow_the_bot_settings`, so the bot still asserts the
  formula its public doc promises (`bot:src/config.rs:228-229`), through `to_link().handshake_bound()`.

### 5.2 New tests

| Test | Module | Asserts | Fails before? |
| --- | --- | --- | --- |
| `link_timeouts_follow_the_bot_settings` | `config` (unit) | `to_link()` carries `connect`, `ping_interval`, `max_in_flight_pings`, no deadline; `handshake_bound()` is 25 s by default, 25 s with 0 pings, 4 s for 2 s × (1 + 1) | n/a (new function) |
| `link_errors_map_to_the_bot_errors` | `connect` (unit) | `from_link`: `TimedOut` → `Timeout`; `Tcp(ConnectionRefused)` → `Tcp` with the same kind and text; `Tls` → `Tls`; `NoAddress` (a variant `connect_address` never returns) → `Tcp` whose text is the library's | n/a |
| `establish_errors_map_to_the_bot_errors` | `connect` (unit) | `from_establish`: `TimedOut` → `Timeout`; `Rejected` keeps kind and reason; `Message(e)` → `Handshake(e.to_string())`, text without a second prefix | n/a |
| `dial_marks_the_slot_when_tcp_completes` | `connect` (unit, loopback, real clock) | a loopback listener that accepts and never speaks TLS; `dial` with a 200 ms window returns `Timeout`, and the `ConnectMark` was set before the timeout (a `#[cfg(test)] pub(crate) fn connected_at()` on `ConnectMark`) | guards the hook wiring (the code of `a299bd6` passes too) |
| `missed_keepalive_ticks_are_delayed_not_burst` | `tests/lifecycle.rs` (paused clock) | after `connected`, `tokio::time::advance(22 s)` in one step: exactly one keep-alive ping more, no disconnect; the next ping 5 s later | guards ADR-0050 D-4 in the bot (a `Burst` interval would send four pings and disconnect at the next tick) |
| `durations_beyond_the_clock_are_refused` | `config` (unit, B03-1 B) | each of the six durations at `MAX_DURATION + 1 ns` → `InvalidTimeout(<name>)`; at `MAX_DURATION` → `Ok` | yes: `validate` accepts them at `a299bd6` |
| `a_handshake_bound_beyond_the_clock_does_not_panic` | `connect` (unit, B03-1) | `establish` against the fake with `ping_interval = Duration::MAX` (bypassing `validate`, `establish` is crate-internal) returns `Ok` | yes: panics at `connect.rs:393` (`a299bd6`) |

The fail-before evidence of the last two goes into their commit bodies (LESSONS L8), produced on a scratch copy
(LESSONS L9, L10, L18).

### 5.3 Gates (every task)

One `&&`-chained command (LESSONS L12), `CARGO_BUILD_JOBS=2`:

`cargo fmt --check && cargo clippy -p mumble-bot --all-targets -- -D warnings && cargo clippy -p mumble-bot-fake --all-targets -- -D warnings && RUSTDOCFLAGS='-D warnings' cargo doc --no-deps && cargo test -p mumble-bot && cargo test -p mumble-bot-fake`

plus `cargo deny check` in T1 and T2 (the only lockfile changes). The whole `mumble-bot` suite runs before every commit
of T2-T6, since each changes shared behaviour or the dependency graph (LESSONS L6, L14); the README doc tests are part
of it.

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
  `mumble-client` to `7416705`).
- Lockfile effect, observed on a scratch copy of near with the bot prototype patched in (§12), to be repeated in the
  commit body: `mumble-client`/`mumble-crypto`/`mumble-proto` at `7416705`; **removed** `protox` 0.9.1, `protox-parse`
  0.9.0, `logos`/`logos-codegen`/`logos-derive` 0.15.1, `beef` 0.5.2 (their only users in near's lockfile are that
  tree); **kept** `rustc_version` 0.4.1, `semver` 1.0.28 and `lazy_static` (other users in near); **moved** `bytes`
  1.12.1 → 1.12.2 for the whole workspace (librumble's manifest requires it; near's own requirement is `1.11.1`,
  `near:Cargo.toml:21`). No new crate. near already locks `pin-project-lite` 0.2.19.
- `scripts/check.sh:75`: the `assert_pin protox 0.9.1` line goes, in the same commit as the lockfile (the gate would
  fail on the lockfile without it).
- `docs/process/BUILD.md:17`: the sentence about protox 0.9.1 goes.
- ADR-0011: a dated amendment ("librumble-bot WP-B03") saying `mumble-bot` no longer brings `protox` 0.9.1,
  `protox-parse` 0.9.0, `logos` 0.15.1 (+ codegen, derive) or `beef`; `scripts/check.sh` asserts `protox` 0.10.0 only.
  ADR-0023: the same note for its dependency row (`near:docs/decisions/0023-mumble.md:90`, "rev of WP-B02").
- `docs/FOLLOW-UPS.md`: U6 moves to "Closed" with the near commit that drops the pin; the follow-ups of this plan that
  concern near (none expected) get rows.
- `docs/plans/WP-B03-librumble-l03-alignment.md`: a pointer to this plan, as near keeps for WP-B01.
- `docs/PROGRESS.md`: plan, merge and pin milestones (orchestrator).

### 6.2 What does not change in near

- **near-mumble code and texts: no change.** The bot's error variants, `Display` texts, `DisconnectReason` and status
  are unchanged (§3.5), so `convert.rs`, `pump.rs` and the platform events carry the same values; near's logs see the
  same bot texts. Only a bot debug line may differ (§3.2, outer vs inner window). Checked on the scratch copy (§12):
  `cargo check -p near-mumble --all-targets` and `cargo test -p near-mumble` pass unchanged against the bot prototype.
- **near's `Timeouts`: none set** (B03-2 A recommended). near keeps the official client's defaults, which WP-L03 now
  implements in one place.
- `rustls`: §2.5, no change in near's build.

### 6.3 Tests and gates (near)

- `scripts/check.sh --deny near-mumble near` (fmt, clippy, rustdoc, the pins without 0.9.1, `cargo deny`).
- `cargo test -p near-mumble` (all its binaries: unit, `fake`, `stack`, against `mumble-bot-fake`; `conformance` stays
  ignored).
- `scripts/full-test.sh --db near-mumble near` (LESSONS L15: `near` is the dependent of `near-mumble`). Its process test
  `a_mumble_instance_is_created_started_and_stopped_over_rest` (`near:crates/near/tests/process.rs:4907-4914`) starts a
  real bot against a closed loopback port, so the refused TCP connect goes through `connect_address` (§3.5, "TCP
  refused"); the `SuperUser` fixture (`:4821-4831`) fails on configuration before any connection. No API answer changes,
  so L17's database rule is met by the same run.
- `crates/near-mumble/tests/conformance.rs` (owner only, `near:docs/process/CONFORMANCE.md`): optional for this
  package; it adds nothing the bot's conformance run does not already cover, but it is OR2 in near's register.

---

## 7. Crypto-agility (near `WORKFLOW.md`, "Crypto-agility")

| Primitive | Where it is chosen | Touched by WP-B03? | Replacement path |
| --- | --- | --- | --- |
| TLS 1.2/1.3 of the control channel, provider aws-lc-rs, protocol versions and cipher suites | one place: `lib:src/tls.rs:70-80` (`config_builder`: `aws_lc_rs::default_provider()`, default versions) | no: `connect_address` takes the caller's `Arc<rustls::ClientConfig>` (`lib:src/connect/dial.rs:38-44`), the same object `dial` passes at `a299bd6` (`bot:src/connect.rs:196-199, 256`) | a different provider or version set is one change in librumble's `config_builder`; no data stored |
| TLS key exchange: X25519MLKEM768 preferred, X25519 fallback (ML-KEM, FIPS 203) | the `prefer-post-quantum` feature in the bot's workspace `rustls` entry (`Cargo.toml:15`, `dbd1b79`) and in near's (`near:Cargo.toml:53`) | no | removing or replacing the group is one feature line; the server negotiates from the client's closed set |
| Server certificate check | `lib:src/tls.rs` `AcceptAnyServerCert` (Mumble servers are self-signed; signature schemes from the provider) | no | as above |
| Client certificate (identity) key and signature | `Identity` (`bot:src/identity.rs:88`), keys made by near (`rcgen`, near ADR-0011) | no | the PEM carries the key type; unchanged |
| Voice: OCB2-AES128 | `mumble-crypto`, imposed by the Mumble protocol (`CryptSetup`) | no (`git diff d0e8e59 7416705 -- crates/mumble-crypto` is empty) | protocol-bound; outside the bot's choice |

Nothing becomes hard-wired: the alignment moves timers, not cryptography, and keeps the TLS configuration a parameter.
The pin move changes no cryptographic crate version in the bot (`rustls` and `aws-lc-rs` are locked as before; `bytes`
and `protox` are not cryptographic).

---

## 8. Tasks

Every task: one logical change, one Conventional Commit, staged by explicit path, pushed at once (LESSONS L4, L8), gate
of §5.3 green before the commit. librumble-bot tasks run on `claude/b03-librumble-l03`; near tasks on a near branch of
their own (LESSONS L13). The tasks of one repository are sequential: T1 and T2 both rewrite `Cargo.lock`, T3-T7 all touch
`connect.rs` or need T2's pin, and the near tasks wait for the bot's merge. No two tasks can run in parallel.

| Task | Commit | Files | Tests and checks |
| --- | --- | --- | --- |
| **T1** | `build(deps): move pin-project-lite off its yanked 0.2.17` | `Cargo.lock` | `cargo deny check` (fails before, passes after: the body records both); whole suites of `mumble-bot` and `mumble-bot-fake` |
| **T2** | `build(deps): move librumble to 7416705 (WP-L03)`; the body lists the lockfile changes of §3.1 | `Cargo.toml`, `Cargo.lock` | §5.3 gate with unchanged code; `cargo deny check`; `cargo test -p mumble-bot`: 605 passed, 39 ignored, as WP-L03 (a) |
| **T3** | `refactor(connect): dial through librumble's connect_address` | `crates/mumble-bot/src/connect.rs` (and its tests), `src/budget.rs` (`#[cfg(test)] connected_at`) | `link_errors_map_to_the_bot_errors`, `dial_marks_the_slot_when_tcp_completes`; whole `mumble-bot` suite (`connect_loopback.rs` included) |
| **T4** | `refactor(connect): bound the handshake with Connection::establish` | `src/connect.rs`, `src/config.rs` (`to_link`) | `link_timeouts_follow_the_bot_settings`, `establish_errors_map_to_the_bot_errors`; removed `handshake_bound_is_ping_interval_times_in_flight_plus_one`; whole suite |
| **T5** | `refactor(actor): drive the keep-alive with librumble's KeepAlive` | `src/actor/live.rs`, `tests/lifecycle.rs` | `missed_keepalive_ticks_are_delayed_not_burst` (its mutation check: a scratch copy whose `Live` uses a raw `Burst` interval fails it); whole suite (§4 rows 1-4) |
| **T6** (B03-1 B; under A only the `checked_add` bullet of §3.7) | `fix(config): refuse durations the clock cannot hold` | `src/config.rs`, `src/connect.rs` | `durations_beyond_the_clock_are_refused`, `a_handshake_bound_beyond_the_clock_does_not_panic` (fail-before in the body); whole suite |
| **T7** | `docs(budget): Murmur counts an attempt just after the TCP connect` | `src/budget.rs`, `src/connect.rs` (comment), `README.md`, `docs/decisions/ADR-0014-librumble-bot.md` (amendment) | gate (rustdoc, README doc tests) |
| **T8** | `docs: add the WP-B03 work log` | `docs/WP-B03.md`, `CLAUDE.md` (names the log), this plan ("As built") | none; then the conformance run of §5.4 (owner or reviewer), recorded in the log |
| — | review, pull request, merge (orchestrator) | | |
| **T9** | near: `build(deps): move mumble-bot to librumble-bot WP-B03` | `Cargo.toml`, `Cargo.lock`, `scripts/check.sh` | §6.3 |
| **T10** | near: `docs: record the protox 0.10 pin and close U6` | `docs/decisions/0011-crate-baseline.md`, `docs/decisions/0023-mumble.md`, `docs/process/BUILD.md`, `docs/FOLLOW-UPS.md`, `docs/plans/WP-B03-librumble-l03-alignment.md` (pointer) | none (docs) |
| **T11** | near: `docs(progress): …` (orchestrator) | `docs/PROGRESS.md` | none |

Each of T3-T6 is about one implementer session; T1, T2 and T7-T11 are short. The scratch prototype of §12 is T3-T5's
shape and passed the whole suite, so the risk of the refactors is low.

---

## 9. Risks

| Risk | Mitigation |
| --- | --- |
| The lockfile refresh moves more than §3.1 lists | the list was observed (§12); T2 repeats it in the body; any crate beyond it stops T2 and is reported (a dependency change is the owner's) |
| Another crate is yanked or gets an advisory between planning and T1 | T1 and T2 run `cargo deny check`; a new finding stops the task and is reported, never silenced in `deny.toml` |
| A future `EstablishError`/`link::ConnectError` variant is mapped silently | `_` arms keep the library text; the variants are `#[non_exhaustive]` by librumble's design (ADR-0050 D-6); a variant that needs its own bot error is a bot API change, decided then |
| `Tick` gains a variant | compile error by design (D-11); handled at the next pin move |
| Double connect window hides a stage | stated (§3.2); the bot has no stage anyway (B03-3) |
| A real-clock loopback test is flaky | `dial_marks_the_slot_when_tcp_completes` uses a 200 ms window and asserts only the order (mark set, then `Timeout`), like the existing `a_peer_that_never_answers_tls_times_out` |
| near's `bytes` moves for every crate | patch release within the semver range; `cargo deny`; the near suites of §6.3 |
| Ban during the conformance run | the README procedure (container restart between processes, control last and alone) |

---

## 10. Decisions for the owner

### B03-1 — Durations too long for the clock

**Context.** Four places of the bot add a configured duration to the current instant with `+`, which panics when the sum
cannot be represented; `validate` checks only for zero, so `ping_interval = Duration::MAX` (a natural "never") or an
enormous `shutdown_drain` or `reconnect.max_delay` passes validation and panics the bot's actor task (§2.4). Two of the
four sites are lines this package rewrites (the keep-alive, fixed by the library's clamp; the handshake deadline).
librumble's rule is "validating user input is the application's job" and clamps its own timers to about 30 years
(`lib:src/connect.rs:22-27`). near uses the defaults, so near is not exposed.

- **A — Only the rewritten lines.** The keep-alive is fixed by `KeepAlive`; `establish_with` uses `checked_add`. The
  shutdown and reconnect sites stay as they are, recorded as a follow-up. No public behaviour change. Leaves a known
  panic in place.
- **B — Refuse such durations in `validate` (recommended).** One named ceiling, `MAX_DURATION`, equal to librumble's
  (about 30 years), for every duration of `Timeouts` and `ReconnectPolicy`; the existing `ConfigError::InvalidTimeout`;
  plus `checked_add` in `establish_with` (§3.7). Bad input fails where zeros already fail, at `Bot::spawn`/`Bot::connect`,
  instead of panicking later. Behaviour change: `validate` refuses values it accepted (all of which panic at `a299bd6`). One
  extra commit (T6).
- **C — Saturate at every site.** `checked_add` with a fallback at all four sites, no validation change. No public
  change, but a value of 100 years silently behaves as "never", and every future site must remember the rule.

**Recommendation: B.** It is the formally complete fix (owner's standing rule), it follows the bot's existing practice
(zeros are refused), and it costs one small commit.

### B03-2 — Should near set its own timeouts or an overall connect deadline?

**Context.** near builds `BotConfig` with the default `Timeouts` (§2.5). WP-L03 offers an optional overall deadline
(`Timeouts::deadline`, ADR-0050 D-7 B) that rumble uses to keep a "connected or failed within 30 s" promise; the bot's
`config::Timeouts` does not expose it, and the bot leaves it unset for the connect stage (D-7). Without it the worst case
of one connection attempt is DNS 30 s + 30 s per resolved address + 25 s handshake (WP-L03 §3.6: 55 s for one address, 85-90 s for
two). near reconnects automatically (ADR-0014 D6) and reports `connecting` meanwhile.

- **A — No change (recommended).** near keeps the official client's defaults. No API change anywhere.
- **B — An overall connect deadline in the bot, set by near.** A new public field of the bot's `Timeouts`
  (non-breaking: `#[non_exhaustive]`), honoured by `connect_host`/`dial`/`establish_with`, and a value chosen by near.
  Gains a bounded attempt time; costs a bot API addition and a near setting with no user need behind it (no
  user waits on a single attempt: near's status is "connecting" across attempts).
- **C — near sets other values** (for example a shorter `connect`). Diverges from the official client's rules, which
  the project chose (ADR-0014 D23); no evidence of a need.

**Recommendation: A.**

### B03-3 — Stage of a timeout in the bot's errors and logs

**Context.** librumble reports which stage timed out (`ConnectStage`: resolution, TCP connect, TLS handshake, Mumble
handshake; `lib:src/connect.rs:160-183`). The bot's `ConnectError::Timeout` carries no stage, and its text "the server did
not answer in time" reaches the bot's `warn!` and near's debug log (§2.5). With the outer per-address window kept, the
library's stage is not reliably the error that comes back (§3.2: either timer may fire).

- **A — Unchanged (recommended).** No stage; texts and API unchanged. A stage can be added when near shows connection
  errors to users (no such surface at `6bb79e4`: `Event::ConnectFailed` is not forwarded).
- **B — Stage in a debug log only.** `dial` logs the library error before mapping it. To make the inner (staged) timer
  the one that fires, `dial` would pass the outer deadline as librumble's overall deadline, which then reports every
  timeout as `overall: true` ("the overall deadline passed"), a misleading text in that log. Small, no API change.
- **C — Stage in the public error.** For example `ConnectError::Timeout` becomes `TimedOut { stage }` with the bot's own
  stage enum (a breaking change of the bot's API, a major version) and texts naming the stage. Also needs the outer
  window removed or aligned so the staged error wins, which rewrites the address-loop tests WP-L03 kept on purpose
  (review M-1).

**Recommendation: A.**

---

## 11. Choices made without asking (following WP-L03 and established practice)

- **Pin `7416705`** (§2.1), the merge commit on librumble `main`, like every pin of the project.
- **`pin-project-lite` 0.2.17 → 0.2.19 in its own commit** (T1, §3.1): every earlier release is yanked, `deny.toml`
  denies yanked crates, and near already locks 0.2.19; a patch release of a crate the lockfile already holds, not a new
  dependency. If the owner prefers to hear about every lockfile move first, T1 waits for that answer.
- **Keep `try_addresses` and its outer window, the DNS timeout, the budget per address and "next address after any
  error"** (WP-L03 §7.2 "Kept", ADR-0050 D-9 A, review M-1).
- **Pass the bot's handshake deadline as librumble's `Timeouts::deadline`** to `Connection::establish` (§3.3), so the
  handshake and the `ServerConfig` wait share one instant as before.
- **`_` arms keep the library's text** (§3.2, §3.3) instead of inventing a bot text for an unknown error.
- **`Actor::keepalive` becomes `Live::keepalive_tick`** rather than an associated function or an `#[expect]` (§3.4).
- **Corrected wording only for m-8** (§3.6), behaviour unchanged (ADR-0050 Consequences: "its budget documentation
  wording is corrected in its next WP").
- **Follow-ups** (to be listed in `docs/WP-B03.md`; near gets a row only if one concerns it):
  - F-B03-1: WP-L04 (allocation-free voice) is a later pin move of its own, when it is merged.
  - F-B03-2: the actor's `select!` is unbiased, so a pong and the fifth keep-alive tick ready in the same poll can be
    handled in either order (§3.4). The window is one poll at the 25th second of silence; a dedicated look at the
    actor loop's arm order, if ever wanted, is its own package.
  - F-B03-3 (only under B03-1 A): the shutdown and reconnect sites of §2.4.

---

## 12. Verification done while planning

On scratch copies outside the repositories (own `CARGO_TARGET_DIR`, `CARGO_BUILD_JOBS=2`, deleted afterwards; nothing
committed or pushed), 2026-12-05:

| Step | Result |
| --- | --- |
| `cargo deny check` on the bot's lockfile of `a299bd6` (and after T2's update alone) | **fails**: `error[yanked]` for `pin-project-lite` 0.2.17 (§3.1) |
| `cargo update -p mumble-client` after the rev edit (T2) | the lockfile changes listed in §3.1, nothing else |
| `cargo update -p pin-project-lite` (T1), then `cargo deny check` | 0.2.17 → 0.2.19; `advisories ok, bans ok, licenses ok, sources ok` |
| Prototype of §3.2-§3.4 (`dial`, `establish_with`, `Live::keepalive_tick`, `Timeouts::to_link`): 3 files, +92 −91 | `cargo clippy -p mumble-bot --all-targets -- -D warnings` clean (no `unused_self`: the tick handler is a method of `Live`); `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` clean |
| `cargo test -p mumble-bot` on the prototype | **604 passed, 39 ignored** (conformance), 0 failed: the 605 of `main` minus the removed `handshake_bound_is_…` |
| `from_link(NoAddress)` (an arm `connect_address` never takes) | `Tcp` with the text "cannot connect to the server: the host name resolved to no address"; the library error is `Send + Sync`, so `io::Error::other` takes it |
| `establish` with `ping_interval = Duration::MAX` on the prototype | **panics**: "overflow when adding duration to instant" (tokio `src/time/instant.rs:161`), §2.4, B03-1 |
| A draft of `missed_keepalive_ticks_are_delayed_not_burst` (advance 22 s in one step, then 5 s) | passes on the prototype: one ping for the late tick, one more 5 s later |
| near at `6bb79e4` with the bot prototype patched in (`[patch]` to the scratch path), `cargo update -p mumble-bot -p mumble-bot-fake` | the lockfile changes listed in §6.1, nothing else |
| `cargo check -p near-mumble --all-targets`, `cargo test -p near-mumble` (`NEAR_TEST_REDIS=skip`) on that copy | pass with no change to near: 226 passed, 2 ignored |

Not run: the Murmur conformance suite (owner or reviewer, §5.4), near's `near` suite (T9 runs it), `cargo deny` on near
(T9).
