# WP-B04 — librumble-bot: align to librumble WP-L05 (voice transport policy and resync rule), then near

**Status:** revision 1 (planner), waiting for the adversarial review. Nothing in "Decisions for the owner" (§10) is
implemented before the owner answers.
**Owner's go.** ADR-0052 D-9 of librumble lets the bot align to WP-L05 "only when the owner says so, with an ADR-0014
D11 amendment" (`L05:decisions/ADR-0052-udp-transport-policy.md`, D-9). The owner chose on 2026-12-06, through the
coordinator, to do it now as a package of its own with WP-B03's pipeline (plan, adversary, owner decisions,
implementation, review, one Murmur conformance run by the reviewer). The D11 amendment itself is decision B04-1.
**Target repositories:** `librumble-bot` (branch `claude/b04-librumble-l05`, from `main` `b291c3f`, the merge of WP-B03,
Mello-Bot/librumble-bot#5), then `near` (its own branch, after this package's pull request is merged; §6).
librumble is not changed by this package.
**Upstream:** librumble `origin/main` `c1568222868fe0bec4d54435ce65cbb8b3f3b8e3`, the merge of WP-L05
(Mello-Bot/librumble#5), fetched on 2026-12-06 (`git fetch origin main`): it is the only merge after the bot's pin
`6132f2e` (root `Cargo.toml:14`), and nothing has landed after it. The pin moves to `c156822`.
**Inputs:** librumble `porting/plans/WP-L05-udp-transport-policy.md` (rev. 2, §2.1, §3.2-§3.5, §7.2) and its review;
`porting/decisions/ADR-0052-udp-transport-policy.md`; `porting/WP-L05.md` ("Consumer checks", "Deviations",
"Follow-ups"); the prototype `porting/prototypes/WP-L05-librumble-bot-alignment.diff`; the sources of
`mumble_client::transport` and `mumble_client::voice::ResyncRule`; this repository's
`docs/decisions/ADR-0014-librumble-bot.md` (D11 and its amendments), `docs/plans/WP-B03-librumble-l03-alignment.md`
(the model of this plan), `docs/WP-B03.md`, `docs/FOLLOW-UPS.md`; near `docs/process/WORKFLOW.md`,
`docs/process/LESSONS.md`, `docs/decisions/0023-mumble.md`, `docs/FOLLOW-UPS.md`.

Citation conventions. `bot:` is `crates/mumble-bot/` of this repository at `b291c3f`, `fake:` is
`crates/mumble-bot-fake/` at `b291c3f`; `lib:` is `crates/mumble-client/` of librumble at `c156822`; `L05:` is
librumble's `porting/` directory at `c156822` (read with `git show c156822:<path>`, the checkout untouched); `proto:`
is the prototype diff `L05:prototypes/WP-L05-librumble-bot-alignment.diff`, whose line numbers are those of the diff
file; `near:` is the near branch `claude/tender-turing-yan0p4` at `5078118` (read with git only). Upstream Mumble
(`mumble@ca092bfa`) is cited through WP-L05 §2.1, which read it; no upstream clone is on this machine, so those
citations are second-hand and marked "(via WP-L05 §2.1)".

---

## Decisions (owner)

Pending. The options, consequences and recommendations are in §10; the table is filled in when the owner answers.

| Decision | Recommended | Owner's answer |
| --- | --- | --- |
| B04-1 Replace D11's own rule with librumble's upstream rule (ADR-0052), tunnelled ping included; the conformance outage grows from 22 s to 35 s | **A** | — |
| B04-2 Which TCP pongs feed the transport rule | **A**, the keep-alive pongs only | — |
| B04-3 `UdpMode::TunnelOnly` (and a connection without a UDP path) | **A**, no policy and no tunnelled ping, as at `b291c3f` | — |

---

## 1. Goal, scope and non-goals

### Goal

librumble WP-L05 put the official client's voice-transport rule and crypt-resync rule into `mumble-client`
(`lib:src/transport.rs`, `lib:src/voice.rs:259-306`; ADR-0052). The bot has its own copies of both rules
(`bot:src/voice/udp.rs`), modelled on pymumble-typed rather than on the official client (ADR-0014 D11). WP-B04 moves
the bot's pin to WP-L05 and replaces its rules by the library's, **with the bot's public API unchanged** (types,
signatures, variants, `Display` texts); the documented behaviour of `UdpMode::Auto` changes, by an ADR-0014 D11
amendment (B04-1). Then near's pin moves to the result.

### In scope

1. librumble-bot:
   - the decisions recorded as an ADR-0014 amendment, and the register rows (T0);
   - the librumble pin `6132f2e` → `c156822` (T1);
   - the actor hands the server's `good` count of the keep-alive pongs to the voice task (T2, B04-2);
   - the voice task over `mumble_client::transport::TransportPolicy` and `mumble_client::voice::ResyncRule`, with the
     tunnelled ping of ADR-0052 D-10; `voice/udp.rs` keeps only the ping timestamps and the RTT matching (T3, B04-1,
     B04-3);
   - an end-to-end test of the fallback through the actor against the fake server (T4);
   - the Murmur conformance tests the rule changes, and one that proves D-10 against Murmur (T5);
   - the docs that describe the rule (`UdpMode::Auto`, README, module docs; in T3) and the work log (T6).
2. near (§6): the `mumble-bot`/`mumble-bot-fake` rev, the lockfile, an ADR-0023 amendment, the register rows, a pointer
   to this plan, `docs/PROGRESS.md`.

### Non-goals

- **No change of the bot's public API** (types, signatures, variants, texts). The transport state is not exposed
  (§3.10; follow-up F-B04-1).
- **No change to librumble.** Its own follow-ups of WP-L05 (`L05:WP-L05.md` "Follow-ups": a legacy ping encoder, how
  uMurmur and Grumble treat a tunnelled ping, the removal of `UdpFallbackPolicy`) stay there; the one that can reach
  near is registered as F-B04-2 (§11).
- **No persistence of the "UDP broken" mark.** The owner decided on 2026-11-06 that it lives in memory for the bot's
  runtime and is never persisted (ADR-0014 "Open", resolved; D11). ADR-0052 O-3 lets the consumer persist it; the bot
  keeps not doing so.
- **No runtime Force TCP.** The bot has no API to switch `UdpMode` during a connection, so `TransportPolicy::set_mode`
  is not used (§3.4).
- **No change to the keep-alive, the connection budget or the reconnect policy** (§3.7).
- F-B03-2 (the unbiased `select!` of the actor) is not touched.

---

## 2. Evidence

### 2.1 What the pin move brings (`git log 6132f2e..c156822` in librumble)

Fourteen commits, all of WP-L05: the plan and its review (`52613a9`, `07f87e0`, `3ffcabe`), ADR-0052 (`7063663`), the
code (`7c4e2bc`, `4ebae4d`, `15a109e`, `f7f299d`, `14f9f94`, `1876900`, `3944bf3`), the work log and the prototypes
(`ffc353f`, `9a358bf`), and the merge `c156822`.

- **No manifest or lockfile change.** `git diff --stat 6132f2e c156822 -- Cargo.toml Cargo.lock 'crates/*/Cargo.toml'`
  is empty; `crates/mumble-crypto` and `crates/mumble-proto` are unchanged (`git diff --stat` empty). Source changes are
  in `mumble-client` only: `src/transport.rs` (new, 930 lines), `src/voice.rs` (+129), `src/udp.rs`,
  `src/connection.rs`, `src/lib.rs`, `tests/transport_timeline.rs` (new).
- **Additive** (`L05:WP-L05.md` "Breaking changes for consumers: None"): module `transport` (`TransportMode`,
  `VoiceRoute`, `PingPlan`, `TransportState`, `FallbackCause` `#[non_exhaustive]`, `TransportChange`,
  `TransportPolicy`, `UDP_LOSS_AFTER`, `UDP_LOSS_PINGS`, `UDP_RECOVERY_PACKETS`); `voice::{ResyncRule, RESYNC_AFTER}`;
  `VoiceSession::encode_tunnel_ping_into`; `udp::UdpFallbackPolicy` `#[deprecated]`. The bot does not name
  `UdpFallbackPolicy` (`grep -rn UdpFallbackPolicy crates/` is empty), so no deprecation warning reaches its
  `-D warnings` gate.
- **The bot against it, unchanged.** WP-L05's consumer check (a) moved the bot of `a299bd6` (pre-WP-B03) to the WP-L05
  code `3944bf3` without a code change: no warning, 605 passed, 39 ignored (`L05:WP-L05.md` "Consumer checks").
  `c156822` adds only documents to `3944bf3` (`ffc353f`, `9a358bf`). That check predates WP-B03 and was not repeated on
  `b291c3f` here (§12); T1 repeats it.
- **Lockfile effect of T1, by reading:** the three git packages `mumble-client`, `mumble-crypto`, `mumble-proto` move
  from `6132f2e` to `c156822` (`bot:../../Cargo.lock:402-431`); no crates.io package moves, since no manifest changed.

### 2.2 The bot's rule at `b291c3f` (to be replaced)

| Part | Where | What it does |
| --- | --- | --- |
| Start | `bot:src/voice/task.rs:211-227`; `bot:src/voice/udp.rs` `UdpPolicy::new` | UDP, unless `known_broken` (an `Arc<AtomicBool>` per bot, memory only) is set, then the tunnel |
| UDP ping | `bot:src/voice/task.rs:256-258` (one at the start of the voice task), `:419-438` (`ping_tick`, at every `VoiceCommand::PingTick` the actor sends at its keep-alive tick, `bot:src/actor/live.rs:211-219`) | one encrypted ping per tick on either transport, encoded into the reused `datagram_out` (WP-B03 T5b) |
| Loss | `UdpPolicy::tick` (`bot:src/voice/udp.rs`, `LOSS_AFTER` 15 s) | on UDP, a tick that finds no good UDP pong for more than 15 s switches to the tunnel |
| Recovery | `UdpPolicy::on_pong` (`RECOVERY_PONGS` 2) | on the tunnel, two consecutive UDP pongs whose timestamps are outstanding switch to UDP; an unanswered ping or a stray pong resets the run |
| Mark | `bot:src/voice/task.rs:441-452` (`switched`) | `known_broken = (to == Tunnel)` at every switch |
| Resync | `bot:src/voice/udp.rs` `ResyncRule` (`RESYNC_AFTER` 5 s); `bot:src/voice/task.rs:483-502` | any `Decrypt(_)` error is a failure; a request when nothing decrypted for more than 5 s and the last request is more than 5 s old |
| RTT | `bot:src/voice/task.rs:507-512`; `udp.rs` (4 outstanding timestamps) | `BotStats::udp_rtt` from matched pongs |
| Server's `good` | `bot:src/actor/live.rs:374-376` | the actor reads only `ping.timestamp` of a TCP pong; the server's counters are not used |

`bot:src/voice/udp.rs` holds 13 unit tests (`grep -c '#\[test\]'`); `bot:src/voice/udp_tests.rs` 19 task-level tests
under paused time. The rule is documented in `bot:src/config.rs:102-111` (`UdpMode::Auto`) and `README.md:191-200`.

### 2.3 The library's rule (ADR-0052), in the bot's terms

From `lib:src/transport.rs:1-32, 143-478` and ADR-0052 D-1 to D-10:

- **Start** (`TransportPolicy::new`, `:318-329`): `Udp`, or `Fallback { RememberedBroken }` with the hint, or `Forced`
  under `TransportMode::ForceTcp`.
- **Pings** (`ping_plan`, `:352-354`): a UDP ping at every tick unless forced; a tunnelled ping while the route is the
  tunnel (D-10). The consumer calls `on_udp_ping_sent` after attempting a UDP ping (`:360-363`).
- **Signal** (`on_tcp_pong`, `:382-424`): at each TCP pong, the server's `good` (its count of our datagrams that
  decrypted) and the local `VoiceCryptState::good()`, counted as monotonic deltas (`Direction::count`, `:272-281`).
  Both sides count every datagram that decrypts, pings included (via WP-L05 §2.1: `ServerHandler.cpp:275-286`,
  Murmur `Server.cpp:986-990`).
- **Loss** (`Direction::stale`, `:285-287`): a direction that has not risen for more than `UDP_LOSS_AFTER` (20 s)
  **and** with at least `UDP_LOSS_PINGS` (4) UDP pings attempted since its last rise. Cause per direction.
- **Return**: both directions counted at least `UDP_RECOVERY_PACKETS` (4) since the fallback (`:411-422`).
- **Mark** (`TransportChange::memory_update`, `:237-247`): `Some(true)` only when a direction never rose since the
  start of the connection (upstream's condition, via WP-L05 §2.1 `ServerHandler.cpp:708-722`), `None` for a fallback
  after UDP worked both ways, `Some(false)` at a return.
- **Tunnelled ping** (D-10, a deliberate deviation from upstream): Murmur sends a client's voice over UDP until it
  receives any `UDPTunnel` message from it (via WP-L05 §2.1: `Server.cpp:1785-1795`, `:1099`, `:1038`), so a client
  that falls back without talking keeps receiving on a dead path. `TransportChange::FellBack` asks for one tunnelled
  ping at once (`:222-224`), and `ping_plan().tunnel` for one per tick while on the tunnel.
- **Resync** (`lib:src/voice.rs:264-306`): only `Decrypt(Rejected)` is a failure; `Decrypt(TooShort)` is neither
  failure nor good (upstream drops it before decrypting, via WP-L05 §2.1 `ServerHandler.cpp:261-263`); both clocks start
  at `new`.
- **Thresholds are fixed** public constants (ADR-0052 D-7), independent of the ping interval, as upstream's 20 s is
  (via WP-L05 §2.1 `ServerHandler.cpp:708-709`).

### 2.4 The prototype and what changed under it

`proto:` was written against the bot of `a299bd6` (code `dbd1b79`), before WP-B03: 6 files, +239 −407, `cargo test -p
mumble-bot` 595 passed, 39 ignored (`L05:WP-L05.md` "Consumer checks" (b)). Its shape is this plan's §3.2: the actor
sends `VoiceCommand::TcpPong { remote_good }` (`proto:209-219`), `UdpState` holds `TransportPolicy`, a `PingClock`
and the library's `ResyncRule` (`proto:293-312`), `ping_tick` follows `ping_plan()` (`proto:330-371`), `switched` takes
a `TransportChange` (`proto:400-430`), `datagram` maps the decrypt errors (`proto:431-479`), `voice/udp.rs` keeps only
`PingClock` (`proto:507-924`), and `udp_tests.rs` and `tests/conformance.rs` change as listed in `L05:WP-L05.md`.

What WP-B03 changed under it (`git log dbd1b79..b291c3f`):

| File of the prototype | Changed by WP-B03? | Consequence for the rebase |
| --- | --- | --- |
| `src/voice/udp.rs`, `src/voice/udp_tests.rs`, `src/voice/mod.rs`, `tests/conformance.rs` | no | the hunks apply as they are, with the corrections of §3 (conformance classifier, the tunnelled ping's timestamp) |
| `src/voice/task.rs` | yes: `4aa2e08` (T5b, the allocation-free hot path), `16a0c4d` (m-2), `f0f207f` (T6) | **`ping_tick` must keep `encode_ping_into` into `datagram_out`**: `proto:346-365` reverts to the owned `encode_ping`, which `the_udp_send_path_allocates_nothing` (`bot:src/voice/task.rs:1832-1851`) fails with 50 allocations (WP-B03 §12, rev. 3 mutant). `datagram` uses `decode_packet_raw_ref` and `RawSink::deliver_ref` at `b291c3f` (`:481-502`), not `decode_packet_raw`/`deliver` as in `proto:437-445`. The `UdpState` literal of the test `the_receive_pause_is_cleared_once_it_is_over` moved to `:1704-1713` |
| `src/actor/live.rs` | yes: `7b1cb75` (T5, `Live::keepalive_tick`), `f0f207f` | the pong capture is at `:374-376`; and B04-2 A replaces `proto:209-219` (§3.3) |

### 2.5 The public surface the change must keep

`config::UdpMode::{Auto, TunnelOnly}` (`bot:src/config.rs:95-114`, `#[non_exhaustive]`), `config::Timeouts`
(`:226-262`), `BotStats::udp_rtt` (`bot:src/stats.rs:130`), `Bot::play` and its doc (`bot:src/bot.rs:520-530`),
`event::Event` and `DisconnectReason` (no transport variant exists: `grep -in 'transport\|udp\|tunnel'
bot:src/event.rs` finds only "A transport error", `:225`), `ConnectionStatus`. The README snippets are doc tests.

### 2.6 near at `5078118`

- Pins `mumble-bot` and `mumble-bot-fake` at `b291c3f` (`near:Cargo.toml:39-40`); its lockfile has the three librumble
  git packages at `6132f2e` (`near:Cargo.lock:1863-1892`).
- near builds `VoiceConfig::default()` with only the channel count and the bandwidth set
  (`near:crates/near-mumble/src/config.rs`, `bot_config`): `UdpMode::Auto`, raw receive off, default `Timeouts`.
- **near-mumble reads nothing of the transport.** `git grep -i 'udp\|tunnel\|known_broken\|udp_rtt\|UdpMode'` in
  `crates/near-mumble` finds only `udp_peer: None` in test transports (`src/convert/tests.rs:403`,
  `src/pump/tests.rs:38`, `tests/stack.rs:79`, `tests/support/rig.rs:91`) and two helpers that count the `UDPTunnel`
  frames the fake received (`tests/stack.rs:257-269`, `tests/support/rig.rs:302-316`). With `udp_peer: None` the bot
  has no UDP path and creates no policy (§3.4, B04-3 A), so those counts do not change.
- `near:docs/process/CONFORMANCE.md:74-75` ("librumble-bot falls back to the TCP tunnel; either path satisfies step
  4") stays true. `near:docs/PROGRESS.md:325` records the WP-B01 conformance result ("nonce resync after 8 s and 22 s UDP
  outages"), a record of that run, not a description of the code.

---

## 3. Design (librumble-bot)

### 3.1 The pin move (T1)

- Root `Cargo.toml:14`: `rev = "6132f2e"` → `rev = "c156822"` (short form, as before; `c156822` is the merge commit on
  librumble `main`, by the convention WP-B03 §2.1 states).
- `cargo update -p mumble-client`: the three git packages move to `c156822`, nothing else (§2.1). The commit body lists
  the observed effect; any crates.io package that moves stops the task (a dependency change is the owner's).
- `cargo deny check` (the lockfile changes). No code change; the whole suites pass unchanged (expected 625 passed, 39
  ignored for `mumble-bot`, 186 for `mumble-bot-fake`, `docs/WP-B03.md` "Gates"), and `cargo clippy --all-targets -D
  warnings` shows no deprecation warning.

### 3.2 The voice task over `TransportPolicy` and `ResyncRule` (T3, B04-1 A)

Files: `bot:src/voice/task.rs`, `src/voice/udp.rs`, `src/voice/udp_tests.rs`, `src/voice/mod.rs` (module doc),
`src/config.rs` (doc of `UdpMode::Auto`), `README.md`.

```rust
// bot:src/voice/task.rs
use mumble_client::transport::{TransportChange, TransportMode, TransportPolicy, VoiceRoute};
use mumble_client::voice::{/* as before, */ ResyncRule};
use mumble_client::voice_crypto::DecryptError;
use super::udp::PingClock;

/// The datagram path of a connection with the policy and bookkeeping that go with it.
struct UdpState {
    path: DatagramPath,
    policy: TransportPolicy,   // was UdpPolicy
    clock: PingClock,          // the timestamps and the RTT matching the library leaves to the caller
    resync: ResyncRule,        // librumble's, was the bot's
    known_broken: Arc<AtomicBool>,
    rx: Vec<u8>,
    rtt: Welford,
    errored: bool,
    retry_at: Option<Instant>,
}
```

- **Creation** (`VoiceTask::new`, `bot:src/voice/task.rs:211-227`): `TransportPolicy::new(TransportMode::Auto,
  known_broken.load(Relaxed), now)`, `PingClock::new(now)`, `ResyncRule::new(now)`, `now` the same
  `tokio::time::Instant::now()` as at `b291c3f` (ADR-0052 D-4 A). `transport` comes from `udp.policy.route()` through a
  private `fn transport_of(VoiceRoute) -> VoiceTransport` (the bitrate planner's own type, `bot:src/voice/bitrate.rs`).
- **`ping_tick`** (`:419-438`), at the voice task's start and at every `VoiceCommand::PingTick`:
  1. `plan = udp.policy.ping_plan()`, `now = Instant::now()`, `timestamp = udp.clock.next(now)` (milliseconds since
     the connection, strictly increasing, as at `b291c3f`);
  2. if `plan.udp`: `datagram_out.clear()`, `session.encode_ping_into(timestamp, &mut datagram_out)`, then
     `path.try_send(&datagram_out)` (a send error is logged at debug as before), and `policy.on_udp_ping_sent(now)` after
     **any attempt**, whatever the send result (`lib:src/transport.rs:356-363`); an encoding error is logged at warn and
     not reported to the policy. The session is never legacy here: `build_session` refuses a non-protobuf session
     (`bot:src/voice/mod.rs`, `VoiceUnavailable::LegacyServer`), which is the guard `on_udp_ping_sent`'s doc asks for
     (`L05:WP-L05.md` "Deviations", first item);
  3. if `plan.tunnel`: `tunnel_ping(timestamp.max(1))` (below).
  The UDP send path stays free of allocations (WP-B03 D13, B03-5 A): `on_udp_ping_sent` and `PingClock::next` touch
  only fields.
- **`tcp_pong(remote_good: u32)`**, new, at `VoiceCommand::TcpPong`: without `udp` it returns (no UDP path, §3.4).
  Otherwise `udp.policy.on_tcp_pong(remote_good, session.crypt_state().good(), Instant::now())`, and a returned change
  goes to `switched`. The local count is read at the pong, as `TransportPolicy::observe` does (`:430-435`); the bot calls
  `on_tcp_pong` directly because the `Message` stays in the actor (§3.3).
- **`switched(change: TransportChange)`** replaces `switched(to: VoiceTransport)` (`:441-452`):
  - `self.transport` from the change (`FellBack` → `Tunnel`, `Recovered` → `Udp`);
  - `known_broken.store(b, Relaxed)` only for `Some(b) = change.memory_update()`; `None` leaves the mark (a fallback
    after UDP worked both ways);
  - `info!` with the cause and `remember` on a fallback, a plain line on a return (log texts are not asserted
    anywhere: `grep` of `bot:` tests and `near:crates`);
  - on `FellBack`, one tunnelled ping at once (`TransportChange::FellBack` doc, `lib:src/transport.rs:222-224`), with
    the timestamp of the last UDP ping (`udp.clock.last().max(1)`);
  - `replan()` as before (the tunnel's overhead lowers the bitrate).
- **`tunnel_ping(timestamp)`**, new: `out.reserve(MAX_UDP_PACKET_SIZE)`, `session.encode_tunnel_ping_into(timestamp,
  &mut out)`, `out.split().freeze()`, `lane.try_send(VoiceJob::Tunnel(packet))`: the same buffer and the same writer
  lane as tunnelled audio (`:697-710`). A full lane drops it with a debug line (a later tick sends the next one); an
  encoding error (only `LegacySendingNotSupported`, impossible here) is a warn line with `out` unchanged.
  **Never timestamp 0** (`.max(1)` at both call sites): a protobuf `Ping` with timestamp 0 encodes to the one type byte
  (proto3 omits the default), and both the fake and, per its sources, Murmur drop a `UDPTunnel` payload shorter than 2
  bytes (`fake:src/voice.rs:10-11, 115-117`, from `Server.cpp:1780-1812` at `08ac9b7`). Whether Murmur clears its UDP
  flag before that length check is not settled by the sources at hand (§9), so the bot never relies on it. The first
  ping of a connection is the only one whose timestamp is 0 (`PingClock`, `[0, 1, 5000, ...]`), and it is a
  tunnelled ping only at a remembered-broken start.
- **`datagram`** (`:454-517`), mapping of the decode result (`lib:src/voice.rs:266-279`):
  - `Ok(event)` → `resync.on_decrypted(now)`; a `Ping` event goes to `udp.clock.pong(timestamp, now)` for the RTT
    (`stats.set_udp_rtt` as before), audio to the raw sink as at `b291c3f` (`decode_packet_raw_ref`,
    `deliver_ref`);
  - `Err(Decrypt(Rejected))` → `resync.on_decrypt_failure(now)`, and a `true` sends `build_resync_request()` through
    the actor as before;
  - `Err(Decrypt(TooShort))` → nothing (a change, §4 row 10);
  - any other `Err` (decrypted, not decodable) → `resync.on_decrypted(now)`.
  A pong no longer switches anything: the transport changes only at a TCP pong.
- **`voice/udp.rs`** keeps `PingClock { connected, outstanding: [Option<(u64, Instant)>; 4], next_slot, last_timestamp }`
  with `new(now)`, `next(now) -> u64`, `last() -> u64`, `pong(timestamp, now) -> Option<Duration>` (`proto:583-735`);
  its module doc points to the library for the rules. `UdpPolicy`, `PingPlan`, `PongOutcome`, `LOSS_AFTER`,
  `RECOVERY_PONGS`, the bot's `ResyncRule` and `RESYNC_AFTER` go, with their 10 tests; the three `PingClock` tests stay
  (renamed as in `proto:783-923`).

### 3.3 The actor hands the keep-alive pongs to the voice task (T2, B04-2 A)

Files: `bot:src/actor/live.rs`, `src/correlate.rs`, `src/voice/mod.rs`, `src/voice/task.rs` (the arm).

```rust
// bot:src/voice/mod.rs
pub(crate) enum VoiceCommand {
    // ...
    /// The pong of a keep-alive ping arrived with the server's count of the bot's datagrams that decrypted (absent:
    /// 0): the voice task applies the transport rule.
    TcpPong { remote_good: u32 },
    // ...
}

// bot:src/correlate.rs
impl Closed {
    /// Whether the closed entry was a keep-alive ping (no command waits for it).
    pub(crate) fn is_keepalive(&self) -> bool { self.command.is_none() }
}
```

- `handle_inbound` (`bot:src/actor/live.rs:361-433`) keeps the pong's `good` with its timestamp:
  `pong = Some((ping.timestamp, ping.good))` at `:374-376`.
- `on_pong(live, timestamp, good)` (`:437-461`): in the `PongResult::Closed(closed)` arm, when `closed.is_keepalive()`,
  `live.voice.notify(VoiceCommand::TcpPong { remote_good: good.unwrap_or(0) })` (absent = 0, as upstream's
  `msg.good()`, `lib:src/transport.rs:371-372`). The barrier pongs of commands (D1) are not handed over; nor are
  `Unknown` and `Lost` pongs. `notify` (not `notify_control`): one per keep-alive interval, like `PingTick`.
- Why only keep-alive pongs (B04-2 A, §10): they are exactly the pongs upstream evaluates (the official client sends no
  other `Ping`, via WP-L05 §2.1 `ServerHandler.cpp:614-674, 689-733`), and the cadence the library's timeline tests
  prove (`lib:tests/transport_timeline.rs`, one pong 50 ms after each keep-alive tick). Barrier pongs come at the
  command rate, up to 32 in flight (`ResourceLimits::max_in_flight`, `bot:src/config.rs:312`), and the voice task's
  command channel holds 16 with 2 reserved for `CryptSetup` and `Close` (`bot:src/voice/mod.rs:60-64`): a burst of
  pongs handed over one by one fills it, and `VoiceLink::play` then answers `PlayError::NotConnected`
  (`bot:src/voice/mod.rs:312-327`) and `notify` drops a `PingTick`, a `Bandwidth` or a `ServerBandwidth` with a warn
  line (`:334-343`). The prototype hands every pong over (`proto:209-219`) and has that defect; T2's test
  `a_burst_of_barrier_pongs_does_not_crowd_out_a_play` pins it.
- Until T3 the voice task's arm for `TcpPong` does nothing, so T2 changes no behaviour (§8).
- A `TcpPong` lost to a full channel loses no information: the counters are cumulative and the next pong's deltas
  include it (`Direction::count`, `lib:src/transport.rs:269-281`); it delays the evaluation by one interval.

### 3.4 `TunnelOnly` and connections without a UDP path (B04-3 A)

`UdpState` exists only with a datagram path: `UdpMode::TunnelOnly`, a transport without an address (the in-memory
connector), or a socket that could not be bound leave `TaskParts::udp` at `None` (`bot:src/voice/mod.rs`, `start`;
`bot:src/voice/task.rs:92-93`). Then, as at `b291c3f`: no policy, no UDP ping, **no tunnelled ping**, voice on the
tunnel, `TcpPong` ignored. Such a bot never sends a datagram, so Murmur never learns a UDP address for it and sends its
voice over TCP already (via WP-L05 §2.1: `Server.cpp:1099` needs a known address); the upstream client in TCP mode
sends neither a UDP nor a tunnelled ping (via WP-L05 §2.1, #7302). The prototype does the same (`L05:WP-L05.md`
"Deviations", last item). The alternative, a `ForceTcp` policy whose plan asks for a tunnelled ping every tick
(ADR-0052 D-10's letter), is B04-3 B.

### 3.5 Timing with the default settings

Ticks every 5 s; `r` is the round trip of a TCP ping. The policy is created in `voice::start`, just before the
`KeepAlive` (`bot:src/actor/live.rs:98-136`), so the keep-alive pong of the 20 s tick is `20 s + r` after the policy's
start. Derived from `lib:src/transport.rs:272-287, 382-424` and the library's timelines (`L05:WP-L05.md`, timeline
table).

| Case | `b291c3f` (D11) | After (ADR-0052, B04-2 A) |
| --- | --- | --- |
| UDP blocked from the start, no mark | fallback at the 20 s tick (the first tick more than 15 s after the start); marked | fallback at the 20 s keep-alive pong (`20 s + r`; five pings attempted: the voice task's first and four ticks); marked (`remember: true`) |
| UDP breaks in mid-connection | at the first tick more than 15 s after the last good UDP pong: 15-20 s after it | at the first keep-alive pong more than 20 s after the last observed rise, with four pings since: 20-30 s after the last datagram that got through; **not marked** |
| Return after a fallback | two consecutive good pongs: 5-10 s | four good datagrams each way since the fallback; with one ping (and one echo) per tick, 15-20 s |
| Remembered-broken start, UDP works | the second good pong, at the 5 s tick | the pong that shows four each way: the 15 s keep-alive pong (pings at 0, 5, 10, 15 s) |
| Round trip of UDP above 5 s | never returns (an unanswered ping resets the run) | returns (counters, no matching) |
| Process stall or suspend over 15 s, TCP alive | fallback at the first tick after it, marked | no fallback: one ping since the last rise (the ping gate, `UDP_LOSS_PINGS`) |
| While on the tunnel | one UDP ping per tick | one UDP ping and one tunnelled ping per tick; one tunnelled ping at the fallback; at a remembered-broken start, one with the voice task's first ping |

**Non-default `Timeouts::ping_interval` `p`.** `UDP_LOSS_AFTER` and `UDP_LOSS_PINGS` are fixed (D-7), so the loss
needs `max(20 s, 4 p)` of silence (checked at keep-alive pongs) and the return four pings, `≈ 4 p`. At `b291c3f` it was
the first tick after 15 s and two ticks. `p = Duration::MAX` (B03-1 C: no keep-alive) sends only the first ping and
never falls back, as at `b291c3f`. near keeps the defaults (§2.6).

**The relay outage of the conformance suite.** The relay drops both directions from the pause `P`
(`bot:tests/conformance.rs:599-651`). The speaker plays throughout, so the server's count rises until `P`; the local
count rises with the ping echoes, the last one sent at `T_k ≥ P - 5 s` and observed at its pong (`T_k + r`) or at the
next (`T_k + 5 s + r`). The fallback is the first keep-alive pong more than 20 s after the last observed rise of a
direction: between `P + 15 s` and `P + 30 s`. At `b291c3f` it was the first tick more than 15 s after the last good pong
(`P - 5 s` to `P`): between `P + 10 s` and `P + 20 s`. Hence:

| Outage | `b291c3f` | After |
| --- | --- | --- |
| 8 s (`udp_outage_below_the_grace_period_is_repaired`) | never a fallback (< 10 s) | never a fallback (< 15 s) |
| 22 s (`udp_outage_beyond_the_grace_period_is_repaired`) | always a fallback (≥ 20 s), 2-12 s on the tunnel | a fallback **only sometimes** (15-30 s): the test's `end > during` assertion would be flaky |
| 35 s (proposed) | — | always a fallback, with at least 5 s on the tunnel for the listener to hear it |

That is the 22 s → 35 s of `L05:WP-L05.md` "Follow-ups" and B04-1: the outage must exceed the latest fallback (30 s)
by enough tunnelled voice for the assertion. The test helper's classifier changes from "below 15 s: stays on UDP" to an
honest three-way rule (§5.4).

### 3.6 The tunnelled ping and Murmur's downstream

Under B04-1 A, a bot that falls back sends a `UDPTunnel` ping at once and one per tick while on the tunnel. On Murmur
the first one moves the bot's downstream to TCP (via WP-L05 §2.1: the flag `aiUdpFlag` drops on any tunnelled
message, `Server.cpp:1785-1795`, and only UDP audio sets it back, `:1038`). Consequences:

- A silent bot with raw receive (a listener or recorder) receives the channel's voice again after its fallback; at
  `b291c3f` it kept receiving nothing until it talked or reconnected. T5's new conformance test proves it on Murmur.
- A bot that does not receive (near's: raw receive off) now receives the channel's voice over its TLS connection
  during a fallback and drops it in the actor (`bot:src/actor/live.rs:514-528`, `tunnel_packet` without a sink). At
  `b291c3f` the same happened as soon as the bot played anything through the tunnel, since any tunnelled audio clears
  the flag; near's bots are music players, so the cost is the one they already had while playing.
- About a dozen bytes per 5 s on the TCP connection; `UDPTunnel` is not rate-limited by Murmur (`fake:src/ratelimit.rs:1-8`
  lists the rate-limited types after `Messages.cpp`), and a tunnelled ping is not a TCP `Ping`, so it creates no FIFO
  entry, no liveness count and no pong (Murmur decodes and drops it, via WP-L05 §2.1 `Server.cpp:1798-1816`; the fake
  drops it too, `fake:src/voice.rs:115-131`).
- On a non-Murmur server the reaction to a tunnelled ping is unverified (ADR-0052 R-1): F-B04-2.

### 3.7 The keep-alive, the connection budget and reconnects

- **Keep-alive** (WP-L03's `KeepAlive`, `bot:src/actor/live.rs:202-221`, `:437-440`): unchanged. The policy never ends
  a connection; a dead TCP path still ends at the fifth tick and takes the voice task with it. The forwarding of §3.3
  sits after `live.keepalive.on_pong()` and changes nothing in the liveness count.
- **Connection budget** (D25): untouched. The transport rule opens no TCP connection and causes no reconnect; the
  tunnelled ping travels on the existing connection.
- **Reconnects** (D6): each connection gets a fresh policy, `PingClock` and `ResyncRule`; the `known_broken` flag is the
  one thing that crosses connections, as at `b291c3f`, with the new meaning of §3.2 (set only when a direction never
  worked in the connection, cleared at a return, left alone by a mid-connection fallback).
- **The TCP pings' counters** (`PingSource`, `CryptCounters`) are unchanged: the voice task publishes them after each
  datagram as before.

### 3.8 Error model

No new error type or variant. Encoding failures of a ping are warn lines as at `b291c3f`; a full voice lane drops a
tunnelled ping with a debug line; a full command channel drops a `TcpPong` with `notify`'s warn line (§3.3).
`PlayError`, `PlaybackEnd`, `VoiceUnavailable` and `DisconnectReason` are unchanged.

### 3.9 Concurrency, ownership, cancellation

- `TransportPolicy`, `PingClock` and `ResyncRule` are plain values owned by the voice task inside `UdpState`; nothing
  is shared, no lock is added (`lib:src/transport.rs:296-298`: "a plain value owned by the task that runs the
  connection").
- The actor-to-voice path is the existing bounded `mpsc` command channel (`CHANNEL_CAPACITY` 16); `TcpPong` adds one
  message per keep-alive interval, as `PingTick` does. No task, channel or timer is added.
- `known_broken` stays an `Arc<AtomicBool>` owned by the actor for the bot's lifetime and written by the voice task
  (`Relaxed`, as at `b291c3f`: one writer at a time, read only when the next voice task starts).
- Cancellation: unchanged. The voice task ends with its connection (`Close`, or the actor dropping its end); the policy
  ends with it. Every method of the library's types is synchronous and has no `.await` (`lib:src/transport.rs`,
  ADR-0052 "Consequences").
- Clock: `tokio::time::Instant::now()` at each call site, so the paused-clock tests drive the rule (ADR-0052 D-4 A).

### 3.10 Public API diff

None for `mumble-bot` and `mumble-bot-fake` (types, signatures, variants, texts). Doc changes of public items:
`UdpMode::Auto` (the rule, its numbers, the tunnelled ping, the mark), README "UDP and the TCP tunnel". Internal items
removed: `UdpPolicy`, `PingPlan`, `PongOutcome`, `LOSS_AFTER`, `RECOVERY_PONGS`, the bot's `ResyncRule` and
`RESYNC_AFTER` (all `pub(super)`). Internal items added: `PingClock` (`pub(super)`), `VoiceCommand::TcpPong`
(`pub(crate)` enum), `Closed::is_keepalive` (`pub(crate)`), `VoiceTask::{tcp_pong, tunnel_ping}`, `transport_of`
(private). `mumble-bot-fake` needs no change.

The transport state (`TransportState`, `FallbackCause`) stays internal: no consumer asks for it (near reads nothing of
the transport, §2.6). Exposing it later is additive (a `BotStats` field or an `Event` variant; `Event` is
`#[non_exhaustive]`), registered as F-B04-1.

### 3.11 Documentation

- `UdpMode::Auto` (`bot:src/config.rs:102-111`): starts on UDP unless the bot's in-memory mark is set; a UDP ping with
  every keep-alive, also on the tunnel; the official client's counters, checked at keep-alive pongs: fallback when a
  direction has not risen for more than 20 s while four pings went out (about 20 s on a path broken from the start,
  20-30 s after a break), return after four good datagrams each way (about 15-20 s); the mark only when a direction
  never worked in the connection; a tunnelled ping while on the tunnel so that the server moves the bot's incoming
  voice to TCP; the thresholds do not scale with `ping_interval`. librumble's `transport::TransportPolicy` named as the
  implementation.
- README `:191-200`: the same in prose; `TunnelOnly` and the in-memory connector as before.
- Module docs of `voice` (`bot:src/voice/mod.rs:9-11`) and `voice::task` (`bot:src/voice/task.rs:1-12`), and the comment
  of the UDP receive error (`:466-469`: "the policy finds out ... by the missing pongs" becomes "by the counters"). The
  comment of `keepalive_tick` (`bot:src/actor/live.rs:217`).
- `Bot::play` (`bot:src/bot.rs:526-527`) stays true and unchanged.

---

## 4. Behaviour changes, one by one

| # | Aspect | Before (`b291c3f`) | After | Observable? | Proved by |
| --- | --- | --- | --- | --- | --- |
| 1 | Signal | UDP pongs matched to outstanding pings | the server's `good` from keep-alive pongs and the local crypt `good` (every datagram that decrypts, voice included) | timing only | `stays_on_udp_while_both_directions_count`; the changed `udp_tests` of §5.1 |
| 2 | Loss at the start | first tick > 15 s after the start (20 s) | the 20 s keep-alive pong, `20 s + r` | same instant up to `r` | `falls_back_at_the_20s_pong_when_nothing_is_received` (task), `udp_blocked_from_the_start_falls_back_and_pings_through_the_tunnel` (fake, T4) |
| 3 | Loss in mid-connection | 15-20 s after the last good pong | 20-30 s after the last datagram counted | yes, up to 10 s more voice lost | `mid_connection_break_falls_back_and_recovers` (fallback at the 35 s pong); conformance `udp_outage_beyond_the_grace_period_is_repaired` (35 s) |
| 4 | Return | two consecutive pongs, 5-10 s | four each way, 15-20 s | yes, longer on the tunnel | `mid_connection_break_…` (return at 55 s), `a_lossy_path_returns_once_four_echoes_arrived`, `known_broken_server_starts_on_tunnel_after_reconnect_and_recovers` (15 s) |
| 5 | Long UDP round trip (> tick) | never returns | returns | yes | `a_lossy_path_returns_once_four_echoes_arrived` (echoes late and missing); the library's `a_lossy_path_does_not_flap` |
| 6 | Stray pong | resets the run of good pongs | counts as a good datagram; no RTT sample | timing only | `a_stray_pong_is_not_a_round_trip` |
| 7 | Mark | set at every fallback, cleared at every return | set only when a direction never rose in the connection; cleared at a return; left by a mid-connection fallback | yes: the next connection starts on UDP after a mid-connection break | `mid_connection_break_…` (`!broken`), `known_broken_is_not_persisted`, `falls_back_at_the_20s_pong_…` (`broken`) |
| 8 | Tunnelled ping | none | one at the fallback, one per tick on the tunnel, one at a remembered-broken start; timestamp never 0 | yes, on the wire (`UDPTunnel` Ping) | `udp_pings_continue_while_on_tunnel` (4), `falls_back_at_the_20s_pong_…` (1 at the move), `known_broken_server_starts_…` (1 at the start, timestamp ≥ 1), T4's fake test; conformance `a_silent_listener_hears_through_the_tunnel_after_its_udp_breaks` |
| 9 | Murmur's downstream to a silent bot during a fallback | stays on the dead UDP path | moves to TCP | yes | conformance `a_silent_listener_hears_…` (T5), with its mutant |
| 10 | Resync | any decrypt error counts | only `Rejected`; `TooShort` ignored | barely (a datagram under the header size) | `a_datagram_shorter_than_a_header_asks_for_no_resync`; unchanged `resync_request_follows_upstream_5s_rule`, `a_good_datagram_postpones_the_resync_request`, `a_long_outage_is_repaired_by_the_resync_through_the_actor` |
| 11 | Pongs the actor hands to the voice task | none | keep-alive pongs, with `good` (absent = 0) | internal | `a_keepalive_pong_hands_the_servers_count_to_the_voice_task`, `a_barrier_pong_is_not_handed_to_the_voice_task`, `a_burst_of_barrier_pongs_does_not_crowd_out_a_play` (T2) |
| 12 | Stall or suspend > 15 s | fallback and mark | none | yes | the library's `a_stall_without_pings_is_not_a_loss`, `suspend_like_gap` (not repeated in the bot) |
| 13 | Non-default `ping_interval` | 15 s at ticks, two pongs | `max(20 s, 4 p)`, four pings | yes, for such configurations | documented (§3.11); the library's constants tests |
| 14 | `TunnelOnly`, no UDP path | no UDP, no ping | the same (B04-3 A) | no | `tunnel_only_has_no_udp_socket_and_no_udp_ping` (exactly 4 `UDPTunnel` frames, unchanged), `a_connection_without_udp_sends_no_tunnelled_ping` (T3) |
| 15 | RTT statistics | from matched pongs | the same (`PingClock`) | no | `crypt_counters_and_rtt_are_published_for_the_pings`, `the_rtt_is_measured_from_the_matching_ping` |
| 16 | Allocations of the UDP send path | 0 per ping and per frame | 0 | no | `the_udp_send_path_allocates_nothing` (unchanged; kills the prototype's owned `encode_ping`) |
| 17 | Logs | "no UDP pong for too long", "UDP pongs are back" | the fallback with its cause and `remember`; "UDP works again" | logs only | none asserts log text |
| 18 | Dependency graph | librumble `6132f2e` | `c156822`; no crates.io change | build only | `cargo deny check` |

---

## 5. Tests (librumble-bot)

### 5.1 Existing tests

- **Removed with the bot's rules** (`bot:src/voice/udp.rs` tests): `starts_on_udp_unless_known_broken`,
  `udp_has_fifteen_seconds_of_grace_and_falls_back_at_the_first_tick_after`, `a_good_pong_renews_the_grace`,
  `recovery_needs_two_consecutive_good_pongs`, `an_unanswered_ping_resets_the_run_of_good_pongs`,
  `a_pong_that_is_not_outstanding_resets_the_run`, `a_lossy_path_does_not_flap`, `resync_waits_for_five_quiet_seconds`,
  `resync_requests_are_five_seconds_apart`, `a_good_datagram_postpones_the_resync` (10). Their subjects are tested in
  librumble (`lib:src/transport.rs` tests 25, `lib:src/voice.rs` resync tests 3, `lib:tests/transport_timeline.rs` 8;
  `L05:WP-L05.md` "Verification").
- **Kept, on `PingClock`:** `timestamps_are_milliseconds_since_the_connection_and_strictly_increase` (with `last()`),
  `the_rtt_is_measured_from_the_matching_ping` (with a stray timestamp), `only_the_last_four_pings_stay_outstanding`
  (`proto:783-923`).
- **Changed in `bot:src/voice/udp_tests.rs`** (`proto:925-1196`, rebased): the rig's `tick_at` follows each tick with
  the TCP pong carrying the server's count (`self.server.crypt.good()`), as the actor does after T2, and its collector
  records tunnelled pings instead of panicking on them (`bot:src/voice/udp_tests.rs:174-181`). Renamed or re-timed:
  `no_fallback_within_15s_grace` → `no_fallback_within_20s`; `falls_back_after_15s_without_good_pong_at_start` →
  `falls_back_at_the_20s_pong_when_nothing_is_received` (marked; one tunnelled ping at the move);
  `mid_connection_break_falls_back_and_recovers` (no change through the 30 s pong, fallback at the 35 s pong, not
  marked, return at the 55 s pong); `a_transient_receive_error_does_not_stop_udp_from_recovering` (return at the 20 s
  pong); `a_single_receive_error_is_retried_at_once` (asserts the two pongs read, `crypt.good == 2`);
  `udp_pings_continue_while_on_tunnel` (+ four tunnelled pings); `single_pong_on_lossy_path_does_not_switch_back` →
  `a_lossy_path_returns_once_four_echoes_arrived`; `mismatched_pong_resets_consecutive_good` →
  `a_stray_pong_is_not_a_round_trip`; `known_broken_server_starts_on_tunnel_after_reconnect_and_recovers` (one
  tunnelled ping at the start, with a timestamp ≥ 1; return at the 15 s pong).
- **Pass unchanged through the new rule** (checked by reading against §3.5): `udp_used_from_the_start`,
  `repeated_receive_errors_are_limited_to_one_attempt_per_second`,
  `a_play_whose_caller_is_gone_leaves_the_running_playback_alone`, `known_broken_is_not_persisted` (fallback
  `CannotReceive` at the 20 s pong: the server counts the pings, no echo comes back, so the local count never rose and
  the mark is set), `bitrate_recomputed_on_transport_switch` (the same fallback), `crypt_counters_and_rtt_are_published_for_the_pings`,
  `a_decrypt_iv_resync_of_the_server_is_counted`, `resync_request_follows_upstream_5s_rule` (24-byte garbage is
  `Rejected`), `a_good_datagram_postpones_the_resync_request`, `a_long_outage_is_repaired_by_the_resync_through_the_actor`;
  every test of `bot:src/voice/task.rs` (its rig has no UDP path, `:764-821`), the allocation tests (`:1832-1930`), and
  `tests/voice_udp.rs` (real time, under a second, far below 20 s).
- `the_receive_pause_is_cleared_once_it_is_over` (`bot:src/voice/task.rs:1702-1725`) builds a `UdpState` literal: it gains
  the `clock` field and the library's types.

### 5.2 Added tests, with the mutant each one kills

Each mutant runs on a scratch copy with its own `CARGO_TARGET_DIR` (LESSONS L9, L10, L11, L18); the result goes into
the commit body. When the disk has no room for a copy, the mutant is skipped and the commit body says so (L18).

| Test | Task, place | Asserts | Kills |
| --- | --- | --- | --- |
| `a_keepalive_pong_hands_the_servers_count_to_the_voice_task` | T2, `bot:src/actor/live.rs` tests (`Live::detached`, `:150-181`, with a `VoiceLink::Running` whose command receiver the test holds) | `keepalive_tick(Tick::Ping)`, then `handle_inbound` with the pong `Ping { timestamp, good: Some(7) }`: the receiver holds `PingTick`, then `TcpPong { remote_good: 7 }`; a second round with `good: None` gives `remote_good: 0` | no forwarding; `good` read from another field; `unwrap_or` of another value |
| `a_barrier_pong_is_not_handed_to_the_voice_task` | T2, same place (a command entry in the FIFO, as `bot:src/actor/commands.rs:953-1007` builds them) | the barrier pong closes the window and the receiver holds no `TcpPong` | forwarding every pong (the prototype) |
| `a_burst_of_barrier_pongs_does_not_crowd_out_a_play` | T2, same place | 32 command windows closed by their pongs while the voice task does not run, then `VoiceLink::play`: the play request reaches the command channel (not answered `NotConnected`) | forwarding every pong: after 14 `TcpPong` only the reserve of 2 is left, and the play is refused (§3.3) |
| `stays_on_udp_while_both_directions_count` | T3, `bot:src/voice/udp_tests.rs` | five minutes of ticks, every ping answered and counted, a playback running: never a tunnelled ping, the mark never set, audio only over UDP | `remote_good` passed as 0 or as the local count; `on_tcp_pong` fed the previous tick's counters |
| `a_datagram_shorter_than_a_header_asks_for_no_resync` | T3, `udp_tests.rs` | at 6 s a 3-byte datagram: no request; then a 24-byte one that does not decrypt: one request | `Decrypt(_)` mapped to `on_decrypt_failure` (the `b291c3f` arm) |
| `a_connection_without_udp_sends_no_tunnelled_ping` | T3, `bot:src/voice/task.rs` tests (rig without a UDP path) | ten `PingTick` and `TcpPong { remote_good: 0 }` over 60 s of paused time: the lane holds no ping, a playback's frames all arrive | a `ForceTcp` policy for a connection without UDP (B04-3 B) |
| changed `falls_back_at_the_20s_pong_when_nothing_is_received` | T3 | marked; exactly one tunnelled ping right after the move | `known_broken` ignoring `memory_update`; no tunnelled ping at `FellBack` |
| changed `mid_connection_break_falls_back_and_recovers` | T3 | no fallback through the 30 s pong, fallback at the 35 s pong, `!broken`; return at the 55 s pong | `known_broken.store(to == Tunnel)` (the `b291c3f` rule); `on_udp_ping_sent` not called (never falls back) |
| changed `known_broken_server_starts_on_tunnel_after_reconnect_and_recovers` | T3 | a tunnelled ping at the start whose timestamp is ≥ 1 | `.max(1)` dropped (timestamp 0) |
| `the_udp_send_path_allocates_nothing` (unchanged) | T3 | 0 allocations for 50 frames and 50 pings | `ping_tick` through the owned `encode_ping` (`proto:356`) |
| `udp_blocked_from_the_start_falls_back_and_pings_through_the_tunnel` | T4, `bot:tests/voice_udp.rs`, `#[tokio::test(start_paused = true)]` | a bot of the fake backend whose UDP peer is a bound socket the test never reads (`set_udp_peer`, `tests/support/mod.rs:65`): no `UDPTunnel` frame before the fallback; at the **25 s** keep-alive pong a tunnelled `Ping` (timestamp ≥ 1) arrives at the fake, then one per tick; a playback started afterwards arrives as tunnelled audio | the actor not forwarding (no fallback ever); no tunnelled ping at the move; `plan.tunnel` ignored at ticks |

Why 25 s in the fake test and 20 s at the task level: the fake answers a TCP ping in zero virtual time and the policy
starts in the same instant as the keep-alive, so the 20 s pong is exactly 20 s after the start, which is not "more
than 20 s" (`Direction::stale`, `lib:src/transport.rs:285-287`); the 25 s pong is the first. With any round trip, as in
the task rig (10 ms settles) and on a real network, it is the 20 s pong. WP-L05's review made the same point for its
timelines (R5-05). The test asserts 25 s and says why in a comment.

The fake test runs with a real UDP socket under the paused clock. tokio advances a paused clock whenever the runtime
has nothing to do, whatever IO is registered; the socket never receives anything (the peer never answers, and loopback
reports no error for a bound port), so nothing races the clock. The test fails, never passes silently, if a datagram
arrives (§9).

### 5.3 Gates (every task)

One `&&`-chained command (LESSONS L12), `CARGO_BUILD_JOBS=2`:

`cargo fmt --check && cargo clippy -p mumble-bot --all-targets -- -D warnings && cargo clippy -p mumble-bot-fake --all-targets -- -D warnings && RUSTDOCFLAGS='-D warnings' cargo doc --no-deps && cargo test -p mumble-bot && cargo test -p mumble-bot-fake`

plus `cargo deny check` in T1 (the only lockfile change). The whole `mumble-bot` suite runs before every commit of T1-T5
(LESSONS L6, L14); README doc tests included. T5 also compiles the conformance binary (`cargo test -p mumble-bot --test
conformance --no-run`).

Expected counts (`mumble-bot`, 625 passed and 39 ignored at `b291c3f`): T1 625; T2 628 (+3); T3 621 (−10 removed, +3
added); T4 622; T5 622 passed, 40 ignored (one conformance test added). `mumble-bot-fake` stays at 186.

### 5.4 Murmur conformance (reviewer, Docker, once; `CLAUDE.md` "Commands")

The package touches voice and the transport, so the reviewer runs the suite once against the pinned image, on a
loopback port, never a live server: `conformance_setup`, the suite with `--skip
reconnect_storm_without_a_budget_is_banned`, then the control alone on a restarted container.

T5 changes and adds:

- `udp_outage_beyond_the_grace_period_is_repaired`: the outage 22 s → **35 s** (§3.5), and its doc ("a bot falls back
  ... 20 to 30 seconds after the last datagram that got through"). Runs about 13 s longer.
- `udp_outage_is_repaired` (the helper, `bot:tests/conformance.rs:711-801`): the classifier becomes three-way, as the
  rule guarantees: below 15 s, assert no tunnelled voice during the outage; from 30 s on, assert tunnelled voice
  (`end > during`); in between, `panic!` at the start of the helper ("the rule does not decide an outage of 15 to 30
  s"), so no caller can assert what the rule does not guarantee. The prototype's 20 s threshold (`proto:1216-1217`) is
  replaced.
- `udp_outage_below_the_grace_period_is_repaired` (8 s): unchanged.
- **New: `a_silent_listener_hears_through_the_tunnel_after_its_udp_breaks`** (ADR-0052 D-10 on Murmur, which librumble
  could not check: WP-L05 O-5, automated tests only). A listener bot with `VoiceReceive::Raw` and its UDP through a
  `Relayed` connector (`:653-683`); a speaker plays continuously; once the listener receives audio over UDP, its relay
  pauses both directions for 45 s; the listener never talks. Asserts that the listener's raw packets resume **while the
  relay is still paused** (they can only come through the tunnel), within 35 s of the pause. Then the relay resumes and
  the test ends. About 60 s.
- **One mutant run of that test**, by the reviewer, on a scratch copy where the voice task ignores `plan.tunnel` and the
  `FellBack` ping: the test must fail (the listener hears nothing until the relay resumes). This is the only proof that
  Murmur 1.5.939 behaves as WP-L05 read on `ca092bfa`.
- What else the run covers for this package: the keep-alive pongs carrying Murmur's real `good` counters
  (`udp_voice_is_relayed`, both outage tests), the resync through the actor after a real outage (both outage tests).

---

## 6. near (consumer section, after the bot's pull request is merged)

### 6.1 Changes

- Branch: near's own branch for this package (LESSONS L13), from near `main` once the WP-B03 adoption
  (`claude/tender-turing-yan0p4`, pending its pull request) is merged; if it is still open, the branch starts from it
  and the pull request says so.
- `Cargo.toml:39-40`: both revs → the full hash of WP-B04's merge commit on librumble-bot `main` (placeholder
  `<WP-B04 merge>`). `cargo update -p mumble-bot -p mumble-bot-fake`. Expected lockfile effect: `mumble-bot`,
  `mumble-bot-fake` at the merge; `mumble-client`, `mumble-crypto`, `mumble-proto` at `c156822`; **no crates.io
  package moves** (librumble and the bot change no manifest, §2.1, §3.10). The commit body lists the observed effect;
  anything more stops the task.
- `scripts/check.sh`: no change (no pin assertion concerns these packages, `near:scripts/check.sh:73-81`).
- ADR-0023 (`near:docs/decisions/0023-mumble.md`): a dated amendment "librumble-bot WP-B04": the dependency row's rev
  is WP-B04's; the bots near runs change their voice transport rule (ADR-0014 D11 amendment, librumble ADR-0052): about
  20 s of voice lost on a path broken from the start (as before), 20-30 s after a break in mid-connection (15-20 s
  before), 15-20 s on the tunnel before UDP returns (5-10 s before), and a tunnelled ping every 5 s while on the tunnel.
  No near code or configuration changes.
- `docs/FOLLOW-UPS.md`: a row with status *upstream* for F-B04-2 (non-Murmur servers and the tunnelled ping), since
  near's operators connect to servers of their choice (§11).
- `docs/plans/WP-B04-librumble-l05-alignment.md`: a pointer in the form of `5078118` ("near holds no copy").
- `docs/PROGRESS.md`: plan, decisions, merge and pin milestones (orchestrator).

### 6.2 What does not change in near

- **near-mumble code and texts.** The bot's public API is unchanged (§3.10), and near reads no transport state
  (§2.6).
- **near-mumble tests.** They connect with `udp_peer: None`, so the bot has no UDP path, no policy and no tunnelled ping
  (B04-3 A); `voice_frames` (`tests/stack.rs:257-269`, `tests/support/rig.rs:302-316`) counts every `UDPTunnel` frame and
  would see tunnelled pings, which is why B04-3 matters to near. Under B04-3 B the rule would still exclude a connection
  without a UDP path (§10).
- **Configuration:** near sets no `UdpMode` and no `Timeouts` (§2.6).

### 6.3 Tests and gates (near)

- `scripts/check.sh --deny near-mumble near` (fmt, clippy, rustdoc, pins, `cargo deny` on the lockfile change).
- `cargo test -p near-mumble` (all its binaries: unit, `fake`, `stack`; `conformance` stays ignored).
- `scripts/full-test.sh --db` over every crate before the pull request (`near:docs/process/WORKFLOW.md`, "Pull requests
  and merges"). No API answer changes, so LESSONS L17 adds nothing; only git packages move, so no other crate's
  dependencies change.
- `crates/near-mumble/tests/conformance.rs` (owner only): optional; step 4 holds on either transport
  (`near:docs/process/CONFORMANCE.md:74-75`).

---

## 7. Crypto-agility (near `WORKFLOW.md`, "Crypto-agility")

| Primitive | Where it is chosen | Touched by WP-B04? | Replacement path |
| --- | --- | --- | --- |
| Voice: OCB2-AES128 (`CryptSetup`) | `mumble-crypto`, imposed by the Mumble protocol | **read only**: the policy reads `VoiceCryptState::good()`; the resync rule decides when to ask for a nonce resync (an empty `CryptSetup`, the protocol's own mechanism). `git diff 6132f2e c156822 -- crates/mumble-crypto` is empty | protocol-bound; outside the bot's choice. A future protocol cipher would bring its own counters; the policy takes plain `u32` counts and stays valid |
| TLS of the control channel (carries the tunnelled ping and tunnelled voice in plaintext inside TLS, ADR-0015) | `lib:src/tls.rs` `config_builder`; key exchange per F-B03-4 | no: the tunnelled ping is one more `UDPTunnel` message on the existing TLS connection | as WP-B03 §7 and F-B03-4 |
| "UDP broken" memory | upstream keys it by the SHA-1 of the server's public key (via WP-L05 §2.1: `ServerHandler.cpp:833-834`) | no hash: the bot keeps one flag per `Bot` in memory (D11), and a bot talks to one server | none needed; if it were ever persisted, the key would be a new decision (hash named in one place, carried by the stored record) |
| Client certificate, server certificate check | `Identity`, `AcceptAnyServerCert` | no | as WP-B03 §7 |

WP-B04 adds no cryptographic primitive, stores nothing, and hard-wires nothing that was configurable.

---

## 8. Tasks

Every task: one logical change, one Conventional Commit, staged by explicit path, pushed at once (LESSONS L4, L8), the
gate of §5.3 green before the commit. librumble-bot tasks run on `claude/b04-librumble-l05`; the near tasks on near's
branch (§6.1). Within librumble-bot the tasks are sequential (T1 rewrites the lockfile; T2-T5 share `voice/` and
`actor/`); T0 touches only documents and may run alongside T1.

| Task | Commit | Files | Tests and checks |
| --- | --- | --- | --- |
| **T0** (implementer, after the owner's answers) | `docs(decisions): record the WP-B04 decisions in ADR-0014` | `docs/decisions/ADR-0014-librumble-bot.md` (a dated amendment "WP-B04": the owner's answers to B04-1..3 as quoted; D11 replaced by librumble's `TransportPolicy` and `ResyncRule` (ADR-0052) with the numbers of §3.5, the mark's new meaning, the tunnelled ping, `TunnelOnly` as decided; the owner confirmation of 2026-11-06 (two consecutive pongs) superseded; the mark stays in memory, never persisted; the conformance outage of 35 s), `docs/FOLLOW-UPS.md` (rows of §11) | none (docs); rows checked against §11 |
| **T1** | `build(deps): move librumble to c156822 (WP-L05)`; the body lists the lockfile effect and WP-L05's additive surface (§2.1) | `Cargo.toml`, `Cargo.lock` | §5.3 gate with unchanged code; `cargo deny check`; 625 passed, 39 ignored; no deprecation warning |
| **T2** | `refactor(actor): hand the keep-alive pongs to the voice task` | `src/voice/mod.rs` (`VoiceCommand::TcpPong`), `src/correlate.rs` (`Closed::is_keepalive`), `src/actor/live.rs` (`handle_inbound`, `on_pong`, tests), `src/voice/task.rs` (an arm that ignores it) | the three T2 tests of §5.2 with their mutants; whole suite (behaviour unchanged) |
| **T3** | `feat(voice): choose the transport with librumble's policy and resync rule` (the body: the D11 amendment, §4 rows 1-10 and 14-17) | `src/voice/task.rs`, `src/voice/udp.rs`, `src/voice/udp_tests.rs`, `src/voice/mod.rs` (doc), `src/config.rs` (doc of `UdpMode::Auto`), `README.md` | the changed and added tests of §5.1-§5.2 with their mutants; whole suite; README doc tests |
| **T4** | `test(voice): fall back through the actor when UDP is blocked` | `tests/voice_udp.rs` | `udp_blocked_from_the_start_falls_back_and_pings_through_the_tunnel` with its mutants (on T3's code); whole suite |
| **T5** | `test(conformance): time the outages by the official client's rule and check the tunnelled ping on Murmur` | `tests/conformance.rs` | `--no-run` of the conformance binary; gate. The run itself is the reviewer's (§5.4) |
| **T6** | `docs: add the WP-B04 work log` | `docs/WP-B04.md`, `CLAUDE.md` (names the log), `docs/FOLLOW-UPS.md` (rows opened or closed as built), this plan ("As built") | none; then the reviewer's conformance run (§5.4), recorded in the log |
| — | review, pull request, merge (orchestrator) | | |
| **T7** | near: `build(deps): move mumble-bot to librumble-bot WP-B04` | `Cargo.toml`, `Cargo.lock` | §6.3, `scripts/full-test.sh --db` before the pull request |
| **T8** | near: `docs: record the WP-B04 pin and the bots' transport rule` | `docs/decisions/0023-mumble.md`, `docs/FOLLOW-UPS.md`, `docs/plans/WP-B04-librumble-l05-alignment.md` (pointer) | none (docs) |
| **T9** | near: `docs(progress): …` (orchestrator) | `docs/PROGRESS.md` | none |

T3 is the one full implementer session (the prototype's shape, rebased per §2.4, plus the corrections of §3.2-§3.4);
the others are short. Commit types follow LESSONS L5: T2 changes no behaviour (`refactor`), T3 changes documented
behaviour without API change (`feat`), T4 and T5 change test files only (`test`).

---

## 9. Risks

| Risk | Mitigation |
| --- | --- |
| The rebase reintroduces an allocation on the UDP send path (`proto:356`, owned `encode_ping`) | `the_udp_send_path_allocates_nothing` fails with 50 allocations; §2.4 names the hunk |
| Murmur 1.5.939 (the pinned image) does not clear its UDP flag on a tunnelled ping as `ca092bfa` does | T5's new conformance test and its mutant show it; under B04-1 A the tunnelled ping then costs a dozen bytes per 5 s and changes nothing else |
| Murmur drops a 1-byte tunnelled ping before clearing the flag | the bot never sends timestamp 0 through the tunnel (§3.2) |
| A non-Murmur server rejects or relays a tunnelled ping (ADR-0052 R-1) | unverified; F-B04-2 (librumble follow-up, near row). A rejection is a message on the TCP stream, not a disconnect, per ADR-0052 §8 of the plan; if a server closed the connection, the reconnect is charged to the budget like any other |
| A server that does not report `good` | falls back after 20 s, is marked, stays on the tunnel (ADR-0052 R-2; as the official client); voice keeps working |
| The paused-clock fake test races a real UDP socket | the peer socket is never read and never answers; the assertions fail loudly on any datagram; the existing real-time tests stay real-time |
| A barrier-pong flood (B04-2 B or C chosen) | §3.3; under B a coalescing slot, under C the defect T2's test pins |
| More voice lost per mid-connection break (up to 10 s) and a longer tunnel phase | accepted with B04-1 A; the upstream rule's numbers (ADR-0052 D-7) |
| A future `FallbackCause` variant | `#[non_exhaustive]` (D-8); the bot only logs it with `?cause` |
| A future `TransportChange` or `TransportState` variant | exhaustive by design (D-8): a compile error at the next pin move, handled there |
| The conformance outage takes longer | about 13 s more, plus about 60 s for the new test |

---

## 10. Decisions for the owner

### B04-1 — Replace D11's own rule with librumble's upstream rule?

**Context.** ADR-0014 D11 (amended twice; owner confirmation of 2026-11-06) gives the bot its own rule after
pymumble-typed: UDP pongs, 15 s to fall back, two consecutive pongs to return, the mark at every fallback (§2.2). The
owner accepted for librumble the official client's rule with three additions (ADR-0052 D-1 B, D-10 A): the server's and
the local good counters at TCP pongs, 20 s and four pings to fall back, four good datagrams each way to return, the mark
only when a direction never worked, a tunnelled ping while on the tunnel. ADR-0052 rejected the bot's rule as the
library's (D-1 C: "neither upstream's signal nor its numbers; a path with RTT > 5 s never returns"). The bot aligns only
with the owner's go and a D11 amendment (D-9). The numbers it changes are in §3.5 and §4.

**Options.**

- **A — Adopt ADR-0052 whole, tunnelled ping included (recommended).** D11 becomes "librumble's `TransportPolicy` and
  `ResyncRule`". Consequences: one rule for rumble and the bot, the official client's signal and thresholds; a break in
  mid-connection detected 20-30 s after it (15-20 s before); the return after 15-20 s (5-10 s before); long-RTT paths
  return; a stall or suspend no longer falls back; a mid-connection break no longer marks the server, so the next
  connection starts on UDP; a silent bot (raw receive) gets its voice back after a fallback (D-10); a dozen bytes per
  5 s on TCP while on the tunnel. The conformance outage grows from 22 s to 35 s (§3.5) and one conformance test is
  added for D-10. The owner confirmation of 2026-11-06 (two consecutive pongs) is superseded.
- **B — Adopt the rule and the resync rule, without the tunnelled ping.** The bot ignores `ping_plan().tunnel` and the
  ping at `FellBack`: upstream literally on that point. Consequences: as A, except that a silent bot keeps receiving on
  a dead UDP path after its fallback until it talks or reconnects (Murmur's flag, §3.6); near's bots talk when they
  play, so near would rarely notice; the D-10 conformance test is not added; the bot departs from ADR-0052's
  instructions to consumers (`TransportChange::FellBack` doc).
- **C — Keep D11.** Move the pin (it is additive) but keep the bot's rule and its 13 tests. Consequences: no
  behaviour change and the 22 s outage stays; two implementations of the rule remain (the library's for rumble, the
  bot's), contrary to the "lowest common layer" rule of both repositories; long-RTT paths never return; a transient
  break marks the server; a silent bot keeps the dead downstream.

**Recommendation: A.** The owner's standing rule is to follow the standard where one exists; here the standard is the
official client's behaviour, which the owner already chose for the library, with the additions the owner accepted
there for reasons that hold for the bot (a listen-only bot is the case D-10 was written for, ADR-0052 D-10). The cost
is slower detection and return on a path that breaks mid-connection, which is upstream's cost; the 35 s conformance
outage follows from it. B saves a dozen bytes per 5 s and keeps a defect the library was built to remove.

### B04-2 — Which TCP pongs feed the transport rule?

**Context.** The library evaluates the rule at each TCP `Ping` reply and accepts any reply (`on_tcp_pong`: "every reply
counts, whichever ping it answers", `lib:src/transport.rs:371-373`); the official client only sends keep-alive pings, so
it evaluates at keep-alive pongs. The bot also sends a barrier `Ping` after every command (D1), up to 32 in flight. The
pongs reach the voice task through its command channel (16 slots, 2 reserved); the prototype hands over every pong
(`proto:209-219`), which can fill that channel during a burst and then refuse a `play` with `NotConnected` and drop a
`PingTick` or a bandwidth change (§3.3).

**Options.**

- **A — Keep-alive pongs only (recommended).** One `TcpPong` per keep-alive interval, like `PingTick`. Upstream's
  evaluation points exactly, and the cadence of the library's timeline tests; deterministic timings (§3.5) whatever the
  command traffic. Detection and return can come up to one interval later than with every pong.
- **B — Every pong, through a coalescing slot.** The actor stores the latest `good` in a shared atomic (or a `watch`)
  and the voice task gets one wake-up per change through a new arm of its `select!`. Evaluates at every pong without
  crowding the channel; adds shared state and an arm to the voice task's biased loop; timings then depend on the
  command traffic (the conformance bounds of §3.5 still hold, as earlier evaluations only shorten them).
- **C — Every pong through the command channel** (the prototype). Rejected by this plan: the defect above.

**Recommendation: A.** It follows the official client, keeps the voice task as it is, and makes the timings the ones
the library proves. Nothing in the rule needs the barrier pongs: the counters are cumulative, so a skipped pong loses
no count.

### B04-3 — `UdpMode::TunnelOnly` and connections without a UDP path

**Context.** ADR-0052 D-10 lists Force TCP among the cases that send a tunnelled ping; WP-L05 §7.2 suggested a
`ForceTcp` policy for `TunnelOnly` "so the state reads `Forced`", and the rumble session left the choice open
(`L05:WP-L05.md` "Follow-ups"). The bot's `TunnelOnly` binds no UDP socket, never sends a datagram, and exposes no
transport state; a transport without an address (near's tests) has no UDP path either.

**Options.**

- **A — No policy and no tunnelled ping, as at `b291c3f` (recommended).** Murmur never learns a UDP address for such a
  bot and sends its voice over TCP already, so a tunnelled ping changes nothing; the upstream client in TCP mode sends
  none. `tunnel_only_has_no_udp_socket_and_no_udp_ping` and near's `voice_frames` counts stay as they are.
- **B — A `ForceTcp` policy for `TunnelOnly`, with a tunnelled ping every tick.** D-10's letter; no effect on Murmur
  for the reason above; the bot's test that counts exactly four `UDPTunnel` frames changes, and near's counters would
  too if the same rule covered connections without a UDP path (it would not under this option: only `TunnelOnly`).

**Recommendation: A.** It is upstream's behaviour for a client that never uses UDP, and B sends bytes that have no
effect.

---

## 11. Choices made without asking

- **The pin target is `c156822`**, the merge commit of WP-L05 on librumble `main`, the only merge after `6132f2e`
  (fetched 2026-12-06); merge commits by convention (WP-B03 §2.1).
- **The mark stays in memory** (D11, owner 2026-11-06), although ADR-0052 O-3 lets a consumer persist it.
- **`on_tcp_pong` instead of `observe`**: the `Message` stays in the actor; the voice task reads the local count at the
  pong, which is what `observe` does.
- **The first UDP ping at the voice task's start stays** (`bot:src/voice/task.rs:256-258`): it lets Murmur learn the
  address at once, and the policy counts it as an attempt.
- **The tunnelled ping's timestamp is never 0** (§3.2), a precaution the library does not need to make for rumble.
- **`PingClock` keeps the RTT statistics** (`BotStats::udp_rtt` is public): the library leaves timestamps to the caller
  (ADR-0052, WP-L05 §1 non-goals).
- **The conformance helper refuses outages the rule does not decide** (§5.4) instead of the prototype's 20 s threshold.
- **A conformance test and one mutant run for D-10** (§5.4): the only check of D-10 on a real Murmur.
- **Follow-ups** (rows T0 opens in `docs/FOLLOW-UPS.md`):
  - F-B04-1 (*watch*): the transport state (`TransportState`, `FallbackCause`) is not exposed; an additive `BotStats`
    field or `Event` variant when a consumer needs it. near has none.
  - F-B04-2 (*upstream*; also a near row, *upstream*): how uMurmur and Grumble treat a tunnelled ping (ADR-0052 R-1,
    librumble's WP-L05 follow-up); a bot of near on such a server sends one every 5 s while on the tunnel.
  - Not opened: the barrier-pong coalescing (unless B04-2 B), the `ForceTcp` policy for `TunnelOnly` (unless B04-3 B).
  - Unchanged: F-B03-2, F-B03-4, F-B03-7.

---

## 12. Verification done while planning

Reading only; nothing compiled. Free disk was 6.4 GB on `/` with another agent compiling near, and every claim below
could be settled by reading, so no scratch build was made (the brief's rule: compile only when reading cannot settle a
claim).

| Step | Result |
| --- | --- |
| `git -C librumble fetch origin main`; `git log --oneline 6132f2e..origin/main` | `origin/main` = `c156822`, 14 commits, all WP-L05 (§2.1) |
| `git diff --stat 6132f2e c156822` over the manifests, the lockfile, `mumble-crypto`, `mumble-proto` | empty |
| `lib:src/transport.rs`, `lib:src/voice.rs:259-306, 883-901` read | the rule of §2.3; `encode_tunnel_ping_into` refuses only a legacy session |
| ADR-0052, the WP-L05 plan rev. 2 (§2.1, §3.2-§3.5, §7.2), its review, `L05:WP-L05.md`, the prototype diff | §2.3, §2.4; the consumer checks (605 and 595 passed, both on `a299bd6`) |
| `git log dbd1b79..b291c3f` on the prototype's files | `udp.rs`, `udp_tests.rs`, `voice/mod.rs`, `conformance.rs` unchanged; `task.rs`, `actor/live.rs` changed (§2.4) |
| The bot at `b291c3f`: `voice/task.rs`, `voice/udp.rs`, `voice/udp_tests.rs`, `voice/mod.rs`, `actor/live.rs`, `correlate.rs`, `config.rs`, `tests/voice_udp.rs`, `tests/conformance.rs` | §2.2, §3; `CHANNEL_CAPACITY` 16 and `CONTROL_RESERVE` 2 (`voice/mod.rs:60-64`) against 32 commands in flight (§3.3); policy created before `KeepAlive` (`actor/live.rs:98-136`) |
| The fake at `b291c3f` | TCP pongs carry `good: Some(0)` (`fake:src/conn.rs:361-381`); a tunnelled payload under 2 bytes or not audio is dropped (`fake:src/voice.rs:115-131`); `UDPTunnel` not rate-limited (`fake:src/ratelimit.rs:1-8`) |
| Every `udp_tests` test not touched by the prototype, against §3.5 | pass by reading (§5.1) |
| The outage arithmetic of §3.5 | 8 s never, 22 s sometimes, 35 s always (§3.5) |
| near at `5078118`: `crates/near-mumble`, `Cargo.toml`, `Cargo.lock`, `scripts/check.sh`, ADR-0023, `CONFORMANCE.md`, `FOLLOW-UPS.md` | §2.6, §6 |

Not run: any build or test, the rebased prototype, the mutants, `cargo deny`, the Murmur conformance suite. T1 checks
the pin move and T3 the rebased prototype on the real tree.
