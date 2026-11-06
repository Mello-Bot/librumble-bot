# WP-B01 work log

Plan: `docs/plans/WP-B01-librumble-bot.md` in the `near` repository (revision 5, ADR-0014). Task ids are the plan's.

## B1: workspace scaffold

- Workspace with crates `mumble-bot` and `mumble-bot-fake`, edition 2024, `rust-version` 1.97, resolver 3, versions
  `0.0.0`, licence `MIT OR Apache-2.0`.
- `mumble-client` is pinned to librumble `d0e8e59` (WP-L02 merged), `default-features = false`, feature `rustls`.
- Lints are near's set plus `missing_docs`; `clippy.toml`, `rustfmt.toml` and `deny.toml` follow near's.
- Every module file of the plan exists with a `//!` header; `ids.rs` is implemented in full.
- `error.rs` starts as a header only: each task that adds an error enum adds its re-export there.

## B2: secret, identity, configuration

- `secret.rs`: `Secret` over `Zeroizing<String>`, redacted `Debug`, no `Display`.
- `identity.rs`: `Identity::from_pem` (PKCS#1, PKCS#8 or SEC1 key and certificates in either order) and `from_der`,
  `IdentityError`; messages never quote the input, and the inner PEM error is kept for `Debug` only.
- `config.rs`: `BotConfig` and its sub-configurations with the defaults of the plan, `BotConfig::validate`,
  `ConfigError`. Validation refuses the user name `SuperUser` (any case, trimmed): Murmur does not relay its voice
  (WP-L02 real-Murmur check). `ConfigError` also has `InvalidPort`, `EmptyUsername` and `SuperUserUsername`.
- `BotConfig` has no `connection_budget` field yet: `ConnectionBudget` (`budget.rs`) belongs to B4.
- Fixtures: `crates/mumble-bot/tests/fixtures/identity_pkcs1.pem` (see `tests/fixtures/README.md`).
- `tests/identity_tls.rs`: a rustls server that requires a client certificate sees the identity's certificate.

## B3: state model and apply rules

- `state/mod.rs`: `ServerState` (snapshot: `seq`, `connection`, `own_user`, `user`, `users`, `channel`, `channels`,
  `users_in`, `children`), `User`, `Channel`, `BlobField` (with `as_str`/`as_bytes`/`hash`), `ConnectionInfo`,
  `ServerVersion` (read from the server's `Version` message; the plan names the type without defining it).
  Maps are keyed by `SessionId` / `ChannelId`. `ServerTextLimits` and `LimitExceeded` are re-exported from librumble.
- `state/apply.rs` (crate-private, re-exported inside `state`): `StateMut` with `apply`, `from_handshake` (channels,
  then users, no changes reported), `snapshot(seq)`, `clear`, `take_kicked`; `Change` (the crate-private change list),
  `StateError` (`TooManyUsers`, `TooManyChannels`; crate-private, so it has no re-export in `error.rs`; the actor maps
  it to `DisconnectReason::Protocol`), `Kicked`, `StateLimits`.
- `event.rs`: `UserField`, `UserChanges`, `ChannelField`, `ChannelChanges` (bit sets with `contains`, `is_empty`,
  `iter`), `IncomingText`. The `Event` enum is B8's.
- Choices where the plan was silent:
  - a blob reply is reported as `Change::BlobReply { hash, content }` (no event) because the `BlobCache` is B12's; the
    actor stores it;
  - blob content length is counted in UTF-16 units for comments and descriptions and in bytes for textures, as Murmur
    decides inline versus hash;
  - a channel created under an unknown (or its own) parent is attached to the root when the root is known, so that no
    created channel points at nothing; a parent change to an unknown channel, below the channel itself or its
    descendants, or of the root, is refused with a warning while the other fields are still merged; walks stop after
    1024 steps and refuse;
  - `ChannelRemove` of channel 0 is ignored; otherwise orphans are reparented, users moved and links to the removed id
    dropped, each as a `ChannelUpdated`/`UserUpdated` before the `ChannelRemoved`, so that events match the snapshot;
  - an empty `links` list on a `ChannelState` means "not sent" (the protocol cannot tell the two apart).
- The module carries `#![allow(dead_code, unused_imports, reason = ...)]` until the actor (B8) uses it; remove it then.
- Tests: 36 in `state::apply::tests` (the plan's State list plus attribution, caps at the limit, link deltas,
  ordering of removal changes, snapshot sharing). `cargo test -p mumble-bot`: whole crate green.

## B4: pure helpers and the connection budget

- `ratelimit.rs`: `BucketBound` (§2.4.1) with `new`, `available`, `next_available`, `begin_group`, `on_pong`; the proof
  is in the module docs. `Lanes` is not part of B4 (B10).
- `limiter_never_overflows_murmur_bucket`: a test-only copy of Murmur's `LeakyBucket` (milliseconds,
  `ServerUser.cpp:166-228`) is fed by arrival times (send time plus a random one-way delay, TCP order kept) and pongs
  (arrival plus a random return delay). 4 parameter pairs (1,5), (1,1), (2,10), (4,15) x 3 demand patterns
  (saturating, bursts of 1-30 at random intervals, spacing of 999/1000/1001 ms) x 1 000 seeds x 300 messages, with
  five network profiles (jitter 0/5/40 ms, spikes of 400 ms on 20 % and 30 % of packets, jitter 200 ms), a
  deterministic xorshift generator, an event-driven clock (takes about 1.3 s). Zero drops are asserted. Fail-before
  (mutations of `BucketBound`, each run against this test): anchoring on send time with no group wait gave 67 drops
  (rate 1, burst 5, seed 1); rounding the drain up gave 19 drops (seed 0); halving the drain failed the throughput
  floor (0.49 msg/s).
- Deviation from the plan's wording of the throughput check ("at least 0.8 x rate at RTT <= 100 ms"): the anchor is
  the pong, so the saturated period is `1/rate + RTT`, and for rate 4 at an RTT of 70 ms that is 3.1 msg/s, below
  0.8 x 4. The test asserts 0.8 x rate when `rate x RTT <= 0.25` and 0.8 x `rate / (1 + rate x RTT)` otherwise (on
  the runs without spikes and with at most 5 ms of jitter). The limiter itself follows §2.4.1 unchanged.
- `budget.rs`: `ConnectionBudget` (`new`, `process_default` over a `OnceLock`, `unlimited`, async `reserve`), tokio
  `Instant` so paused-time tests work; a sliding window per lower-cased host; `max_attempts` 0 is read as 1; a
  cancelled `reserve` records nothing. `BotConfig::connection_budget` (default `process_default()`),
  `with_connection_budget` and the `Debug` line were added to `config.rs` for this.
- `backoff.rs`: `Backoff` (`next_delay`, `max_delay` for configuration rejects without advancing the sequence,
  `connection_ended(uptime)` resetting at `reset_after`, `reset`), equal jitter in `[d/2, d]` from a per-bot
  `RandomState` hasher.
- `stats.rs`: public `BotStats`, `OutcomeCounts` (applied / denied / no_effect / failed; the plan's "by kind" is kept
  independent of `CommandKind`, which is B5's), `RttSummary`; crate-private `StatsAtomics` (relaxed atomics, `f32` as
  bits, `fetch_max` high-water mark) and `Welford` (population variance, as Mumble's `Ping` message reports).
  `repaired_decodes` is added by B13.
- `voice/bitrate.rs`: `opus_bitrate`, `plan_bitrate` (fails with `BandwidthTooLow { available, needed }` below
  overhead + 8 kb/s: 22 800 b/s on UDP, 27 600 b/s tunnelled at 20 ms), `overhead`, `needed_bandwidth`,
  `VoiceTransport`; ceiling from librumble's `MAX_OPUS_PAYLOAD` (384 kb/s at 20 ms). `voice/gain.rs`: public `Gain`
  (`new`, `UNITY`, `SILENT`, `get`) and the saturating `apply` with `audioop.mul` semantics; `voice/mod.rs` gained
  `pub use gain::Gain;` (the only edit outside B4's file list, needed so `Gain` is reachable). `voice/pacer.rs`:
  `Pacer` (absolute 20 ms deadlines, resync after more than 100 ms of lateness reporting the missed ticks) and
  `FrameCounter` (steps of two, advances over missed ticks, saturating).
- The private modules carry `#![allow(dead_code, reason = ...)]` until the actor and voice task use them.
- Tests: ratelimit 11, budget 9, backoff 9, stats 7, bitrate 8, gain 6, pacer 9 plus one config test.
  `cargo test -p mumble-bot`: whole crate green (136 unit, 2 integration).

## B5: command types, matchers and correlation

- `command.rs`: public `Outcome<T>` (`applied`, `is_applied`, `map`), `NoEffectReason`, `NotApplied`, `CommandResult`,
  `TextOutcome`, `Denial` (with `Display`), `DenialKind`, `TextTarget`, `InvalidArgument` (`EmptyText`), `CommandError`;
  crate-private `CommandKind` (one variant per row of plan 3.4.3; kick and ban are one variant with a `ban` flag),
  `Recipient` (a `TextTarget` with `CurrentChannel` resolved by `TextTarget::resolve`), `Wire` (the message a command
  sends, with `check_limits`), `Payload`, `Answer` (`Outcome` or `Text`), `Reply` (a oneshot of
  `Result<Answer, CommandError>`; the `Bot` methods type it) and `Matcher`.
  `CommandKind` also offers `validate`, `check_present` (`UserNotPresent`/`ChannelNotPresent`, D9), `is_limited(own)`
  and `wire(own)`. `error.rs` re-exports `CommandError`, `InvalidArgument` and `NotApplied`.
- Choices where the plan was silent or differs:
  - `DenialKind` uses `SessionId` for `subject` and the `MissingCertificate` session (the plan's rev. 6 text still
    says `u32`; D9 names plain `SessionId`). A denial without `channel_id` reports `ChannelId(0)`, a missing type is
    `Text`, an unknown type is `Unknown(raw)`.
  - `Matcher::new(kind, own)` stores the bot's own session, so `observe(message, changes)` has no `own` argument.
    Matchers read the raw message for attribution (actor, session, fields) and the state's `Change`s only for the
    echoed entity and to tell a blob reply (`Change::BlobReply`) from a description echo.
  - A matched window whose entity is gone after the barrier falls back to the echo; with neither it is
    `NoEffect(TargetGone)`.
  - Blob commands match an actor-less `UserState`/`ChannelState` that carries the field (plan table); the payload is
    the message's content (`Payload::Text`/`Bytes`).
- `correlate.rs`: `PingFifo` (`push`, `mark_written`, `mark_rejected`, `observe`, `on_pong`, `teardown`), `InFlight`
  (keepalive or command; the ping timestamp is the id the writer reports `Written`/`Rejected` with), `Closed::finish`
  (answers from the state as of the pong, or `Rejected`), `PongResult` (`Closed`, `Lost`, `Unknown`), `finalize`,
  `finalize_teardown`, `diagnose`.
  - `observe` returns a denial that no command owns (front is a keepalive or the FIFO is empty) for
    `Event::UnattributedDenial`.
  - On a pong for a later entry, the skipped entries fail with `CorrelationLost` and the matching entry stays; the
    actor tears the connection down (`DisconnectReason::CorrelationLost`) and `teardown` answers the rest.
  - `teardown` finalises the front window when it holds a denial or an echo, answers a writer-refused command with
    `Rejected`, and fails the others with `ConnectionLost { written }`. A text without a denial is never answered
    `NotRefused` at teardown.
- Both modules carry `#![allow(dead_code, unused_imports, reason = ...)]` until the actor (B8/B10) uses them.
- Tests: 44 in `correlate::tests` (the plan's correlation list on synthetic windows, plus teardown, rejected, create
  and blob cases) and 12 in `command::tests` (denial mapping, helpers, lanes, presence, wire messages, limits).
  `cargo test -p mumble-bot`: whole crate green (192 unit, 2 integration).
- Fail-before (mutations run against `correlate::tests`): dropping the actor check of the move matcher failed
  `w4_actorless_move_of_self_is_not_an_echo`, `echo_with_another_actor_is_not_ours` and
  `w10_noop_detected_after_barrier_not_before`; letting an echo win over a denial failed
  `denial_and_echo_reports_denied` and `concurrent_create_with_same_name_reports_denied`.
