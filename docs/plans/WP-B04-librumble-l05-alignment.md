# WP-B04 — librumble-bot: align to librumble WP-L05 (voice transport policy and resync rule), then near

**Status:** **accepted on 2026-12-06** (revision 3).
- The owner answered "Come raccomandato" (as recommended): B04-1 A, B04-2 A, B04-3 A.
- The tunnelled ping (P-1 of revision 2) is settled in librumble: ADR-0052 D-10 as amended, merged as
  Mello-Bot/librumble#7. The bot ignores the tunnelled ping and behaves exactly like the official client.
- Revision history:
  - revision 2 answered the adversarial review (`WP-B04-librumble-l05-alignment.review.md`, `3d8776b`; §13);
  - revision 3 records the decisions, moves the pin target to `ac75709`, and drops the conditional tasks T3t and T5t,
    the conditional decision B04-4 and the F-B04-2 rows.

**Owner's go.** ADR-0052 D-9 of librumble lets the bot align to WP-L05 "only when the owner says so, with an ADR-0014
D11 amendment" (`L05:decisions/ADR-0052-udp-transport-policy.md:62-64`). The owner chose on 2026-12-06 to do it as a
package of its own, with WP-B03's pipeline: plan, adversary, owner decisions, implementation, review, and one Murmur
conformance run by the reviewer. T0 writes the D11 amendment.

**Target repositories.**
- `librumble-bot`: branch `claude/b04-librumble-l05`, from `main` `b291c3f`, the merge of WP-B03
  (Mello-Bot/librumble-bot#5).
- `near`: its own branch from near `main` (`3e830b1`, the merge of near#53, which adopted WP-B03), after this
  package's pull request is merged (§6).
- librumble: not changed by this package.

**Upstream.** The pin moves to librumble `origin/main` `ac75709a466556fa24fe667a0a6d611e4d2ad999`, fetched on
2026-12-06. It contains three merges after the bot's pin `6132f2e` (root `Cargo.toml:14`):
- `c156822`: WP-L05, Mello-Bot/librumble#5;
- `d20dbfb`: a note marking the prototypes superseded, #6;
- `ac75709`: the D-10 amendment, #7.

**Inputs.**
- From librumble:
  - `porting/plans/WP-L05-udp-transport-policy.md` (rev. 2) and its review;
  - `porting/decisions/ADR-0052-udp-transport-policy.md`, with its "Amendment to D-10";
  - `porting/WP-L05.md`;
  - the prototype `porting/prototypes/WP-L05-librumble-bot-alignment.diff` (marked superseded by `d20dbfb`; its shape
    is still this plan's);
  - the sources of `mumble_client::transport` and `mumble_client::voice::ResyncRule`.
- From this repository: `docs/decisions/ADR-0014-librumble-bot.md`, `docs/plans/WP-B03-librumble-l03-alignment.md`,
  `docs/WP-B03.md`, `docs/FOLLOW-UPS.md`.
- From near: `docs/process/WORKFLOW.md`, `docs/process/LESSONS.md`, `docs/decisions/0023-mumble.md`,
  `docs/FOLLOW-UPS.md`.

**Citation conventions.**

| Prefix | Means |
| --- | --- |
| `bot:` | `crates/mumble-bot/` at `b291c3f` |
| `fake:` | `crates/mumble-bot-fake/` at `b291c3f` |
| `lib:` | librumble `crates/mumble-client/` at `ac75709`, read with `git show` (the checkout is untouched). Line numbers that did not move are those of `c156822`; §2.1 lists what moved |
| `L05:` | librumble `porting/` at `ac75709` |
| `proto:` | the prototype diff, by its own line numbers |
| `near:` | near `main` `3e830b1` |
| `murmur:` | `mumble-voip/mumble` `master`, read through the web on 2026-12-06, cited by function |
| `mumble@ca092bfa` | as verified by the rumble session in ADR-0052's D-10 amendment |

---

## Decisions

### Owner

| Decision | Owner's answer (2026-12-06) |
| --- | --- |
| B04-1 Replace D11's own rule with librumble's rule (`TransportPolicy`, `ResyncRule`); the mark in memory only; the conformance outage from 22 s to 35 s | **A**, "Come raccomandato" |
| B04-2 Only the keep-alive pongs feed the rule | **A**, "Come raccomandato" |
| B04-3 `UdpMode::TunnelOnly` and connections without a UDP path: no policy | **A**, "Come raccomandato" |
| P-1 The tunnelled ping | **Settled in librumble.** The owner amended ADR-0052 D-10: the tunnelled ping is the consumer's choice, and "rumble sends it; the bot does not (it then behaves exactly as the official client)" (`L05:decisions/ADR-0052-udp-transport-policy.md`, "Amendment to D-10"). The rumble session relayed this as the owner's decision, and the owner did not correct it |

The owner's remarks on the review, also 2026-12-06, relayed by the coordinator:
- on the timings: "I tempi non sono realmente un problema" (the timings are not really a problem);
- on the tunnelled ping: "il ping UDP dentro tunnel TCP invece non mi sembra molto sensato, con l'uso del tunnel il
  canale è uno e ha già il suo ping" (a UDP ping inside the TCP tunnel does not seem very sensible: with the tunnel
  there is one channel, and it already has its own ping).

The options and their consequences, as the owner saw them, are kept in §10.

### Consequences recorded with P-1

- **The bot never sends a tunnelled ping**, whatever its configuration: on a fallback, while on the tunnel, at a
  remembered-broken start, and with raw receive on. T3 pins this with a test (§5.2).
- **A known upstream limitation follows.** When UDP fails only from the server to the bot, Murmur keeps sending
  incoming voice to the dead UDP path until the bot sends a tunnelled message (ADR-0052, "Amendment to D-10":
  `Server.cpp:1786-1795, 1038` at `ca092bfa`). So a bot with `VoiceReceive::Raw` that never plays receives no raw
  packets during such a fallback, exactly as with the official client. A bot that plays sends tunnelled audio, which
  moves the downstream to TCP.
  - near's bots do not receive voice, so near is not affected.
  - The register gets a *watch* row, F-B04-2 (§11): reopen only if a consumer needs listen-only reception on such
    networks.

---

## 1. Goal, scope and non-goals

### Goal

librumble WP-L05 put the official client's voice-transport rule and crypt-resync rule into `mumble-client`
(`lib:src/transport.rs`, `lib:src/voice.rs:259-306`; ADR-0052). The bot has its own copies of both rules
(`bot:src/voice/udp.rs`), modelled on pymumble-typed (ADR-0014 D11).

WP-B04:
- moves the bot's librumble pin to `ac75709`;
- replaces the bot's rules with the library's, **with the bot's public API unchanged** (types, signatures, variants,
  `Display` texts) and without the tunnelled ping;
- then moves near's pin.

The documented behaviour of `UdpMode::Auto` changes; T0 records it as the D11 amendment.

### In scope

In librumble-bot:

| Task | Content |
| --- | --- |
| T0 | ADR-0014 amendment; register rows |
| T1 | librumble pin `6132f2e` → `ac75709` |
| T2 | The actor hands the server's `good` count of the keep-alive pongs to the voice task, and asks for the tick's UDP ping before it queues the TCP ping (§3.3) |
| T3 | The voice task over `TransportPolicy` and `ResyncRule`, ignoring `PingPlan::tunnel`. `voice/udp.rs` keeps only the ping timestamps and the RTT matching. Docs: `UdpMode::Auto`, README, module docs |
| T4 | An end-to-end fallback test through the actor against the fake |
| T5 | The Murmur conformance tests the rule changes |
| T6 | The work log |

In near (§6): the rev, the lockfile, an ADR-0023 amendment, the pointer, and `docs/PROGRESS.md`.

### Non-goals

- **No change of the bot's public API.** The transport state is not exposed (F-B04-1).
- **No tunnelled ping** (P-1).
- **No change to librumble.** Its own follow-ups stay in `L05:WP-L05.md`. They are a legacy ping encoder, how uMurmur
  and Grumble treat a tunnelled ping, and the removal of `UdpFallbackPolicy`. None of them reaches the bot, since the
  bot sends no tunnelled ping.
- **No persistence of the "UDP broken" mark.** B04-1 restates the memory-only premise; see §10.1.
- **No runtime Force TCP** (`set_mode` unused).
- **No change** to the keep-alive, the connection budget or reconnects (§3.7). F-B03-2 is untouched.

---

## 2. Evidence

### 2.1 What the pin move brings (`git log 6132f2e..ac75709` in librumble: 18 commits)

**`6132f2e..c156822`: WP-L05, 14 commits.**
- The plan and review: `52613a9`, `07f87e0`, `3ffcabe`.
- ADR-0052: `7063663`.
- The code: `7c4e2bc`, `4ebae4d`, `15a109e`, `f7f299d`, `14f9f94`, `1876900`, `3944bf3`.
- The log and the prototypes: `ffc353f`, `9a358bf`.
- The merge: `c156822`.

What it adds is additive only (`L05:WP-L05.md`, "Breaking changes for consumers: None"):
- the module `transport`;
- `voice::{ResyncRule, RESYNC_AFTER}`;
- `VoiceSession::encode_tunnel_ping_into`;
- the deprecation of `udp::UdpFallbackPolicy`, which the bot never names.

**`c156822..ac75709`: 4 commits.** `5ed74f0` and its merge `d20dbfb`; `c7ee5e5` and its merge `ac75709`. Checked with
`git diff --stat c156822 ac75709` on 2026-12-06. Five files change:
- `crates/mumble-client/src/transport.rs`: documentation of the module, of `PingPlan::tunnel` and of
  `TransportChange::FellBack` only. It says the tunnelled ping is for clients that play incoming voice and never
  replaces the UDP ping, and why librumble differs from the official client.
- `crates/mumble-client/src/voice.rs`:
  - `encode_tunnel_ping_into` sends timestamp 0 as 1 (`let timestamp = timestamp.max(1);`);
  - its doc comment;
  - a new unit test, `a_tunnelled_ping_is_never_shorter_than_murmur_accepts`.
  The bot does not call this function.
- `porting/WP-L05.md`, `porting/decisions/ADR-0052-udp-transport-policy.md` and `porting/prototypes/README.md`:
  documents.

That is exactly what the coordinator stated. No other source, manifest or lockfile change:
`git diff --stat c156822 ac75709 -- Cargo.toml Cargo.lock 'crates/*/Cargo.toml' crates/mumble-crypto crates/mumble-proto`
is empty, and so is the same diff from `6132f2e`.

Line numbers: the module doc of `transport.rs` changes by 0 lines net and the `PingPlan::tunnel` doc grows by 17 at
`:181`, so `lib:src/transport.rs` citations up to `:181` (such as `:36-38`) hold at `ac75709` and those after it move by
+17 (`on_tcp_pong` is at `:399`, `stale` at `:302`). The plan keeps the `c156822` numbers and names the item each one
refers to.

**Effect on the bot.**
- WP-L05's consumer check moved the bot (pre-WP-B03) to the WP-L05 code with no code change: no warning, 605 passed,
  39 ignored.
- T1 repeats that check on `b291c3f` at `ac75709`. The lockfile moves only the three librumble git packages.

### 2.2 The bot's rule at `b291c3f` (to be replaced)

| Part | Where | What it does |
| --- | --- | --- |
| Start | `bot:src/voice/task.rs:211-227` | starts on UDP, or on the tunnel when `known_broken` (an `Arc<AtomicBool>` per bot, memory only) is set |
| UDP ping | `bot:src/voice/task.rs:256-258` (one ping at the task's start), `:419-438` (`ping_tick`) | one encrypted ping per tick on either transport, into the reused `datagram_out` |
| Ping order | `bot:src/actor/live.rs:211-218` | the TCP ping is queued first, then `PingTick` |
| Loss | `UdpPolicy::tick` (15 s) | at a tick, no good UDP pong for more than 15 s moves voice to the tunnel |
| Recovery | `UdpPolicy::on_pong` (2) | two consecutive outstanding pongs move voice back to UDP |
| Mark | `bot:src/voice/task.rs:441-452` | `known_broken = (to == Tunnel)` at every switch |
| Resync | `bot:src/voice/udp.rs`; `task.rs:483-502` | any `Decrypt(_)` error is a failure; the 5 s rule |
| RTT | `task.rs:507-512` | `BotStats::udp_rtt` |
| The server's `good` | `bot:src/actor/live.rs:374-376` | not used |

`bot:src/voice/udp.rs` holds 13 tests; `udp_tests.rs` holds 19. The rule is documented in `bot:src/config.rs:102-111`
and `README.md:191-200`.

### 2.3 The library's rule (ADR-0052), in the bot's terms

- **Start** (`TransportPolicy::new`): `Udp`; `Fallback { RememberedBroken }` when the hint is set.
- **Pings** (`ping_plan`): a UDP ping at every tick. `tunnel` asks for a tunnelled ping on the tunnel, and **the bot
  ignores it** (P-1).
  - The consumer calls `on_udp_ping_sent` after any attempt, "whatever the send result".
  - The UDP ping goes "just before the TCP ping of the same tick" (`lib:src/transport.rs:36-38`; the example at
    `:100-121`).
- **Signal** (`on_tcp_pong`): at each TCP pong, the server's `good` and the local `VoiceCryptState::good()`, taken as
  monotonic deltas.
- **Loss** (`stale`): a direction that has not risen for more than 20 s, with at least 4 UDP pings attempted since its
  last rise.
- **Return:** at least 4 datagrams each way since the fallback. Only UDP pings and their echoes count, and Murmur
  answers UDP pings over UDP whatever path it uses for voice (`force = true`; ADR-0052 D-10 amendment).
- **Mark** (`memory_update`): `Some(true)` only when a direction never rose; `None` after UDP worked both ways;
  `Some(false)` at a return.
- **Resync** (`lib:src/voice.rs:264-306`):
  - only `Decrypt(Rejected)` is a failure;
  - `TooShort` (under the 4-byte wire header) is neither a failure nor a good datagram;
  - both clocks start at `new`.

**Upstream.** The official client (`murmur:src/mumble/ServerHandler.cpp`; `mumble@ca092bfa` `:638-647`):
- it sends the UDP ping first, then the TCP `Ping`;
- it falls back when either count is 0, returns when both exceed 3, and persists the mark by server digest;
- it never tunnels a ping.

**Where ADR-0052 goes beyond upstream, and the bot follows:**
- it detects a break mid-connection;
- the ping gate.

The tunnelled ping is the third deviation, and the bot does not take it.

### 2.4 The prototype and what changed under it

`proto:` was written against the bot of `a299bd6`, code `dbd1b79` (595 passed, 39 ignored). Its shape:
- `VoiceCommand::TcpPong { remote_good }`;
- `UdpState` with the policy, a `PingClock` and the library's `ResyncRule`;
- `ping_tick` following `ping_plan()`;
- `switched(TransportChange)`;
- the decrypt mapping;
- `PingClock`.

`d20dbfb` marks it superseded. The bot's own plan, this one, is what the implementer follows.

| Prototype file | Changed by WP-B03? | Consequence |
| --- | --- | --- |
| `voice/udp.rs`, `udp_tests.rs`, `voice/mod.rs`, `tests/conformance.rs` | no | the hunks apply, minus the tunnelled ping, with the corrections of §3 and §5 |
| `voice/task.rs` | yes | `ping_tick` keeps `encode_ping_into` into `datagram_out`: `proto:346-365` would fail `the_udp_send_path_allocates_nothing`. `datagram` keeps `decode_packet_raw_ref` and `deliver_ref`. The prototype's tunnel-ping code (`proto:372-430`) is not taken |
| `actor/live.rs` | yes | the pong capture is at `:374-376`. B04-2 A replaces `proto:209-219` |

### 2.5 The public surface the change keeps

- `UdpMode` (`bot:src/config.rs:98-114`), `VoiceReceive` (`:119-129`), `Timeouts`.
- `BotStats::udp_rtt`.
- `Bot::play` and `Bot::voice_packets`.
- `Event`, `DisconnectReason`, `ConnectionStatus`.
- The README doc tests.

### 2.6 near at `main` `3e830b1`

- The pins are `b291c3f` (`near:Cargo.toml:39-40`). The librumble packages are at `6132f2e`
  (`near:Cargo.lock:1863-1892`).
- `near:crates/near-mumble/src/config.rs:55-65` uses `VoiceConfig::default()`: `UdpMode::Auto`, raw receive off, the
  default `Timeouts`.
- near-mumble reads nothing of the transport.
- Its tests use `udp_peer: None`: no UDP path, no policy (B04-3 A). The `voice_frames` counts do not change.
- `near:docs/process/CONFORMANCE.md:75` stays true.

### 2.7 Murmur facts

Read on `master` on 2026-12-06; the rumble session confirmed them at `ca092bfa`.

| Fact | Where | Used by |
| --- | --- | --- |
| A user starts with `aiUdpFlag = 1` and no UDP address | `ServerUser.cpp:34` | B04-3 A |
| A `UDPTunnel` message of at least 2 bytes clears the flag | `Server.cpp:1786-1795` | the limitation recorded with P-1 |
| Only UDP voice sets the flag again | `Server.cpp:1038` | the same, and §3.6 |
| UDP ping echoes are sent with `force = true` | `Server.cpp:1057` | the return never depends on the downstream |
| A TCP `Ping` does not touch the flag | — | the owner's remark |

---

## 3. Design (librumble-bot)

### 3.1 The pin move (T1)

- Root `Cargo.toml:14`: `rev = "6132f2e"` → `rev = "ac75709"`.
- `cargo update -p mumble-client`: the three git packages move to `ac75709`, and nothing else. A crates.io package
  that moves stops the task.
- `cargo deny check`; the whole suites pass unchanged (625 passed, 39 ignored; `mumble-bot-fake` 186); no deprecation
  warning.
- The commit body lists the 18 commits by merge (§2.1) and the lockfile effect.

### 3.2 The voice task over `TransportPolicy` and `ResyncRule` (T3, B04-1 A)

Files: `bot:src/voice/task.rs`, `src/voice/udp.rs`, `src/voice/udp_tests.rs`, `src/voice/datagram.rs` (test support),
`src/voice/mod.rs` (doc), `src/config.rs` (doc of `UdpMode::Auto`), `README.md`.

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

**Creation** (`:211-227`):
- `TransportPolicy::new(TransportMode::Auto, known_broken.load(Relaxed), now)`, `PingClock::new(now)` and
  `ResyncRule::new(now)`, all with one `tokio::time::Instant::now()`.
- The route comes from `policy.route()`, through a private `fn transport_of(VoiceRoute) -> VoiceTransport`.

**`ping_tick`** (`:419-438`):
1. `timestamp = clock.next(now)`.
2. If `policy.ping_plan().udp`:
   - `datagram_out.clear()`, `encode_ping_into`, `path.try_send`;
   - then `policy.on_udp_ping_sent(now)` **whatever the send result**;
   - an encoding error is a warn line and is not reported to the policy. The session is never legacy here, because
     `build_session` refuses one.
3. `ping_plan().tunnel` is not read (P-1). A comment says so and cites ADR-0052's D-10 amendment.

The path stays free of allocations.

**`tcp_pong(remote_good)`**:
- without `udp`, it returns at once (§3.4);
- otherwise it calls `policy.on_tcp_pong(remote_good, session.crypt_state().good(), now)`, and a change goes to
  `switched`.

**`switched(change: TransportChange)`** replaces `switched(to)` (`:441-452`):
- the route follows the change;
- `known_broken.store(b)` only for `Some(b) = change.memory_update()`;
- an `info!` line with the cause and `remember`, or for the return;
- `replan()`.

It sends nothing else: no tunnelled ping at `FellBack` (P-1).

**`datagram`** (`:454-517`) maps the decode result:

| Decode result | Action |
| --- | --- |
| `Ok(event)` | `resync.on_decrypted(now)`. A `Ping` goes to `clock.pong` (RTT); audio goes to the raw sink (`decode_packet_raw_ref`, `deliver_ref`) |
| `Err(Decrypt(Rejected))` | `resync.on_decrypt_failure(now)`; a `true` sends `build_resync_request()` through the actor |
| `Err(Decrypt(TooShort))` | nothing |
| other `Err` | `resync.on_decrypted(now)` |

A pong no longer switches anything.

**`voice/udp.rs`** keeps only `PingClock` (`new`, `next`, `last`, `pong`; `proto:583-735`) and its 3 tests.
`UdpPolicy`, `PingPlan`, `PongOutcome`, `LOSS_AFTER`, `RECOVERY_PONGS`, the bot's `ResyncRule` and `RESYNC_AFTER` go,
with their 10 tests. `PingClock::last` stays only if the code uses it; otherwise it goes, with its assertion.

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
- In `on_pong` (`:437-461`), only the `PongResult::Closed(closed)` arm with `closed.is_keepalive()` calls
  `live.voice.notify(VoiceCommand::TcpPong { remote_good: good.unwrap_or(0) })`.
- Barrier, `Unknown` and `Lost` pongs are not handed over.
- `is_keepalive` is exact: only `InFlight::keepalive` (`live.rs:214`) has no command (`commands.rs:335`).
- Why (B04-2 A, §10.2):
  - these are upstream's evaluation points;
  - 14 barrier pongs handed over through `notify` would leave `capacity() <= CONTROL_RESERVE` (`voice/mod.rs:60-64,
    312-343`). `play` would then answer `NotConnected`, and a `PingTick` or a bandwidth change would be dropped;
  - a lost `TcpPong` loses no count, since the counters are cumulative.

**The order** (review M-2; the owner's remark on the timings).
- `keepalive_tick` (`:211-218`) calls `self.voice.notify(VoiceCommand::PingTick)` **before**
  `self.control.try_send(WriterJob::Ping { .. })` and the FIFO push.
- This is upstream's order and the library's integration note.
- It changes nothing else: the two channels are independent, and the keep-alive count, the FIFO entry and the TCP
  ping's `CryptCounters` are untouched.
- The voice task and the writer still race, so §3.5 carries one tick of slack.
- No test can observe the order of two synchronous sends on two channels; the line carries a comment citing upstream
  and the library.

Until T3, the `TcpPong` arm does nothing, so T2 changes no behaviour.

### 3.4 `TunnelOnly` and connections without a UDP path (B04-3 A)

`UdpState` exists only with a datagram path. It is absent, as at `b291c3f`, for:
- `TunnelOnly`;
- a transport without an address;
- a socket that could not be bound.

Then there is no policy and no UDP ping, voice goes through the tunnel, and `TcpPong` is ignored. Murmur never learns a
UDP address for such a bot, so it sends the bot's voice over TCP already (§2.7).

### 3.5 Timing with the default settings

Ticks are every 5 s and `r` is a TCP round trip. `P` is the instant a path breaks, `H` the instant it heals. The policy
starts in `voice::start`, before `KeepAlive` (`bot:src/actor/live.rs:100, 131`).

**Slack.** Whether the server has counted a tick's UDP ping when it answers that tick's TCP ping is a race (§3.3). When
it has not, the rise shows one tick later. The voice task's biased `select!` (commands before datagrams) is a second
source of the same lag: a `TcpPong` ready in the same poll as the tick's echo is read first. The slack covers both.
Every bound below includes that tick. The ADR texts of T0 and T8 use these bounds and no exact instants.

| Case | `b291c3f` (D11) | After: bound | Usually |
| --- | --- | --- | --- |
| UDP blocked from the start | the 20 s tick; marked | the 20 s keep-alive pong (`20 s + r`); marked | same |
| Break mid-connection | `P + 10..20 s` | `P + 15..30 s`; not marked | — |
| Return after a fallback | 5-10 s after `H` | 15-25 s after `H` | 15-20 s |
| Remembered-broken start, UDP works | 5 s | the 15 s or the 20 s pong | 15 s |
| UDP round trip longer than a tick | never returns | returns | — |
| Stall or suspend over 15 s | fallback, marked | none (the ping gate) | — |
| On the tunnel | a UDP ping per tick | the same; no tunnelled ping | — |

**Non-default `ping_interval` `p`.** The loss needs `max(20 s, 4 p)` and the return about `4 p` to `5 p`.
`p = Duration::MAX` never falls back. near keeps the defaults.

**The relay outage of the conformance suite.** The relayed bot is the speaker, which plays throughout; its tunnelled
audio moves Murmur's downstream, so these tests do not need a tunnelled ping.

| Outage | `b291c3f` | After |
| --- | --- | --- |
| 8 s | never a fallback | never a fallback |
| 22 s | always a fallback | sometimes (flaky) |
| 35 s | — | always, at least about 5 s before the outage ends |

### 3.6 Murmur's downstream after a fallback

The bot sends no tunnelled ping (P-1), so this is the official client's behaviour (§2.7). It is the same as at
`b291c3f`:

- **A bot that plays during a fallback** moves Murmur's downstream to TCP with its first tunnelled frame:
  - with raw receive it hears the channel;
  - without it (near), the actor drops the voice (`bot:src/actor/live.rs:517`).
- **A silent bot during a fallback** keeps a UDP downstream. It receives nothing if the path is broken that way. This is
  the limitation recorded with P-1, F-B04-2.
- **After the return**, a bot that played through the tunnel and is then silent keeps a TCP downstream until its next
  UDP voice.

### 3.7 The keep-alive, the connection budget and reconnects

- **Keep-alive:** unchanged. The forwarding comes after `keepalive.on_pong()`.
- **Budget (D25):** untouched. The rule opens no connection and causes no reconnect.
- **Reconnects (D6):** a fresh policy, `PingClock` and `ResyncRule` per connection. Only `known_broken` crosses
  connections.
- **`CryptCounters` on TCP pings:** unchanged.

### 3.8 Error model

No new error type or variant.
- An encoding failure is a warn line.
- A `TcpPong` that does not fit is dropped with `notify`'s warn line.

### 3.9 Concurrency, ownership, cancellation

- The three library values are plain values owned by the voice task. Nothing is shared and no lock is added.
- `TcpPong` uses the existing bounded channel, once per interval. No task, channel or timer is added.
- `known_broken`: one writer at a time.
- Cancellation is unchanged, and the library's methods are synchronous.
- The clock is `tokio::time::Instant::now()`.

### 3.10 Public API diff

**None.** The docs of `UdpMode::Auto` and the README change.

Internal items removed: `UdpPolicy`, `PingPlan`, `PongOutcome`, `LOSS_AFTER`, `RECOVERY_PONGS`, the bot's `ResyncRule`
and `RESYNC_AFTER`.

Internal items added:
- `PingClock`;
- `VoiceCommand::TcpPong`;
- `Closed::is_keepalive`;
- `VoiceTask::tcp_pong`;
- `transport_of`;
- `MemoryPeer::fail_sends` (test support).

The transport state stays internal (F-B04-1).

### 3.11 Documentation (T3)

**`UdpMode::Auto`** describes:
- a start on UDP unless the in-memory mark is set;
- a UDP ping with every keep-alive;
- the official client's counters, read at keep-alive pongs: the fallback about 20 s into a path broken from the start,
  and 15-30 s after a break; the return after four good datagrams each way (15-25 s);
- the mark only when a direction never worked;
- the thresholds do not scale with `ping_interval`;
- **no tunnelled ping**: as with the official client, a bot that does not talk keeps receiving over UDP after a
  fallback, so with one-way (server-to-client) loss it receives no voice until it plays;
- librumble's `TransportPolicy` named as the implementation.

The doc gives no exact instants. Also changed: the README (`:191-200`), the module docs of `voice` and `voice::task`,
and the comments at `task.rs:466-469` and of `keepalive_tick`.

---

## 4. Behaviour changes, one by one

| # | Aspect | Before (`b291c3f`) | After | Observable? | Proved by |
| --- | --- | --- | --- | --- | --- |
| 1 | Signal | UDP pongs matched to pings | the server's `good` from keep-alive pongs and the local crypt `good` | timing | `stays_on_udp_while_both_directions_count`; §5.1 |
| 2 | Loss at the start | the 20 s tick | the 20 s keep-alive pong | same, give or take `r` | `falls_back_at_the_20s_pong_when_nothing_is_received`; T4 |
| 3 | Loss mid-connection | `P + 10..20 s` | `P + 15..30 s` | up to 10 s more lost | `mid_connection_break_…` in both orders; conformance 35 s |
| 4 | Return | 5-10 s | 15-25 s | longer on the tunnel | `mid_connection_break_…`, `known_broken_server_starts_…` in both orders; `a_lossy_path_returns_once_four_echoes_arrived` |
| 5 | Round trip longer than a tick | never returns | returns | yes | `a_lossy_path_returns_once_four_echoes_arrived` |
| 6 | Stray pong | resets the run | counts; no RTT sample | timing | `a_stray_pong_is_not_a_round_trip` |
| 7 | Mark | at every fallback | only when a direction never rose; cleared at a return | the next connection starts on UDP after a mid-connection break | `mid_connection_break_…`, `known_broken_is_not_persisted`, `falls_back_at_the_20s_pong_…`, `a_server_that_counts_nothing_…` |
| 8 | Failed UDP send | — | still counts as attempted | a vanished route falls back | `a_ping_that_cannot_be_sent_still_counts_as_attempted` |
| 9 | Upstream-only break while others talk | fallback | fallback `CannotSend` while the local count rises | yes | `a_server_that_counts_nothing_falls_back_while_echoes_arrive` |
| 10 | Resync | any decrypt error | only `Rejected` | barely | `a_datagram_shorter_than_a_header_asks_for_no_resync`; the 3 resync tests |
| 11 | Pongs to the voice task | none | keep-alive pongs, `good` (absent = 0) | internal | the three T2 tests |
| 12 | Ping order | TCP ping first | UDP ping asked for first | the count usually includes the tick's ping | the rig's two orders |
| 13 | Stall or suspend | fallback and mark | none | yes | librumble's `a_stall_without_pings_is_not_a_loss` |
| 14 | Tunnelled ping | none | **none** (P-1) | no change | `a_fallback_sends_no_tunnelled_ping` (T3); T4 |
| 15 | Downstream of a silent bot | the official client's (§3.6) | the same | no change | — (Murmur) |
| 16 | `TunnelOnly`, no UDP path | no UDP | the same | no | `tunnel_only_has_no_udp_socket_and_no_udp_ping` (4 frames) |
| — | RTT, allocations, logs, dependencies | — | RTT unchanged; 0 allocations, the pong path included; new log lines; librumble `ac75709` | — | `crypt_counters_and_rtt_…`, `the_udp_send_path_allocates_nothing` (extended), `cargo deny check` |

---

## 5. Tests (librumble-bot)

### 5.1 Existing tests

**Removed:** the 10 rule tests of `bot:src/voice/udp.rs`:
- `starts_on_udp_unless_known_broken`;
- `udp_has_fifteen_seconds_of_grace_…`;
- `a_good_pong_renews_the_grace`;
- `recovery_needs_two_consecutive_good_pongs`;
- `an_unanswered_ping_resets_…`;
- `a_pong_that_is_not_outstanding_resets_the_run`;
- `a_lossy_path_does_not_flap`;
- the three resync tests.

librumble tests their subjects. **Kept:** the 3 `PingClock` tests.

**Changed in `udp_tests.rs`.**

The rig:
- `tick_at` follows each tick with a `TcpPong` carrying the server's count, after the server collected the tick's ping.
  This is the library's order (`proto:976-1004`).
- `tick_at_late` sends the `TcpPong` with the count read before the collection (M-2).
- The tunnel collector keeps panicking on any non-audio tunnel packet (`bot:src/voice/udp_tests.rs:174-181`). The
  prototype's `tunnel_pings` recorder is not taken.
- **The route is observed through audio.** `probe_route()` plays one 20 ms frame and reports `Tunnel` if it reached
  the tunnel collector, `Udp` otherwise.
  - A probe over a cut link costs one nonce, which the server's crypt state tolerates.
  - `a_long_outage_is_repaired_by_the_resync_through_the_actor` still passing confirms it.

Renamed or re-timed (prototype, rebased; route assertions by probe instead of tunnelled pings):
- `no_fallback_within_15s_grace` → `no_fallback_within_20s`.
- `falls_back_after_15s_…` → `falls_back_at_the_20s_pong_when_nothing_is_received`: marked; `Tunnel`.
- `mid_connection_break_falls_back_and_recovers`:
  - `Udp` through the 30 s pong;
  - `Tunnel` after the 35 s pong, not marked;
  - the return after the 55 s pong.
- `a_transient_receive_error_…`: the return at the 20 s pong.
- `a_single_receive_error_is_retried_at_once`: `crypt.good == 2`.
- `udp_pings_continue_while_on_tunnel`.
- `single_pong_on_lossy_path_…` → `a_lossy_path_returns_once_four_echoes_arrived`.
- `mismatched_pong_…` → `a_stray_pong_is_not_a_round_trip`.
- `known_broken_server_starts_on_tunnel_after_reconnect_and_recovers`: the return at the 15 s pong.

Unchanged, checked by reading:
- `udp_used_from_the_start`;
- `repeated_receive_errors_…`;
- `a_play_whose_caller_is_gone_…`;
- `known_broken_is_not_persisted`;
- `bitrate_recomputed_on_transport_switch`;
- `crypt_counters_and_rtt_…`;
- `a_decrypt_iv_resync_…`;
- the three resync tests;
- `a_long_outage_is_repaired_…`;
- every test of `task.rs`, except the `UdpState` literal at `:1704-1713`, which gains `clock`;
- `tests/voice_udp.rs`.

### 5.2 Added tests, with the mutant each one kills

Mutants run on scratch copies with their own `CARGO_TARGET_DIR`, only with at least 5 GB free, and the copies are
deleted afterwards (LESSONS L9, L10, L16, L18). Results go into the commit body; a skipped mutant is said so.

| Test | Task | Asserts | Kills |
| --- | --- | --- | --- |
| `a_keepalive_pong_hands_the_servers_count_to_the_voice_task` | T2, `actor/live.rs` tests (`Live::detached`, the command receiver held by the test) | after a keep-alive tick and its pong `good: Some(7)`: `PingTick` then `TcpPong { remote_good: 7 }`; with `good: None`, `remote_good: 0` | no forwarding; another field; another default |
| `a_barrier_pong_is_not_handed_to_the_voice_task` | T2 | a barrier pong closes its window and no `TcpPong` follows | forwarding every pong |
| `a_burst_of_barrier_pongs_does_not_crowd_out_a_play` | T2 | 32 windows closed while the voice task does not run, then `VoiceLink::play` reaches the channel | the same; it pins the visible consequence |
| `stays_on_udp_while_both_directions_count` | T3 | five minutes, every ping answered, a playback running: always `Udp`, never marked | `remote_good` passed as 0 |
| `a_ping_that_cannot_be_sent_still_counts_as_attempted` | T3 | `MemoryPeer::fail_sends(u32::MAX)` (next to `fail_recvs`, `voice/datagram.rs:128`): `Tunnel` after the 20 s pong, marked | `on_udp_ping_sent` only on `Ok` |
| `a_server_that_counts_nothing_falls_back_while_echoes_arrive` | T3 | pings answered, every `TcpPong` with `remote_good: 0`: `Tunnel` after the 20 s pong, marked | the local count passed as `remote_good` |
| `a_datagram_shorter_than_a_header_asks_for_no_resync` | T3 | a 3-byte datagram at 6 s, a 24-byte undecryptable one at 7 s: exactly one request, at 7 s | `Decrypt(_)` → failure (two requests); `TooShort` → `on_decrypted` (none) |
| **`a_fallback_sends_no_tunnelled_ping`** | T3, the rig **with raw receive on** (a rig parameter if it has none) | a fallback at the 20 s pong, then five ticks on the tunnel, then a reconnect-like remembered-broken start with five ticks: the tunnel lane carries only audio, every packet decoding as `Audio` (P-1) | sending a tunnelled ping at `FellBack`; honouring `plan.tunnel`; honouring it only with raw receive |
| `mid_connection_break_…_when_the_pong_comes_first` | T3, `tick_at_late` | `Tunnel` after the 40 s pong; the return one tick later than in the library's order | proves the one-tick slack (M-2) |
| `known_broken_server_…_when_the_pong_comes_first` | T3, `tick_at_late` | the return after the 20 s pong | the same |
| changed `mid_connection_break_falls_back_and_recovers` | T3 | the exact pongs of §5.1; `!broken` | `known_broken.store(to == Tunnel)`; `on_udp_ping_sent` never called; `on_tcp_pong` fed the previous tick's counts |
| changed `falls_back_at_the_20s_pong_…` | T3 | marked | `memory_update` ignored |
| `the_udp_send_path_allocates_nothing`, extended | T3 | each iteration also handles one `TcpPong` with a rising count, within 20 s of the start, so the route does not change: 0 allocations | the owned `encode_ping` (`proto:356`); an allocation on the evaluation path |
| `udp_blocked_from_the_start_falls_back_through_the_actor` | T4, `tests/voice_udp.rs`, paused clock | see below | no forwarding by the actor; a tunnelled ping |

**`udp_blocked_from_the_start_falls_back_through_the_actor`.** The bot's UDP peer is a bound socket the test never
reads. The test:
- at 19.98 s installs `Script::new().sleep(50 ms)` on the connection, so the 20 s TCP ping is answered at about
  20.03 s (`fake:src/script.rs`; afterwards the model takes over);
- plays one frame at 19 s: no `UDPTunnel` frame reaches the fake;
- plays one at 20.2 s: tunnelled audio arrives;
- at 45 s, asserts that every `UDPTunnel` frame the fake recorded is audio: no tunnelled ping.

This asserts the 20 s pong without relying on a zero round trip (librumble review R5-05,
`L05:plans/WP-L05-udp-transport-policy.review.md:164-178`).

### 5.3 Gates (every task)

One `&&`-chained command, with `CARGO_BUILD_JOBS=2`:

`cargo fmt --check && cargo clippy -p mumble-bot --all-targets -- -D warnings && cargo clippy -p mumble-bot-fake --all-targets -- -D warnings && RUSTDOCFLAGS='-D warnings' cargo doc --no-deps && cargo test -p mumble-bot && cargo test -p mumble-bot-fake`

Plus `cargo deny check` in T1, and `cargo test -p mumble-bot --test conformance --no-run` in T5.

**Expected counts** for `mumble-bot` (625 passed and 39 ignored at `b291c3f`):

| After | Passed | Ignored | Change |
| --- | --- | --- | --- |
| T1 | 625 | 39 | — |
| T2 | 628 | 39 | +3 |
| T3 | 625 | 39 | −10 + 7 |
| T4 | 626 | 39 | +1 |
| T5 | 626 | 39 | — |

`mumble-bot-fake` stays at 186.

### 5.4 Murmur conformance (reviewer, Docker, once)

The procedure:
1. Start the pinned image on a loopback port, never a live server, with at least 5 GB free.
2. Run `conformance_setup`, then the suite with `--skip reconnect_storm_without_a_budget_is_banned`.
3. Run the control alone on a restarted container.
4. Any further test process starts after a container restart and a fresh `conformance_setup`, or 130 s later
   (`bot:tests/conformance.rs:8-12`).

T5 changes:
- `udp_outage_beyond_the_grace_period_is_repaired` goes from 22 s to **35 s**; its doc says "15 to 30 seconds after the
  path breaks".
- `udp_outage_is_repaired`:
  - below 15 s, it asserts no tunnelled voice;
  - from 35 s on, it asserts tunnelled voice;
  - between 15 s and 35 s, it panics at its start.
- The 8 s test is unchanged.

The run covers Murmur's real `good` counters in keep-alive pongs, the fallback and return, and the resync after a real
outage.

---

## 6. near (consumer section, after the bot's pull request is merged)

### 6.1 Changes

- **Branch:** near's own branch from `main` (LESSONS L13).
- **`Cargo.toml:39-40`:** both revs move to the full hash of WP-B04's merge (`<WP-B04 merge>`).
  - `cargo update -p mumble-bot -p mumble-bot-fake`.
  - Expected lockfile effect: the bot packages at the merge, the three librumble packages at `ac75709`, no crates.io
    package. Anything more stops the task.
- **`scripts/check.sh`:** unchanged.
- **ADR-0023:** a dated amendment "librumble-bot WP-B04". It states the rev, and that the bots' transport rule follows
  the official client (ADR-0014 D11 amendment; librumble ADR-0052, without the tunnelled ping):
  - about 20 s of voice lost on a path broken from the start, as before;
  - 15-30 s after a mid-connection break, where it was 10-20 s;
  - 15-25 s on the tunnel before UDP returns, where it was 5-10 s;
  - no near code or configuration change.
- **`docs/FOLLOW-UPS.md`:** no row. near's bots send no tunnelled ping and receive no voice.
- **`docs/plans/WP-B04-librumble-l05-alignment.md`:** a pointer in the form of `5078118`.
- **`docs/PROGRESS.md`** (orchestrator).

### 6.2 What does not change in near

- near-mumble code, texts and tests: `udp_peer: None` means no policy.
- Configuration.

### 6.3 Tests and gates (near)

- `scripts/check.sh --deny near-mumble near`.
- `cargo test -p near-mumble`.
- `scripts/full-test.sh --db` before the pull request.
- `crates/near-mumble/tests/conformance.rs` (owner only): optional.

---

## 7. Crypto-agility (near `WORKFLOW.md`, "Crypto-agility")

| Primitive | Where chosen | Touched by WP-B04? | Replacement path |
| --- | --- | --- | --- |
| Voice OCB2-AES128 | `mumble-crypto`, imposed by the protocol | read only: `good()`; the resync rule decides when to send the protocol's empty `CryptSetup`. `mumble-crypto` is unchanged between `6132f2e` and `ac75709` | protocol-bound. The policy takes plain `u32` counts |
| TLS of the control channel | `lib:src/tls.rs`; F-B03-4 | no; the bot sends nothing new on it | as WP-B03 §7 |
| "UDP broken" memory | upstream: the SHA-1 digest of the server's certificate | no hash: one flag per `Bot`, in memory | none needed. Persisting it would be a new decision |
| Certificates | `Identity`, `AcceptAnyServerCert` | no | as WP-B03 §7 |

WP-B04 adds no primitive, stores nothing, and hard-wires nothing that was configurable.

---

## 8. Tasks

Every task is one logical change and one Conventional Commit, staged by explicit path, pushed at once, with the gate of
§5.3 green. The tasks run in order; T0 may run alongside T1.

| Task | Commit | Files | Tests and checks |
| --- | --- | --- | --- |
| **T0** (implementer) | `docs(decisions): record the WP-B04 decisions in ADR-0014` | `docs/decisions/ADR-0014-librumble-bot.md`, `docs/FOLLOW-UPS.md` | none; checked against "Decisions", §10 and §11 |
| **T1** | `build(deps): move librumble to ac75709 (WP-L05)` | `Cargo.toml`, `Cargo.lock` | the gate; `cargo deny check`; 625/39 |
| **T2** | `refactor(actor): hand the keep-alive pongs to the voice task after its UDP ping` | `src/voice/mod.rs`, `src/correlate.rs`, `src/actor/live.rs`, `src/voice/task.rs` (the arm) | 3 tests with mutants; whole suite |
| **T3** | `feat(voice): choose the transport with librumble's policy and resync rule` | `src/voice/{task,udp,udp_tests,datagram,mod}.rs`, `src/config.rs`, `README.md` | §5.1-§5.2 with mutants; whole suite; README doc tests |
| **T4** | `test(voice): fall back through the actor when UDP is blocked` | `tests/voice_udp.rs` | its test with its mutants; whole suite |
| **T5** | `test(conformance): time the outages by the official client's rule` | `tests/conformance.rs` | `--no-run`; the gate |
| **T6** | `docs: add the WP-B04 work log` | `docs/WP-B04.md`, `CLAUDE.md`, `docs/FOLLOW-UPS.md`, this plan ("As built") | none; then the reviewer's conformance run (§5.4) |
| — | review, pull request, merge (orchestrator) | | |
| **T7** | near: `build(deps): move mumble-bot to librumble-bot WP-B04` | `Cargo.toml`, `Cargo.lock` | §6.3 |
| **T8** | near: `docs: record the WP-B04 pin and the bots' transport rule` | `docs/decisions/0023-mumble.md`, the pointer | none |
| **T9** | near: `docs(progress): …` (orchestrator) | `docs/PROGRESS.md` | none |

**T0 in detail.** The ADR-0014 amendment "WP-B04" (2026-12-06) records:
- the answers to B04-1..3 with the owner's words, "Come raccomandato";
- D11's own rule replaced by librumble's `TransportPolicy` and `ResyncRule`, with the **bounds** of §3.5;
- the mark's new meaning, and the memory-only premise restated (§10.1);
- `TunnelOnly` without a policy;
- keep-alive pongs only;
- the UDP ping before the TCP ping;
- **no tunnelled ping**, per ADR-0052's D-10 amendment, with the limitation it leaves (§3.6);
- the owner confirmation of 2026-11-06 (two consecutive pongs) superseded;
- the 35 s conformance outage.

T0 also adds the `docs/FOLLOW-UPS.md` rows of §11.

**Commit types:** T2 is `refactor` (no behaviour change at `b291c3f`); T3 is `feat` (documented behaviour, API
unchanged); T4 and T5 are `test`.

---

## 9. Risks

| Risk | Mitigation |
| --- | --- |
| The rebase brings back an allocation, or the prototype's tunnel-ping code (`proto:372-430`) | `the_udp_send_path_allocates_nothing`; `a_fallback_sends_no_tunnelled_ping` and the rig's panicking collector |
| The rig shows exact instants the wire does not guarantee | both orders are tested; the docs and ADRs carry only bounds |
| A listen-only bot on one-way (server-to-client) UDP loss hears nobody until it plays | the official client's behaviour, accepted with P-1; F-B04-2 (watch); near is not affected |
| A server that does not report `good` | fallback after about 20 s, marked, voice on the tunnel (ADR-0052 R-2) |
| The paused fake test races a real UDP socket | the peer never answers; the assertions fail loudly on any datagram |
| More voice lost per break, a longer tunnel phase | accepted with B04-1 A ("the timings are not really a problem") |
| A future `FallbackCause`, `TransportChange` or `TransportState` variant | the first is `#[non_exhaustive]` and only logged; the others are a compile error at the pin move that brings them |
| A longer conformance run | about 13 s more |

---

## 10. Decisions for the owner (answered 2026-12-06: as recommended)

Kept as the owner saw them; the answers are in "Decisions".

### 10.1 B04-1 — Replace D11's own rule with librumble's rule? **Answered: A.**

**Context.** D11 is the bot's rule after pymumble-typed:
- UDP pongs;
- 15 s to fall back;
- two consecutive pongs to return (2026-11-06);
- the mark at every fallback, in memory only "because the probe is fast".

ADR-0052, accepted for the library, uses the official client's counters at TCP pongs: 20 s and four pings to fall back,
four datagrams each way to return, the mark only when a direction never worked. It goes beyond upstream with
mid-connection detection and the ping gate. The tunnelled ping is settled separately (P-1).

**Options.**
- **A — Adopt it (recommended).**
  - Consequences:
    - one rule for rumble and the bot;
    - a mid-connection break detected at `P + 15..30 s` (`P + 10..20 s` before);
    - the return after 15-25 s (5-10 s before);
    - long round trips return;
    - a stall does not fall back;
    - a mid-connection break does not mark the server;
    - the conformance outage goes from 22 s to 35 s;
    - the 2026-11-06 confirmation is superseded.
  - The mark stays in memory only, on a changed premise. The probe from a remembered-broken start takes 15-25 s
    (5-10 s before), and the mark now means "UDP never worked in a connection". The conclusion stands:
    - only the first connection of a process pays the 20 s loss (ADR-0052 R-3);
    - a mistaken mark costs one probe of 15-25 s;
    - persisting it needs a key and a store the bot does not have.
- **B — Keep D11.** No behaviour change, but two implementations remain, long round trips never return, and a
  transient break marks the server.

**Recommendation: A.**

### 10.2 B04-2 — Which TCP pongs feed the rule? **Answered: A.**

**Options.**
- **A — Keep-alive pongs only (recommended).** Upstream's evaluation points.
- **B — Every pong through a coalescing slot.** Shared state, a new arm, and timings that depend on the command
  traffic.
- **C — Every pong through the command channel** (the prototype). 14 barrier pongs make `play` answer `NotConnected`.

**Recommendation: A.**

### 10.3 B04-3 — `TunnelOnly` and connections without a UDP path. **Answered: A.**

**Options.**
- **A — No policy, as at `b291c3f` (recommended).** Murmur already sends such a bot's voice over TCP; nothing changes
  in the bot's or near's tests.
- **B — A `ForceTcp` policy.** A `Forced` state that nothing reads.

**Recommendation: A.**

### 10.4 P-1 — The tunnelled ping. **Resolved in librumble (ADR-0052 D-10, as amended, #7).**

The tunnelled ping is the consumer's choice. librumble's documentation says it is for clients that play incoming voice
and never replaces the UDP ping; rumble sends it, and the bot does not. B04-4 of revision 2 (which bots send it) and the
tasks T3t and T5t fall away.

---

## 11. Choices made without asking

- **The pin target is `ac75709`.** The diff since `c156822` was checked to be documentation, plus the ping-encoding fix
  and its test (§2.1).
- **The UDP ping goes before the TCP ping** (§3.3).
- **Timings are bounds with one tick of slack.**
- **`on_tcp_pong` rather than `observe`.**
- **The first UDP ping at the task's start stays.**
- **`PingClock` keeps the RTT statistics.**
- **The conformance helper refuses outages of 15-35 s.**
- **The route is observed by probe frames.**
- **`MemoryPeer::fail_sends`.**
- **T4 delays the fake's pong with a script.**
- **Follow-ups** (rows T0 opens in `docs/FOLLOW-UPS.md`):
  - F-B04-1 (*watch*): the transport state is not exposed. An additive `BotStats` field or `Event` variant when a
    consumer needs it.
  - F-B04-2 (*watch*): a bot with `VoiceReceive::Raw` that never plays receives nothing during a fallback caused by
    one-way (server-to-client) UDP loss: the official client's limitation, kept by P-1. The remedy exists in librumble
    (`PingPlan::tunnel`, ADR-0052 D-10 as amended); reopen only if a consumer needs listen-only reception on such
    networks. near is not affected.
  - F-B03-2, F-B03-4 and F-B03-7 are unchanged. Revision 2's F-B04-2 (non-Murmur servers and the tunnelled ping) and
    F-B04-3 (P-1 pending) are not opened.

---

## 12. Verification done while planning

Reading only; nothing was compiled (6.4 GB free throughout). Every claim could be settled by reading.

| Step | Result |
| --- | --- |
| librumble `git fetch origin main`; `git log 6132f2e..ac75709`; `git diff --stat c156822 ac75709`; the source diff of `transport.rs` and `voice.rs` | §2.1: documentation, the `timestamp.max(1)` fix and its test; manifests, lockfile, `mumble-crypto` and `mumble-proto` unchanged |
| `lib:src/transport.rs`, `voice.rs`, `voice_crypto.rs`; ADR-0052 with its D-10 amendment; the WP-L05 plan, review and log; the prototype | §2.3, §2.4 |
| `murmur:` `Server.cpp`, `ServerUser.cpp`, `ServerHandler.cpp` (`master`, through the web) | §2.3, §2.7; consistent with the rumble session's `ca092bfa` citations |
| The bot at `b291c3f`: `actor/live.rs`, `voice/{task,udp,udp_tests,datagram,mod}.rs`, `correlate.rs`, `config.rs`, `tests/voice_udp.rs`, `tests/conformance.rs` | §2.2, §3, §5 |
| The fake: `conn.rs`, `script.rs`, `world.rs`, `voice.rs` | §5.2 |
| near `main` `3e830b1` | §2.6, §6 |

Not run: any build or test, the mutants, `cargo deny`, the Murmur conformance suite.

---

## 13. Response to review (`3d8776b`)

Revision 2 answered every finding; revision 3 changes only what P-1's resolution made moot.

### 13.1 Major

- **M-1 — accepted.** It led to the owner's D-10 amendment in librumble: the bot sends no tunnelled ping at all.
  - That is stricter than the review's A′ (only bots with raw receive), so all three effects the review lists are
    absent for every bot.
  - The row "a silent bot stays on TCP after the return" no longer applies to a tunnelled ping. Its analogue for a bot
    that played through the tunnel is §3.6, as at `b291c3f`.
  - The review's keep-alive pressure argument was not needed for the conclusion.
- **M-2 — accepted.** Checked: `bot:src/actor/live.rs:211-218`, `lib:src/transport.rs:36-38, 100-121`, upstream
  `sendPingInternal`.
  - T2 swaps the order, which is not a decision, per the owner.
  - The timings are bounds with one tick of slack.
  - Both orders are tested.
  - The order itself cannot be pinned by a test (two channels); a comment cites upstream instead.
- **M-3 — accepted.** Two tests added (`fail_sends`; a frozen `remote_good`), and the "Kills" column is corrected.

### 13.2 Minor

- **m-1 — accepted.** T4 delays the pong with a script and asserts the 20 s pong; the R5-05 claim is withdrawn.
- **m-2 — accepted; moot for the bot.** librumble applies `.max(1)` itself (`ac75709`), and the bot sends no tunnelled
  ping.
- **m-3 — accepted.** The bound is 35 s, and 15-35 s panics.
- **m-4 — moot.** The D-10 conformance test (T5t) is dropped with the tunnelled ping.
- **m-5 — accepted** for the normal run (§5.4). The mutant run it was about is dropped.
- **m-6 — accepted** (6 s and 7 s, both mutants).
- **m-7 — accepted** (near `main` `3e830b1`).
- **m-8 — accepted** (§10.1, T0).
- **m-9 — accepted** (the allocation test extended).

### 13.3 Kept against the review

- **The burst test of T2 is kept.** It kills no extra mutant, but it pins the visible consequence (`play` refused).

---

## 14. As built

The work log is `docs/WP-B04.md`. Commits of the package on `claude/b04-librumble-l05`:

| Task | Commit |
| --- | --- |
| T0 | `2bce1f9` `docs(decisions): record the WP-B04 decisions in ADR-0014` |
| T1 | `a558c3d` `build(deps): move librumble to ac75709 (WP-L05)` |
| T2 | `57e5182` `refactor(actor): hand the keep-alive pongs to the voice task after its UDP ping` |
| T3 | `b891d12` `feat(voice): choose the transport with librumble's policy and resync rule` |
| T4 | `2d7b91a` `test(voice): fall back through the actor when UDP is blocked` |
| T5 | `c412bd2` `test(conformance): time the outages by the official client's rule` |

Counts as planned (§5.3): 625, 628, 625, 626 and 626 passed with 39 ignored; `mumble-bot-fake` 186. The public API is
unchanged. The deviations are listed in the work log; none changes behaviour or a decision. The Murmur conformance run
(§5.4) was done by the reviewer against Murmur 1.5.939: the main suite passed (38) and the ban control passed alone;
after the review fixes the UDP-outage test passed again (2/2), with the return to UDP observed. The timings are in the
code review (sections "Conformance run against Murmur" and "Re-check of the fixes") and in the work log.
