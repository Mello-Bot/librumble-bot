# WP-B04 — adversarial review of the plan (revision 1, commit `ae58462`)

**Reviewer:** adversary. **Subject:** `docs/plans/WP-B04-librumble-l05-alignment.md` at `ae58462` on
`claude/b04-librumble-l05` (base `b291c3f`). **Method:** reading only. Nothing was compiled: every claim could be
settled by reading, and the free disk (6.4 GB) is close to the 5 GB floor. The Murmur conformance suite was not run and
no server was contacted.

**Sources read.**
- The bot at `b291c3f`: `voice/{mod,task,udp,udp_tests,datagram}.rs`, `actor/live.rs`, `correlate.rs`, `config.rs`,
  `tests/{voice_udp,conformance}.rs`, `tests/support/mod.rs`, `tests/scenarios/voice.rs`, README, ADR-0014 (D11,
  "Open", amendments), `docs/FOLLOW-UPS.md`, `docs/WP-B03.md`.
- The fake: `conn.rs` (TCP pong), `voice.rs`, `ratelimit.rs`, `world.rs`.
- librumble at `c156822`, read with `git show`: `transport.rs`, `voice.rs` (`ResyncRule`, `encode_tunnel_ping_into`),
  `voice_crypto.rs` (`DecryptError`), `ping.rs` (`KeepAlive`), `connection.rs`, `udp.rs`; `git diff 6132f2e c156822`;
  ADR-0052; the WP-L05 plan review (R5-01 to R5-07); the prototype diff.
- Murmur `master` (`src/murmur/Server.cpp`, `ServerUser.cpp`), read through the web, for the four facts the plan takes
  second-hand.
- near `main` `3e830b1`: `Cargo.toml`, `Cargo.lock`, `crates/near-mumble`, ADR-0023, `FOLLOW-UPS.md`,
  `CONFORMANCE.md`, `PROGRESS.md`, `scripts/check.sh`, `WORKFLOW.md`, `LESSONS.md`.

Citation conventions as in the plan (`bot:`, `fake:`, `lib:`, `L05:`, `proto:`).

**Counts:** 0 blockers, 3 major, 9 minor.

---

## Major

### M-1 — B04-1 is missing an option: the tunnelled ping costs a bot without raw receive (near's bots) and gains it nothing

**Claim.** §3.6, §10 B04-1: D-10 is adopted whole. "A listen-only bot is the case D-10 was written for." For bots that
do not receive, "the cost is the one they already had while playing".

**Evidence.**
- The tunnelled ping exists only to move Murmur's downstream to TCP. The flag starts at 1 (`ServerUser.cpp`
  constructor, `aiUdpFlag = 1`). Any `UDPTunnel` of 2 bytes or more clears it (`Server::message`). Only UDP *audio*
  sets it again (`Server::run`, `case Audio`). UDP pings do not touch it, and their echo is sent with `force = true`,
  which ignores the flag. So the return to UDP, which counts echoes, never needs the downstream.
- near builds `VoiceConfig::default()` and never enables raw receive (`near:crates/near-mumble/src/config.rs:55-65`). A
  bot without raw receive drops every tunnelled packet in the actor (`bot:src/actor/live.rs:514-517`,
  `bot:src/voice/mod.rs` `tunnel_packet` with `tunnel: None`). For near, a TCP downstream is pure cost.
- Under A, near's bots would see three new effects:
  1. **Idle during a fallback.** An idle bot receives the whole channel's voice over TLS, through the reader, the
     inbound budget and the actor's loop. At `b291c3f` this happened only once the bot played through the tunnel.
  2. **After the return.** A bot that stays silent after `Recovered` keeps its downstream on TCP until it sends UDP
     audio. Nothing in the plan's §4 lists this.
  3. **Remembered-broken start.** The tunnelled ping goes with the voice task's first ping (§3.2). An idle bot then
     gets the channel's voice over TCP for the whole connection, even after UDP proves itself.
- The keep-alive interaction that §3.7 dismisses ("the policy never ends a connection"): UDP usually fails on a lossy
  or congested path. Moving every talker's voice onto the TCP connection of that same path adds retransmission
  pressure on the stream that carries the keep-alive pongs. Five unanswered pings end the connection
  (`LivenessTimeout`, about 25 s), and the reconnect is charged to the connection budget.
- F-B04-2 (unverified behaviour of non-Murmur servers) exists only because the tunnelled ping is sent. A near bot does
  not need it.

**Failure scenario.** A near music bot sits idle in a channel with five talkers on Wi-Fi that drops UDP. After its
fallback it receives about 250 `UDPTunnel` frames per second over TLS and discards them. TCP retransmissions on the
degraded link delay its pongs past the liveness bound. The bot reconnects and spends a budget slot. Without the
tunnelled ping, Murmur would have kept sending that voice into the dead UDP path at no cost to the bot.

**Fix.**
- Add option **A′** to B04-1: adopt ADR-0052 and send the tunnelled ping (at `FellBack` and per `ping_plan().tunnel`)
  only when the connection has raw receive. Without raw receive, follow upstream literally on that point. Record the
  deviation from `TransportChange::FellBack`'s doc in the D11 amendment, with this reason.
- Present the three effects above as consequences of A, including the missing §4 row "a silent bot's downstream stays
  on TCP after the return until it sends UDP audio".
- Re-derive the near consequences in §6.1 (ADR-0023 text, F-B04-2's near row) under A′. With near's configuration,
  near would send no tunnelled ping.
- The D-10 conformance test of §5.4 is unchanged: its listener has raw receive.
- This changes the owner's decision B04-1.

### M-2 — The bot sends the TCP ping before the UDP ping, contrary to the library's integration note and upstream; the test rig models only the opposite order

**Claim.** §3.5 and §4 timings, for example "remembered-broken start … the 15 s keep-alive pong", "return … 15-20 s".
The rig "follows each tick with the TCP pong carrying the server's count, as the actor does after T2" (§5.1).

**Evidence.**
- `bot:src/actor/live.rs:211-218` queues `WriterJob::Ping` on the control lane first, then
  `voice.notify(VoiceCommand::PingTick)`. The UDP ping is sent later, by another task, after a channel hop.
- `lib:src/transport.rs:36-38`: "The UDP ping goes just before the TCP ping of the same tick, so the reply usually
  counts it." The library's example (`:100-121`) follows that order, as does upstream: `ServerHandler::sendPingInternal`
  (`mumble@master`) sends the UDP ping, then the TCP `Ping`.
- The prototype rig (`proto:976-1004`, `tick_at` then `tcp_pong`) sends `PingTick`, lets the server collect the ping,
  then sends the `TcpPong` with a count that already includes it. That is the library's order. On the wire, the bot's
  order makes the count usually miss the tick's own ping, by a race between the writer task and the voice task.
- The plan never states the order, and §11 does not record it as a choice.

**Consequences.**
- For a bot whose only datagrams are pings, every observed rise is one tick late, at random.
- The remembered-broken probe returns at the 15 s or the 20 s pong.
- The task-level tests assert exact pongs (fallback at 35 s, return at 55 s, return at 15 s) for the favourable order
  only. A regression in the order, or a change that adds a tick of lag, is invisible to them.
- The numbers that T0 writes into ADR-0014 and T8 into near's ADR-0023 describe the rig, not the bot.

**Fix.**
1. In `keepalive_tick`, notify `PingTick` before queueing the TCP ping, and record it in §3.2 and §11. It is closer to
   the library and upstream, but still not a guarantee, since two tasks write.
2. State in §3.5 that the wire order is a race and give every timing with the one-tick slack. For example, the
   remembered-broken return comes at the 15 or 20 s pong. The fallback bounds already hold with it: I re-derived them
   (P+15 to P+30 for the outage, see "Checked and sound").
3. Add a rig variant in which the server collects the tick's ping after the `TcpPong`, and run one fallback and one
   return test in both orders.

### M-3 — Two plausible implementation errors that break the rule in real failures pass every listed test; the mutant table claims otherwise

**Claim.** §5.2: `stays_on_udp_while_both_directions_count` kills "`remote_good` passed as … the local count".
`mid_connection_break_…` kills "`on_udp_ping_sent` not called".

**Evidence and failure scenarios.**

- **(a) `on_udp_ping_sent` only when the send succeeds.**
  - Neither the rig nor T4 ever fails a send. The memory link returns `Ok(())` while cut
    (`bot:src/voice/datagram.rs:202-205`), and T4's peer is a bound socket.
  - On a real socket, a vanished route makes every send fail (`ENETUNREACH`/`EHOSTUNREACH`). With the mutant, no ping
    is ever counted, so `pings_since_rise` stays below `UDP_LOSS_PINGS` and the bot never falls back. Voice is lost for
    the rest of the connection.
  - The library makes this property explicit ("whatever the send result", `lib:src/transport.rs:356-360`). The plan
    restates it in prose (§3.2), but no test pins it.
- **(b) the local count passed as `remote_good`.**
  - In every listed test where the local count rises, the server's count rises too. Where the server's count stays
    flat (the fake's `good: Some(0)`, `fake:src/conn.rs:372-378`), no echo comes back either. So the mutant survives
    the whole suite.
  - Real case: an upstream-only break after a NAT rebinding while others talk. Murmur still sends their voice to the
    known address, so the local count rises; the server counts none of the bot's datagrams. The mutant never falls
    back, and the bot's music is lost.
- **(c) Lag mutant attributed to the wrong test.** "`on_tcp_pong` fed the previous tick's counters" is not killed by
  `stays_on_udp_…`: a steady state rises at every tick in either case. The exact-pong assertions of
  `mid_connection_break_…` kill it.

**Fix.**
- Give the memory link a `fail_sends(n)` (as `fail_recvs` exists). Add a test in which every send fails and the
  fallback comes at the 20 s pong.
- Add a test in which pings are answered (or voice arrives) but the `TcpPong` carries a frozen `remote_good`. The
  fallback must come at the 20 s pong, and the bot must be marked when the count never rose.
- Correct the "Kills" column for (b) and (c).

---

## Minor

### m-1 — T4's "25 s" sits on the boundary that WP-L05's review told the library to avoid; the plan cites that review as agreeing

- §5.2 asserts the fallback at the 25 s pong because the fake answers in zero virtual time, so the 20 s pong is
  exactly 20 s.
- WP-L05's review R5-05 (`L05:plans/WP-L05-udp-transport-policy.review.md:164-178`) calls exactly this an artefact
  ("the boundary depends on the paused clock having zero RTT"). It resolved it the other way: the scripted server
  answers 50 ms later and the tests assert 20.05 s; the exact boundary keeps one unit test.
- The determinism holds today, since the policy and `KeepAlive` are created in one instant. But any added await or
  settle on the connect path flips the test to 20 s.
- **Fix:** delay the fake's pong in the test (or advance the bot side by a few ms before the pong). Then assert the
  20 s pong, matching §4 row 2, and drop "R5-05 made the same point".

### m-2 — The open question of §3.2 and §9 is settled by Murmur's source: the length check comes before the flag is cleared

- The UDPTunnel branch of `Server::message` (Murmur `master`) returns on `len < 2 || len > MAX_UDP_PACKET_SIZE`
  *before* `u->aiUdpFlag = 0`. A 1-byte tunnelled ping (timestamp 0) would therefore leave Murmur's downstream on
  UDP, so `.max(1)` is required, not a precaution.
- The same reading confirms two premises:
  - the flag starts at 1 and `sUdpSocket` starts invalid (`ServerUser` constructor), which is B04-3 A's premise;
  - the flag is set again only by UDP audio, which is D-10's premise.
- **Fix:** update §3.2, the risk row of §9 and §11 with these citations (`mumble@master`; the plan's `ca092bfa`
  line numbers stay second-hand).

### m-3 — The conformance classifier's upper boundary "from 30 s on" is a knife edge

- The latest fallback is the first keep-alive pong strictly more than 20 s after a rise observed up to `P + 5 s + r`.
  That is `P + 30 s + r` plus the jitter of the pong spacing. The tunnelled voice then still has to reach the
  listener.
- A 30 s outage can end before any tunnelled packet arrives.
- **Fix:** let the helper assert tunnelled voice only from 35 s on (or `> 30 s` plus a stated margin), and `panic!` for
  15-35 s. The 35 s caller is unaffected.

### m-4 — The new D-10 conformance test needs a baseline after the drain and a UDP marker, or its mutant can pass

- §5.4 asserts that the listener's raw packets "resume while the relay is still paused". Packets already in the
  socket buffer or in the raw queue at the pause arrive after it.
- "Once the listener receives audio over UDP" has no observable as written: `VoicePacket` does not say its path.
- **Fix:**
  - take the baseline about 2 s after the pause, as `udp_outage_is_repaired` does with `during`;
  - assert no growth until `P + 15 s` (the earliest fallback), then growth before `P + 35 s`;
  - detect UDP downstream with a `down_voice` counter in `Relay` (datagrams over 40 bytes, as `up_voice`).

### m-5 — The mutant run of the conformance test is a second test process: the ban rule, disk and target directory

- §5.4's mutant run starts a new process with a fresh per-process budget. `tests/conformance.rs:8-12` says that two
  processes within 130 s can together exceed Murmur's 10 connections per 120 s.
- **Fix:** state the following steps in §5.4.
  1. Restart the container (and run `conformance_setup`) between the normal run and the mutant run, or wait 130 s.
  2. Build the scratch copy with its own `CARGO_TARGET_DIR`, only with at least 5 GB free, and delete it afterwards
     (LESSONS L7, L10, L16, L18).

### m-6 — `a_datagram_shorter_than_a_header_asks_for_no_resync` must place the second datagram within 5 s of the first

- The mutant "`TooShort` → `on_decrypted`" survives unless the 24-byte datagram follows the 3-byte one by less than
  `RESYNC_AFTER`: at 6 s and 7 s the correct code requests and the mutant does not, while at 6 s and 12 s both request.
- **Fix:** write the instants into the test row (for example 6 s and 7 s) and add the mutant to its "Kills" column.

### m-7 — The near section is stale: WP-B03's adoption is already on near `main`

- near `main` is `3e830b1`, "Merge pull request #53: adopt librumble-bot WP-B03", which contains `5078118`.
- **Fix:** cite `near:` at `main` `3e830b1`, start near's branch from `main`, and drop the "if it is still open"
  clause of §6.1.

### m-8 — T0 keeps "memory only" without restating its premise

- ADR-0014 "Open" resolves persistence with "memory only, never persisted, … because the probe is fast". Under B04-1
  A, the probe from a remembered-broken start takes 15-20 s instead of 5-10 s, and the mark means "never worked in a
  connection".
- The conclusion probably stands (ADR-0052 R-3: only the first connection of a process pays 20 s).
- **Fix:** the T0 amendment restates the reason with the new numbers, so that the owner's earlier answer is not
  silently carried over a changed premise.

### m-9 — The policy's evaluation path is outside every allocation test

- `the_udp_send_path_allocates_nothing` drives `send` and `ping_tick` only (`bot:src/voice/task.rs:1832-1851`).
  `tcp_pong` → `on_tcp_pong` → `switched` runs on the voice task every 5 s and is not measured.
- **Fix:** add one `VoiceCommand::TcpPong` handling per iteration (no change of route) to the measured loop.

---

## Owner decisions B04-1, B04-2, B04-3

- **B04-1.** The options are fair, but incomplete without A′ (M-1). The recommendation follows ADR-0052, not upstream:
  mid-connection detection, the ping gate and D-10 are all deviations. §10 says so for D-10 only.
- **B04-2.** Sound. The prototype defect is real. Barrier pongs go through `notify` (`proto:209-219`), and 14 of them
  leave `capacity() <= CONTROL_RESERVE`, so `play` answers `NotConnected` (`bot:src/voice/mod.rs:312-343`).
  - On a multi-thread runtime it is more likely than §3.3 suggests: the voice task woken by the actor sits in the
    worker's LIFO slot, which other workers cannot steal, until the actor yields. The actor handles one pong per batch
    without yielding while its inputs are ready.
  - A is upstream's evaluation point, and `Closed::is_keepalive` = `command.is_none()` is exact: only
    `InFlight::keepalive` (`bot:src/actor/live.rs:214`) has no command; `actor/commands.rs:335` always sets one.
  - The burst test kills the same mutant as `a_barrier_pong_is_not_handed_to_the_voice_task`. It is redundant but
    documents the consequence.
- **B04-3.** Sound, and confirmed by Murmur's source (m-2). Nothing else is decided silently except the ping order
  (M-2).

---

## Checked and found sound

- **Pin move.** `git log 6132f2e..c156822` has 14 commits, matching §2.1. `git diff --stat` over the manifests, the
  lockfile, `mumble-crypto` and `mumble-proto` is empty. The remaining changes are additive (`transport`, `ResyncRule`,
  `encode_tunnel_ping_into`, the doc of `connection.rs`, the deprecation in `udp.rs`). The bot never names
  `UdpFallbackPolicy`; `use mumble_client::udp::{self, …}` does not warn.
- **§2.3 against `lib:src/transport.rs`.**
  - All line citations hold: `new` 318-329, `ping_plan` 352-354, `on_udp_ping_sent` 356-363, `on_tcp_pong` 382-424,
    `count` 272-281, `stale` 285-287, `memory_update` 237-247, `observe` 430-435.
  - The monotonic deltas, the gate, the return and the mark are described correctly.
  - `DecryptError` is exhaustive, with two variants, so the `datagram` mapping is total.
- **Resync.** The bot's `ResyncRule` (`last_request: None`) and the library's (`last_request = new`) are equivalent:
  "quiet" implies more than 5 s since `new`. The only change is `TooShort`, as §4 row 10 says.
- **Stall and suspend.** `KeepAlive` uses `MissedTickBehavior::Delay` (`lib:src/ping.rs:156-157`), so a stall gives
  one late `PingTick`, never a burst. The ping gate holds in the bot.
- **Outage arithmetic.** Re-derived with the one-tick lag of M-2 and with the server's nonce resync after the relay
  heals:
  - **8 s never falls back.** The first echo after the heal is counted at the latest 20 s after the last observed
    rise. `count` runs before `stale`, so that pong is a rise.
  - **35 s always falls back**, by `P + 30 s + r`.
  - **22 s is undecided.**
  - For the D-10 test, the listener falls back by `P + 30 s + r`, inside its 35 s bound.
- **Murmur ban rule.** Bots and raw logins of the conformance suite all go through `ConnectionBudget::process_default()`
  (`tests/conformance.rs:126-140`, `bot_tuned`). The new test adds two connections inside that budget. See m-5 for the
  second process.
- **Allocations.** The plan keeps `encode_ping_into` into `datagram_out`. The test that kills the prototype's owned
  `encode_ping` is named. The tunnelled ping runs only on the tunnel route, with the same amortised buffer as tunnelled
  audio.
- **Keep-alive, budget, reconnect, cancel-safety.**
  - No await, task, channel or timer is added, and every library method is synchronous.
  - `known_broken` keeps one writer at a time.
  - The keep-alive liveness count is untouched.
- **T4 and real I/O.** The fake's transport is in-memory (`tests/support/mod.rs:110-116`). Only the bot's UDP socket
  is real and never receives, so the paused clock is not raced (see m-1 for the boundary).
- **Test counts.** 13 tests in `udp.rs`, 10 removed and 3 kept; 19 in `udp_tests.rs`; 625 + 3 − 10 + 3 + 1 = 622 passed,
  40 ignored. This matches `docs/WP-B03.md:124`.
- **Crypto-agility (§7).** Correct. Nothing is chosen, stored or hard-wired. The tunnelled ping carries a timestamp
  inside TLS.
- **near.**
  - The lockfile moves only git packages (`near:Cargo.lock:1841-1891`), and `scripts/check.sh` asserts no pin on them.
  - `near-mumble` reads no transport state and connects its tests with `udp_peer: None`, so B04-3 A leaves the
    `voice_frames` counts unchanged.
  - Raw receive is off in production (which is why M-1 matters to near).
- **Citations spot-checked as correct.**
  - Bot: `bot:src/voice/mod.rs:60-64, 312-343`; `bot:src/voice/task.rs:197-227, 256-258, 419-517, 697-710,
    1702-1725, 1832-1851`; `bot:src/actor/live.rs:151, 203-219, 361-461, 514-528`; `bot:src/config.rs:102-111, 312`.
  - Fake: `fake:src/voice.rs:10-11, 115-117`; `fake:src/ratelimit.rs:1-8`.
  - Prototype: `proto:209-219, 346-365, 1216-1217`.
