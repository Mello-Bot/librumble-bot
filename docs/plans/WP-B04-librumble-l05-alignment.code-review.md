# WP-B04 code review: librumble-bot aligned to librumble WP-L05 (transport policy and resync rule)

**Reviewer:** reviewer agent, 2026-12-06.
**Range:** `2bce1f9..47e846a` (T0 to T6) on branch `claude/b04-librumble-l05`, on top of the accepted plan `d592d2f`;
compared with `main` `b291c3f`.
**Checked against:** the plan `WP-B04-librumble-l05-alignment.md` (revision 3, accepted 2026-12-06, "Decisions" and §14
"As built"), its adversarial review `WP-B04-librumble-l05-alignment.review.md`, the work log `docs/WP-B04.md`, the
ADR-0014 amendment "WP-B04" and `docs/FOLLOW-UPS.md` (F-B04-1, F-B04-2); librumble at `ac75709` (read with `git show`,
checkout not touched): `crates/mumble-client/src/transport.rs` (`TransportPolicy`, `Direction::{count, stale}`,
`PingPlan`, `TransportChange::memory_update`), `src/voice.rs` (`ResyncRule`, `RESYNC_AFTER`), ADR-0052 with its D-10
amendment; the rules of this repository's `CLAUDE.md`, near's `CLAUDE.md`, `LESSONS.md` and the `near-rust-conventions`
skill.

## Verdict

**0 blockers, 0 must-fix, 1 should-fix, 5 nits.** The package does what the plan and the owner's decisions say: the
voice task runs librumble's `TransportPolicy` and `ResyncRule`, only keep-alive pongs reach it (B04-2 A), connections
without a UDP path have no policy (B04-3 A), and nothing reads `PingPlan::tunnel`, so the bot never sends a tunnelled
ping (P-1); every test rig fails if one ever appears. The public API is unchanged, the lockfile moves exactly the three
librumble packages, every gate is green, and the Murmur conformance suite passes (38 + 1), with the 35 s outage
falling back on Murmur's real counters about 18.5 s after the break, inside the documented 15-30 s.

**Mergeable.** S-1 is a gap in what the conformance run proves (the return to UDP is never observed against Murmur),
not a defect in the code; fix it or record it as accepted. The nits are optional.

## Commands run

All with `CARGO_BUILD_JOBS=2` and the shared target directory outside the tree, at `47e846a`.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings` | clean |
| `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` | clean |
| `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok` (warnings only: unmatched licence allowances) |
| `cargo test -p mumble-bot` | **626 passed, 39 ignored** (conformance), 0 failed: unit 426, `channel_commands` 18, `connect_loopback` 4, `identity_tls` 2, `lifecycle` 60, `text_and_blobs` 27, `transcripts` 31, `user_commands` 32, `voice` 17, `voice_udp` 5, README doc tests 4; matches the work log |
| `cargo test -p mumble-bot-fake` | **186 passed** |
| `udp_blocked_from_the_start_falls_back_through_the_actor` 30 times; `voice::udp_tests` (26 tests) 10 times; `actor::live::tests` | 0 failures |
| `git diff b291c3f..47e846a -- Cargo.lock` | only `mumble-client`, `mumble-crypto`, `mumble-proto` move to `ac75709`; no crates.io package |
| Public API: the diff of `crates/` searched for `pub` lines outside `pub(..)` | none |
| Murmur conformance | 38 passed, then the ban control alone 1 passed (last section) |

No mutant was built. The disk had 3.5-3.8 GB free, under the plan's 5 GB floor for scratch builds (§5.2), and each
question below was settled by reading the code against the library and by the passing tests; where a mutant would
survive, the review says so from the code.

## Findings

### Blockers

None.

### Must-fix

None.

### Should-fix

#### S-1 — The conformance run never observes the return to UDP

**Where:** `crates/mumble-bot/tests/conformance.rs:776-805` (`udp_outage_is_repaired`, after `relay.resume()`), commit
`c412bd2`; plan §5.4 ("The run covers Murmur's real `good` counters in keep-alive pongs, the fallback and return").

**Defect.** For the 35 s outage the test proves the fallback, indirectly (`end > during`: tunnelled voice was relayed),
and that UDP pings are answered again (three RTT samples). It then calls `playback.stop()` at the heal and plays the
final 25 frames by whichever route the bot is on, so the return to UDP, the part of B04-1 whose timing changes most
(15-25 s after the heal, from 5-10 s) and the only part that depends on Murmur counting the bot's datagrams again after
its crypt resync, is never observed against a real server. This run shows it: after the heal, `up_voice` stayed at 10
(no UDP voice) and nothing in the test or its output says whether the bot was back on UDP when the final playback
started.

**Failure scenario.** A regression where the bot never returns from a mid-connection fallback against Murmur, for
example a resync that leaves the server's `good` frozen, or a `TcpPong` never handed over after a reconnect of the
crypt state, passes the whole suite: the final playback reaches the listener through the tunnel.

**Fix.** In the `>= 35 s` branch, after the three samples, play short bursts (or keep a playback running instead of
stopping it at the heal) and wait, with a bound of about 60 s from the heal (the server first needs its resync: here
the pongs came back 18.5 s after the heal), until `relay.up_voice` rises; assert it and print the time from the heal.
If the owner prefers not to lengthen the run (about 30-40 s more), correct plan §5.4 and the work log instead: the run
covers the fallback, not the return.

### Nits

- **n-1 — `probe_route` undercounts its cost.** `crates/mumble-bot/src/voice/udp_tests.rs:315-316` says a probe over a
  cut link "costs the server's crypt state one nonce at most"; a probe sends the frame and its terminator, two
  datagrams (as `udp_used_from_the_start` counts: five frames give six). In `break_and_heal` the server misses seven
  nonces (five pings, one probe), far inside the window the crypt state accepts, so `failures == 0` holds; only the
  comment is off. Say "two nonces".
- **n-2 — The late variant does not check the crypt state.**
  `mid_connection_break_falls_back_and_recovers_when_the_pong_comes_first` (`udp_tests.rs:513-527`) omits the
  `assert_eq!(rig.server.failures, 0)` its sibling has (`:507`). Add it.
- **n-3 — A test claim the test does not prove.** `a_lossy_path_returns_once_four_echoes_arrived`
  (`udp_tests.rs:635-636`, and plan §4 row 5) says a path "whose round trip exceeds a tick still returns", but the
  server drops every other echo (the unanswered ping is consumed by `collect`), which is loss, not a late echo. The
  behaviour holds by construction (cumulative counts), and the `_when_the_pong_comes_first` variants show an echo
  counted one pong late. Reword the comment, or add a variant whose server answers each ping only after the next
  tick's pong.
- **n-4 — Lines of 121 columns.** `README.md:194, 198, 199`, `crates/mumble-bot/src/voice/mod.rs:11`,
  `docs/WP-B04.md:41`, `docs/decisions/ADR-0014-librumble-bot.md:232` (rustfmt does not wrap comments). Rewrap to 120.
- **n-5 — A second, in-process source of the one-tick lag is undocumented.** The voice task's `select!` is biased with
  commands first and datagrams last (`voice/task.rs:305-331`), so when a `TcpPong` and the tick's echo are both ready in
  one poll, the policy reads the local count before the echo is decrypted. The one tick of slack of plan §3.5 covers
  it, and the docs give bounds only, but the comment of `keepalive_tick` (`actor/live.rs:212-216`) names only the race
  between the two channels. One sentence there or on `tcp_pong` would record it.

## The implementer's questions

1. **Probe frames and `failures == 0`.** Sound. The datagrams lost on the cut link only move the server's IV forward
   (seven in `break_and_heal`: the pings of 15-35 s and one probe of two datagrams), which the crypt state accepts and
   counts as lost; nothing is decrypted out of step, so `failures == 0` is a meaningful assertion (a desync would fail
   it) and the probe does not disturb the policy (audio counts on the server, not in the local direction, and the
   probes happen while the link is cut or after the fallback). See n-1 and n-2 for the comment and the sibling test.
2. **Late-pong timings.** Each checked against `Direction::count` (a rise resets `rose_at` and `pings_since_rise`),
   `Direction::stale` (`> 20 s` **and** `>= 4` pings) and the `Fallback` arm (four each way since the fallback). The
   start ping (`run()` calls `ping_tick`) is attempted and answered before the 5 s pong in every rig.
   - Library order, mid-connection: rises at the 5 s and 10 s pongs; cut at 12 s; at the 30 s pong 20.000 s have
     passed (not more), at 35 s 25 s with five pings: falls back, both directions stale, `remember = false`. Healed at
     36 s, one datagram each way per tick from 40 s: four at the 55 s pong. **35 and 55, correct.**
   - Pong first, mid-connection: each pong sees the previous tick's echo, so the last rise is the 15 s pong (the 10 s
     ping, answered after its pong); at 35 s exactly 20 s, at 40 s 25 s with five pings: falls back (the 40 s ping
     reached the healed server but is collected after the pong). Its echo and those of 45, 50, 55 count at the 45-60 s
     pongs: four at **60**. **40 and 60, correct.**
   - Remembered-broken start: the start ping and its echo count at the 5 s pong (two each way), then one per pong: four
     at **15** in the library order; one pong behind, four at **20** with the pong first. **Correct**, and within plan
     §3.5 ("the 15 s or the 20 s pong").
3. **`udp_outage_is_repaired` and its refusal of 15-35 s.** The bounds are right. The speaker plays throughout, so the
   remote direction rises at every pong before the break; the local one rises only by ping echoes. The earliest
   fallback is about P + 15 s (the last echo counted one pong early, the next one lost, and a pong more than 20 s after
   it with four pings), the latest P + 30 s (an echo counted one pong late). Below 15 s no fallback can happen; from
   35 s at least about 5 s of tunnelled voice reach the listener. Against Murmur 1.5.939: 8 s, no fallback (heard 10 at
   2 s and 10 at the end); 35 s, heard 10 at 2 s and 837 at the end, 827 frames (16.5 s) through the tunnel, so the
   fallback came about 18.5 s after the break, on Murmur's real `good` counters. The assertion sits at the start of the
   helper, before any connection, so a misuse costs no budget. What the test does not show is the return (S-1).
4. **Send order, untested.** Acceptable. Swapping the two lines of `keepalive_tick` survives every test (the actor test
   reads two independent channels, and the voice rigs drive the order themselves), and no test can tell the order of
   two synchronous `try_send`s on two channels without instrumenting the actor. A regression would cost the one tick
   the documented bounds already include, which `tick_at_late` proves for both scenarios. The comment at
   `actor/live.rs:212-216` cites upstream and the library; see n-5 for the lag it does not mention.
5. **Deviations.**
   - **T2's temporary `expect(dead_code)`:** fine; gone at T3 (no `expect(dead_code)` is left in `voice/` except the
     test-only `RawKeep`, which has its reason), and `refactor` is the right type for T2: the order change and the
     unused command change no behaviour under the D11 rule of that commit.
   - **T4's window, 19.9 s plus 200 ms:** fine and more robust than the plan's 50 ms. "Whatever the offset" in the work
     log overstates it: the window holds the 20 s ping when the policy and the keep-alive start within 100 ms of the
     test's `start`, which paused time gives (0 failures in 30 runs). The no-pause mutant the log reports shows the
     window is what makes the 20 s pong count.
   - **The tunnel collector counts instead of panicking:** an improvement on the plan (a panic in a spawned task is
     invisible to the test). Every test in `udp_tests.rs` ends with `shutdown` on each rig (28 calls, 26 tests), and
     `a_fallback_sends_no_tunnelled_ping` asserts the count explicitly.
   - **`PingClock::last` removed:** allowed by plan §3.2; nothing reads it without a tunnelled ping.
   - **The cut link in two tests:** right. Cutting both directions makes the cause `CannotSendOrReceive` and keeps the
     name of `falls_back_at_the_20s_pong_when_nothing_is_received` true; `known_broken_is_not_persisted` and
     `bitrate_recomputed_on_transport_switch` keep a server that counts the pings and a bot that gets no echo
     (`CannotReceive`, marked), which still proves what they are about.

## Checked and sound

- **Plan conformance.** Tasks T0-T6 match plan §8 (files, commit types and subjects); the tests of §5.2 exist with the
  plan's names and assertions; the counts in the commit bodies (625, 628, 625, 626, 626) add up. The as-built section
  of the plan matches the branch.
- **The policy's inputs.** `ping_tick` asks `ping_plan().udp`, encodes into the reused `datagram_out`, and calls
  `on_udp_ping_sent` after any send attempt and never after an encoding error, as the library's contract says; the
  session is never legacy (`build_session` refuses one). `tcp_pong` reads `crypt_state().good()` at the pong and
  passes the server's `good` (absent: 0). `switched` follows the change, stores only `memory_update()` values, logs the
  cause and `remember`, and replans the bitrate. The decode mapping is the library's table (`Rejected` a failure,
  `TooShort` nothing, any other error decrypted).
- **Keep-alive pongs only.** `Closed::is_keepalive` is exact: only `InFlight::keepalive` has no command. The pong goes
  on after `keepalive.on_pong()` and the RTT, before `finish`; `Unknown` and `Lost` pongs are not handed over.
  `PingTick` and `TcpPong` share the voice task's FIFO channel, so a tick's ping is always handled before its pong.
  A dropped `TcpPong` (full channel) loses no count, since the counts are cumulative.
- **No tunnelled ping.** Nothing in the crate reads `PingPlan::tunnel` or calls `encode_tunnel_ping_into`; the rig's
  collector and `shutdown`, `a_fallback_sends_no_tunnelled_ping` (raw receive on, fallback, five ticks on the tunnel,
  remembered-broken start) and T4 (at the fake) would each catch one.
- **Concurrency and allocation.** No task, lock, timer or channel added; the library values are plain values owned by
  the voice task; `known_broken` keeps one writer. `the_udp_send_path_allocates_nothing` covers 50 pings and 50
  evaluations with 0 allocations and still asserts the 100 datagrams the server received.
- **Lint and safety.** No `unsafe`, no `unwrap`/`expect` outside tests, the remaining `#[expect]` carries a reason.
- **Records.** The ADR-0014 amendment states the owner's answers, the bounds of plan §3.5, the mark's meaning, P-1 with
  its limitation, and the 35 s outage; F-B04-1 and F-B04-2 are *watch* rows with the plan's wording; `UdpMode::Auto`,
  the README and the module docs give bounds, not instants. No personal data, host names or credentials; the comments
  are timeless; commit subjects are Conventional Commits, one change each, with the attribution trailers.
- **Crypto-agility.** No primitive moves: `mumble-crypto` is unchanged between the two pins, and the policy reads plain
  counts.

## What needs code changes

S-1 (`tests/conformance.rs`: observe the return, or correct plan §5.4 and the work log). The nits are optional.

## Owner decisions

None needed. S-1's alternative (accept the gap instead of a longer conformance run) is the owner's call if the
implementer does not add the check.

## Conformance run against Murmur (2026-12-06)

Run once, by the reviewer, at `47e846a`, following `README.md` "Conformance tests against Murmur" and `CLAUDE.md`, with
`CARGO_BUILD_JOBS=2` and the shared target directory.

**Setup.** `dockerd` 29.9.2 started in the background. Image
`docker.io/mumblevoip/mumble-server@sha256:2373aaf071dfcea95b0d45bc2ddf6c10318674a313a7e4816e826e9ba4bca942`, the
digest the README pins (label `org.opencontainers.image.version` = `v1.5.939`; the server logs "Murmur 1.5.939"). A
disposable container `mumble-bot-conformance`, ports published on `127.0.0.1:64738` (TCP and UDP) only, a throw-away
`SuperUser` password generated per container and never written to the repository, `MUMBLE_CONFIG_REMEMBERCHANNEL=false`.
No live server was contacted. `conformance_setup` ran once per fresh container and ended with "conf-admin is in the
admin group".

**Process 1** (fresh container): `cargo test -p mumble-bot --test conformance -- --ignored --test-threads=1 --skip
reconnect_storm_without_a_budget_is_banned` (with `--nocapture`, for the outage lines), 13:01:19Z to 13:26:10Z.
**38 passed, 0 failed**, libtest time 1491.09 s. Transcripts checked against the committed ones (no
`MUMBLE_BOT_RECORD`); the working tree is unchanged afterwards.

**Process 2** (the container stopped, which removed it, and a fresh one started; `conformance_setup` again):
`… --ignored --test-threads=1 --exact reconnect_storm_without_a_budget_is_banned`, 13:26:46Z to 13:27:46Z.
**1 passed** (60.07 s).

Durations are wall-clock seconds between consecutive results (the ~125 s entries are waits for the process-wide
connection budget):

| Test | Result | s |
| --- | --- | --- |
| `ban_applied` | ok | 1 |
| `channel_description_applied` | ok | 0 |
| `channel_edits_denied_without_permission` | ok | 1 |
| `channel_ids_follow_the_highest_stored_id` | ok | 131 |
| `channel_max_users_applied` | ok | 0 |
| `create_channel_applied` | ok | 1 |
| `create_channel_denied_without_permission` | ok | 0 |
| `create_channel_with_a_taken_name_is_denied` | ok | 0 |
| `handshake_burst` | ok | 126 |
| `invalid_utf8_text_does_not_disconnect` | ok | 3 |
| `join_channel_moves_the_bot` | ok | 1 |
| `kick_and_ban_denied_without_permission` | ok | 1 |
| `kick_applied` | ok | 125 |
| `move_channel_applied` | ok | 3 |
| `move_user_already_there_is_no_effect` | ok | 1 |
| `move_user_applied` | ok | 1 |
| `move_user_denied_without_permission` | ok | 0 |
| `mute_and_deaf_applied` | ok | 128 |
| `mute_and_deaf_denied_without_permission` | ok | 1 |
| `own_comment_applied` | ok | 0 |
| `raw_receive_over_the_tunnel` | ok | 1 |
| `raw_receive_over_udp` | ok | 130 |
| `reconnect_storm_respects_attempt_budget` | ok | 385 |
| `remove_channel_cascades_and_moves_users` | ok | 6 |
| `rename_channel_applied` | ok | 1 |
| `rename_to_same_name_is_denied_channel_name` | ok | 0 |
| `self_mute_and_deaf_applied` | ok | 1 |
| `stopped_playback_ends_with_a_terminator` | ok | 122 |
| `temporary_channel_create_moves_the_creator_in` | ok | 6 |
| `text_burst_of_20_all_delivered` | ok | 17 |
| `text_to_a_user_is_received` | ok | 1 |
| `text_to_channels_reaches_their_users` | ok | 112 |
| `texts_refused_locally` | ok | 0 |
| `tunnel_voice_is_relayed` | ok | 17 |
| `udp_outage_below_the_grace_period_is_repaired` | ok | 26 |
| `udp_outage_beyond_the_grace_period_is_repaired` | ok | 135 |
| `udp_voice_is_relayed` | ok | 6 |
| `user_comment_is_read_inline_fetched_and_empty` | ok | 1 |
| `reconnect_storm_without_a_budget_is_banned` (process 2, alone) | ok | 60 |

**The UDP outage tests** (the test's own output):

| Outage | Heard at 2 s / at the end | Through the tunnel | Healed at | UDP pongs back after | Relay counters after the heal |
| --- | --- | --- | --- | --- | --- |
| 8 s | 10 / 10 | none: no fallback, as asserted | 8.003 s | 11.75 s (1 → 4 samples) | down 4, up 16, UDP voice 11 |
| 35 s | 10 / 837 | 827 frames (16.5 s): fallback about 18.5 s after the break | 35.002 s | 18.52 s (16 → 19 samples) | down 19, up 31, UDP voice 10 |

The 35 s test passed on the first attempt; the fallback came in the middle of the 15-30 s bound, so the case the
implementer expected to be sensitive to Murmur's counters has about 11 s of margin on the late side and 3.5 s on the
early side of what the helper refuses. The return to UDP is not measured (S-1).

**What it proves for WP-B04.** Murmur 1.5.939 reports `good` in its keep-alive pongs as the policy expects: every
voice test passed with the policy running (`udp_voice_is_relayed` and `raw_receive_over_udp` included), the 8 s
outage stayed on UDP, and the 35 s outage fell back on the counters alone and
had its tunnelled voice relayed. The crypt resync after both outages works (UDP pongs back, voice heard afterwards, no
reconnect). `tunnel_voice_is_relayed` and `raw_receive_over_the_tunnel` pass with no tunnelled ping.

**Flakiness.** None seen: one attempt, every test passed the first time. Not run: the record mode, the live check.

**Clean-up.** The container is removed, the pulled image deleted, the throw-away password file deleted; `dockerd` left
running. Free disk on `/home` afterwards: 3.8 GB.

## Re-check of the fixes (2026-12-06)

**Range:** `d0220c0..defd0d1` (`9f3b724` S-1, `1512dd9` n-1, n-2, n-3, `defd0d1` docs, n-4, n-5, work log); librumble
pin unchanged (`ac75709`, read with `git show`).

### Verdict

**Mergeable.** S-1 and the five nits are fixed as asked, and the Murmur run observes the return to UDP after the 35 s
outage, 10.6 s after the server answered UDP pings again, inside the 30 s bound. Three new nits, all optional: R-1 (two
prose lines over 120 columns introduced by the rewrap itself), R-2 (the derivation of the 30 s bound overcounts; the
bound is safe) and R-3 (against Murmur the return takes longer than the documented 15-25 s after the heal). No change
of behaviour, public API or dependency outside the fixes.

### The fixes

- **S-1, fixed.** `bot_returns_to_udp` (`tests/conformance.rs:816-850`) plays 10-frame bursts until `relay.up_voice`
  rises above its value at the heal.
  - *The measurement proves UDP voice.* The relay carries only the bot's UDP datagrams: tunnelled voice goes over the
    TLS stream of the `TcpTlsConnector`, which never passes through it. `up_voice` counts forwarded datagrams over 40
    bytes; a UDP ping is far smaller (the 35 s run shows 6 pings in `up 16, voice 10`), and while the bot is on the
    tunnel every voice frame, terminators included, takes the tunnel (`route()` is `Tunnel` in `Fallback`). So the
    counter rises only on a UDP voice frame, which the voice task sends only after `TransportChange::Recovered`.
  - *It cannot pass vacuously.* The helper runs only for the 35 s case, after `end > during` has proven the fallback;
    `up_voice_at_heal` is read after the playback is stopped and before any wait, while the bot is still on the tunnel
    (the return needs four counts each way, which take ticks); and the final assertion is `after > up_voice_at_heal`.
    A bot that never returns, or that tunnels every burst, fails it after 30 s.
  - *The bound.* librumble's return (`transport.rs:428-439` at `ac75709`) needs `since_fallback >= 4` in both
    directions, counted at the TCP pongs. The helper starts when three echoes have arrived since the heal (the caller
    waits for `samples + 3`); each echo is a ping the server decrypted (its `good` rose) and a datagram the bot
    decrypted (its `good` rose), so three of the four counts each way are already made. One more ping, at most a tick
    later, and the one tick of lag (the race at the server, or the biased `select!`) give `Recovered` at most about two
    ticks after the helper starts, plus one burst cycle (0.7 s) for the relay to see UDP voice. Six ticks (30 s) is a
    safe bound with about 19 s of margin; see R-2 for the comment.
- **n-1, fixed.** `probe_route` says two nonces, the frame and its terminator.
- **n-2, fixed.** `mid_connection_break_falls_back_and_recovers_when_the_pong_comes_first` asserts `failures == 0`.
- **n-3, fixed both ways.** The lossy test claims loss only. `an_echo_later_than_a_tick_still_counts_towards_the_return`
  starts remembered-broken and answers the start ping at once; from then on the server answers the ping of tick T only
  after the TCP pong of tick T+5 s, so each echo reaches the bot a full tick late and counts at the pong of T+10 s.
  Traced: the local count is 1, 1, 2, 3 at the 5-20 s pongs (`broken` asserted at each) and 4 at the 25 s pong
  (`!broken`); the remote count is already 2-5. In time, the count would be 4 at the 15 s pong, so the test fails both
  on an echo that does not count and on one that counts early. Mutant rerun on a scratch copy with its own target
  directory (echoes with an RTT over 1 s subtracted from the local count in `tcp_pong`): only this test fails
  (`udp_tests.rs:679`, the assertion at 25 s); the other 128 `voice::` unit tests and the `voice` and `voice_udp`
  suites pass. 30 runs of the test and 10 runs of `voice::udp_tests` (27 tests): 0 failures.
- **n-4, fixed for the lines named**, with R-1 below. The lines over 120 columns left in the touched files predate the
  package (the same counts at `b291c3f`: README 6, `conformance.rs` 4, string literals and a type rustfmt does not wrap,
  and the plan's tables, which markdown cannot wrap). Acceptable: rewrapping them is churn outside the package.
- **n-5, fixed.** The comment on the voice task's `select!` (`voice/task.rs:305-308`) names the second source of the
  one-tick lag; the ADR-0014 amendment and plan §3.5 say the slack covers it.
- **Work log, fixed.** The T4 window holds when the policy and the keep-alive start within 100 ms of the test's start,
  which paused time guarantees.

### New findings

- **R-1 (nit) - the rewrap introduced two prose lines over 120 columns.** `docs/decisions/ADR-0014-librumble-bot.md:239`
  (125 columns) and `docs/plans/WP-B04-librumble-l05-alignment.md:422` (184), both from `defd0d1` (the n-5 text);
  `docs/WP-B04.md:41-42` also breaks after "fails every test that". Rendering is unaffected. Fix: rewrap the three
  paragraphs to 120 columns.
- **R-2 (nit) - the derivation of the 30 s bound overcounts.** `tests/conformance.rs:819-824` and the S-1 entry of
  `docs/WP-B04.md` count "four ticks for the four echoes" from the moment the server answers UDP pings again, but the
  caller has already waited for three echoes by then, so the return needs about two ticks (see S-1 above); the run
  shows 10.6 s. The bound is safe, only looser than its reasoning says: a return slowed to three times its expected
  time would still pass. Fix: correct the comment ("three of the four counts are made when the helper starts: one more
  ping, one tick of lag, one tick of margin for the phase"), and optionally tighten the bound to four ticks (20 s).

- **R-3 (nit) - the documented return time does not hold against Murmur after a break that lost voice.**
  `README.md:198-199` ("It returns to UDP once four datagrams got through each way, 15 to 25 s after the path heals")
  and the ADR-0014 amendment (line 242, "return: ... 15-25 s after the path heals") count from the heal. Against Murmur
  1.5.939 the server answered no UDP ping for 18.5 s and 19.6 s after the heal in the two runs (most likely its crypt
  resync: the UDP voice lost during the break moved the bot's encrypt nonce far past the server's; not traced in
  Murmur), and the return came 30.2 s after the heal (below). The library behaves as designed; only the stated bound is
  optimistic. Failure scenario: an operator who reads the README expects the bot back on UDP within 25 s of the network
  healing and sees it tunnel for about 30 s. Fix: say in both places that the 15-25 s count from when the server
  decrypts the bot's datagrams again, which against Murmur takes about 20 s more after a break that lost voice, as the
  comment of `bot_returns_to_udp` already says.

### Commands run

All with `CARGO_BUILD_JOBS=2` and the shared target directory outside the tree, at `defd0d1`.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings` | clean |
| `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` | clean |
| `cargo test -p mumble-bot` | **627 passed, 39 ignored**, 0 failed (unit 427, the integration suites as before, doc tests 4) |
| `cargo test -p mumble-bot-fake` | **186 passed** |
| `an_echo_later_than_a_tick_still_counts_towards_the_return` 30 times; `voice::udp_tests` 10 times | 0 failures |
| Mutant of n-3 on a scratch copy (own target directory, deleted) | killed by the late-echo test only |
| `git diff d0220c0..defd0d1 -- Cargo.toml Cargo.lock crates/*/Cargo.toml` | empty |
| `git diff d0220c0..defd0d1 -- crates/*/src` | two comments (`voice/mod.rs`, `voice/task.rs`) and test code; no `pub` item |

### Conformance run against Murmur

Run by the reviewer, following `README.md` "Conformance tests against Murmur": `dockerd` 29.9.3 started; image
`docker.io/mumblevoip/mumble-server@sha256:2373aaf071dfcea95b0d45bc2ddf6c10318674a313a7e4816e826e9ba4bca942` (the
server logs "Murmur 1.5.939"); a fresh container with its ports published on `127.0.0.1:64738` only, a throw-away
`SuperUser` password generated for it and never written to the repository, `MUMBLE_CONFIG_REMEMBERCHANNEL=false`; no
live server contacted. `conformance_setup` once ("conf-admin is in the admin group"), then one process:
`cargo test -p mumble-bot --test conformance -- --ignored --exact udp_outage_beyond_the_grace_period_is_repaired
udp_outage_below_the_grace_period_is_repaired --test-threads=1 --nocapture`. **2 passed** on the first attempt
(96.8 s); no rerun was needed.

| Outage | Heard at 2 s / at the end | Fallback after the break | UDP pongs back after the heal | `up_voice` rises after the pongs | Margin of the 30 s bound |
| --- | --- | --- | --- | --- | --- |
| 8 s | 10 / 10 | none, as asserted | 11.74 s (1 -> 4 samples) | not measured (no fallback) | - |
| 35 s | 10 / 530 | about 24.6 s (520 frames, 10.4 s, tunnelled) | 19.63 s (1 -> 4 samples) | 10.56 s (10 -> 15 voice datagrams) | 19.4 s |

The fallback came inside the documented 15-30 s (24.6 s here, 18.5 s in the first review's run). The return came
30.2 s after the heal: Murmur's crypt resync (19.6 s, before which no UDP ping is answered) plus about two ticks, as
derived above. That is outside the "15 to 25 s after the path heals" of the README and ADR-0014, which assume the server
counts the bot's datagrams from the heal on (R-3). The 30 s bound of the helper left 19.4 s of margin.

**Clean-up.** The container is stopped (removed by `--rm`), the image deleted, the password file shredded, the mutant's
scratch copy and target directory deleted; `dockerd` left running. Free disk on `/`: 58 GB.
