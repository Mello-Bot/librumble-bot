> Moved from the `near` repository (`docs/plans/WP-B01-librumble-bot.final-review.md` at `b6a213c`) on 2026-12-05: plans and decisions live in the repository they are about. Paths inside the text are the original ones in `near`; ADR numbers are kept as stable names.

# WP-B01 final review (review fixes, B13-B18, CR2)

**Status:** complete. **Verdict:** approve with fixes. Nothing blocks the pull request to `main`. Fix the two medium
findings, both reproduced, before near's Mumble work package depends on the crate. The minor items can go into the
same follow-up.

**Range:** `librumble-bot` `46539f3..f72955e` (branch `claude/tender-turing-yan0p4`), 39 commits:
- the fixes of the first review (`dd84a07..8cc563a`, `bb56b17`);
- B13 (client type, `repaired_decodes`, UTF-8);
- B14 (tunnel voice);
- B15 (UDP voice, fallback, resync);
- B16 (raw receive);
- CR2 (fake fixes, re-recorded transcripts, storm and outage tests);
- B17 (`live_check`, README, `CLAUDE.md`);
- B18 (integration log).

**Checked against:**
- plan rev. 6: §3.8 voice, §3.9 observability, §3.10 cancellation, §3.12 hygiene;
- ADR-0014 with both D25 amendments;
- the first code review (`WP-B01-librumble-bot.code-review.md`);
- `near/CLAUDE.md`, `LESSONS.md` (L1-L12), `librumble-bot/CLAUDE.md`, the `near-rust-conventions` skill;
- the work log `librumble-bot/docs/WP-B01.md`.

Paths below are relative to `librumble-bot/crates/` unless they start with a repository name.

## Commands run

All commands ran in `librumble-bot` at `f72955e` with `CARGO_BUILD_JOBS=2 AWS_LC_SYS_USE_SYSTEM=0`.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings` | clean |
| `cargo test -p mumble-bot` | 0 failed. 378 unit tests. Integration: 18 + 4 + 2 + 54 + 25 + 31 + 32 + 17 + 4. 4 doc tests (the README). `conformance`: 0 run, 39 ignored. |
| `cargo test -p mumble-bot-fake` | 186 passed |
| `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` | clean |

`Cargo.toml`, `Cargo.lock` and `deny.toml` do not change in the range, so `cargo deny` was not needed. No `--ignored`
Murmur test was run and no container was started.

Two reproductions ran on a scratch copy (`git archive HEAD`) with its own `CARGO_TARGET_DIR` (L10). The copy and its
target directory were deleted afterwards, and the real tree was never modified.
- **F-1:** a temporary unit test in `voice::udp_tests`, plus a test-only switch in the memory datagram path that returns
  one `HostUnreachable` from `recv`. It fails: `known_broken after 55 s of answered pings: true`.
  - A separate Python check (`python3 -I`, raw ICMP on loopback) confirms the kernel behaviour behind it. One ICMP type
    3 code 13 ("administratively prohibited") aimed at a connected UDP socket makes the next `recv` fail once with
    `EHOSTUNREACH`. The following `recv` returns the server's datagram normally.
- **F-2:** a temporary test in `tests/voice.rs` fails with
  `first playback after a cancelled play: Ok(Replaced), frames 11`.

## The fixes of the first review

| Finding | Commit(s) | Verdict |
| --- | --- | --- |
| M-1 parked blob read cached under the wrong hash | `dd84a07` | **Resolved.** `Parked` keeps the hash and the content is cached under it. The command is answered only while the field still holds that hash; otherwise it is routed again. The test reproduces the original scenario and also checks the miss → server path. |
| M-2 `Events` never `Closed` while a handle exists | `5480d6b` | **Resolved.** `Shared` keeps a `broadcast::WeakSender`, and `subscribe` on a stopped bot returns an already closed receiver. Tested with a handle held. |
| M-3 slot dated at reservation | `6916e3e` | **Resolved.** A `Slot` is pending (it counts but has no date) until `ConnectMark::connected`, which `dial` calls right after `TcpStream::connect`, on success and on failure. A slot that times out is dated when it is dropped. The dates stay sorted, and waiters with nothing dated are woken by `Notify`. ADR-0014 is amended. `the_budget_is_per_address_and_the_slot_is_dated_at_the_tcp_connect` and the storm test with slow connects cover it. |
| m-1 budget keyed by the host string | `6916e3e`, `bb56b17` | **Resolved.** Keyed by the canonical IP without the port, which matches `Meta::banCheck`. ADR amended. |
| M-4 user content in `Debug` and logs | `ce713ca` | **Resolved.** Hand-written `Debug` (lengths only) for every content-bearing type, in `redact.rs`. Re-audit of the log sites in this range: the remaining `?`/`%` fields are ids, hashes, counters, errors and the server's denial texts. The voice code logs no audio and no key material: `VoicePacket`'s `Debug` prints the length, and `VoiceSessionError` carries no keys. |
| M-5 transcripts without window boundaries | `6452e33`, `5212545`, `0ef3c76`, `baba900` | **Resolved.** The bot→server direction is tapped to find the barriers but is not rendered, and each barrier pong renders as `-- barrier`. All 29 transcripts were re-recorded on Murmur and are compared whole. The check would have caught `5285bac`: five tests fail on the fake's old default. The `ServerSync` gaps (`max_bandwidth`, welcome text) are closed too. |
| m-2 early messages bounded by count only | `4c6847a` | **Resolved.** Also bounded by `limits.inbound_bytes`. It can overshoot by at most one frame, which the frame limit bounds. |
| m-3 blob files not synced | `b4011da` | **Resolved**, apart from the stale temporary files (deferred, see below). The file is synced, then renamed, then the directory is synced (best effort), and an empty file counts as a miss. Everything runs on `tokio::fs`, so nothing blocks the runtime. |
| m-7 missing re-exports | `7a13c0b` | **Resolved**, with a reachability test. |
| m-8 queue capacities can panic | `43a6fbf` | **Resolved.** `MAX_QUEUE_CAPACITY` = 2^20, also applied to `voice_packet_queue`. |
| Nits (timeless comment, `/tmp` leftovers) | `c28363e`, `e70d5f7` | **Resolved.** The `TestDir` guard is `#[cfg(test)]`. |

## What was checked and holds

- **Transport policy (`voice/udp.rs`)** matches plan §3.8.1:
  - optimistic start unless `known_broken`;
  - `last_good_pong` starts at the connection, so the grace is 15 s;
  - the loss rule is strict `> 15 s` and is checked at each tick;
  - recovery needs 2 consecutive good pongs;
  - an unknown pong or a missed ping resets the run;
  - the 4 most recent pings are tracked;
  - timestamps are milliseconds since the connection and strictly increase;
  - `known_broken` is kept per bot, in memory only.
  - The pure-function tests and the voice-task tests under paused time pin every rule. The fail-before evidence for
    each rule is credible.
- **Resync (`ResyncRule`)** follows upstream's rule (5 s quiet and 5 s spacing). Only `VoiceSessionError::Decrypt`
  counts as a failure. librumble's `decode_packet_raw` returns `Decrypt` for short and unauthenticated datagrams and
  `UnrecognizedPacket` only after OCB2 authentication, so treating the other errors as good datagrams is correct.
- **Tunnel packets are never decrypted.** `decode_tunnel_packet_raw` leaves the crypt state alone.
  `tunnel_packets_from_others_are_not_decrypted` asserts the counters and the missing resync request, so it would fail
  if this broke.
- **Concurrency.**
  - The voice task is the single owner of `VoiceSession` and uses no lock.
  - Every `select!` arm is cancel-safe: `mpsc::recv`, `Notify::notified`, `sleep_until` and `UdpSocket::recv`.
  - The select is `biased`: command, stop, prime and tick come before the datagram and tunnel arms, so incoming voice
    cannot delay the pacing.
  - All channels are bounded:
    - the command and back channels (16);
    - the tunnel queue (`voice_packet_queue`);
    - the raw queue;
    - the voice lane.
  - No lock is held across an `.await`. The `watch::borrow` in `RawSink::deliver` is a lookup only, and the budget's
    critical sections are synchronous.
  - The `try_clone`d non-blocking std socket is sound:
    - `O_NONBLOCK` is set before the `dup`, and the flag is shared by the duplicate;
    - every `send` is a single non-blocking syscall, and `WouldBlock` drops the datagram;
    - tokio keeps the receive side.
    - The justification is correct: a fresh tokio registration has no write readiness until the driver turns.
- **Hot paths.**
  - The receive buffer is reused.
  - The tunnel packets come from one `BytesMut`, split and frozen per frame.
  - PCM frames circulate through an 8-buffer pool.
  - `RawSink` moves librumble's `opus_data` into `Bytes` without copying it.
  - The allocations left are librumble's `encode_audio_frame`, `encode_ping` and `decrypt`, the accepted residual
    m-10 of the plan.
- **Shutdown.**
  - `VoiceLink::close` makes the voice task queue its terminator.
  - The writer drains the voice lane before `Close`, which `close_writes_what_the_voice_lane_holds_first` tests.
  - The other teardowns end the playback with `Disconnected` through `EndGuard`.
- **Ping statistics.** The writer builds keep-alive and barrier pings from one `PingSource`. This deviates from the
  plan (the plan has the actor build them), and the deviation is justified: Murmur stores whatever a ping reports.
  `keepalive_and_barrier_pings_carry_the_crypt_and_rtt_statistics` checks both kinds of ping.
- **Raw receive.**
  - Only sessions in the published snapshot are delivered.
  - Unknown senders are not counted as drops.
  - A consumer that is gone costs nothing.
  - The queue is handed out once and lasts across reconnects.
  - The fail-before mutations are listed for each of these.
- **Secrets.**
  - `live_check` moves the password straight into `with_password`.
  - It never formats the configuration, and its failure messages hold only `Display` of errors, which carry no
    secrets.
  - `#![allow]` attributes carry reasons.
  - It has no `unwrap` or `expect`.
- **Fake fidelity.**
  - `async_effects` is on by default, as on Murmur.
  - `ServerSync.max_bandwidth` defaults to 558 000.
  - Both are backed by the re-recorded transcripts. The barrier markers show the second, actor-less `UserRemove` after
    the barrier, and the `-- barrier` lines are compared whole.
- **Commits.**
  - Conventional subjects, all authored as `Claude <noreply@anthropic.com>`.
  - The `test` commits touch only `tests/`, transcripts or `#[cfg(test)]` code (L5).
  - No `Cargo.lock` change.
  - The known clippy break `6452e33` → `5212545` is recorded in L12.
- **Privacy.**
  - Addresses are `example.org`, `127.0.0.1` and the documentation ranges `192.0.2.0/24` and `2001:db8::/32`.
  - The welcome text is the Docker image's public text.
  - The image names are public registries.
  - No home paths, private hosts or credentials appear in code, docs, transcripts or commit messages. The fake's
    `admin-secret` is a fixture of the in-process fake, older than this range.
- **README.** Checked claim by claim against the code. Correct:
  - 32 commands in flight;
  - burst 5 at 1/s;
  - 72 000 b/s default bandwidth;
  - 8 attempts per 130 s per IP;
  - the blob layout `<dir>/<server>/<hh>/<hash-hex>`;
  - the listed statistics;
  - the fake controls.
  - The snippets compile as doc tests, and the fake one runs. The exceptions are F-3 and n-1.

## Findings

No blockers and no majors. Severity order: medium, then minor, then nits.

### F-1 (medium): one transient UDP receive error stops UDP for the rest of the connection

`mumble-bot/src/voice/task.rs:433-447` (and the arm guard `:297`):

```rust
Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => { debug!(..); return; }
Err(error) => {
    warn!(%error, "the UDP socket failed; voice stays on its transport until the pongs stop");
    if let Some(udp) = self.udp.as_mut() { udp.receiving = false; }
    return;
}
```

`receiving` is never set back to `true`. On a connected UDP socket, Linux reports several kinds of ICMP error as a
one-shot `recv` error (`sk_err`, cleared once it is read). Only port-unreachable maps to `ConnectionRefused`. Some
others:
- `EHOSTUNREACH` for "host/administratively prohibited", i.e. a firewall `REJECT --reject-with icmp-host-prohibited` or
  `icmp-admin-prohibited` (firewalld's default reject);
- `EACCES` for ICMPv6 administratively prohibited;
- `EHOSTDOWN` and `ENETUNREACH` for the remaining fatal codes.

The socket keeps working after the error, as the Python check shows.

**Failure scenario.**
1. A bot has been on UDP for hours, and the firewall of the Murmur host is reloaded. During the reload one bot datagram
   is rejected with ICMP admin-prohibited.
2. The voice task's `recv` returns `HostUnreachable`, and `receiving` becomes `false`.
3. The UDP pongs are no longer read. 15-20 s later the policy falls back to the tunnel and sets `known_broken`.
4. The path is healthy, but nothing reads the pongs, so voice stays on the tunnel until the next reconnect. A bot's
   connection can last days.
5. D11's mid-connection recovery goal ("a recovered path is used again", plan §3.8.1) is lost, silently: one `warn`,
   then nothing.

Reproduced: one injected `HostUnreachable`, then 55 s of answered pings, and `known_broken` is still `true`. No test
covers this branch.

**Fix.**
- Treat every receive error as transient: log at `debug` and keep receiving.
- To guard against a hot loop on an error that persists (not seen on Linux for UDP, but cheap to rule out), stop only
  after N consecutive errors with no datagram in between (for example 8). Or wait a short fixed delay, about 1 s,
  before the next `recv` after an error.
- Add an error-injection hook to the memory `DatagramPath` (`#[cfg(test)]`) and a test along the lines of the
  reproduction: after a transient error the pongs are still read and the transport stays on, or returns to, UDP.

### F-2 (medium): a cancelled `Bot::play` ends the running playback with `Replaced` and plays nothing

`mumble-bot/src/voice/task.rs:506-535`. `play` ends the previous playback (`self.active.take()` →
`finish(.., Replaced, ..)`) before it tries `reply.send`. When the caller's future is already gone, the new playback
is discarded (`self.active = None`), but the previous one is already ended. The doc comment ("a dropped `play` future
plays nothing") and plan §3.10 ("dropped before … never sent; after ⇒ the command completes") both describe an
all-or-nothing effect. Here the effect is partial, and the remaining playback reports a successor that does not exist.

**Failure scenario.**
1. near's player starts the next track with `timeout(t, bot.play(..))`, or inside a `select!` against a user's skip or
   stop. The cancellation lands after the request has been queued, while the actor or voice queue is busy.
2. The current track stops at once.
3. Its `Playback::finished` reports `Replaced`, so near's state machine assumes another playback owns the voice.
4. Nothing plays, and nobody is told.

Reproduced: first playback running, a second `play` cancelled by a zero timeout. The first ends with `Replaced` after
11 frames.

**Fix.**
- Check `reply.is_closed()` first, before touching the running playback, and return without changing anything when the
  caller has gone. A caller that drops the future in the tiny window after that check still gets the documented
  behaviour.
- Better: build the new `Active` and send the reply first, and end the previous playback only when `send` succeeded.
- Add the reproduction as a test (a fake-server test like the one above, or on the voice-task rig).

### F-3 (minor): the documented fallback delay is "up to 15 s", the real one is up to 20 s

`README.md:193-194`, `mumble-bot/src/config.rs:103-105` (`UdpMode::Auto`), and plan §3.8.1 "Cost". The loss rule is
checked only at keep-alive ticks (5 s), so a path that breaks right after a good pong falls back at the first tick
more than 15 s later. That is 20 s in `udp_has_fifteen_seconds_of_grace_and_falls_back_at_the_first_tick_after` and in
`falls_back_after_15s_without_good_pong_at_start`. Up to 20 s of voice can be lost, not 15.

**Fix.** "voice falls back at the first keep-alive tick more than 15 s after the last good pong; up to 20 s of voice can
be lost". Alternatively, check the rule on a timer of its own at `last_good_pong + 15 s`.

### F-4 (minor): drops in the tunnel queue are counted although most would not have been delivered

`mumble-bot/src/voice/mod.rs:333-341`. When the actor→voice tunnel queue is full, the packet is counted in
`voice_packets_dropped` before anything checks whether it is audio of a known session. `RawSink::deliver` deliberately
does not count unknown senders, so the counter mixes two meanings. A consumer that tunes `voice_packet_queue` from this
counter can be misled while strangers or pings are tunnelled.

**Fix.** Either document that the counter includes undelivered packets of the internal tunnel queue, or count those
drops in a separate statistic. Cheaply parsing the packet in the actor is not worth it.

### F-5 (minor): a full voice command channel loses `Close`, a server `CryptSetup` or a ping tick

`mumble-bot/src/voice/mod.rs:323-354`. `notify` and `close` use `try_send` on a 16-slot channel.
- `Close` that finds the channel full is skipped, and the playback ends without a terminator (other clients show the
  bot talking until their own timeout).
- A dropped server `CryptSetup` (the answer to a resync) leaves UDP undecryptable until the next 5 s resync.

This needs 16 queued commands. The voice task drains them synchronously, so it happens only when the task is
starved; the impact is small.

**Fix.** Use `send().await` bounded by the drain timeout for `Close`. For `CryptSetup`, either keep `try_send` and log
at `warn` (as today), or let it overwrite a single-slot `watch`.

### F-6 (minor): the UDP socket drops the IPv6 scope id

`mumble-bot/src/voice/datagram.rs:35`. `SocketAddr::new(peer.ip().to_canonical(), peer.port())` rebuilds a V6 address
without `scope_id` and `flowinfo`. With a link-local server address (`fe80::…%eth0`), `connect` fails, and that
connection has no UDP (a `warn`, then the tunnel only).

**Fix.** Canonicalise only a V4-mapped address and keep the original `SocketAddrV6` otherwise.

### Nits

- **n-1:** `README.md:282-284` says the transcripts make "a divergence fail a test". That holds for the 29 recorded
  scenarios. The voice, UDP and raw-receive scenarios are `on_murmur_unrecorded!`, and the fake has no UDP path, so the
  fake's voice relay is pinned only by the fake-side tests. One sentence would make this clear.
- **n-2:** a shutdown can wait up to three times `shutdown_drain`: the in-flight drain, `VoiceLink::close` and
  `close_gracefully` (`actor/live.rs:468`, `:495-506`). Each wait is bounded, and the voice wait is normally instant.
  Document it on `Timeouts::shutdown_drain`, or share one deadline.
- **n-3:** `UdpPolicy::tick` resets `consecutive_good` when the previous ping is still unanswered at the next tick. On a
  path with an RTT above the 5 s ping interval, recovery therefore never happens. Such a path is useless for voice
  anyway; worth a sentence in the module docs.

## Deferred items

| Item | Agree to defer? | Note |
| --- | --- | --- |
| m-4 `join_channel` / `CurrentChannel` resolved in the handle | **Yes, with a condition** | Murmur reuses freed session ids, and Mello bots hold `Move`, so the stale-session path can move another user. The window is the time a request waits in the actor's queue across a reconnect, which is narrow. Do it before near's Mumble work package uses `join_channel` from its reconnect handling. Until then, near must not call it right after `Connected`. |
| m-5 dangling channel id on `UserState` | **Yes** | A conformant Murmur never sends it, and the fix needs a state-model decision plus a test rewrite. |
| m-6 unlimited lane starving the limited lane | **Yes, but record it in near's plan** | near's typical load (blob requests for avatars and comments while a sync runs) is exactly the pattern that delays texts and self moves. Bring the policy (reserved slot or alternation) and a fairness test to near's Mumble work package, or to a follow-up of B01 if near hits it. |
| m-9 fake reads ahead through unbounded channels | **Yes** | Test-only. The write back-pressure of the bot cannot be shown until it is fixed, which near's tests should know. |
| Stale `*.tmp-<pid>-<n>` blob files | **Yes** | The reason (another bot may be writing) is right. An age rule (for example, remove `*.tmp-*` older than 1 h when the store starts) is enough. The files are bounded by the number of crashes during a write. |

The unverified Murmur facts listed in the B18 entry are honestly reported: `HTMLFilter` between the limits, remembered
channels, whisper and shout contexts, and the first packet racing `UserJoined`. None of them is needed for the B01
gate.

## Recommendation

Merge WP-B01 to `main` once the owner accepts this verdict. Before near depends on the crate:
- fix F-1 and F-2, each with its reproduction as a fail-before test;
- correct the docs for F-3;
- take F-4 to F-6 and the nits in the same follow-up.

Of the deferred items, carry m-4 and m-6 into the plan of near's Mumble work package as preconditions.

## Re-review of the fixes (f72955e..0a1324a)

**Status:** complete. **Verdict:** approve. Every finding of this review is resolved, and each fix's test fails when
the fix is reverted (F-6 only when the revert is made inside `canonical`). The fixes introduce no regression in
concurrency, cancellation safety or shutdown, no blocking call, no unbounded wait and no panic path. Two new minor
findings and three nits remain, all in the F-1 receive back-off or in test coverage. None of them blocks.

**Range:** `librumble-bot` `f72955e..0a1324a` (9 commits: 7 `fix(bot)`, 2 `docs`), plus `near` `ea23eb2` (plan
§3.8.1 "Cost"). Paths are relative to `librumble-bot/crates/` unless they start with a repository name.

### Commands run

All commands ran in `librumble-bot` at `0a1324a` (clean tree) with `CARGO_BUILD_JOBS=2 AWS_LC_SYS_USE_SYSTEM=0`,
chained with `&&` (L12). Exit status 0.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings` | clean |
| `cargo test -p mumble-bot` | 0 failed. 387 unit tests (378 + 9). Integration: 18 + 4 + 2 + 54 + 25 + 31 + 32 + 17 + 4. 4 doc tests. `conformance`: 0 run, 39 ignored. |
| `cargo test -p mumble-bot-fake` | 186 passed |
| `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` | clean |

`Cargo.toml`, `Cargo.lock` and `deny.toml` do not change in the range. No `--ignored` test was run and no container
was started.

**Mutation checks.** They ran on a `git archive 0a1324a` copy with its own `CARGO_TARGET_DIR` (L10). The script used
`set -euo pipefail` and refused any path outside the scratch directory (L11). The copy and its target directory were
deleted afterwards.

| Mutant | Test run | Result |
| --- | --- | --- |
| F-1: an error stops receiving (back-off of one day) | `a_transient_receive_error_does_not_stop_udp_from_recovering` | **fails** (`udp_tests.rs:369`) |
| F-1: no back-off after an error | all `voice::` tests | passes (the back-off is untested, R-3) |
| F-2: previous playback ended before the reply | `a_play_whose_caller_is_gone_leaves_the_running_playback_alone` | **fails** (`udp_tests.rs:392`) |
| F-5: `CONTROL_RESERVE = 0` | `a_full_command_channel_still_takes_a_crypt_setup_and_close` | **fails** (`task.rs:1168`) |
| F-5: `Close` sent with `try_send` again | same test | passes (R-3) |
| F-4: every drop counted | `a_full_tunnel_queue_drops_and_counts` | **fails** (`receive_tests.rs:344`) |
| n-2: `close_gracefully` given a fresh deadline | whole `mumble-bot` suite | passes (R-3) |
| Sweep: age rule removed | `stale_temporary_files_are_removed_when_the_store_starts` | **fails** (fresh temp file removed) |
| Sweep: name rule removed | same test | **fails** (stored blob removed) |
| Sweep: call removed | same test | **fails** |
| F-6: old rebuild inside `canonical` | `canonical_keeps_the_scope_id_and_unmaps_ipv4` | **fails** |
| F-6: old rebuild in `bind`, `canonical` unchanged | same test | passes (the test pins the helper, not its call site; acceptable) |

### Verdict per finding

| Finding | Commit | Verdict |
| --- | --- | --- |
| F-1 | `5db656b` | **Resolved.** Every receive error is now treated as transient. `UdpState::retry_at` delays the next `recv` by 1 s. The pause is a `sleep_until` inside the datagram arm of the `biased` select, so only that arm waits. Commands, stop, prime, the pacing tick and the tunnel arm keep running. The arm is cancel-safe: the sleep is rebuilt from `retry_at` on every poll, and `UdpSocket::recv` is cancel-safe. A persistent error costs one `recv` and one `debug` line per second, which rate-limits the log. The test fails without the fix. The hook (`Link::fail_next_recv`) is in the `#[cfg(test)]` `memory` module. See R-1 and R-2. |
| F-2 | `f450482` | **Resolved.** `play` builds the `Playback`, sends the reply, and only after a successful send ends the previous playback with `Replaced` and installs the new `Active`. The steps run synchronously in one handler, with no `.await`, so there is no window where two playbacks run or where a running playback is ended for nothing. If the caller drops the future after the send, the handle is dropped and the playback runs to its end. Dropping a handle has always meant this, so the `Replaced` it reports is truthful. The test fails without the fix. |
| F-3 | `1b8d15a`, `near` `ea23eb2` | **Resolved.** The README, `UdpMode::Auto`, the `voice/udp.rs` module docs and plan §3.8.1 all say: first tick more than 15 s after the last good pong, up to 20 s with the default 5 s tick. |
| F-4 | `7f1e030` | **Resolved.** A drop counts only when `RawSink::would_count` holds. `peek_sender_session` is safe on untrusted input. The type byte is checked first. A varint reads at most 10 bytes, and the largest shift is 63, so it cannot overflow. Every skip uses `get(n..)`, which returns `None` past the end. Wire types 3, 4, 6 and 7 are refused. Each loop pass consumes at least one byte, so the walk always ends. Nothing allocates. Any input yields a count decision and never a panic. The prefix sweep in `peeking_refuses_what_is_not_audio_or_is_cut_short` covers truncation. A legacy-format tunnel packet cannot reach the check, because `start_with_path` refuses voice on non-protobuf servers (`VoiceUnavailable::LegacyServer`). A duplicated `sender_session` field is read first-wins rather than last-wins, which only affects a counter. The documentation of `voice_packets_dropped` says what is counted. |
| F-5 | `9fabb0f` | **Resolved.** The actor is the only producer on the command channel (the voice task only consumes), so the check `capacity() <= CONTROL_RESERVE` followed by `try_send` cannot race. Hot-path commands stop two slots early. `notify_control` (`CryptSetup`) may use the reserve. `Close` awaits a slot, bounded by the deadline. **No deadlock:** the voice task never awaits anything outside its `select!`. Every send it makes is a `try_send`: to the actor `task.rs:383`, `:476`; to the writer lane `:685`; on UDP `:421`, `:664`; on recycle `:602`. So it can never be blocked on the actor while the actor awaits it. If the voice task is starved, the actor's `send` gives up at the deadline. A play rejected at 14 queued commands gets `NotConnected`, the same answer a full channel gave before. The test fails without the reserve. See R-3. |
| F-6 | `9d61c8b` | **Resolved.** `canonical` rewrites only an IPv4-mapped V6 address and returns every other address unchanged, keeping `scope_id` and `flowinfo`. |
| n-1 | `1b8d15a` | **Resolved.** The README limits the transcript claim to the recorded scenarios and names the unrecorded ones. |
| n-2 | `86d34b7` | **Resolved.** One `deadline` is shared by `VoiceLink::close` (the awaited send and then the acknowledgement) and `close_gracefully`. A shutdown waits at most twice `shutdown_drain`, as `Timeouts::shutdown_drain` documents. If the voice close uses up the deadline, `close_gracefully` still queues `WriterJob::Close`. It then returns as soon as the inbound queue is empty: tokio's `Timeout` polls the inner future first, and the coop budget ends a flood. TLS `close_notify` may therefore be skipped when the voice task is stuck, an accepted consequence of the bound. See R-3. |
| n-3 | `1b8d15a` | **Resolved.** Documented in the policy module, on `UdpMode::Auto`, in the README and in the plan. |
| Stale `*.tmp-*` files | `b4697ef` | **Resolved.** The sweep runs once per `BlobStore` task (one per bot, `actor/mod.rs:166`), before the task serves its queue. It runs entirely on `tokio::fs`, so nothing blocks. It looks only at `<root>/<prefix>/<file>`, so it never recurses and never touches another server's directory. A file is removed only if its name contains `.tmp-` (stored blobs are bare hex) and it is a regular file whose `mtime` is more than 1 h in the past. A future `mtime` gives `duration_since` an `Err`, so the file is kept. `DirEntry::metadata` does not follow symlinks on Unix, so a symlinked `*.tmp-*` is skipped. A symlinked prefix directory would be listed, but only the operator can place one there. Every error is ignored (`continue`, or a `debug` line), and concurrent sweeps by bots of the same server at most race to a `NotFound`. Reads queued during the sweep wait for it, which is a one-time startup cost. All three rules (age, name, call) are pinned by the test. |

**Commits.** All subjects are Conventional, one change per commit. Every `fix` body records its fail-before evidence
(L8). The `docs` commits touch only documentation. No `test:` type is used for code changes (L5). Comments added in
the range are timeless. Addresses in the range are `example.org` and the documentation ranges only.

### New findings

#### R-1 (minor): `retry_at` is never cleared, so after the first receive error every loop pass registers a timer

`mumble-bot/src/voice/task.rs:116-118`, `:453`. `retry_at` is set on an error and never reset to `None`:

```rust
if let Some(until) = self.retry_at {
    sleep_until(until).await;
}
```

From the first error until the end of the connection, every call of `VoiceTask::wait` polls a fresh
`sleep_until(past)`. tokio 1.54 registers the entry on its first poll: it takes the timer wheel's shard lock, `insert`
reports `Elapsed`, and the entry fires. The entry is deregistered again on drop. Behaviour stays correct, because the
sleep completes at once.

**Cost.** The voice loop wakes at least 50 times per second per playback, plus once per received datagram. A single ICMP
message (one firewall reload) therefore adds one or two timer-lock round trips per wake, on the hot path of every
affected bot, for the rest of its connection, which can last days. This goes against the hot-path rule of
`librumble-bot/CLAUDE.md`.

**Fix.** Clear it once the pause is over. This stays cancel-safe: a cancellation during the sleep leaves `retry_at` set,
and a cancellation after the sleep finds it already cleared:

```rust
if let Some(until) = self.retry_at {
    sleep_until(until).await;
    self.retry_at = None;
}
```

#### R-2 (minor): the 1 s pause also follows a single port-unreachable, and lets the socket buffer fill

`mumble-bot/src/voice/task.rs:59-62`, `:444-456`. Before the fix, `ConnectionRefused` was read and receiving went on at
once. Every error now pauses the receive side for 1 s, including the first one. Meanwhile the kernel keeps queuing
the server's datagrams: relayed voice at 50 packets per second per speaker, plus pongs.

**Failure scenario.** A Murmur restart answers one datagram with port-unreachable while several users talk. The default
`rmem` (about 208 KiB, with a truesize of about 1 KiB per small datagram) holds roughly 200 datagrams. With five or more
speakers, part of that second of incoming voice is dropped by the kernel. Raw receive loses it, and a pong can be lost
with it, which costs one extra tick before recovery. The pause buys nothing on the first error: on Linux, a connected
UDP socket reports each ICMP message once and then works again, as the final review's Python check showed.

**Fix.** Back off only when errors repeat. Retry at once after an error that follows a datagram, and pause
(`RECV_ERROR_BACKOFF`, or a shorter 100 ms) only after a second consecutive error with no datagram in between. That
keeps the spin guard and loses nothing on a one-shot ICMP report. The R-1 fix composes with this: clear the pause
state on any `Ok`.

#### R-3 (nit): three properties of the fixes are not pinned by any test

The mutation table shows three mutants that survive the whole suite:
- **F-1 back-off:** removing it changes no test. If the hook could stay armed, a test with a persistent error under
  paused time could assert at most one `recv` per second.
- **F-5 awaited `Close`:** a `try_send` passes too, because `a_full_command_channel_still_takes_a_crypt_setup_and_close`
  leaves exactly one free slot for `Close`. Fill the reserve with two `CryptSetup`s first. Then show that `Close` is
  queued once a slot is freed before the deadline, and dropped after it.
- **n-2 shared deadline in `Actor`:** `close_waits_until_the_deadline_it_is_given_and_no_longer` tests
  `VoiceLink::close` in isolation. Giving `close_gracefully` a fresh deadline in `actor/live.rs:471` fails nothing. A
  lifecycle test with a stuck voice task and a writer that never ends could assert that `shutdown` returns within
  `2 × shutdown_drain`.

#### R-4 (nit): one README line is left unwrapped

`librumble-bot/README.md:197` is 143 characters long: the edit of `1b8d15a` left the rest of the paragraph unwrapped.
Several other README lines already exceed 120 characters, so this is cosmetic only.

### Recommendation

The fixes close the final review. WP-B01 can merge as the final review recommends. R-1 is a two-line fix. Take R-1 and
R-2 together in the next `librumble-bot` change, before near's Mumble work package runs bots for long periods, and fold
the R-3 tests into the same change. The deferred items (m-4 and m-6 as preconditions of near's Mumble work package,
then m-5 and m-9) are unchanged.
