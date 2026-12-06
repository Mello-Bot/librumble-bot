# WP-B04 — librumble-bot: align to librumble WP-L05 (voice transport policy and resync rule), then near

**Status:** revision 2 (planner), after the adversarial review (`WP-B04-librumble-l05-alignment.review.md`, `3d8776b`:
0 blockers, 3 major, 9 minor; every finding is answered in §13). It also folds in two remarks the owner made on
2026-12-06 about the review, relayed by the coordinator (§13.0). Nothing in "Decisions for the owner" (§10) is
implemented before the owner answers. The tunnelled ping waits for librumble (P-1, §10.4): its parts sit in separate
tasks (T3t, T5t) that can be kept or dropped without touching the rest.

**Owner's go.** ADR-0052 D-9 of librumble lets the bot align to WP-L05 "only when the owner says so, with an ADR-0014
D11 amendment" (`L05:decisions/ADR-0052-udp-transport-policy.md:62-64`). The owner chose on 2026-12-06, through the
coordinator, to do it now as a package of its own with WP-B03's pipeline: plan, adversary, owner decisions,
implementation, review, and one Murmur conformance run by the reviewer. The D11 amendment itself is decision B04-1.

**Target repositories.**
- `librumble-bot`: branch `claude/b04-librumble-l05`, from `main` `b291c3f` (the merge of WP-B03, Mello-Bot/librumble-bot#5).
- `near`: its own branch from near `main` `3e830b1`, after this package's pull request is merged (§6). `3e830b1` is the
  merge of near#53, which adopted WP-B03.
- librumble is not changed by this package.

**Upstream.** librumble `origin/main` `c1568222868fe0bec4d54435ce65cbb8b3f3b8e3` is the merge of WP-L05
(Mello-Bot/librumble#5), fetched on 2026-12-06. It is the only merge after the bot's pin `6132f2e` (root
`Cargo.toml:14`). The pin moves to `c156822`, **or to a later librumble merge** if the rumble session changes D-10
(the tunnelled ping) before T1 runs (P-1, §3.1).

**Inputs.**
- From librumble:
  - `porting/plans/WP-L05-udp-transport-policy.md` (rev. 2, §2.1, §3.2-§3.5, §7.2) and its review;
  - `porting/decisions/ADR-0052-udp-transport-policy.md`;
  - `porting/WP-L05.md` ("Consumer checks", "Deviations", "Follow-ups");
  - the prototype `porting/prototypes/WP-L05-librumble-bot-alignment.diff`;
  - the sources of `mumble_client::transport` and `mumble_client::voice::ResyncRule`.
- From this repository: `docs/decisions/ADR-0014-librumble-bot.md` (D11 and its amendments),
  `docs/plans/WP-B03-librumble-l03-alignment.md` (the model of this plan), `docs/WP-B03.md`, `docs/FOLLOW-UPS.md`.
- From near: `docs/process/WORKFLOW.md`, `docs/process/LESSONS.md`, `docs/decisions/0023-mumble.md`,
  `docs/FOLLOW-UPS.md`.

**Citation conventions.**

| Prefix | Means | Read at |
| --- | --- | --- |
| `bot:` | `crates/mumble-bot/` of this repository | `b291c3f` |
| `fake:` | `crates/mumble-bot-fake/` | `b291c3f` |
| `lib:` | `crates/mumble-client/` of librumble | `c156822`, with `git show c156822:<path>` (the checkout is untouched) |
| `L05:` | librumble's `porting/` directory | `c156822` |
| `proto:` | the prototype diff `L05:prototypes/WP-L05-librumble-bot-alignment.diff` | line numbers of the diff file |
| `near:` | near | `main` `3e830b1` |
| `murmur:` | the Mumble repository (`mumble-voip/mumble`) | `master`, read through the web on 2026-12-06; no clone is on this machine |

Line numbers in `murmur:` citations are not given, because `master` moves; each one names the function. Citations
with `ca092bfa` line numbers come from WP-L05 §2.1 and are marked "(via WP-L05 §2.1)".

---

## Decisions (owner)

Pending. The options, their consequences and the recommendations are in §10; this table is filled in when the owner
answers.

| Decision | Recommended | Owner's answer |
| --- | --- | --- |
| B04-1 Replace D11's own rule with librumble's rule (ADR-0052 `TransportPolicy` and `ResyncRule`), the mark kept in memory only, the conformance outage from 22 s to 35 s | **A** | — |
| B04-2 Which TCP pongs feed the rule | **A**, the keep-alive pongs only | — |
| B04-3 `UdpMode::TunnelOnly` and connections without a UDP path | **A**, no policy, as at `b291c3f` | — |
| P-1 The tunnelled ping (ADR-0052 D-10) | **pending on librumble** (rumble session); not an owner question here (§10.4) | — |
| B04-4 *(conditional: asked only if librumble keeps D-10)* Which bots send the tunnelled ping | **A′**, only bots with raw receive | — |

Already settled by the owner (2026-12-06, through the coordinator; §13.0):
- The timings are "not really a problem".
- The order of the pings follows upstream and is not a decision (§3.3).
- The tunnelled ping is not asked here: it waits for librumble (P-1).

---

## 1. Goal, scope and non-goals

### Goal

librumble WP-L05 put the official client's voice-transport rule and crypt-resync rule into `mumble-client`
(`lib:src/transport.rs`, `lib:src/voice.rs:259-306`; ADR-0052). The bot has its own copies of both rules
(`bot:src/voice/udp.rs`), modelled on pymumble-typed rather than on the official client (ADR-0014 D11).

WP-B04 does three things:
1. moves the bot's librumble pin to WP-L05;
2. replaces the bot's rules with the library's, **with the bot's public API unchanged** (types, signatures, variants,
   `Display` texts);
3. moves near's pin to the result.

The documented behaviour of `UdpMode::Auto` changes, by an ADR-0014 D11 amendment (B04-1).

### In scope

1. In librumble-bot:
   - T0: the decisions, recorded as an ADR-0014 amendment, and the register rows.
   - T1: the librumble pin, `6132f2e` → `c156822` (or later, P-1).
   - T2: the actor hands the server's `good` count of the keep-alive pongs to the voice task (B04-2), and asks for the
     tick's UDP ping before it queues the TCP ping (§3.3).
   - T3: the voice task runs on `TransportPolicy` and `ResyncRule`, **without a tunnelled ping**.
     `voice/udp.rs` keeps only the ping timestamps and the RTT matching (B04-1, B04-3).
   - T4: an end-to-end test of the fallback through the actor, against the fake server.
   - T5: the Murmur conformance tests that the rule changes.
   - T3t and T5t (conditional on P-1): the tunnelled ping and its Murmur conformance test.
   - T6: the work log. The docs that describe the rule (`UdpMode::Auto`, README, module docs) change in T3.
2. In near (§6): the `mumble-bot`/`mumble-bot-fake` rev, the lockfile, an ADR-0023 amendment, the register rows (if
   any), a pointer to this plan, and `docs/PROGRESS.md`.

### Non-goals

- **No change of the bot's public API.** The transport state is not exposed (§3.10; follow-up F-B04-1).
- **No change to librumble.** P-1 is settled by the rumble session with the owner, in librumble. WP-L05's other
  follow-ups (`L05:WP-L05.md` "Follow-ups") stay in librumble:
  - a legacy ping encoder;
  - the removal of `UdpFallbackPolicy`;
  - how non-Murmur servers treat a tunnelled ping. Only this one can reach near, and only through T3t (F-B04-2).
- **No persistence of the "UDP broken" mark.** It stays in memory, as the owner decided (ADR-0014 "Open"); B04-1
  restates that decision on the changed premise (m-8).
- **No runtime Force TCP.** The bot has no API to switch `UdpMode` during a connection, so
  `TransportPolicy::set_mode` is not used.
- **No change** to the keep-alive, the connection budget or the reconnect policy (§3.7).
- F-B03-2 (the unbiased `select!` of the actor) is not touched.

---

## 2. Evidence

### 2.1 What the pin move brings (`git log 6132f2e..c156822` in librumble)

Fourteen commits, all of WP-L05:
- the plan and its review: `52613a9`, `07f87e0`, `3ffcabe`;
- ADR-0052: `7063663`;
- the code: `7c4e2bc`, `4ebae4d`, `15a109e`, `f7f299d`, `14f9f94`, `1876900`, `3944bf3`;
- the work log and the prototypes: `ffc353f`, `9a358bf`;
- the merge, `c156822`.

What they change:
- **No manifest or lockfile change.** `git diff --stat 6132f2e c156822 -- Cargo.toml Cargo.lock 'crates/*/Cargo.toml'`
  is empty, and so is the diff of `crates/mumble-crypto` and `crates/mumble-proto`. Source changes are in
  `mumble-client` only:
  - `src/transport.rs` (new, 930 lines);
  - `src/voice.rs` (+129);
  - `src/udp.rs`, `src/connection.rs`, `src/lib.rs`;
  - `tests/transport_timeline.rs` (new).
- **The changes are additive** (`L05:WP-L05.md` "Breaking changes for consumers: None"):
  - a module `transport`, with `TransportMode`, `VoiceRoute`, `PingPlan`, `TransportState`, `FallbackCause`
    (`#[non_exhaustive]`), `TransportChange`, `TransportPolicy`, `UDP_LOSS_AFTER`, `UDP_LOSS_PINGS` and
    `UDP_RECOVERY_PACKETS`;
  - `voice::{ResyncRule, RESYNC_AFTER}`;
  - `VoiceSession::encode_tunnel_ping_into`;
  - `udp::UdpFallbackPolicy` marked `#[deprecated]`. The bot never names `UdpFallbackPolicy`, so no deprecation
    warning reaches its `-D warnings` gate.
- **The bot builds against it unchanged.** WP-L05's consumer check (a) moved the bot of `a299bd6` to the WP-L05 code
  `3944bf3` with no code change: no warning, 605 passed, 39 ignored. `c156822` adds only documents to `3944bf3`. That
  check predates WP-B03; T1 repeats it on `b291c3f`.
- **The lockfile effect of T1**, by reading: the three git packages move to `c156822`, and no crates.io package moves.

### 2.2 The bot's rule at `b291c3f` (to be replaced)

| Part | Where | What it does |
| --- | --- | --- |
| Start | `bot:src/voice/task.rs:211-227` | starts on UDP, or on the tunnel when `known_broken` (an `Arc<AtomicBool>` per bot, memory only) is set |
| UDP ping | `bot:src/voice/task.rs:256-258` (one ping at the task's start); `:419-438` (`ping_tick`, at every `VoiceCommand::PingTick`) | one encrypted ping per tick on either transport, encoded into the reused `datagram_out` |
| Ping order | `bot:src/actor/live.rs:211-218` | **the TCP ping is queued first, then `PingTick`** (§3.3) |
| Loss | `UdpPolicy::tick` (`LOSS_AFTER` 15 s) | on UDP, a tick that finds no good UDP pong for more than 15 s moves voice to the tunnel |
| Recovery | `UdpPolicy::on_pong` (`RECOVERY_PONGS` 2) | on the tunnel, two consecutive outstanding UDP pongs move voice back to UDP |
| Mark | `bot:src/voice/task.rs:441-452` (`switched`) | `known_broken = (to == Tunnel)` at every switch |
| Resync | `bot:src/voice/udp.rs` `ResyncRule`; `bot:src/voice/task.rs:483-502` | any `Decrypt(_)` error is a failure; a request goes out after more than 5 s without a good datagram, at most every 5 s |
| RTT | `bot:src/voice/task.rs:507-512` | `BotStats::udp_rtt` from matched pongs |
| The server's `good` | `bot:src/actor/live.rs:374-376` | not used: the actor reads only `ping.timestamp` |

`bot:src/voice/udp.rs` holds 13 unit tests, and `bot:src/voice/udp_tests.rs` holds 19 task-level tests under paused
time. The rule is documented in `bot:src/config.rs:102-111` and `README.md:191-200`.

### 2.3 The library's rule (ADR-0052), in the bot's terms

Sources: `lib:src/transport.rs:1-121, 143-478` and ADR-0052 D-1 to D-10.

- **Start** (`new`, `:318-329`): `Udp`; `Fallback { RememberedBroken }` when the hint is set; `Forced` under
  `ForceTcp`.
- **Pings** (`ping_plan`, `:352-354`): a UDP ping at every tick unless forced, plus a tunnelled ping while on the tunnel
  (D-10, P-1). The consumer calls `on_udp_ping_sent` after any attempt, "whatever the send result" (`:356-363`).
  - **Order:** "The UDP ping goes just before the TCP ping of the same tick, so the reply usually counts it"
    (`:36-38`; the example at `:100-121`).
- **Signal** (`on_tcp_pong`, `:382-424`):
  - At each TCP pong, the rule reads two counts: the server's `good` and the local `VoiceCryptState::good()`.
  - Each is taken as a monotonic delta (`count`, `:272-281`).
  - Both sides count every datagram that decrypts.
- **Loss** (`stale`, `:285-287`): a direction that has not risen for more than 20 s, **and** saw at least 4 UDP pings
  attempted since its last rise.
- **Return:** both directions counted at least 4 datagrams since the fallback (`:411-422`).
- **Mark** (`memory_update`, `:237-247`):
  - `Some(true)` only when a direction never rose since the reference point (the start of the connection, or the last
    return to UDP);
  - `None` after UDP had worked both ways;
  - `Some(false)` at a return.
- **Resync** (`lib:src/voice.rs:264-306`):
  - only `Decrypt(Rejected)` counts as a failure;
  - `TooShort` (fewer than the 4-byte wire header, `lib:src/voice_crypto.rs:32, 61`) counts as neither a failure nor a
    good datagram;
  - both clocks start at `new`.
- **The thresholds are fixed** (D-7).

What upstream does, read on 2026-12-06 (`murmur:src/mumble/ServerHandler.cpp` `sendPingInternal` and `message`):
- `sendPingInternal` sends the UDP ping first, with `force = true`, and skips it under TCP mode or `!bUdp`. Then it
  sends the TCP `Ping`.
- It falls back when `m_statsRemote.good == 0 || m_statsLocal.good == 0`, and returns when both are greater than 3.
- It persists the mark by server digest (`database->setUdp`).
- It never sends a tunnelled ping. Its only `UDPTunnel` traffic is non-forced voice while `!bUdp`.

ADR-0052 deviates from upstream in three ways:
- it detects a mid-connection break, which upstream never does;
- the ping gate (`UDP_LOSS_PINGS`);
- the tunnelled ping (D-10).

The first two come with B04-1; the third is P-1.

### 2.4 The prototype and what changed under it

`proto:` was written against the bot of `a299bd6` (code `dbd1b79`): 595 passed, 39 ignored. Its shape:
- `VoiceCommand::TcpPong { remote_good }` (`proto:209-219`);
- `UdpState` holding the policy, a `PingClock` and the library's `ResyncRule` (`proto:293-312`);
- `ping_tick` following `ping_plan()` (`proto:330-371`);
- `switched` taking a `TransportChange` (`proto:400-430`);
- `datagram` mapping the decrypt errors (`proto:431-479`);
- `PingClock` in `voice/udp.rs` (`proto:507-924`).

| Prototype file | Changed by WP-B03? | Consequence |
| --- | --- | --- |
| `src/voice/udp.rs`, `udp_tests.rs`, `voice/mod.rs`, `tests/conformance.rs` | no | the hunks apply, with the corrections of §3 and §5 (no tunnelled ping in T3, the classifier, the order of the rig) |
| `src/voice/task.rs` | yes (`4aa2e08`, `16a0c4d`, `f0f207f`) | **`ping_tick` keeps `encode_ping_into` into `datagram_out`**: `proto:346-365` goes back to the owned `encode_ping`, which `the_udp_send_path_allocates_nothing` (`:1832-1851`) fails. `datagram` keeps `decode_packet_raw_ref` and `deliver_ref` (`:481-502`). The `UdpState` literal of a test moved to `:1704-1713` |
| `src/actor/live.rs` | yes (`7b1cb75`, `f0f207f`) | the pong capture is at `:374-376`. B04-2 A replaces `proto:209-219` (§3.3) |

### 2.5 The public surface the change must keep

- `config::UdpMode::{Auto, TunnelOnly}` (`bot:src/config.rs:98-114`), `config::VoiceReceive` (`:119-129`),
  `config::Timeouts`.
- `BotStats::udp_rtt` (`bot:src/stats.rs:130`).
- `Bot::play` (`bot:src/bot.rs:520-530`) and `Bot::voice_packets` (`:590`).
- `event::Event`, which has no transport variant, `DisconnectReason`, `ConnectionStatus`.
- The README snippets, which are doc tests.

### 2.6 near at `main` `3e830b1`

- It pins `mumble-bot` and `mumble-bot-fake` at `b291c3f` (`near:Cargo.toml:39-40`). Its lockfile has the three
  librumble git packages at `6132f2e` (`near:Cargo.lock:1863-1892`).
- `near:crates/near-mumble/src/config.rs:55-65` builds `VoiceConfig::default()` with only the channel count and the
  bandwidth set:
  - `UdpMode::Auto`;
  - **raw receive off**;
  - the default `Timeouts`.
- **near-mumble reads nothing of the transport.** Its test transports use `udp_peer: None`, and the `voice_frames`
  helpers count the `UDPTunnel` frames the fake received (`tests/stack.rs:257-269`, `tests/support/rig.rs:302-316`).
  With `udp_peer: None` the bot has no UDP path and no policy (B04-3 A), so those counts do not change.
- `near:docs/process/CONFORMANCE.md:75` ("falls back to the TCP tunnel; either path satisfies step 4") stays true.

### 2.7 Murmur facts (read on 2026-12-06, `murmur:src/murmur/`, `master`)

| Fact | Where | Used by |
| --- | --- | --- |
| A user starts with `aiUdpFlag = 1` and `sUdpSocket = INVALID_SOCKET` | `ServerUser.cpp`, constructor | B04-3 A: a bot that never sends a datagram has no UDP address, so Murmur sends its voice over TCP |
| The `UDPTunnel` branch returns on `len < 2 \|\| len > MAX_UDP_PACKET_SIZE` **before** `u->aiUdpFlag = 0` | `Server.cpp`, `Server::message` | T3t: a 1-byte tunnelled ping (timestamp 0) leaves the downstream on UDP, so `.max(1)` is required |
| Any other `UDPTunnel` message clears the flag, audio or not | `Server.cpp`, `Server::message` | P-1: the effect of the tunnelled ping |
| The flag returns to 1 only in the UDP audio path | `Server.cpp`, `Server::run` (`if (ok) { u->aiUdpFlag = 1; ...`) | §3.6: a silent bot keeps a TCP downstream after the return |
| UDP is used when `(aiUdpFlag == 1 \|\| force) && sUdpSocket != INVALID_SOCKET`; otherwise the packet goes through `tcpTransmit` | `Server.cpp`, `Server::sendMessage` | P-1 |
| A UDP ping echo is sent with `force = true` | `Server.cpp`, `Server::run` | the return to UDP never depends on the downstream flag |
| A TCP `Ping` does not touch `aiUdpFlag` | `Server.cpp`: the flag appears only in the three places above | P-1: the TCP ping does not move the downstream |

The fake follows the same length check (`fake:src/voice.rs:10-11, 115-117`).

---

## 3. Design (librumble-bot)

### 3.1 The pin move (T1)

- Root `Cargo.toml:14`: `rev = "6132f2e"` → `rev = "c156822"`.
- **If the rumble session has merged its answer to P-1 into librumble `main` before T1 runs**, the rev is that merge
  instead. The implementer reads the `git log` and the diff since `c156822` and lists them in the commit body. Any
  change beyond D-10 (the policy's numbers, the resync rule, a public signature) stops the task and comes back to the
  planner.
- `cargo update -p mumble-client` moves the three git packages, and nothing else. A crates.io package that moves stops
  the task.
- `cargo deny check`; the whole suites pass unchanged (625 passed, 39 ignored for `mumble-bot`; 186 for
  `mumble-bot-fake`); no deprecation warning.
- **If librumble's answer lands after T3**, a second pin move (T1′, `build(deps)`) follows it. T3 never names
  `PingPlan::tunnel`, `encode_tunnel_ping_into` or the tunnelled-ping doc of `TransportChange::FellBack`, so removing
  or changing them in librumble needs only the pin move. T3t is then planned against the result or dropped (§10.4).

### 3.2 The voice task over `TransportPolicy` and `ResyncRule` (T3, B04-1 A)

Files: `bot:src/voice/task.rs`, `src/voice/udp.rs`, `src/voice/udp_tests.rs`, `src/voice/datagram.rs` (test support
only), `src/voice/mod.rs` (doc), `src/config.rs` (doc of `UdpMode::Auto`), `README.md`.

```rust
// bot:src/voice/task.rs
use mumble_client::transport::{TransportChange, TransportMode, TransportPolicy, VoiceRoute};
use mumble_client::voice::ResyncRule;
use mumble_client::voice_crypto::DecryptError;
use super::udp::PingClock;

/// The datagram path of a connection with the policy and bookkeeping that go with it.
struct UdpState {
    path: DatagramPath,
    policy: TransportPolicy,   // replaces UdpPolicy
    clock: PingClock,          // the timestamps and the RTT matching, which the library leaves to the caller
    resync: ResyncRule,        // librumble's, replaces the bot's
    known_broken: Arc<AtomicBool>,
    rx: Vec<u8>,
    rtt: Welford,
    errored: bool,
    retry_at: Option<Instant>,
}
```

**Creation** (`VoiceTask::new`, `:211-227`):
- `TransportPolicy::new(TransportMode::Auto, known_broken.load(Relaxed), now)`, `PingClock::new(now)` and
  `ResyncRule::new(now)`, all with the same `tokio::time::Instant::now()`.
- The route comes from `udp.policy.route()`, through a private `fn transport_of(VoiceRoute) -> VoiceTransport`.

**`ping_tick`** (`:419-438`):
1. `now`, then `timestamp = udp.clock.next(now)`.
2. If `udp.policy.ping_plan().udp`:
   - `datagram_out.clear()`, `encode_ping_into(timestamp, &mut datagram_out)`, then `path.try_send(&datagram_out)`;
   - then `policy.on_udp_ping_sent(now)` **whatever the send result**.
   - An encoding error is a warn line and is not reported to the policy. The session is never legacy here, because
     `build_session` refuses one.
3. T3 does not read `plan.tunnel` (P-1; T3t).

The path stays free of allocations: `on_udp_ping_sent` and `PingClock::next` touch only fields.

**`tcp_pong(remote_good: u32)`**, at `VoiceCommand::TcpPong`:
- It returns at once without `udp` (§3.4).
- Otherwise it calls `udp.policy.on_tcp_pong(remote_good, session.crypt_state().good(), Instant::now())`, and a change
  goes to `switched`.
- It reads the local count at the pong, as `observe` does (`:430-435`).

**`switched(change: TransportChange)`** replaces `switched(to)` (`:441-452`):
- the route follows the change;
- `known_broken.store(b)` only when `Some(b) = change.memory_update()`;
- an `info!` line with the cause and `remember`, or for the return (no test asserts log texts);
- `replan()` as before.

T3 sends no tunnelled ping at a `FellBack`. That is upstream's behaviour and the open point P-1. The code carries a
comment naming P-1, so that T3t or the work log closes it.

**`datagram`** (`:454-517`) maps the decode result:

| Decode result | Action |
| --- | --- |
| `Ok(event)` | `resync.on_decrypted(now)`. A `Ping` event goes to `udp.clock.pong` for the RTT; audio goes to the raw sink (`decode_packet_raw_ref`, `deliver_ref`, as at `b291c3f`) |
| `Err(Decrypt(Rejected))` | `resync.on_decrypt_failure(now)`; a `true` sends `build_resync_request()` through the actor |
| `Err(Decrypt(TooShort))` | nothing |
| any other `Err` (decrypted, not decodable) | `resync.on_decrypted(now)` |

A pong no longer switches anything: the route changes only at a TCP pong.

**`voice/udp.rs`** keeps only `PingClock`, with `new`, `next`, `last` and `pong` (`proto:583-735`), and its 3 tests.
`UdpPolicy`, `PingPlan`, `PongOutcome`, `LOSS_AFTER`, `RECOVERY_PONGS`, the bot's `ResyncRule` and `RESYNC_AFTER` go,
with their 10 tests.

### 3.3 The actor: keep-alive pongs to the voice task, UDP ping first (T2, B04-2 A)

Files: `bot:src/actor/live.rs`, `src/correlate.rs`, `src/voice/mod.rs`, `src/voice/task.rs` (the arm).

```rust
// bot:src/voice/mod.rs
pub(crate) enum VoiceCommand {
    // ...
    /// The pong of a keep-alive ping arrived with the server's count of the bot's datagrams that decrypted (absent:
    /// 0): the voice task applies the transport rule.
    TcpPong { remote_good: u32 },
}

// bot:src/correlate.rs
impl Closed {
    /// Whether the closed entry was a keep-alive ping (no command waits for it).
    pub(crate) fn is_keepalive(&self) -> bool { self.command.is_none() }
}
```

**The pongs.**
- `handle_inbound` keeps the pong's `good` with its timestamp (`:374-376`).
- `on_pong` (`:437-461`) acts only in its `PongResult::Closed(closed)` arm, and only when `closed.is_keepalive()`. It
  then calls `live.voice.notify(VoiceCommand::TcpPong { remote_good: good.unwrap_or(0) })`.
- No other pong reaches the voice task: not the barrier pongs, not `Unknown`, not `Lost`.
- `is_keepalive` is exact: only `InFlight::keepalive` (`bot:src/actor/live.rs:214`) has no command
  (`bot:src/actor/commands.rs:335` always sets one).

**Why only keep-alive pongs (B04-2 A).**
- They are upstream's evaluation points, and the cadence of the library's timeline tests.
- Barrier pongs arrive at the command rate, with up to 32 in flight. Handed over one by one through `notify`, 14 of
  them leave `capacity() <= CONTROL_RESERVE`:
  - `play` then answers `NotConnected`;
  - `notify` drops a `PingTick` or a bandwidth change (`bot:src/voice/mod.rs:60-64, 312-343`).
- On a multi-thread runtime this is more likely than one might think. The woken voice task waits in the worker's LIFO
  slot until the actor yields (review, B04-2).
- A `TcpPong` lost to a full channel loses no count, since the counters are cumulative.

**The order of the pings** (M-2; the owner, §13.0).
- `keepalive_tick` (`:211-218`) calls `self.voice.notify(VoiceCommand::PingTick)` **before**
  `self.control.try_send(WriterJob::Ping { .. })` and the FIFO push.
- This is the order of upstream (`sendPingInternal`, §2.3) and of the library's integration note (`lib:src/transport.rs:36-38`).
- It changes nothing else:
  - the two sends go to different channels and neither depends on the other;
  - the keep-alive count, the FIFO entry and the TCP ping's `CryptCounters` are untouched;
  - at `b291c3f` the voice task's loss rule does not read the TCP pong, so T2 changes no behaviour.
- It is not a guarantee. The voice task and the writer task race, so the wire order may still be TCP first. The timings
  of §3.5 carry one tick of slack for that, and T3 tests both orders (§5.2).
- No test can observe the order of two synchronous sends on two channels, so the line carries a comment citing upstream
  and the library.

Until T3, the voice task's arm for `TcpPong` does nothing.

### 3.4 `TunnelOnly` and connections without a UDP path (B04-3 A)

`UdpState` exists only with a datagram path. In these cases `TaskParts::udp` stays `None`, as at `b291c3f`:
- `UdpMode::TunnelOnly`;
- a transport without an address (the in-memory connector);
- a socket that could not be bound.

Such a connection has no policy, no UDP ping and no tunnelled ping (not even after T3t); its voice goes through the
tunnel, and `TcpPong` is ignored.

Murmur never learns a UDP address for such a bot (`sUdpSocket` starts invalid, §2.7), so it sends the bot's voice over
TCP already. The upstream client in TCP mode sends no UDP ping (`forcedTcp`, §2.3) and no tunnelled ping.

### 3.5 Timing with the default settings

Assumptions:
- ticks every 5 s; `r` is a TCP round trip;
- `P` is the instant a path breaks, `H` the instant it heals;
- all timings are measured from the policy's start (created in `voice::start`, before `KeepAlive`,
  `bot:src/actor/live.rs:100, 131`).

**Slack.** Whether the server has counted a tick's UDP ping when it answers that tick's TCP ping is a race (§3.3). When
it has not, the rise shows one tick later. Every bound below includes that tick; the "usually" column is the order the
library documents. The owner does not need exact numbers (§13.0), and the ADR texts of T0 and T8 use the bounds.

| Case | `b291c3f` (D11) | After (ADR-0052, B04-2 A): bound | Usually |
| --- | --- | --- | --- |
| UDP blocked from the start | fallback at the 20 s tick; marked | at the 20 s keep-alive pong (`20 s + r`); marked. Nothing ever rises, so the order does not matter | same |
| UDP breaks mid-connection | `P + 10 s` to `P + 20 s` | `P + 15 s` to `P + 30 s` (re-derived by the review with the lag); **not marked** | — |
| Return after a fallback | 5-10 s after `H` | 15-25 s after `H`: four pings must be counted each way | 15-20 s |
| Remembered-broken start, UDP works | at the 5 s tick | at the 15 s or the 20 s pong | 15 s |
| UDP round trip longer than a tick | never returns | returns | — |
| Process stall or suspend over 15 s | fallback, marked | none (the ping gate) | — |
| While on the tunnel | one UDP ping per tick | the same; the tunnelled ping is P-1 | — |

**Non-default `Timeouts::ping_interval` `p`.**
- The loss needs `max(20 s, 4 p)` of silence; the return needs four pings, about `4 p` to `5 p`.
- `p = Duration::MAX` (no keep-alive) sends only the first ping and never falls back, as at `b291c3f`.
- near keeps the defaults.

**The relay outage of the conformance suite** (`bot:tests/conformance.rs:599-651`; review "Checked and sound").

| Outage | `b291c3f` (fallback at `P + 10..20 s`) | After (fallback at `P + 15..30 s + r`) |
| --- | --- | --- |
| 8 s | never a fallback | never a fallback |
| 22 s | always a fallback | **sometimes**: the test would be flaky |
| 35 s | — | always a fallback, at least about 5 s before the end of the outage |

The speaker in that test is the bot whose UDP breaks, and it plays throughout. Its tunnelled *audio* clears Murmur's
flag, so these tests do not depend on P-1.

### 3.6 Murmur's downstream after a fallback, without the tunnelled ping (T3)

Without a tunnelled ping, Murmur keeps sending a bot's received voice to the bot's UDP address until it receives a
`UDPTunnel` message from that bot (§2.7). For the bot's own audio this works as follows:

- **A bot that plays during a fallback** sends its audio through the tunnel. The first frame clears the flag, so Murmur
  sends the channel's voice over TCP:
  - with raw receive, the bot hears it;
  - without raw receive (near), the actor drops it (`bot:src/actor/live.rs:517`).
  This is the same as at `b291c3f`.
- **A silent bot during a fallback** keeps a UDP downstream:
  - it receives nothing if the path is broken that way;
  - it receives normally if only its upstream is broken.
  This is the same as at `b291c3f`, and it is what P-1 is about.
- **After the return to UDP**, the flag returns to 1 only with the bot's next UDP audio. A bot that played through the
  tunnel and is silent after the return keeps a TCP downstream until it plays again. This is the same as at `b291c3f`;
  §4 row 14 lists it.

### 3.7 The keep-alive, the connection budget and reconnects

- **Keep-alive** (`bot:src/actor/live.rs:202-221, 437-440`): unchanged. The policy never ends a connection. The
  forwarding of §3.3 comes after `keepalive.on_pong()`; the order change of §3.3 does not touch the liveness count.
- **Connection budget** (D25): untouched. The rule opens no connection and causes no reconnect.
- **Reconnects** (D6): each connection gets a fresh policy, `PingClock` and `ResyncRule`. Only `known_broken` crosses
  connections, with the meaning of §2.3.
- **`CryptCounters` on TCP pings**: unchanged.

### 3.8 Error model

No new error type or variant.
- A ping that fails to encode is a warn line.
- A `TcpPong` that does not fit is dropped with `notify`'s warn line.
- `PlayError`, `PlaybackEnd`, `VoiceUnavailable` and `DisconnectReason` are unchanged.

### 3.9 Concurrency, ownership, cancellation

- `TransportPolicy`, `PingClock` and `ResyncRule` are plain values owned by the voice task. Nothing is shared and no
  lock is added.
- `TcpPong` takes the existing bounded command channel, once per keep-alive interval. No task, channel or timer is
  added.
- `known_broken` keeps one writer at a time (`Relaxed`).
- Cancellation is unchanged. The library's methods are synchronous.
- The clock is `tokio::time::Instant::now()`, so paused-clock tests drive it.

### 3.10 Public API diff

**None** for `mumble-bot` and `mumble-bot-fake`.

Doc changes:
- `UdpMode::Auto`;
- README "UDP and the TCP tunnel".

Internal items removed: `UdpPolicy`, `PingPlan`, `PongOutcome`, `LOSS_AFTER`, `RECOVERY_PONGS`, the bot's
`ResyncRule` and `RESYNC_AFTER`.

Internal items added:
- `PingClock`;
- `VoiceCommand::TcpPong`;
- `Closed::is_keepalive`;
- `VoiceTask::tcp_pong`;
- `transport_of`;
- `MemoryPeer::fail_sends` (test support);
- `VoiceTask::tunnel_ping`, in T3t only.

The transport state stays internal (F-B04-1).

### 3.11 Documentation (T3)

**`UdpMode::Auto`** describes:
- a start on UDP unless the in-memory mark is set;
- a UDP ping with every keep-alive, on either route;
- the official client's counters, checked at keep-alive pongs: the fallback after about 20 s on a path broken from the
  start and 15-30 s after a break, and the return after four good datagrams each way (15-25 s);
- that the mark is set only when a direction never worked in the connection;
- that the thresholds do not scale with `ping_interval`;
- that librumble's `transport::TransportPolicy` is the implementation.

The doc gives no exact instants. Also changed:
- the README `:191-200`, in prose;
- the module docs of `voice` and `voice::task`;
- the comment of the UDP receive error (`:466-469`);
- the comment of `keepalive_tick`.

---

## 4. Behaviour changes, one by one

Rows 1-15 come with T2-T5, rows 16-19 with T3t (P-1).

| # | Aspect | Before (`b291c3f`) | After | Observable? | Proved by |
| --- | --- | --- | --- | --- | --- |
| 1 | Signal | UDP pongs matched to pings | the server's `good` from keep-alive pongs and the local crypt `good` | timing | `stays_on_udp_while_both_directions_count`; the tests of §5.1 |
| 2 | Loss at the start | the 20 s tick | the 20 s keep-alive pong | same instant, give or take `r` | `falls_back_at_the_20s_pong_when_nothing_is_received`; T4 |
| 3 | Loss mid-connection | `P + 10..20 s` | `P + 15..30 s` | up to 10 s more voice lost | `mid_connection_break_…` in both orders; conformance 35 s |
| 4 | Return | 5-10 s | 15-25 s | longer on the tunnel | `mid_connection_break_…`, `known_broken_server_starts_…` in both orders, `a_lossy_path_returns_once_four_echoes_arrived` |
| 5 | Round trip longer than a tick | never returns | returns | yes | `a_lossy_path_returns_once_four_echoes_arrived` |
| 6 | Stray pong | resets the run | counts as a datagram; no RTT sample | timing | `a_stray_pong_is_not_a_round_trip` |
| 7 | Mark | at every fallback | only when a direction never rose; cleared at a return | the next connection starts on UDP after a mid-connection break | `mid_connection_break_…`, `known_broken_is_not_persisted`, `falls_back_at_the_20s_pong_…`, `a_server_that_counts_nothing_…` |
| 8 | Failed UDP send | — | still counts as an attempted ping | a route that vanished falls back | `a_ping_that_cannot_be_sent_still_counts_as_attempted` |
| 9 | Upstream-only break while others talk | fallback (no pongs) | fallback `CannotSend`, although the local count rises | yes | `a_server_that_counts_nothing_falls_back_while_echoes_arrive` |
| 10 | Resync | any decrypt error counts | only `Rejected` | barely | `a_datagram_shorter_than_a_header_asks_for_no_resync`; the 3 resync tests, unchanged |
| 11 | Pongs handed to the voice task | none | keep-alive pongs, with `good` (absent = 0) | internal | the three T2 tests |
| 12 | Ping order | TCP ping queued first | UDP ping asked for first | the server's count usually includes the tick's ping | the rig's two orders (§5.2) |
| 13 | Stall or suspend | fallback and mark | none | yes | the library's `a_stall_without_pings_is_not_a_loss` |
| 14 | Downstream after the return, for a bot that played through the tunnel and then stays silent | TCP until its next UDP audio | the same | no change | — (Murmur, §3.6) |
| 15 | `TunnelOnly`, no UDP path | no UDP | the same | no | `tunnel_only_has_no_udp_socket_and_no_udp_ping` (4 frames, unchanged) |
| — | RTT, allocations, logs, dependencies | — | RTT unchanged; 0 allocations, the pong path included; new log texts; librumble `c156822` | — | `crypt_counters_and_rtt_…`, `the_udp_send_path_allocates_nothing` (extended), `cargo deny check` |
| 16 | *(T3t)* Tunnelled ping | none | per the librumble outcome and B04-4 | on the wire | §5.5 |
| 17 | *(T3t)* Downstream of a silent bot during a fallback | stays on the dead UDP path | moves to TCP | yes | conformance `a_silent_listener_hears_…` |
| 18 | *(T3t, D-10 whole)* Downstream of a silent bot after the return | as row 14 | TCP for the rest of the connection, or until it plays over UDP: a bot that never plays never gets UDP back | yes | — (Murmur) |
| 19 | *(T3t, D-10 whole)* An idle bot without raw receive during a fallback, or after a remembered-broken start | no TCP downstream while idle | the channel's voice over TLS, dropped in the actor | cost only | — (§10.5) |

---

## 5. Tests (librumble-bot)

### 5.1 Existing tests

**Removed** (`bot:src/voice/udp.rs`, 10 tests):
- `starts_on_udp_unless_known_broken`;
- `udp_has_fifteen_seconds_of_grace_…`;
- `a_good_pong_renews_the_grace`;
- `recovery_needs_two_consecutive_good_pongs`;
- `an_unanswered_ping_resets_…`;
- `a_pong_that_is_not_outstanding_resets_the_run`;
- `a_lossy_path_does_not_flap`;
- the three resync tests.

Their subjects are tested in librumble: 25 transport tests, 3 resync tests and 8 timelines.

**Kept**: the 3 `PingClock` tests (`proto:783-923`).

**Changed in `udp_tests.rs`.**

*The rig:*
- `tick_at` follows each tick with a `TcpPong` carrying the server's count (`proto:976-1004`), after the server has
  collected the tick's ping. That is the library's order.
- A second helper, `tick_at_late`, sends the `TcpPong` with the count read **before** the server collects (M-2).
- Without T3t the collector still panics on a non-audio tunnel packet, so any tunnelled ping fails the test loudly.
- **The route is observed through audio.** `probe_route()` plays one 20 ms frame and reports `Tunnel` if it reached the
  tunnel collector and `Udp` otherwise. The prototype used the count of tunnelled pings for this, which T3 does not send.
  - A probe sent over a cut link costs the bot one nonce. The server's crypt state tolerates the gap, as it does on a
    real lossy network.
  - The implementer checks this with `a_long_outage_is_repaired_by_the_resync_through_the_actor` still passing.

*Renamed or re-timed (prototype, rebased):*
- `no_fallback_within_15s_grace` → `no_fallback_within_20s`.
- `falls_back_after_15s_…` → `falls_back_at_the_20s_pong_when_nothing_is_received`: marked, and a probe goes through
  the tunnel.
- `mid_connection_break_falls_back_and_recovers`, in the library's order:
  - `Udp` through the 30 s pong;
  - `Tunnel` after the 35 s pong, not marked;
  - the return after the 55 s pong.
- `a_transient_receive_error_…`: the return at the 20 s pong.
- `a_single_receive_error_is_retried_at_once`: `crypt.good == 2`.
- `udp_pings_continue_while_on_tunnel`.
- `single_pong_on_lossy_path_…` → `a_lossy_path_returns_once_four_echoes_arrived`.
- `mismatched_pong_…` → `a_stray_pong_is_not_a_round_trip`.
- `known_broken_server_starts_on_tunnel_after_reconnect_and_recovers`: the return at the 15 s pong.

*Unchanged, checked by reading:*
- `udp_used_from_the_start`;
- `repeated_receive_errors_…`;
- `a_play_whose_caller_is_gone_…`;
- `known_broken_is_not_persisted`: `CannotReceive` at the 20 s pong; marked, because the local count never rose;
- `bitrate_recomputed_on_transport_switch`;
- `crypt_counters_and_rtt_…`;
- `a_decrypt_iv_resync_…`;
- the three resync tests (24-byte garbage is `Rejected`);
- `a_long_outage_is_repaired_…`;
- every test of `task.rs`;
- `tests/voice_udp.rs`.

`the_receive_pause_is_cleared_once_it_is_over` gains the `clock` field.

### 5.2 Added tests, with the mutant each one kills

Each mutant runs on a scratch copy with its own `CARGO_TARGET_DIR`, only with at least 5 GB free, and the copy is
deleted afterwards (LESSONS L9, L10, L16, L18). The result goes into the commit body. Without the disk, the mutant is
skipped and the body says so.

| Test | Task | Asserts | Kills |
| --- | --- | --- | --- |
| `a_keepalive_pong_hands_the_servers_count_to_the_voice_task` | T2, `actor/live.rs` tests (`Live::detached`, the voice command receiver held by the test) | after a keep-alive tick and its pong `good: Some(7)`, the receiver holds `PingTick` and `TcpPong { remote_good: 7 }`; with `good: None`, `remote_good: 0` | no forwarding; another field; another default |
| `a_barrier_pong_is_not_handed_to_the_voice_task` | T2 | a command's barrier pong closes its window, and no `TcpPong` follows | forwarding every pong (`proto:209-219`) |
| `a_burst_of_barrier_pongs_does_not_crowd_out_a_play` | T2 | 32 windows closed while the voice task does not run, then `VoiceLink::play` reaches the channel | the same mutant. Kept, although redundant, because it pins the consequence (§13, B04-2) |
| `stays_on_udp_while_both_directions_count` | T3 | five minutes, every ping answered, a playback running: always `Udp`, never marked | `remote_good` passed as 0 |
| `a_ping_that_cannot_be_sent_still_counts_as_attempted` | T3 | `MemoryPeer::fail_sends(u32::MAX)` (the peer of `fail_recvs`, `bot:src/voice/datagram.rs:128`): every send fails; the fallback comes at the 20 s pong; marked | `on_udp_ping_sent` called only on `Ok` (M-3 a) |
| `a_server_that_counts_nothing_falls_back_while_echoes_arrive` | T3 | pings answered, so the local count rises, while every `TcpPong` carries `remote_good: 0`: `Tunnel` after the 20 s pong, marked | the local count passed as `remote_good` (M-3 b) |
| `a_datagram_shorter_than_a_header_asks_for_no_resync` | T3 | a 3-byte datagram at 6 s, a 24-byte one that does not decrypt at **7 s**: exactly one request, at 7 s | `Decrypt(_)` → failure (the `b291c3f` arm): two requests. `TooShort` → `on_decrypted`: none (m-6) |
| `mid_connection_break_…_when_the_pong_comes_first` | T3, `tick_at_late` | the same scenario: `Tunnel` after the 40 s pong, the return one tick later than in the library's order | proves the one-tick slack of §3.5 (M-2) |
| `known_broken_server_…_when_the_pong_comes_first` | T3, `tick_at_late` | the return after the 20 s pong | the same |
| changed `mid_connection_break_falls_back_and_recovers` | T3 | the exact pongs above; `!broken` | `known_broken.store(to == Tunnel)`; `on_udp_ping_sent` never called; **`on_tcp_pong` fed the previous tick's counts** (M-3 c: the exact pongs move) |
| changed `falls_back_at_the_20s_pong_…` | T3 | marked | `known_broken` ignoring `memory_update` |
| `the_udp_send_path_allocates_nothing`, **extended** | T3 | each iteration also handles one `TcpPong` with a rising count, all within 20 s of the start, so the route does not change: 0 allocations (m-9) | `ping_tick` through the owned `encode_ping` (`proto:356`); an allocation on the evaluation path |
| `udp_blocked_from_the_start_falls_back_through_the_actor` | T4, `tests/voice_udp.rs`, paused clock | see below | the actor not forwarding (no fallback ever) |

**`udp_blocked_from_the_start_falls_back_through_the_actor`.** The bot's UDP peer is a bound socket the test never
reads (`set_udp_peer`). The test:
- at 19.98 s installs `Script::new().sleep(50 ms)` on the connection (`fake:src/script.rs`; afterwards the model takes
  over), so the 20 s TCP ping is answered at about 20.03 s;
- plays one frame at 19 s: no `UDPTunnel` audio reaches the fake;
- plays one at 20.2 s: tunnelled audio arrives.

This asserts the fallback at the **20 s** pong, as §4 row 2 says, without relying on the exact boundary of a zero
round trip. This is the remedy of librumble's review R5-05 (`L05:plans/WP-L05-udp-transport-policy.review.md:164-178`);
the exact boundary keeps its unit test in librumble (m-1).

### 5.3 Gates (every task)

One `&&`-chained command (LESSONS L12), with `CARGO_BUILD_JOBS=2`:

`cargo fmt --check && cargo clippy -p mumble-bot --all-targets -- -D warnings && cargo clippy -p mumble-bot-fake --all-targets -- -D warnings && RUSTDOCFLAGS='-D warnings' cargo doc --no-deps && cargo test -p mumble-bot && cargo test -p mumble-bot-fake`

Plus:
- `cargo deny check` in T1 and T1′;
- `cargo test -p mumble-bot --test conformance --no-run` in T5 and T5t.

Expected counts for `mumble-bot` (625 passed, 39 ignored at `b291c3f`):

| After | Passed | Ignored | Change |
| --- | --- | --- | --- |
| T1 | 625 | 39 | — |
| T2 | 628 | 39 | +3 |
| T3 | 624 | 39 | −10 + 6 |
| T4 | 625 | 39 | +1 |
| T5 | 625 | 39 | — |
| T3t | 626 (627 under B04-4 A′) | 39 | §5.5 |
| T5t | — | 40 | +1 |

`mumble-bot-fake` stays at 186.

### 5.4 Murmur conformance (reviewer, Docker, once)

**The procedure** (m-5):
1. Start the pinned image on a loopback port, never a live server, with at least 5 GB free.
2. Run `conformance_setup`, then the suite with `--skip reconnect_storm_without_a_budget_is_banned`.
3. Run the control test alone, on a restarted container.
4. Every further test process (the mutant run of §5.5) starts after a container restart and a fresh
   `conformance_setup`, or 130 s later. Two processes within 130 s can together exceed Murmur's 10 connections per
   120 s (`bot:tests/conformance.rs:8-12`).
5. A mutant copy is built in the scratchpad with its own `CARGO_TARGET_DIR` and deleted afterwards (LESSONS L7, L10,
   L16, L18).

**What T5 changes:**
- `udp_outage_beyond_the_grace_period_is_repaired`: the outage goes from 22 s to **35 s**; its doc says the fallback
  comes "15 to 30 seconds after the path breaks".
- The helper `udp_outage_is_repaired`:
  - below 15 s, it asserts no tunnelled voice;
  - from **35 s** on, it asserts tunnelled voice (`end > during`);
  - from 15 s to 35 s, it panics at its start, so no caller asserts what the rule does not guarantee (m-3).
  - The fallback may come as late as `P + 30 s + r`, and voice must then cross, which is why the upper bound is 35 s.
- `udp_outage_below_the_grace_period_is_repaired` (8 s): unchanged.

What the run covers: Murmur's real `good` counters in keep-alive pongs, the fallback and return under the rule, and the
resync after a real outage.

### 5.5 T3t and T5t (conditional on P-1 and B04-4)

These run only if librumble keeps D-10 (in some form) and after the owner answers B04-4. Otherwise they are dropped,
and the work log records why.

**T3t, the code.**
- `tunnel_ping(timestamp)`: `out.reserve(MAX_UDP_PACKET_SIZE)`, `encode_tunnel_ping_into(timestamp.max(1), &mut out)`,
  `out.split().freeze()`, then `lane.try_send(VoiceJob::Tunnel(_))`. A full lane drops it with a debug line.
- It is called at `FellBack`, with `udp.clock.last()`, and in `ping_tick` when `plan.tunnel`.
- Under B04-4 A′, both calls also need `self.raw.is_some()`.
- `.max(1)`: Murmur drops a tunnelled payload under 2 bytes **before** it clears the flag (§2.7), and timestamp 0 encodes
  to one byte.
- Whatever librumble settles is followed as written. If its rule differs from D-10 as cited here (for example, only at
  the move), T3t is re-planned.

**T3t, the tests.**
- The rig's collector records tunnelled pings, as in the prototype.
- The task tests gain the `tunnel_pings` assertions (`proto:1050-1196`): one at the move, one per tick on the tunnel,
  one at a remembered-broken start with a timestamp ≥ 1.
- Under A′, the rig with `raw: None` asserts none.
- New: `a_connection_without_udp_sends_no_tunnelled_ping`, and under A′
  `a_bot_without_raw_receive_sends_no_tunnelled_ping`.
- T4's test gains one assertion: a tunnelled `Ping` (timestamp ≥ 1) arrives at the fake at the fallback, when the bot's
  configuration sends one.
- Mutants:
  - no ping at `FellBack`;
  - `plan.tunnel` ignored;
  - `.max(1)` dropped;
  - under A′, the raw-receive condition dropped.

**T5t: `a_silent_listener_hears_through_the_tunnel_after_its_udp_breaks`** (m-4).
- A listener bot with `VoiceReceive::Raw` connects through `Relayed`; a speaker bot without a relay plays continuously.
- The `Relay` gains a `down_voice` counter: datagrams to the bot over 40 bytes, like `up_voice`.
- The steps:
  1. Wait until `down_voice` grows and raw packets arrive: the downstream is UDP.
  2. Pause the relay at `P`. The listener never talks.
  3. Take the baseline of raw packets at `P + 2 s`, after the queues drain.
  4. Assert no growth until `P + 15 s`, the earliest fallback.
  5. Assert growth before `P + 35 s`, while the relay is still paused: those packets can only come through the tunnel.
  6. Resume the relay and end the test.
- It takes about 60 s.
- **One mutant run** (procedure of §5.4): with the tunnelled ping disabled, the test must fail. This is the only check
  that the pinned Murmur 1.5 behaves as `master` reads.

---

## 6. near (consumer section, after the bot's pull request is merged)

### 6.1 Changes

- **Branch:** near's own branch for this package, from near `main` (`3e830b1` or later; LESSONS L13). WP-B03 is merged
  there (near#53).
- **`Cargo.toml:39-40`:** both revs move to the full hash of WP-B04's merge (placeholder `<WP-B04 merge>`).
  - `cargo update -p mumble-bot -p mumble-bot-fake`.
  - Expected lockfile effect: the bot packages at the merge; the three librumble packages at `c156822`, or at the
    merge settling P-1; **no crates.io package moves**. Anything more stops the task.
- **`scripts/check.sh`:** unchanged.
- **ADR-0023:** a dated amendment "librumble-bot WP-B04". It states the rev, and that the bots near runs change their
  voice transport rule (ADR-0014 D11 amendment; librumble ADR-0052):
  - about 20 s of voice lost on a path broken from the start, as before;
  - 15-30 s after a mid-connection break, where it was 10-20 s;
  - 15-25 s on the tunnel before UDP returns, where it was 5-10 s;
  - no near code or configuration change.
  Whether near's bots send a tunnelled ping is stated as built (T3t; under B04-4 A′ they send none).
- **`docs/FOLLOW-UPS.md`:** a row with status *upstream* for F-B04-2, **only if near's bots send tunnelled pings**:
  under B04-4 A, or if T3t covers all bots.
- **`docs/plans/WP-B04-librumble-l05-alignment.md`:** a pointer, in the form of `5078118`.
- **`docs/PROGRESS.md`** (orchestrator).

### 6.2 What does not change in near

- near-mumble code and texts.
- near-mumble tests: `udp_peer: None` means no policy and no tunnelled ping in any outcome (B04-3 A).
- Configuration: near sets no `UdpMode`, no `VoiceReceive` and no `Timeouts`.

### 6.3 Tests and gates (near)

- `scripts/check.sh --deny near-mumble near`.
- `cargo test -p near-mumble`.
- `scripts/full-test.sh --db` before the pull request.
- `crates/near-mumble/tests/conformance.rs` (owner only): optional; step 4 holds on either transport.

---

## 7. Crypto-agility (near `WORKFLOW.md`, "Crypto-agility")

| Primitive | Where chosen | Touched by WP-B04? | Replacement path |
| --- | --- | --- | --- |
| Voice OCB2-AES128 (`CryptSetup`) | `mumble-crypto`, imposed by the protocol | **read only**: `VoiceCryptState::good()`; the resync rule decides when to send the protocol's empty `CryptSetup`. `mumble-crypto` is unchanged between the two revs | protocol-bound. The policy takes plain `u32` counts and stays valid under another cipher |
| TLS of the control channel | `lib:src/tls.rs`; F-B03-4 | no. T3t adds a plaintext `UDPTunnel` ping inside the existing TLS stream | as WP-B03 §7 |
| "UDP broken" memory | upstream keys it by the SHA-1 digest of the server's certificate (`database->setUdp(qbaDigest, …)`) | no hash: one flag per `Bot`, in memory | none needed. If it were ever persisted, the key would be a new decision |
| Certificates | `Identity`, `AcceptAnyServerCert` | no | as WP-B03 §7 |

WP-B04 adds no primitive, stores nothing, and hard-wires nothing that was configurable.

---

## 8. Tasks

The rules for every task:
- one logical change and one Conventional Commit;
- files staged by explicit path, pushed at once (LESSONS L4, L8);
- the gate of §5.3 green.

The tasks run in order. T0 touches only documents and may run alongside T1. T3t and T5t wait for P-1 and B04-4.

| Task | Commit | Files | Tests and checks |
| --- | --- | --- | --- |
| **T0** (after the owner's answers) | `docs(decisions): record the WP-B04 decisions in ADR-0014` | `docs/decisions/ADR-0014-librumble-bot.md`, `docs/FOLLOW-UPS.md` (see below) | none; checked against §10, §11 |
| **T1** | `build(deps): move librumble to c156822 (WP-L05)` (or the P-1 merge, §3.1) | `Cargo.toml`, `Cargo.lock` | the gate; `cargo deny check`; 625/39 |
| **T2** | `refactor(actor): hand the keep-alive pongs to the voice task after its UDP ping` | `src/voice/mod.rs`, `src/correlate.rs`, `src/actor/live.rs`, `src/voice/task.rs` (the arm) | 3 tests with mutants; whole suite |
| **T3** | `feat(voice): choose the transport with librumble's policy and resync rule` | `src/voice/{task,udp,udp_tests,datagram,mod}.rs`, `src/config.rs`, `README.md` | §5.1-§5.2 with mutants; whole suite |
| **T4** | `test(voice): fall back through the actor when UDP is blocked` | `tests/voice_udp.rs` | its test with its mutant; whole suite |
| **T5** | `test(conformance): time the outages by the official client's rule` | `tests/conformance.rs` | `--no-run`; the gate |
| **T1′** (only if librumble answers P-1 after T1) | `build(deps): move librumble to <merge>` | `Cargo.toml`, `Cargo.lock` | as T1 |
| **T3t** (conditional) | `feat(voice): send the tunnelled ping …` (wording per the outcome) | `src/voice/task.rs`, `udp_tests.rs`, `tests/voice_udp.rs`, `src/config.rs`, `README.md` | §5.5 with mutants; whole suite |
| **T5t** (conditional) | `test(conformance): check on Murmur that the tunnelled ping moves the downstream` | `tests/conformance.rs` | `--no-run`; the reviewer runs it and its mutant |
| **T6** | `docs: add the WP-B04 work log` | `docs/WP-B04.md`, `CLAUDE.md`, `docs/FOLLOW-UPS.md`, this plan ("As built") | none; then the reviewer's conformance run (§5.4) |
| — | review, pull request, merge (orchestrator) | | |
| **T7** | near: `build(deps): move mumble-bot to librumble-bot WP-B04` | `Cargo.toml`, `Cargo.lock` | §6.3 |
| **T8** | near: `docs: record the WP-B04 pin and the bots' transport rule` | `docs/decisions/0023-mumble.md`, `docs/FOLLOW-UPS.md` (if any), the pointer | none |
| **T9** | near: `docs(progress): …` (orchestrator) | `docs/PROGRESS.md` | none |

**T0 in detail.** The ADR-0014 amendment "WP-B04" records:
- the answers to B04-1..3 (and B04-4 when asked);
- D11's own rule replaced by librumble's `TransportPolicy` and `ResyncRule`, with the **bounds** of §3.5 and no exact
  instants;
- the mark's new meaning;
- `TunnelOnly`;
- the 2026-11-06 owner confirmation (two pongs) superseded;
- the memory-only mark restated on its changed premise (m-8, B04-1);
- the 35 s conformance outage;
- the ping order;
- the tunnelled ping pending on P-1.

The `docs/FOLLOW-UPS.md` rows of §11.

**Commit types** follow LESSONS L5:
- T2 changes no behaviour at `b291c3f` (`refactor`);
- T3 changes documented behaviour without changing the API (`feat`);
- T4 and T5 change only tests (`test`).

T3 is the one full implementer session.

---

## 9. Risks

| Risk | Mitigation |
| --- | --- |
| The rebase brings back an allocation (`proto:356`) | `the_udp_send_path_allocates_nothing` |
| The rig shows exact instants the wire does not guarantee (M-2) | both orders are tested; the docs and ADRs carry only bounds |
| librumble changes more than D-10 when it answers P-1 | T1 and T1′ stop and return to the planner (§3.1) |
| P-1 stays open for a long time | T0-T6 do not depend on it; the bot behaves as upstream until then |
| Murmur 1.5 (the pinned image) differs from `master` on the flag | T5t and its mutant (if T3t runs) |
| A server that does not report `good` | fallback after about 20 s, marked, voice on the tunnel (ADR-0052 R-2, as upstream) |
| The paused fake test races a real UDP socket | the peer never answers; the assertions fail loudly on any datagram |
| More voice lost per mid-connection break, a longer tunnel phase | accepted with B04-1 A; the owner: "the timings are not really a problem" |
| A future `FallbackCause` variant | it is `#[non_exhaustive]`; the bot only logs it |
| A future `TransportChange` or `TransportState` variant | a compile error at the pin move that brings it |
| Longer conformance runs | about 13 s more (35 s outage), plus about 60 s for T5t |

---

## 10. Decisions for the owner

### 10.1 B04-1 — Replace D11's own rule with librumble's rule?

**Context.** ADR-0014 D11 gives the bot its own rule, after pymumble-typed:
- it listens for UDP pongs;
- it falls back after 15 s without one;
- it returns after two consecutive pongs (owner confirmation, 2026-11-06);
- it marks the server at every fallback, in memory only, "because the probe is fast" (ADR-0014 "Open").

For librumble the owner accepted ADR-0052 instead: the official client's counters, read at TCP pongs; 20 s plus four
pings to fall back; four datagrams each way to return; the mark only when a direction never worked. ADR-0052 also adds
three things upstream does not do:
- it detects a break mid-connection;
- the ping gate, so that a stall is not a loss;
- the tunnelled ping. That one is **not** part of this decision: it is P-1.

D-9 asks the owner's go and a D11 amendment before the bot aligns. The changes are listed in §3.5 and §4, as bounds.

**Options.**

- **A — Adopt librumble's rule and resync rule (recommended).**
  - Consequences:
    - one rule for rumble and the bot;
    - the official client's counters and thresholds;
    - a mid-connection break detected at `P + 15..30 s` (`P + 10..20 s` before);
    - the return after 15-25 s (5-10 s before);
    - paths with a long round trip return to UDP;
    - a stall or a suspend no longer falls back;
    - a mid-connection break no longer marks the server;
    - the conformance outage grows from 22 s to 35 s;
    - the 2026-11-06 confirmation is superseded.
  - **The mark stays in memory only.** The premise changes: from a remembered-broken start, the probe takes 15-25 s
    (5-10 s before), and the mark now means "UDP never worked in a connection of this bot". The conclusion stands:
    - only the first connection of a process pays the 20 s loss (ADR-0052 R-3);
    - a server marked by mistake costs one probe of 15-25 s on the next connection;
    - persisting the mark would need a key for the server and a store, which the bot does not have (§7).
- **B — Keep D11.** The pin moves (it is additive) and the bot keeps its 13 tests.
  - Consequences:
    - no behaviour change; the 22 s outage stays;
    - two implementations of the rule remain, against the "lowest common layer" rule of both repositories;
    - paths with a long round trip never return;
    - a transient break marks the server.

**Recommendation: A.** It follows the standard (the official client) and the rule the owner already chose for the
library. Two of its points go beyond upstream, mid-connection detection and the ping gate. Both make the bot safer
than upstream, and both were accepted by the owner in ADR-0052. The cost is slower detection and return, which the
owner called "not really a problem".

### 10.2 B04-2 — Which TCP pongs feed the rule?

**Context.**
- `on_tcp_pong` accepts any reply (`lib:src/transport.rs:371-373`). The official client sends only keep-alive pings.
- The bot also sends a barrier `Ping` after every command, with up to 32 in flight.
- Pongs reach the voice task through its 16-slot command channel, 2 of them reserved.
- The prototype hands over every pong. A burst of 14 then makes `play` answer `NotConnected` and drops a `PingTick`
  (§3.3).

**Options.**
- **A — Keep-alive pongs only (recommended).** One `TcpPong` per interval. Exactly upstream's evaluation points, and
  timings independent of the command traffic. A rise can show up to one interval later than with every pong.
- **B — Every pong, through a coalescing slot** (an atomic or a `watch`, and a new arm in the voice task). It
  evaluates more often, without crowding the channel, but adds shared state and an arm to the biased loop, and the
  timings then depend on the command traffic.
- **C — Every pong through the command channel** (the prototype). It has the defect above.

**Recommendation: A.** The counters are cumulative, so skipping barrier pongs loses nothing.

### 10.3 B04-3 — `UdpMode::TunnelOnly` and connections without a UDP path

**Context.** WP-L05 §7.2 suggested a `ForceTcp` policy for `TunnelOnly`, "so the state reads `Forced`". The bot's
`TunnelOnly` never sends a datagram and exposes no state. A transport without an address (near's tests) has no UDP
path either.

**Options.**
- **A — No policy, as at `b291c3f` (recommended).**
  - Murmur never learns a UDP address for such a bot (`sUdpSocket` starts invalid, §2.7), so it already sends the
    bot's voice over TCP.
  - The upstream client in TCP mode sends no ping over UDP.
  - The test counting four `UDPTunnel` frames and near's `voice_frames` stay as they are.
- **B — A `ForceTcp` policy for `TunnelOnly`.** The state would read `Forced`, but nothing reads it. If librumble
  keeps D-10, it adds a tunnelled ping per tick with no effect on Murmur, and changes the bot's test.

**Recommendation: A.** It is upstream's behaviour, and it holds whatever librumble decides on P-1.

### 10.4 P-1 — The tunnelled ping: pending on librumble, not asked here

**The owner, 2026-12-06:** "a UDP ping inside the TCP tunnel does not seem very sensible: with the tunnel there is one
channel and it already has its own ping". The owner asked the rumble session to verify the official client and, if
needed, to correct librumble (ADR-0052 D-10). The bot then aligns with the result.

**Facts for that check**, read on 2026-12-06 (§2.3, §2.7). The rumble session decides; these are not arguments for one
outcome.
- The official client never sends a tunnelled ping. Its UDP ping is sent with `force = true`, and its TCP ping follows.
- On Murmur, the TCP `Ping` does not touch the per-user flag that chooses UDP or TCP for the voice **sent to** that
  user. Only a `UDPTunnel` message of 2 bytes or more clears it, and only UDP audio from the user sets it again.
- D-10's purpose is therefore not liveness, which the TCP ping already provides. It is to move that downstream to TCP
  for a client that does not talk. A client that talks moves it with its own tunnelled audio.

**How this plan stays robust.**
- T0-T6 send no tunnelled ping, which is upstream's behaviour, and never name the D-10 API (§3.1).
- If librumble drops D-10, T3t and T5t are dropped, T1 or T1′ pins the result, and F-B04-2 is not opened.
- If librumble keeps D-10 in some form, T3t and T5t follow it, and B04-4 is asked first.

### 10.5 B04-4 — *(conditional: asked only if librumble keeps D-10)* Which bots send the tunnelled ping?

**Context.**
- The tunnelled ping helps only a bot that receives voice (`VoiceReceive::Raw`). For a silent one, it moves Murmur's
  downstream to TCP after a fallback, and at a remembered-broken start (§3.6, §2.7).
- For a bot without raw receive, all of near's bots included, received voice is dropped in the actor, so a TCP
  downstream is pure cost.

**Options.**
- **A — Every bot sends it (ADR-0052 D-10 whole).** It follows librumble's instruction to consumers. For a bot
  without raw receive:
  - while idle during a fallback, it receives the whole channel's voice over TLS (about 250 frames per second with
    five talkers) and drops it;
  - after a remembered-broken start, it does so for the whole connection;
  - after the return, a silent bot stays on a TCP downstream until it plays over UDP (§4 rows 18-19);
  - this adds load to the same degraded path that carries the keep-alive pongs, a risk the review raises but nobody
    has measured;
  - F-B04-2 (non-Murmur servers, ADR-0052 R-1) reaches near.
- **A′ — Only bots with raw receive (recommended if this is asked).** A listening bot gets D-10's benefit; any other
  bot behaves as upstream and as at `b291c3f`.
  - near sends none, so F-B04-2 gets no near row.
  - It deviates from librumble's `TransportChange::FellBack` doc, which the ADR-0014 amendment records with this
    reason.
  - Raw receive is fixed per connection, so the condition is a field test (`self.raw.is_some()`).
- **B — No bot sends it** (upstream). A silent listener keeps receiving nothing on a downstream-broken path until it
  talks or reconnects.

**Recommendation: A′.** It keeps D-10 exactly where its reason applies and upstream's behaviour everywhere else.

---

## 11. Choices made without asking

- **The pin target is `c156822`**, unless P-1 lands first (§3.1).
- **The ping order follows upstream:** UDP ping first (§3.3). The owner's remark of 2026-12-06 placed this outside the
  decisions.
- **The timings are bounds, with one tick of slack.** The docs and ADRs carry no exact instants.
- **`on_tcp_pong` rather than `observe`:** the `Message` stays in the actor.
- **The first UDP ping at the voice task's start stays:** Murmur learns the address at once.
- **`PingClock` keeps the RTT statistics.**
- **The conformance helper refuses outages of 15-35 s.**
- **The task tests observe the route through probe frames,** not through tunnelled pings.
- **`MemoryPeer::fail_sends`** is added as test support.
- **T4 delays the fake's pong with a script** rather than asserting a zero-round-trip boundary.
- **The tunnelled-ping parts are in separate tasks** (T3t, T5t).
- **Follow-ups** (rows T0 opens):
  - F-B04-1 (*watch*): the transport state is not exposed. An additive `BotStats` field or `Event` variant when a
    consumer needs it.
  - F-B04-3 (*upstream*, open until librumble answers): P-1, the tunnelled ping (rumble session, ADR-0052 D-10). It
    closes with T3t, T5t or their removal.
  - F-B04-2 (*upstream*): how uMurmur and Grumble treat a tunnelled ping (ADR-0052 R-1). Opened **only with T3t**; a
    near row only if near's bots send it.
  - F-B03-2, F-B03-4 and F-B03-7 are unchanged.

---

## 12. Verification done while planning

Reading only; nothing was compiled (6.4 GB free on `/` during both revisions, while another agent was compiling).
Every claim could be settled by reading.

| Step | Result |
| --- | --- |
| librumble `git fetch`, `git log 6132f2e..origin/main`, `git diff --stat` | §2.1 |
| `lib:src/transport.rs` (the `:36-38` order note and the `:100-121` example), `voice.rs`, `voice_crypto.rs` | §2.3 |
| ADR-0052, the WP-L05 plan, its review (R5-05), `L05:WP-L05.md`, the prototype diff | §2.3, §2.4, §5.2 |
| `murmur:` `Server.cpp` (`message`, `run`, `sendMessage`), `ServerUser.cpp` (constructor), `src/mumble/ServerHandler.cpp` (`sendPingInternal`, `message`), read through the web | §2.3, §2.7. They confirm the review's m-2 and its B04-3 premise |
| The bot at `b291c3f`: `actor/live.rs:195-221` (the order), `voice/datagram.rs:110-205` (`fail_recvs`, a cut link answers `Ok`), `config.rs:98-129`, `udp_tests.rs` (`bitrate_recomputed_…`), `tests/conformance.rs:599-801` (the relayed bot is the speaker) | §3.3, §3.5, §5 |
| The fake: `conn.rs:361-381`, `script.rs:1-7, 100-125` (a script's `sleep`, then the model takes over), `world.rs:944-956, 980-987`, `voice.rs:115-131` | §5.2 (T4) |
| near `main` `3e830b1`: `Cargo.toml`, `Cargo.lock`, `near-mumble/src/config.rs:55-65`, `CONFORMANCE.md:75`, ADR-0023, `FOLLOW-UPS.md` | §2.6, §6 |

Not run: any build or test, the rebased prototype, the mutants, `cargo deny`, the Murmur conformance suite.

---

## 13. Response to review (`3d8776b`)

### 13.0 The owner's remarks on the review (2026-12-06, relayed by the coordinator)

- On M-2: "the timings are not really a problem". The order follows upstream, is not a decision, and the timings
  carry one tick of slack.
- On M-1 and B04-1: the tunnelled ping "does not seem very sensible", and the rumble session verifies it in librumble.
  It is pending (P-1), its parts are separable (T3t, T5t), and B04-1 covers only the rule.

### 13.1 Major

- **M-1 — accepted, and reshaped by the owner's remark.**
  - Checked:
    - Murmur's flag (§2.7, read on `master`);
    - near's raw receive off (`near:crates/near-mumble/src/config.rs:55-65`);
    - the drop in the actor (`bot:src/actor/live.rs:517`).
  - The review's option A′ is B04-4 A′, the recommendation if librumble keeps D-10.
  - The three effects on bots without raw receive are B04-4 A's consequences and §4 rows 18-19. The row "a silent bot's
    downstream stays on TCP after the return" is row 18, and row 14 is its `b291c3f` analogue.
  - The keep-alive pressure argument is plausible but unmeasured. The plan states it as an unmeasured risk and does not
    rest the recommendation on it.
  - The near consequences (§6.1) are conditional on the outcome.
- **M-2 — accepted.**
  - Checked: `bot:src/actor/live.rs:211-218` queues the TCP ping first; the library's note and example are at
    `lib:src/transport.rs:36-38, 100-121`; upstream's `sendPingInternal` sends the UDP ping first.
  - Changes in the plan:
    - T2 swaps the order (§3.3). It is the standard order and changes nothing else, so it is not a decision, as the
      owner wished.
    - §3.5, §4, §3.11 and the T0 and T8 texts give bounds with one tick of slack.
    - T3 tests the fallback and the return in both orders (§5.2).
  - One point cannot be done: a test that pins the order of two synchronous sends on two channels. The line carries a
    citing comment instead.
- **M-3 — accepted.**
  - Checked: a cut memory link answers `Ok` (`bot:src/voice/datagram.rs:203-205`), and the fake's pong carries
    `good: Some(0)`.
  - Added: `a_ping_that_cannot_be_sent_still_counts_as_attempted` (with `fail_sends`) and
    `a_server_that_counts_nothing_falls_back_while_echoes_arrive`.
  - The "Kills" column is corrected: the lag mutant is killed by the exact pongs of `mid_connection_break_…`, not by
    `stays_on_udp_…`.

### 13.2 Minor

- **m-1 — accepted.** R5-05 resolved the boundary the other way. T4 delays the 20 s pong by 50 ms with a fake script
  and asserts the 20 s pong. The claim "R5-05 made the same point" is withdrawn.
- **m-2 — accepted.** The length check comes before the flag is cleared (`murmur:` `Server::message`), so `.max(1)` is
  required (§2.7, §5.5); the other two facts are in §2.7.
- **m-3 — accepted.** The tunnelled-voice assertion starts at 35 s, and 15-35 s panics.
- **m-4 — accepted.** The baseline is taken at `P + 2 s`, then no growth until `P + 15 s`, growth before `P + 35 s`,
  and `down_voice` (§5.5). The test moved to T5t with the tunnelled ping.
- **m-5 — accepted** (§5.4, procedure steps 4-5).
- **m-6 — accepted.** The instants are 6 s and 7 s, and both mutants are named.
- **m-7 — accepted.** near is cited at `main` `3e830b1`, the branch starts from `main`, and the "still open" clause is
  gone.
- **m-8 — accepted.** B04-1 A restates the memory-only premise with the new numbers and its conclusion; T0 records it.
- **m-9 — accepted.** The existing allocation test also handles a `TcpPong` per iteration. No new dependency is
  needed: the counting allocator is already there.

### 13.3 Rebutted or kept against the review

- **The redundant burst test (B04-2 remark).** Kept. It kills no extra mutant, but it pins the user-visible
  consequence (`play` refused). Without it, a later change to the channel's capacity could make the barrier test pass
  while the defect it guards against comes back in another form.
- **M-1's failure scenario as the basis of the recommendation.** Not rebutted in substance. B04-4's recommendation
  rests on "no benefit without receive", not on the unmeasured keep-alive pressure.
- Nothing else is rebutted.

---

## 14. As built

Filled in by T6.
