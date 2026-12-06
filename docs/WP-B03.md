# WP-B03 work log

Plan: `docs/plans/WP-B03-librumble-l03-alignment.md` (revision 3, accepted by the owner on 2026-12-06) and the ADR-0014
amendment of the same date. Task ids are the plan's; T9 to T11 (near) follow the merge of this package's pull request.
Branch `claude/b03-librumble-l03`, from `main` `a299bd6`. Every mutant below ran on a scratch copy of the tree with its
own `CARGO_TARGET_DIR` (LESSONS L9, L10, L18) and was killed by the test named.

## T0: the decisions recorded

Commit `e9dd90a`. ADR-0014 gained a dated amendment (the owner's go of 2026-12-05 and the answers to B03-1 to B03-6, D23,
D13, the 30-year rule); `docs/FOLLOW-UPS.md` was created with F-B03-2 (open), F-B03-4 (upstream) and F-B03-7 (owner).

## T1: `pin-project-lite` off its yanked release

Commit `eb530df`. `cargo update -p pin-project-lite` (0.2.17 to 0.2.19). `cargo deny check` fails before
(`error[yanked]`) and passes after. The commit body says "mumble-bot-fake 18 passed"; the 18 is the `channel_commands`
binary of `mumble-bot`, and `mumble-bot-fake` has 186 tests.

## T2: the pin moves to librumble `6132f2e`

Commit `5cde38e`. `Cargo.toml` rev `d0e8e59` to `6132f2e`, `cargo update -p mumble-client`. Lockfile effect exactly as the
plan lists: `bytes` 1.12.1 to 1.12.2, `protox` and `protox-parse` to 0.10.0; removed `beef`, `lazy_static`, `logos`
(three crates), `rustc_version`, `semver`; no crate added. `cargo deny check` passes. Code unchanged: 605 passed, 39
ignored.

## T3: `dial` over `connect_address`

Commit `98f0e27`. `dial` takes the window and passes the budget hook to `connect_address`; `ConnectError::from_link`
maps the library error and the library's error is logged with its stage at debug level (B03-3 B). `ConnectMark` gained
a `#[cfg(test)] connected_at`. Tests: `link_errors_map_to_the_bot_errors`, `dial_marks_the_slot_when_tcp_completes`,
`dial_does_not_mark_when_the_tcp_connect_never_completes` (Linux, a listen queue of 0 holding one connection).
Mutants killed: hook not passed; slot marked before `connect_address`; `Tcp` and `Tls` arms swapped;
`InvalidServerName` in the fallback arm.

## T4: `establish_with` over `Connection::establish`

Commit `f718aa5`. `Timeouts::to_link` (crate-private), `ConnectError::from_establish`; the bot's `handshake_bound` and
its default-pings constant are gone; the bot's own deadline, taken before the call, bounds the `ServerConfig` wait.
Tests: `link_timeouts_follow_the_bot_settings` (takes over the formula assertions of the removed
`handshake_bound_is_ping_interval_times_in_flight_plus_one`), `establish_errors_map_to_the_bot_errors`,
`a_server_without_server_config_is_accepted_at_the_bound` sharpened (handshake held 10 s, returns exactly 25 s after the
call). Mutants killed: `to_link` dropping `ping_interval`, swapping `connect` and `ping_interval`, setting a deadline;
the inner error mapped through the outer `Display`; `Rejected` mapped to `Handshake`; a `ServerConfig` wait with a fresh
bound (returns at 35 s).

## T5: the keep-alive over `KeepAlive`

Commit `7b1cb75`. `Live` holds a `KeepAlive`; `Live::keepalive_tick` matches `Tick` exhaustively. Tests in
`tests/lifecycle.rs`: `missed_keepalive_ticks_are_delayed`, `a_disabled_liveness_check_never_disconnects`,
`a_custom_in_flight_limit_ends_the_connection_at_its_tick`. Mutants killed: `KeepAlive` built from default timeouts
(both settings tests); the pong not resetting the count (`any_pong_resets_in_flight_count`); librumble's
`MissedTickBehavior` changed to `Skip` and to `Burst` (`missed_keepalive_ticks_are_delayed`).

## T5b: the voice hot path over WP-L04's functions

Commit `4aa2e08`. `VoiceTask::datagram_out` (reused `BytesMut`), `encode_audio_frame_into`, `encode_ping_into`,
`decode_packet_raw_ref`, `decode_tunnel_packet_raw_ref`, `RawSink::deliver_ref` over `deliver_audio` (copy after the
sender check); `RawSink::deliver` is `#[cfg(test)]`. `src/test_alloc.rs` is the counting allocator
(`#![expect(unsafe_code, reason = ..)]`, a `// SAFETY:` comment on every block, the pattern of librumble's
`tests/alloc_free_voice.rs`). Tests in `voice::task`: `the_udp_send_path_allocates_nothing`,
`the_udp_receive_path_allocates_nothing`, `raw_receive_from_an_unknown_sender_allocates_nothing`,
`a_delivered_raw_packet_costs_its_own_buffer_only`, `tunnel_receive_allocates_only_for_a_delivered_packet`. Mutants
killed: owned `encode_ping`; owned `encode_audio_frame`; an extra copy of the datagram before decoding; the payload
copied before the sender check; owned `decode_tunnel_packet_raw` with the owned `deliver`.

## T6: durations beyond the clock

Commit `f0f207f`. `src/clock.rs` (`MAX_WAIT`, `deadline`), used at the five sites. Fail-before: the five integration
tests panic with "overflow when adding duration to instant" on the tree without the fix. Tests:
`the_longest_wait_saturates`, `a_budget_window_beyond_the_clock_does_not_panic`,
`a_handshake_bound_beyond_the_clock_does_not_panic`, `a_ping_interval_beyond_the_clock_means_no_keepalive`,
`a_shutdown_drain_beyond_the_clock_does_not_panic`, `a_reconnect_delay_beyond_the_clock_does_not_panic`. Mutants killed:
`deadline` without the limit; a ceiling of 31 years (killed only after the test pinned the value in seconds); each of
the five sites reverted to `+`, the two shutdown sites one at a time.

## T7: wording and runtime requirement

Commit `f411c22`. The module doc of `budget`, `ConnectMark::connected` and the README say that Murmur counts a moment
after the mark; ADR-0014 has a dated amendment below the D25 one; `Bot::spawn`, `Bot::connect` and the crate doc state
the runtime requirement. Gate: rustdoc and the README doc tests.

## Deviations from the plan

None changes behaviour, the public API or a decision. Each is a detail of how a task was done:

- **Allocation tests count after a warm-up.** The two tests that count delivered packets warm the queue up past two
  32-slot blocks first. Tokio's bounded mpsc allocates a block when it first crosses a block boundary and recycles it
  afterwards: without the warm-up the count is one more than the number of packets (51 for 50, 101 for 100). The
  assertion stays "exactly one allocation per delivered packet" in steady state.
- **The receive allocation tests do not use the socket's receive.** They write the encrypted datagram into the task's
  receive buffer and call `datagram`, as the task does after `recv`; the send tests use a real loopback UDP socket.
  The receive path measured is the same, minus a system call.
- **`MAX_WAIT` is written `Duration::from_hours(24 * 365 * 30)`**, because clippy's `duration_suboptimal_units` refuses
  the plan's `from_secs(86_400 * 365 * 30)`. The value is the same and a test pins it (946 080 000 s).
- **Skip and Burst mutants of T5 ran against a patched copy of librumble.** The bot no longer owns the interval, so the
  mutant changes `MissedTickBehavior` in a scratch copy of librumble's `ping.rs`, reached through a scratch-only
  `[patch]` (never committed).
- **The `connected_at` test hook (T3) and the visibility of `state_with`, `relayed`, `KNOWN` and `STRANGER` in
  `voice::receive_tests` (T5b) widened for tests only** (`#[cfg(test)]` and `pub(super)` of a test module).
- **T1's commit body names the wrong crate for "18 passed"** (see T1); it was already pushed.

## Gates

Each commit passed the `&&`-chained gate: `cargo fmt --check`, `cargo clippy -p mumble-bot --all-targets -- -D warnings`,
the same for `mumble-bot-fake`, `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`, `cargo test -p mumble-bot` and
`cargo test -p mumble-bot-fake`; `cargo deny check` after T1 and T2.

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
| `voice_udp` | 4 |
| doc tests (README) | 4 |
| `conformance` | 0 run, 39 ignored (Murmur, owner or reviewer only) |

`mumble-bot`: 625 passed, 39 ignored, 0 failed (605 on `main`; 623 before the code review fixes). `mumble-bot-fake`: 186 passed.

Not run: the Murmur conformance suite (plan section 5.4), the live check, and librumble's `l03_check` example.

## Code review fixes

Review: `docs/plans/WP-B03-librumble-l03-alignment.code-review.md` (`7819cfe`): 0 blockers, 0 majors, 3 minors, 4 nits.

- **m-1** (commit `41f64e7`): `ConnectionBudget::new` stores `window.min(clock::MAX_WAIT)`, so the pruning and the wake-up
  instant use one window; before, a window of 30 years or more spun once the limited deadline had passed. Test
  `a_window_of_thirty_years_or_more_ends_after_thirty_years` (a real-time watchdog around a paused-clock runtime).
  Fail-before on the tree without the fix: "the budget spun instead of waiting" after the 10 s watchdog.
- **m-2** (commit `16a0c4d`): `RawSink::deliver_audio` takes a permit with `try_reserve` before it copies the payload, so
  a packet that meets a full or closed queue costs no allocation, as the module doc says; counters and `Delivery` values
  are unchanged. Test `raw_packets_dropped_on_a_full_queue_allocate_nothing`. Fail-before: 50 allocations where 0 are
  expected.
- **m-3, n-1, n-2, n-3** (commit `396ac89`): the 30-year rule is a sentence on `Timeouts`, `ReconnectPolicy`,
  `ConnectionBudget::new` (that sentence landed with the m-1 commit, whose code it describes) and the `retry_at` of
  `ConnectionStatus::Waiting`; long lines wrapped in `connect.rs`, `README.md` and `CLAUDE.md`; "Any place" in `clock.rs`;
  `wrapping_add` in `test_alloc.rs`. n-4 needed nothing.

The commit bodies of the two fixes state 626 and 627 passed; the counts are 625 after both (and 624 after the first).
