# WP-B04 work log

Plan: `docs/plans/WP-B04-librumble-l05-alignment.md` (revision 3, accepted by the owner on 2026-12-06) and the ADR-0014
amendment of the same date. Task ids are the plan's; T7 to T9 (near) follow the merge of this package's pull request.
Branch `claude/b04-librumble-l05`, from `main` `b291c3f`. Every mutant below ran on a scratch copy of the tree with its
own `CARGO_TARGET_DIR` (LESSONS L9, L10, L18), was built without debug information to save disk, and was killed by the
tests named; the copies and their targets were deleted afterwards.

## T0: the decisions recorded

Commit `2bce1f9`. ADR-0014 gained a dated amendment (B04-1 A, B04-2 A, B04-3 A, P-1, the mark, the 35 s conformance
outage, the 2026-11-06 confirmation superseded); `docs/FOLLOW-UPS.md` gained F-B04-1 and F-B04-2 (both *watch*).

## T1: the pin moves to librumble `ac75709`

Commit `a558c3d`. Root `Cargo.toml` rev `6132f2e` to `ac75709`, `cargo update -p mumble-client`. Lockfile effect: only
the three librumble git packages (`mumble-client`, `mumble-crypto`, `mumble-proto`); no crates.io package. `cargo deny
check` passes. Code unchanged: 625 passed, 39 ignored, no deprecation warning.

## T2: the keep-alive pongs reach the voice task

Commit `57e5182`. `VoiceCommand::TcpPong { remote_good }`, `Closed::is_keepalive`; `Actor::on_pong` hands over the
`good` count (absent: 0) of the pong of a keep-alive ping only; `keepalive_tick` asks for the UDP ping (`PingTick`)
before it queues the TCP ping. The voice task ignored the new command until T3. Tests in `actor::live`:
`a_keepalive_pong_hands_the_servers_count_to_the_voice_task`, `a_barrier_pong_is_not_handed_to_the_voice_task`,
`a_burst_of_barrier_pongs_does_not_crowd_out_a_play`. Mutants killed: no forwarding; forwarding every pong (barrier and
burst tests); default count 1; the count read from the timestamp. The order of the two sends cannot be observed (two
channels); a comment cites upstream and librumble.

## T3: the voice task over `TransportPolicy` and `ResyncRule`

Commit `b891d12`. `UdpState` holds `TransportPolicy`, `PingClock` and librumble's `ResyncRule`; `ping_tick`,
`tcp_pong`, `switched(TransportChange)`, the decode mapping (`Rejected` is a failure, `TooShort` nothing) and
`transport_of`. `PingPlan::tunnel` is not read. `voice/udp.rs` keeps `PingClock` and its 3 tests; the 10 rule tests go.
`MemoryPeer`'s link gained `fail_sends`. Docs: `UdpMode::Auto`, the README, the module docs of `voice` and
`voice::task`.

Rig of `udp_tests.rs`: `tick_at` follows each tick with a `TcpPong` whose count is read after the server collected the
tick's ping (the library's order); `tick_at_late` sends it before the server read the ping; the route is observed with
`probe_route` (one frame, tunnel or not); every rig counts the packets of the tunnel lane that are not plaintext audio
and `shutdown` asserts there are none, so a tunnelled ping fails every test that ends. Changed:
`no_fallback_within_20s`,
`falls_back_at_the_20s_pong_when_nothing_is_received` (link cut), `mid_connection_break_falls_back_and_recovers`
(not marked; `Udp` through the 30 s pong, `Tunnel` after the 35 s pong, back after the 55 s pong),
`a_transient_receive_error_...` (the 20 s pong), `a_single_receive_error_is_retried_at_once`,
`a_lossy_path_returns_once_four_echoes_arrived`, `a_stray_pong_is_not_a_round_trip`,
`known_broken_server_starts_on_tunnel_after_reconnect_and_recovers` (the 15 s pong). Added:
`stays_on_udp_while_both_directions_count`, `a_ping_that_cannot_be_sent_still_counts_as_attempted`,
`a_server_that_counts_nothing_falls_back_while_echoes_arrive`, `a_datagram_shorter_than_a_header_asks_for_no_resync`,
`a_fallback_sends_no_tunnelled_ping` (raw receive on, a fallback, five ticks on the tunnel, and a remembered-broken
start), and the `..._when_the_pong_comes_first` variants of the mid-connection break (fall at the 40 s pong, return at
the 60 s one) and of the remembered-broken start (return at the 20 s pong). `the_udp_send_path_allocates_nothing` also
feeds a `TcpPong` after each ping.

Mutants killed: `remote_good` as 0; the local count as `remote_good`; `on_udp_ping_sent` only on `Ok`, and never; any
`Decrypt` error as a failure; `TooShort` as a good datagram; a tunnelled ping at the fallback, from `plan.tunnel`, and
from `plan.tunnel` with raw receive only (only the raw test kills this one); the mark by route and the mark ignored;
the previous tick's counts; no replan at a switch; the routes swapped; the hint ignored at the start; `on_decrypted`
not called; an allocation in `tcp_pong`; `TcpPong` ignored; the RTT dropped.

## T4: the fallback through the actor

Commit `2d7b91a`. `udp_blocked_from_the_start_falls_back_through_the_actor` in `tests/voice_udp.rs`, under paused time.
The plan has the script installed at 19.98 s for 50 ms; the test installs it at 19.9 s for 200 ms, so that the 20 s ping
is held when the policy and the keep-alive start within 100 ms of the test's start, which paused time guarantees, and
plays at 19 s and 20.5 s. Mutants killed: no
forwarding by the actor; `TcpPong` ignored; a tunnelled ping at the fallback and from `plan.tunnel`; no scripted pause
(the fallback then comes at the 25 s pong, since a pong exactly 20 s after the start is not more than 20 s).

## T5: the conformance outages

Commit `c412bd2`. `udp_outage_beyond_the_grace_period_is_repaired` uses 35 s; `udp_outage_is_repaired` refuses an outage
from 15 s to 35 s; below 15 s it asserts voice stays on UDP, from 35 s that tunnelled voice is relayed. `cargo test -p
mumble-bot --test conformance --no-run` compiles. Not run: the Murmur suite (the reviewer's, once).

## Deviations from the plan

None changes behaviour, the public API or a decision. Each is a detail of how a task was done:

- **T2 carries a lint expectation for one commit.** `TcpPong::remote_good` is read only from T3 on; at T2 the field
  carried `#[cfg_attr(not(test), expect(dead_code, ...))]`, and the arm of the voice task ignored the command.
  `rustfmt` and clippy accepted it; T3 removed it.
- **T4's script window is 19.9 s plus 200 ms**, not 19.98 s plus 50 ms (see T4).
- **The tunnel collector counts instead of panicking.** The plan keeps the collector panicking on a packet that is not
  audio; a panic inside a spawned task is invisible to the test, so the collector counts such packets and `shutdown`
  asserts the count is zero. `a_fallback_sends_no_tunnelled_ping` also asserts it explicitly.
- **`PingClock::last` is gone**: nothing reads it without a tunnelled ping (the plan allowed this).
- **`falls_back_at_the_20s_pong_when_nothing_is_received` and `no_fallback_within_20s` cut the link**, so that the
  server counts nothing and the cause is both directions; `known_broken_is_not_persisted` and
  `bitrate_recomputed_on_transport_switch` keep the old call (the server counts the pings, the bot receives no echo: a
  fallback with cause "cannot receive", marked).
- **FOLLOW-UPS.md**: no row changed in T6; F-B04-1 and F-B04-2 were opened by T0.

## Gates

Each commit passed the `&&`-chained gate: `cargo fmt --check`, `cargo clippy -p mumble-bot --all-targets -- -D
warnings`, the same for `mumble-bot-fake`, `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`, `cargo test -p mumble-bot`
and `cargo test -p mumble-bot-fake`; `cargo deny check` after T1.

| Binary | Tests at the end |
| --- | --- |
| unit | 426 |
| `channel_commands` | 18 |
| `connect_loopback` | 4 |
| `identity_tls` | 2 |
| `lifecycle` | 60 |
| `text_and_blobs` | 27 |
| `transcripts` | 31 |
| `user_commands` | 32 |
| `voice` | 17 |
| `voice_udp` | 5 |
| doc tests (README) | 4 |
| `conformance` | 0 run, 39 ignored (Murmur, owner or reviewer only) |

`mumble-bot`: 626 passed, 39 ignored, 0 failed (625 at T1, 628 after T2, 625 after T3, 626 after T4 and T5).
`mumble-bot-fake`: 186 passed.

Not run: the Murmur conformance suite (plan section 5.4), the live check.

## Review fixes

Review: `docs/plans/WP-B04-librumble-l05-alignment.code-review.md` (`d0220c0`): 0 blockers, 0 must-fix, 1 should-fix,
5 nits. The owner chose S-1 option A (fix the test) and every nit.

- **S-1**: after the heal, `udp_outage_is_repaired` plays short bursts in the 35 s case until the relay's `up_voice`
  rises above its value at the heal, and asserts it (`bot_returns_to_udp`). The bound is six keep-alive ticks (30 s)
  counted from the moment the server answers UDP pings again, which the test already waits for (60 s at most). When the
  helper starts, the caller has already waited for echoes, so three of the four counts each way of librumble's return
  rule are made; the return needs about one more ping plus one tick of lag, about two ticks (10 s). The 30 s bound is
  deliberately loose, a ceiling for a Murmur run; the tight timings are checked by the fake-server tests of
  `voice::udp_tests`. The test compiles; it was not run against Murmur here.
- **n-1**: the doc of `probe_route` says a probe costs two nonces (the frame and its terminator).
- **n-2**: the pong-first break test asserts `failures == 0`, like its sibling.
- **n-3**: both. `a_lossy_path_returns_once_four_echoes_arrived` claims loss only; the new
  `an_echo_later_than_a_tick_still_counts_towards_the_return` answers each ping after the next tick's TCP pong (a round
  trip over a tick, no new infrastructure) and expects the return at the 25 s pong, where in-time echoes return at 15 s.
  Fail-before: on a scratch copy that leaves echoes with a round trip over 1 s out of the local count, that test alone
  fails.
- **n-4**: the lines of more than 120 columns named by the review are wrapped (`README.md`, `voice/mod.rs`, this log,
  ADR-0014).
- **n-5**: the voice task's `select!` documents that commands before datagrams are a second source of the one-tick lag;
  the ADR-0014 amendment and plan section 3.5 say the bounds' slack covers it.
- **Work log**: the T4 window holds only when the policy and the keep-alive start within 100 ms of the test's start;
  paused time guarantees it. The earlier wording ("whatever the offset") overstated it.

## Review fixes of the re-check

Re-check: the "Re-check of the fixes" section of `docs/plans/WP-B04-librumble-l05-alignment.code-review.md`: three
nits, documentation and comments only.

- **R-1**: the paragraphs of ADR-0014, the plan (section 3.5) and this log that exceeded 120 columns are rewrapped.
- **R-2**: the comment of `bot_returns_to_udp` and the S-1 entry above say that three of the four counts are made when
  the helper starts and the return needs about two ticks. The 30 s bound (`TICK * 6`) is kept, as a deliberately loose
  ceiling for a Murmur run; a tighter bound would need another Murmur run.
- **R-3**: README, ADR-0014 and the rustdoc of `UdpMode::Auto` count the 15 to 25 s from when the server decrypts the
  bot's datagrams again, and record that Murmur 1.5.939 took about 30 s after the heal in two runs.

Counts after the fixes: `mumble-bot` 627 passed, 39 ignored; `mumble-bot-fake` 186.

## Murmur conformance

Run by the reviewer (plan section 5.4) against Murmur 1.5.939, in a disposable local container; details in the
sections "Conformance run against Murmur" and "Re-check of the fixes" of the code review.

- At `47e846a`: the main suite passed (38), and the ban control passed alone on a fresh container.
- At `defd0d1`, after the review fixes: `udp_outage_is_repaired` passed for both outages (2/2). With the 35 s outage the
  bot fell back about 24.6 s after the break; the server answered UDP pings again 19.6 s after the heal, and the bot
  was back on UDP 10.6 s later, about 30 s after the heal.
