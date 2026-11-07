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

## B6: fake server I (world, connections, handshake, scripts, transcripts)

- `wire.rs` (not in the plan's file list, added because three modules need it): framing helpers on librumble's public
  codecs only (`tcp::write_frame`, `message::write_message`/`read_message`); the `async fn`s run over a `Vec`/slice and
  complete without suspending, so they are polled once with `Waker::noop()` and the helpers stay synchronous. The fake
  needs no `prost` dependency (the codecs are generic over the message type; `mumble_proto` does not re-export it).
- `world.rs`: `FakeServer` (cloneable handle over one `Mutex<State>`, never held across an await), `FakeServerBuilder`
  (version, release, welcome text, `max_bandwidth`, `max_users`, text limits, server password, `ServerSync`
  permission bits, autoban parameters, `stream_capacity`, `channel(id, parent, name)`, `user(session, name, channel)`),
  `ConnId`, `NotConnected`, `Received` (frame plus decoded message; `Debug` omits the payload), `ClientHello`
  (release, `version_v2`, username, `client_type`, opus, token count; no password), `UserInfo`.
  Controls: `push`, `push_raw`, `push_bytes`, `stall_pings`/`resume_pings`, `drop_connection`, `reject_next`,
  `hang_next`, `script`, `script_next`, `mark`; queries: `connections`, `is_closed`, `session_of`, `hello`, `users`,
  `received`, `received_messages`, `transcript`. `connect()`/`connect_from(address)` return the id and the client end
  of a `tokio::io::duplex` (plain stream, no TLS; it replaces the stream a TLS connector returns).
- Autoban follows `Meta::banCheck` (`Meta.cpp:998-1021`) and `successfulConnectionFrom` (`:987-997`): an attempt
  from a host that is not banned is recorded, the attempt after `autoban_attempts` inside the timeframe bans the host;
  a banned host gets a stream that ends at once and does not add attempts; tokio `Instant`, so paused time works.
- `conn.rs`: one task per connection plus a reader task that calls `tcp::read_frame` (not cancel-safe, so it never
  races) and hands frames over a channel. The task takes one frame at a time and finishes everything for it before
  the next. `select!` is biased: controls, then the script's sleep, then frames; while a script sleeps, frames stay
  unread. A framing error (an oversized header included) or end of stream closes the connection. A frame that does not
  decode is recorded with `message: None` and ignored, as Murmur ignores a failed `ParseFromArray`.
  The model of a live connection is the `dispatch` method: `Ping` echo (`Messages.cpp:2127-2156`: timestamp back,
  the server's four counters, which are zero) and nothing else. **B9 adds its semantics in `Conn::dispatch`** (the
  one place outside its own files it has to touch); B11 does the same for tunnel relay.
- `handshake.rs`: server `Version` first; `Version`/`Authenticate` from the client; checks in Murmur's order
  (invalid name, server password, name in use from another address, server full); a name reused from the same
  address kicks the ghost (`UserRemove` with the reason of `Messages.cpp:350`, then close); burst `CryptSetup`
  (fixed valid bytes), `CodecVersion`, channels breadth first, own `UserState` (broadcast to the others first),
  the other users, `ServerSync`, `ServerConfig`. Pre-authentication frames other than `Version`/`Authenticate` are
  dropped. `ServerConfig` comes after `ServerSync`, so a `Connection` delivers it as its first event.
  A closing connection broadcasts an actor-less `UserRemove`. `SuperUser`, registered ids and certificates are not
  modelled (B9 with the permission oracle); the minimal `ChannelRecord`/`UserRecord` of `world.rs` are what B9's
  `model.rs` replaces.
- `script.rs`: `Script` (`send`, `sleep`, `reply_to(kind, closure)`, `await_frame(kind)`, `close`) and `Out`
  (`Message`, `Raw`, `Bytes`). While a script runs, it owns the connection: other frames are recorded and dropped
  and the model, pings included, is silent; after the last step the model resumes. `script_next` arms the next
  handshake.
- `transcript.rs`: `Transcript` of `Entry` (window marker, frame, raw bytes), `Names` (session/channel ids to
  scenario-local names), `render_message`/`render_frame` (type and the fields the matchers read; ping timestamps,
  key material and versions are left out so a run reproduces), `since_window`, `messages`.
- Dev-dependency added to the fake: `tokio` with `test-util` (same crate and feature as D17 lists for `mumble-bot`;
  no new package, `Cargo.lock` unchanged).
- Tests: `wire` 4, `transcript` 6, `selftest.rs` 31 (raw `mumble_client::Connection`s and raw streams under paused
  time): burst order and content, text limits reaching the client, hello recording (bot type, trimmed name, no
  password in `Debug`), every reject kind, `reject_next`, `hang_next` plus a late pushed `ServerSync`, messages before
  `Authenticate` dropped, ping echo, pong after the script's output, sleeping connection not reading ahead, wire-order
  recording with undecodable and tunnel frames, `stall_pings`, `push`/`push_raw` (invalid UTF-8 repaired by
  librumble)/`push_bytes` (half frame), `NotConnected`, shared users and join/leave broadcast, ghost kick, autoban
  (11th banned, 300 s expiry, other host unaffected, window expiry, tuning, off, successful connections not counted),
  five script scenarios, oversized client header, client close, window markers. `cargo test -p mumble-bot-fake`: 41
  tests green (repeated five times, no flake).
- Fail-before (mutations on a scratch copy, each run against the self-tests): autoban threshold `>=` instead of `>`
  failed 2 tests; the ping echo ignoring the stall flag failed `stalled_pings_get_no_answer_until_resumed`; echoing
  timestamp 0 failed 5; no broadcast of a joining user, a silent departure and no ghost kick each failed their
  test; `ServerSync` before the user states failed the burst-order test; the model answering during a script
  failed 4; reading frames while a script sleeps failed `a_sleeping_connection_does_not_read_ahead`.
- Not done here (other tasks): `before_frame`, `async_effects`, read-only flag, permission policy, server
  limiter, user/channel/text/blob semantics, tunnel relay (B9, B11).

## B7: connector, establishment, reader, writer and inbound channel

- `io/inbound.rs`: crate-private `Inbound` (`Message` with its byte-budget permit, `Written { id }`, `Rejected { id,
  error }`, `ReaderEnded`, `WriterEnded`), `ByteBudget` (a semaphore of `inbound_bytes` permits; a message takes
  its encoded size, a message above the budget takes all of it) and `weight` (the encoded size, taken through
  `OutgoingMessage`, which every protocol message implements, so `prost` is not a dependency). The report id is the
  barrier ping's timestamp, as B5's `PingFifo` expects.
- `io/reader.rs`: `run_reader` (decode, wait for permits, queue; the last item is `ReaderEnded`, also returned),
  `ReaderEnd` (`Closed`, `Io`, `Protocol`, `Detached`), `adaptive_frame_limit` (§3.12: `max(floor, 3 × length +
  64 KiB)` capped at the protocol maximum, `None` gives the maximum). After each `ServerConfig` the reader re-derives
  the limit from the tracked limits and calls `set_frame_limit`.
- `io/writer.rs`: `run_writer`, `WriterJob` (`Command { message: Box<Wire>, barrier }`, `Ping`, `Close`), `VoiceJob`
  (`Tunnel(Vec<u8>)`, plaintext packets), `WriterEnd`. A command is sent, reported, then followed by its barrier, also
  when librumble refuses it. The control lane wins (`biased`) over the voice lane; a refused tunnel payload is dropped.
  The end is queued as `WriterEnded` after everything else, so the actor sees reports and messages before the end
  (m-4: an echo that precedes a close is processed first).
- `connect.rs`: public `AsyncStream`, `BoxStream`, `Transport`, `Connector`, `TcpTlsConnector` (`new(identity,
  timeout)`, `from_config`), `ConnectError`, and `RejectKind` (the plan names the type but not its definition: one
  variant per proto reject type plus `Unknown(i32)`, and `is_configuration()` for the reject policy of B8).
  Crate-private `establish(connector, config)`, `Established { connection, outcome, early, server_config_seen,
  udp_peer }`, `handshake_bound`, `CredentialsGuard`.
- Choices where the plan was silent:
  - `Established.early` holds the messages read after `ServerSync` up to and including the first `ServerConfig`; the
    actor applies them after `StateMut::from_handshake` (B8). At most 1024 are kept; a server that sends more
    before its `ServerConfig` is treated like one that sends none.
  - The handshake bound (D23) covers the Mumble handshake and the `ServerConfig` wait with one deadline that starts
    when the transport is ready. A timeout inside the handshake is `ConnectError::Timeout`; a timeout while waiting
    for the `ServerConfig` accepts the connection with a warning, as the plan says.
  - `max_in_flight_pings == 0` (liveness check disabled) uses the default count of 4 for the handshake bound,
    otherwise the bound would shrink to one ping interval.
  - DNS resolution is bounded by the same per-address timeout (the plan names only TCP and TLS); `lookup_host` can
    block for as long as the system resolver does.
  - `ClientInfo` carries `hide_os: true`, so no OS data is sent; the release is `BotConfig::release`.
  - A connection that ends after `ServerSync` but before the `ServerConfig` is `ConnectError::Handshake`.
  - The guard wipes username, password and tokens. Zeroing cannot be observed without `unsafe`, so a test-only probe
    records at drop time that every secret field was emptied; the zeroing itself is `zeroize`'s.
- The private modules carry `#![allow(dead_code, reason = ...)]` until the actor (B8) uses them.
- Tests: 12 reader (limit arithmetic, routing, byte budget, malformed and oversized frames, limit follows
  `ServerConfig`, detach), 7 writer (order, report before barrier, rejected command, lanes, close, detach, broken
  stream), 17 connect (address order, blackholed first address, budget per attempt, handshake bound, reject mapping,
  `ServerConfig` wait, frame limits, bot client type, password and tokens on the wire, silent server, credentials
  after success, error, abort and connector failure), 4 loopback sockets in `tests/connect_loopback.rs` (identity
  presented over a real `TcpListener`, refused connection, TLS that never answers, budget reservation).
  `cargo test -p mumble-bot`: whole crate green (236 unit, 4 + 2 integration).
- Fail-before (mutations on a scratch copy): the barrier written before the report failed
  `report_is_queued_before_the_barrier_is_written`; no barrier after a refused command failed
  `rejected_command_still_sends_its_barrier`; a zero-size budget failed both byte-budget tests; no `set_frame_limit`
  failed `the_frame_limit_follows_a_server_config`; no `ServerConfig` wait failed 4 connect tests; a guard that does
  not wipe failed 4 credential tests; no budget reservation failed 2 budget tests.

## B8: actor core and `Bot` lifecycle

- `actor/mod.rs`: `run` (the actor future), `Args`, `Request` (`Shutdown`; a test-only `Panic`), `Phase` (`Waiting`,
  `Connecting`, `Connected`, `Stopped`), the publish routine, connect and retry handling, the stop guard.
  `actor/live.rs`: `Live` (reader and writer in a `JoinSet`, the inbound channel, the ping FIFO, the keep-alive
  clock), batch processing, liveness, teardown. `bot.rs`: `Bot`, `ConnectionStatus`, `spawn`/`spawn_with`/`connect`/
  `connect_with`, `status`, `wait_connected`, `state`, `watch_state`, `subscribe`, `stats`, `shutdown`. `event.rs`:
  `Event`, `EventEnvelope`, `Events`, `EventsError`, `DisconnectReason`. `actor/commands.rs` stays empty (B10).
- The actor loop is `step` per phase: each step takes the `Live` out of the phase, runs one `select!` whose arms only
  produce a small event value, then handles the value with plain `&mut self` code. No borrow of a future outlives the
  `select!`, and a panic leaves the phase `Stopped`, which the drop guard also publishes.
- Publication (`Actor::publish`): sequence numbers are assigned, then the snapshot (`seq` of the batch's last event) is
  published, then the events are broadcast. Every batch with events publishes a snapshot, also text-only batches, so
  `ServerState::seq` always covers the events a subscriber has received. `Connected` publishes its snapshot, then the
  status, then the event; what the server sent between `ServerSync` and `ServerConfig` is applied to the initial state
  without events.
- Batches: a batch ends at a pong, after 64 messages, at the end of the connection, or when the channel is empty;
  `Written`/`Rejected` reports go to the FIFO, messages to the state and the front matcher. A pong that matches a later
  entry (the server answers out of order) ends the connection with `DisconnectReason::CorrelationLost`; a pong with an
  unknown timestamp is ignored. Any pong resets the unanswered-keepalive count.
- Keep-alive: `interval_at(now + ping_interval)` with `MissedTickBehavior::Delay`; a tick that finds
  `max_in_flight_pings` keep-alives unanswered since the last pong ends the connection (`LivenessTimeout`) instead of
  pinging, so four unanswered pings are followed by the disconnect at the fifth tick (25 s). A ping the full control
  lane refuses is counted but not queued in the FIFO. The ping statistics are `PingStats::default()` until the voice
  task feeds them (B15).
- Reconnection: `attempt` counts the attempts since the last stable connection (it resets with the backoff);
  `Event::Connecting`/`ConnectFailed`, `ConnectionStatus::Connecting`/`Waiting`; `RejectPolicy` as specified
  (configuration rejects: `SlowRetry` waits `max_delay`, `Retry` uses the normal backoff, `Stop` ends the bot;
  transient rejects always use the normal backoff). `ReconnectPolicy::enabled == false` ends the bot at the first
  failure or loss. `Bot::connect` makes the first attempt final: `ConnectFailed` carries `retry_in: None`, the error is
  returned and the bot stops. `reconnects` in `BotStats` counts attempts that follow a wait. An own removal (kick or
  ban) tears the connection down at once with `DisconnectReason::Kicked`, without waiting for the server's close.
- Shutdown (`Request::Shutdown`, or the last `Bot` handle dropped: the request channel closes): while connecting it
  aborts the establish task (the credentials guard wipes the secrets); while waiting it stops at once; while connected
  it sets a drain deadline of `shutdown_drain`, ends when the FIFO holds no command or the deadline passes, then sends
  `WriterJob::Close`, waits (bounded by `shutdown_drain`) for the writer to flush and close, aborts the tasks and emits
  `Disconnected { Shutdown }`. `Bot::shutdown` returns when the status is `Stopped`.
- Dead-code allows removed from `connect`, `backoff`, `io/*` and `state/*`, and narrowed in `correlate` and the writer
  to item-level `expect`s for what the command pipeline (B10) and the voice task (B14) use.
- Choices where the plan was silent or differs:
  - `ConnectError::Config(ConfigError)` is a new variant (`connect.rs`, B7's file): the plan gives
    `Bot::connect_with` the error type `ConnectError` but a configuration can be invalid; `spawn` returns
    `ConfigError` as planned.
  - `PingFifo::has_commands()` is a new method (`correlate.rs`, B5's file, with a test): the shutdown drain waits for
    commands only, not for keep-alives in flight.
  - The initial status is `Connecting { attempt: 1 }` and the `Events` returned by `spawn`/`connect` are created
    before the actor starts, so they hold `Connecting` and everything after it.
  - `Request` has no `Command` variant yet; B10 adds it with `actor/commands.rs`.
  - No connection span child per task beyond `connection{seq}` on the reader and writer tasks.
- Tests: `tests/lifecycle.rs` (36 tests over `tests/support/mod.rs`, whose `FakeConnector` charges the connection
  budget like the TCP connector and can inject failures) and 3 unit tests in `bot.rs` (panic publishes `Stopped`
  while connected and while connecting, `Debug`). Plan names covered: `connect_publishes_snapshot_and_connected_event`,
  `connected_waits_for_server_config`, `connect_returns_rejected`, `spawn_retries_with_backoff_and_equal_jitter_bounds`,
  `backoff_resets_after_stable_connection`, `config_reject_retries_at_max_delay`, `reject_policy_stop_stops`,
  `reconnect_storm_respects_attempt_budget`, `four_unanswered_keepalives_disconnect_at_fifth_tick`,
  `any_pong_resets_in_flight_count`, `keepalive_every_five_seconds`, `sessions_unchanged_across_bot_reconnect`,
  `shutdown_drains_then_closes`, `drop_last_handle_shuts_down`, `actor_panic_publishes_stopped`,
  `event_never_ahead_of_snapshot` (plus `snapshot_is_published_before_the_event_is_broadcast`),
  `events_seq_and_snapshot_seq_align`, `lagged_subscriber_gets_lagged_then_continues`,
  `malformed_frame_tears_down_within_budget`. Extra: negative control of the storm (no budget is banned), policy
  `Retry`, transient reject under `Stop`, disabled reconnect, kick, correlation lost, unknown pong, shutdown while
  waiting and while connecting, cancelled `connect`, invalid configuration, `spawn` without a runtime, RTT counting.
  `cargo test -p mumble-bot`: whole crate green (240 unit, 4 + 2 + 36 integration); clippy `--all-targets -D warnings`,
  `fmt --check` and `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` clean.
- Not done here, because they need commands (B10) or are covered elsewhere: `commands_when_disconnected_fail_fast`,
  `command_for_absent_session_is_user_not_present`, `command_for_absent_channel_is_channel_not_present`,
  `in_flight_command_lost_reports_written`, `queued_command_lost_reports_not_written`,
  `barrier_pings_do_not_count_towards_liveness`, the drain of commands in `shutdown_drains_then_closes` (B10); the
  blackholed-address, `handshake_bounded_by_ping_budget`, `budget_counts_every_address_attempt`, credentials,
  frame-limit and byte-budget tests live at the `connect`/`io` level (B7, B13).
- Findings for the owner or the orchestrator:
  - **Budget window versus Murmur's autoban.** Murmur keeps an attempt in its count up to and including the
    timeframe (`<=`), and the fake does the same. `ConnectionBudget` frees a slot exactly one window after the
    attempt, so a burst of 8 followed by a burst of 8 one window later overlaps the server's count (16 > 10) and the
    fake bans the host: the storm test failed with the default `new(8, 120 s)` for that reason. Network jitter makes
    the overlap real in production too. The storm test therefore uses a window of 130 s; the default
    (`process_default`, 120 s) should carry a margin of the same kind (a window above the timeframe, or a strict
    boundary plus margin). The change is B4's file and a small design choice, so it is left to the orchestrator.
  - A keep-alive that is never answered stays in the FIFO; if a later ping is answered, the pong "matches a later
    entry" and ends the connection with `CorrelationLost`, as the plan prescribes for a server that does not answer in
    order. A server that is slow but in order (answers 1, 2, 3 and then 4) is fine, and each pong resets the
    liveness count.
  - The `rt-multi-thread` feature of tokio is not in D17, so `event_never_ahead_of_snapshot` runs on the paused
    single-thread runtime. The publish-before-broadcast order is checked by a probe waker that reads the snapshot at
    the moment the broadcast wakes it (deterministic, fails when the order is swapped).
  - Mutations in `cargo test -p mumble-bot --test lifecycle` and the lib tests detect (each on a scratch copy, one at a
    time): broadcast before snapshot (probe test), `>` instead of `>=` in the liveness check (2 tests), no pong reset
    (2), `Stop` ignored (1), no abort of the connecting task on shutdown (2), own removal ignored (1), no backoff
    reset (1), `stopping` not set (shutdown hangs: caught by the 5-minute bound of `stop`), no stop guard (1),
    early messages not applied (1), `enabled` ignored (1), keep-alive clock started at half an interval (3).
    A scratch copy must not share `CARGO_TARGET_DIR` with the real tree: the build metadata of a path package does not
    include its location, so the two collide.

## Fix: connection budget window (follow-up to B8)

- `ConnectionBudget::process_default()` is 8 attempts per 130 s (was 120 s). Murmur counts an attempt up to and including
  the timeframe (`Meta.cpp:1001-1020`, defaults at `Meta.cpp:131-134`), so with a window of exactly 120 s two bursts of 8
  that follow each other after one window put 16 attempts inside the server's count. The 10 s margin absorbs jitter; the
  attempt count stays 8.
- `tests/lifecycle.rs::reconnect_storm_respects_attempt_budget` uses `process_default()` again (the private
  `BUDGET_WINDOW` is gone). New unit tests in `budget.rs`: back-to-back bursts under the default never exceed 10 attempts
  in any inclusive 120 s window, plus a negative control showing that a 120 s window does.
- Fail-before (scratch copy, own target dir): with `DEFAULT_WINDOW` at 120 s the new unit test reports 16 attempts
  inside the window and the storm test fails.
- For ADR-0014 D25 (owner amends): the default budget window is the autoban timeframe plus a 10 s margin (130 s), not the
  timeframe itself.

## B9: fake server II (permission model, user semantics, controls)

Sources are `mumble@08ac9b7:src/murmur/` (the planner's fetched copy); line numbers in the code comments refer to it.

- `model.rs`: `ChannelRecord` (parent, name, temporary, position, max users, description with its hash, links) and
  `UserRecord` (flags, comment and texture with their hashes, registered id, certificate, the permission values last
  sent) replace the placeholders of `world.rs`; `Registered`; public `Registration` (id, name, password, certificate);
  `sha1` (no dependency), `text_hash`/`bytes_hash` (blobs of 128 units or more travel as a hash, `Server::hashAssign`,
  `Server.cpp:2481-2495`; text counts UTF-16 units, textures bytes); `valid_user_name` (`Server.cpp:2363-2373`,
  unanchored match); `is_text_allowed` (`Server.cpp:2497-2557`, shared with the text model of B11).
- `perms.rs`: `perm` constants, `Subject`, `PermissionPolicy` (a closure over subject, channel and one permission bit;
  default is Murmur's default root ACL, `perm::DEFAULT_GRANT` = 0x30e for everybody), and the oracle on `State`:
  `SuperUser` (id 0) holds everything, several bits asked at once are satisfied by any one of them.
- `ratelimit.rs`: `LeakyBucket`, a copy of `ServerUser.cpp:166-228` on tokio's clock, one per connection from the accept
  (`ServerUser.cpp:21`). It is charged by `Version` at every stage (`Messages.cpp:2212`, so the handshake costs one
  token and a limited `Version` is dropped unprocessed) and by a `UserState` addressed to the sender (`:816-818`).
  `State::rate_limited(session, now)` is what B11 calls for channel creation and `TextMessage`. Defaults 1 and 5
  (`Meta.cpp:148-149`), builder `message_limit(rate, burst)`. A user seeded by the builder has no connection and is not
  limited.
- `users.rs`: handlers are synchronous functions over the locked world that fill a `Ctx` (ordered deliveries, users to
  disconnect, posted effects); `finish` applies it. `handle_user_state` follows `msgUserState` step by step
  (SuperUser guard, name, rate limit, move with its three checks, speak flags, temporary-channel rule, comments, textures,
  registration, self-only fields ignored for others, then the act phase in the source's order with the implications
  `self_deaf` -> `self_mute`, `deaf` -> `mute`, unmute clears deaf, echo to the requester first and then to the others,
  long blobs replaced by the target's hash). The `setComment` quirk is reproduced: the comment is stored on the
  requester, the broadcast names the target and carries the target's hash. `handle_user_remove` follows
  `msgUserRemove` (the denial for a kick asks `Ban | Kick`, for a ban `Ban`; SuperUser cannot be removed; ban methods;
  `sendAll` then reject). `userEnterChannel` is modelled with the suppress mirror, the priority-speaker reset, the
  `PermissionQuery` for the channel and its parent only when the value differs from what the client was told, and the
  posted removal of an emptied temporary channel; `clearACLCache` with the flush rule.
- Effects (`async_effects`, builder or runtime): the second, actor-less `UserRemove` after a kick (the socket close) and
  the removal of an emptied temporary channel are posted effects. By default they run right after the frame, inside
  the command's window; with `async_effects(true)` they are queued on the connection whose frame posted them and run
  after the next pong it writes. `flush_effects()` releases them when no pong is coming; an effect of a connection that
  closes runs at once. The general `ChannelRemove` with its cascade is B11's: the one here removes an empty temporary
  leaf, which is all Murmur ever posts.
- `handshake.rs` follows `msgAuthenticate` more closely: registered users (password, certificate), `SuperUser` (a row from the
  start; it cannot log in without the password the builder sets), the reasons of `Messages.cpp:268-290` where a later
  failure replaces an earlier one, the name-reuse rule (same address or same certificate, registered ids always kick the
  ghost), `certificate_required`, the right to enter the root, `can_enter` from the oracle, `ServerSync.permissions`
  from the oracle (SuperUser: all), `suppress` on the own state, user id / hash / comment / texture on the user states,
  link messages, the `PermissionQuery` of `userEnterChannel` before the own `UserState`. Registered comments and
  textures are loaded at login and stored by the handlers (ids above 0).
- Controls added to `FakeServer`: `async_effects`, `flush_effects`, `set_read_only` (and builder `read_only`; the filter
  drops everything but the essentials, `Server.cpp:1817-1857`, and rejects `Authenticate` with `NoNewConnections`, so a
  bot can only meet it by the flag flipping while connected), `set_text_limits` (the server's limits change without the
  client being told, which is how a test sends an over-limit text past librumble's own check), `before_frame(conn,
  index, action)` (`index` counts frames from the first the server reads; the action runs before that frame and what it
  caused is written first), `act_as(session, message)` (the model processes the message for that user now; works for
  users seeded by the builder, `UserState` and `UserRemove` only), `connect_with_certificate` and
  `connect_from_with_certificate`, `registered_users`, `allow_recording`, builder `register`, `superuser_password`,
  `permission_policy`, `certificate_required`, `temporary`, `channel_max_users`, `channel_description`,
  `user_comment`, `user_texture`. `UserInfo` gained the flags, comment, texture, registered id and certificate;
  new public `RegisteredInfo`, `ActError`, `Registration`, `PermissionPolicy`, `Subject`, `perm`.
- Server bans (`UserRemove { ban }`): an address ban is checked at accept after the autoban counted the attempt
  (`Server.cpp:1432-1462`); a certificate ban lets the `Version` through and then ignores the client
  (`Server.cpp:1590-1596`).
- Files outside the plan's list for B9: `conn.rs` (dispatch, read-only filter, `Version` token, hooks), `world.rs`
  (state, builder, controls), `handshake.rs` (admission), `lib.rs`, `selftest.rs` (helpers made `pub(crate)`, the burst
  test now expects the `PermissionQuery`), and the new test file `selftest_users.rs`.
- Choices where the sources are silent or not among the fetched files (the fake states each in its docs):
  - `ChanACL.cpp` and the database layer are not fetched. The any-of reading of several permission bits is taken from
    the call site `hasPermission(uSource, root, Ban | Kick)`. Whether Murmur's permission cache value carries the
    `Cached` bit (0x8000000) is unknown: the fake reports plain granted bits in `PermissionQuery` and `ServerSync`.
    Registered names are matched case-insensitively (the `qsName.toLower()` rule of `msgAuthenticate`).
  - Comment and description hashes are 40 lower-case hex digits (the SHA-1 helper is not among the fetched files, I
    recall `toHex()`); CR1 will show the real form, and the bot treats hashes as opaque bytes.
  - `HTMLFilter::filter` is not fetched: with HTML disallowed only the length is checked; with HTML allowed the `<img src>`
    stripping uses a tolerant scanner instead of the XML parser.
  - Not modelled: channel listeners (the fields are dropped), temporary access tokens, texture compression, e-mail
    authentication, remembered channels and a default channel other than the root, `iMaxUsersPerChannel`, clients older
    than 1.2.2.
  - Defensive paths no wire message reaches: a failed `registerUser` (names are unique at login), frames on a
    connection that was just rejected (the drop is processed first).
- Handed to B10/B11: `State::rate_limited`, `State::has_permission`, `State::is_channel_full`, `is_text_allowed`,
  `users::{Ctx, finish}` for the channel and text handlers, `Hook`/`act_as` for interleavings.
- Tests: 70 new, 111 in `cargo test -p mumble-bot-fake` (five runs, no flake). `cargo test -p mumble-bot`: whole crate
  green (242 unit, 4 + 2 + 36 integration, unchanged). `cargo clippy -p mumble-bot-fake --all-targets -- -D warnings`,
  `cargo fmt --check`, `RUSTDOCFLAGS='-D warnings' cargo doc -p mumble-bot-fake --no-deps` clean.
- Fail-before (20 mutations on a scratch copy with its own `CARGO_TARGET_DIR`, each run against the fake's suite): any-of
  turned all-of (the warden kick test), `setComment` on the target (2 quirk tests), no `self_deaf` -> `self_mute` (1),
  bucket `>=` (8), effects never deferred (3), `PermissionQuery` always sent (3), no SuperUser guard (1; the first run
  survived because the speak-flag check gave the same denial, so the test now also moves SuperUser), no temporary
  channel removal (1), SuperUser texture stored (1), read-only filter off (2), hash threshold 129 (2), no drain before a
  hooked frame (1), first failure wins (1), posted effects not released by the pong (2), no `Version` token (3),
  registered users bound to the address rule (1), no certificate ban (1), no address ban (1), `suppress` allowed (1),
  ban without a method (1).

## B10: user commands, lanes and the scenario harness

- `actor/commands.rs`: `Lanes` (limited and unlimited queue), `Actor::accept` (local checks in the plan's order:
  `Terminated` once a shutdown has begun, `InvalidArgument`, presence, the server's text limits against the tracked
  limits, lane choice, `QueueFull`), `Actor::dispatch`. The unlimited lane is sent while the FIFO is below
  `max_in_flight`; the limited lane is sent as one group of `min(lane, available, room)` when no group is in flight,
  and the actor arms `sleep_until(next_available)` otherwise (`LiveEvent::LimiterDue`; the wait is counted once in
  `limiter_waits`). `send_head` pops a command, drops it if its caller is gone, and `try_send`s it; a full (or closed)
  control lane gives the message back and the command returns to the head of its lane. The barrier ids come from the
  keep-alive counter; one skipped on a full lane is harmless (the FIFO matches by timestamp).
- `Live` carries `own`, `lanes`, `bound` (`BucketBound`, `anchor` = the moment the actor builds `Live`, which is after
  `ServerSync`, so it only makes the bound more conservative) and the limiter wake-up. A limited entry's pong calls
  `BucketBound::on_pong`. `Request::Command { kind, reply }`; while connecting or waiting it is answered
  `NotConnected`. `Bot::{move_user, join_channel, set_mute, set_deaf, set_self_mute, set_self_deaf, set_own_comment,
  kick, ban}` (`kick`/`ban` take `Option<String>`); `join_channel` reads the own session from the status. Outcomes are
  counted in `BotStats` by the `Bot` method (every path, local refusals and losses included).
- Choices where the plan was silent or differs:
  - After a request the actor drains the requests already queued (up to 64) before the first dispatch. Without it the
    first of a burst goes out as a group of one and the rest wait for its pong (the actor sees one request per loop);
    a burst of concurrent callers is exactly what the groups are for.
  - `lane_capacity` bounds both the writer's control lane and each accept lane, as the plan says; a burst larger than
    the lane in one drain gets `QueueFull` for the excess, because dispatch only runs after the drain.
  - Shutdown: no command is accepted once it has begun (`Terminated`); the drain ends when the FIFO holds no command
    **and** the lanes are empty (the lanes keep dispatching during the drain); what is left at the deadline fails with
    `ConnectionLost { written: false }`.
  - `rate_limit.enabled == false` sends the otherwise limited commands on the unlimited lane and keeps no group.
  - Item-level dead-code attributes replace the module-level allows of `command` and `stats`: `cfg_attr(not(test),
    expect(..))` where the unit tests use the item, `allow` for `SetChannelMaxUsers` and `set_udp_rtt`, which no test
    constructs or calls.
  - `ConnectionLost { written }` is the only answer for a limited command that waited in the lane; a `Bot` method that
    receives an answer of the wrong kind reports `CorrelationLost` (cannot happen with the matchers of B5).
- Harness: `tests/scenarios/mod.rs` (`Backend`: `bot(Role)`, `lobby()`, `music()`; roles `Privileged`, `Unprivileged`,
  `Target`; `FakeBackend` with a policy that grants every permission to names starting with `admin`, default ACL to the
  rest) and `tests/scenarios/user.rs` (11 backend-neutral scenarios). `tests/user_commands.rs` runs them on the fake and
  holds the fake-only tests; `tests/conformance.rs` runs the same scenarios on a real Murmur (`#[ignore]`, environment
  variables in its module docs).
- Tests: lifecycle +9 (the B8-deferred names plus the shutdown drain with commands: fail fast in connecting, waiting and
  after the end; absent session and channel with nothing sent; lost in flight reports `written: true`; queued reports
  `written: false`; barrier pings and liveness (25 s with eight unanswered barriers); drain waits for a command; drain
  gives up after 2 s; `Terminated` once the shutdown began), `user_commands` 32 (11 scenarios, limiter groups with
  pong-anchored booking: handshake token (4 at once, then 1/s), burst after idle (5 at once), group waits for its pongs
  although the bucket drained, 20 commands delayed 16-20 s and none dropped, unlimited lane not blocked, a server
  stricter than the configuration and a disabled limiter both give `NoEffect(Unexplained)`, self move limited and other
  move not, W2 target leaving in the window, W3 cancellation before and after the write, W10 stale cache, read-only
  server, pipelining with per-window answers, the echo that precedes a close, idempotent second removal with
  `async_effects`, unattributed denial, local rejection of an over-limit comment, drain waiting for queued limited
  commands), 5 unit tests of the lanes. `cargo test -p mumble-bot`: whole crate green (247 unit, 11 ignored conformance,
  4 + 2 + 45 + 32 integration); clippy `--all-targets -D warnings`, `cargo fmt --check` and
  `RUSTDOCFLAGS='-D warnings' cargo doc -p mumble-bot --no-deps` clean.
- Fail-before (mutations on a scratch copy with its own `CARGO_TARGET_DIR`, each against the whole crate): request drain
  limited to one (12 tests), no `begin_group` (8), every limited command on the limited lane (3), none on it (8),
  cancelled commands not skipped (first run: 0, because the limited-lane head skip covered it; the two unit tests that
  followed fail it), queued commands not failed at teardown (1), no `Terminated` after the shutdown began (1), no
  presence check (3), no `BucketBound::on_pong` (the suite spins until killed), drain ignoring the lanes (1), no
  accept-time limit check (survived until the test also asserted that no barrier was written, since the writer's own
  refusal gives the same `Rejected`).
- Not done, and why:
  - **Transcript recording and comparison** (`tests/transcripts/*`, `transcript_matches_murmur_*`): it needs the
    Murmur run of CR1; the fake's `Transcript` is ready for it.
  - **`tests/correlation.rs`**: the W-tests sit in `tests/user_commands.rs` next to the scenarios they belong to.
  - `report_precedes_pong_across_batches` (m-2) has no scenario; the writer unit test and the single `Inbound` channel
    cover the ordering. W4 (actor-less echo of self) stays a unit test of B5.
  - The conformance backend cannot use `SuperUser` as the plan says: `BotConfig::validate` refuses that name (B2, from
    the WP-L02 check that its voice is not relayed). `conformance.rs` asks for a registered admin account instead
    (`MUMBLE_BOT_ADMIN_USER`/`_PASSWORD`). It has never run: no Murmur is available here.
  - Channel, text and blob commands and their scenarios are B12.

## B11: fake server III (channels, texts, blobs, tunnelled voice)

Sources: `mumble@08ac9b7:src/murmur/` (the planner's copy) plus, fetched for this task, `src/murmur/AudioReceiverBuffer.cpp`,
`src/Channel.cpp`, `src/ACL.cpp` and `src/murmur/database/*` of the same commit. Line numbers in the code comments refer to them.

- `channels.rs`: `handle_channel_state` (`Messages.cpp:1315-1611`, step by step: token only for a creation, parent, `links`
  cleared, description length, name pattern, sibling check that includes the channel itself, nesting limit, then the creation
  or the edit branch), `handle_channel_remove` (`:1613-1630`) and `remove_channel` (`Server.cpp:1996-2075`): children first
  (a loop in post-order), per channel the links dropped silently, its users moved to the parent of the channel that was asked
  for (climbing while the user may not enter or the channel is full), a `UserState` per move after `userEnterChannel`'s own
  messages, then the channel's `ChannelRemove`. `remove_temp_if_empty` of `users.rs` now calls it (no children check, as
  Murmur; the deferred removal finds nothing when the channel is gone or replaced).
- Creation: the creator becomes `ChannelRecord::owner` (`model::Owner`), read by the oracle for `Write | Traverse` on that
  channel only (`Messages.cpp:1397-1413`; the group form of a registered creator is granted the same two bits, the default
  `admin` ACL of the root is in `ServerDB`, not fetched). `ChannelState` of a temporary channel moves the creator in.
- `text.rs`: the model reads the frame payload itself (`parse`/`encode`, a protobuf reader with the C++ runtime's tolerance)
  because librumble's lenient decoding repairs invalid UTF-8 and the relayed message has to keep the bytes. The relayed frame is
  a `Message::Other` with the re-encoded payload (actor first, lists as sent, unknown fields gone).
- `blobs.rs`: `msgRequestBlob` (`:2495-2538`). `voice.rs`: the tunnel branch of `Server::message` and `processMsg`, the
  `BandwidthRecord`, `State::linked_channels`.
- Controls: `FakeServer::channels()` returning `ChannelInfo` (public). Files outside the plan's list for B11: `model.rs`,
  `perms.rs` (owner ACL), `users.rs` (shared helpers `pub(crate)`, delegating removal), `world.rs` (`ChannelInfo`, the
  bandwidth record of a connection), `conn.rs` (dispatch, `UDPTunnel` before the read-only filter), `lib.rs`,
  `selftest_users.rs` (test helpers `pub(crate)`), and the test files `selftest_channels.rs`, `selftest_traffic.rs`,
  `selftest_voice.rs`.
- Choices where the sources are silent (each is in the module docs): channel ids (smallest free id above 0, which is the
  database wrapper's `getNextAvailableChannelID`, not fetched; temporary ids count down from `i32::MAX`); children in id
  order and users in session order instead of Murmur's insertion order; nesting limit 10 and count limit 1000 fixed; the reason
  text old clients get is never sent; a description with invalid UTF-8 is broadcast repaired (the bot's decoding repairs it
  anyway); the legacy (pre-1.5) packet format, `VoiceTarget` (an unregistered target reaches nobody, as on the server),
  whisper/shout contexts, listeners and a volume adjustment are not modelled; receivers are everybody in the channel and the
  linked channels the sender may speak in, minus the sender and the deafened (`AudioReceiverBuffer.cpp:60`); the bandwidth
  record is backdated by one second (see the module docs: virtual time does not move between a login and the first frame).
- Tests: `selftest_channels` 32, `selftest_traffic` 15 (texts and blobs), `selftest_voice` 11, 8 unit tests (5 in `text.rs`, 3
  in `voice.rs`). `cargo test -p mumble-bot-fake`: 177 passed (111 before), three runs, no
  flake; `cargo test -p mumble-bot` (whole crate) green and unchanged; `cargo clippy -p mumble-bot-fake -p mumble-bot
  --all-targets -D warnings`, `cargo fmt --check` and `RUSTDOCFLAGS='-D warnings' cargo doc -p mumble-bot-fake --no-deps`
  clean. Each of the three commits was also built and tested alone on a scratch copy (143, 163 and 177 tests).
- Fail-before: 26 mutations on a scratch copy with its own `CARGO_TARGET_DIR`, each run against the fake's suite; all are
  caught: name pattern unanchored (2 tests), sibling check without the channel itself (1), nesting `>` for `>=` (2), cascade
  parents first (2), no climbing (2), links removed before added (1), creation not limited (1), text repaired before
  forwarding (2), actor zero (2), sender among the recipients (6), tree ignores the permission (1), unknown channel skipped (1),
  no text limiter (1), voice echoes the sender (1), deaf ignored (1), linked channels without `Speak` (1), no bandwidth limit
  (1), muted sender relayed (1), audio without Opus accepted (1), tunnel filtered when read-only (1), no owner ACL (2),
  temporary creator stays (1), blob comments before textures (2), no description hash on edit (1), empty name accepted (2),
  count limit 1001 (1). The commit body of the channel commit says 24 mutations for the channel part, the correct count is
  the 14 channel lines of this list.
- Findings for the orchestrator (not fixed here, they are B9's files):
  - **Anchoring of the name patterns (B9, `model::valid_user_name`).** `Server.cpp:494-497` and `:628-631` wrap both patterns
    in `QRegularExpression::anchoredPattern`, so the whole name has to match. B9 documents the match as unanchored (one
    allowed character is enough); the channel model uses the anchored form, which also explains why a real Murmur refuses a
    name with invalid UTF-8 (WP-L02). `valid_user_name` and its test should be anchored too.
  - **`SuperUser` does not hold `Speak` and `Whisper`** (`ACL.cpp`, `effectivePermissions`: `All & ~(Speak | Whisper)`), while
    the oracle and `ServerSync.permissions` report `perm::ALL`. The default grant also includes `Listen` there
    (`Traverse | Enter | Speak | Whisper | TextMessage | Listen`), which `perm::DEFAULT_GRANT` lacks. Harmless for the bot
    (never `SuperUser`), but the transcripts of CR1 will show it.
  - `ChanACL`'s `Cached` bit and the form of the description hash are still unverified (CR1).
- Not done: nothing of the B11 row. `VoiceTarget` and the whisper contexts are left out on purpose (the bot does not whisper).

## B11 follow-up: fixes to the fake found while building B12

- `model::valid_user_name` anchors the pattern like the channel model (`Server.cpp:494-497`, `:628-631`,
  `QRegularExpression::anchoredPattern`): every character has to be allowed and the name is not empty.
- `perm::DEFAULT_GRANT` includes `Listen` (`ACL.cpp`, `defaultPermissions`: `Traverse | Enter | Speak | Whisper |
  TextMessage | Listen`), so the default `ServerSync.permissions` is `0xb0e`.
- `SuperUser`: `effectivePermissions` is `All & ~(Speak | Whisper)` (`ACL.cpp`), now `perm::SUPERUSER`, used by the
  oracle (`hasPermission`, `PermissionQuery` computation). The finding was **half right**: `ServerSync.permissions`
  of `SuperUser` stays `All`, because `Messages.cpp:581-583` sets `ChanACL::All` explicitly there, so the fake was
  correct on that line (a comment says so). Sources fetched at `mumble@08ac9b7` (`ACL.cpp`, `ACL.h`, `Messages.cpp`).
- Fail-before: with the three fixes taken out, 5 tests are red (`user_names_follow_the_default_pattern`,
  `all_is_the_union_of_every_bit`, `superuser_holds_everything_but_speak_and_whisper`,
  `handshake_sends_the_burst_in_murmur_order`, `superuser_does_not_hold_speak`); 179 green with them.

## B12: channel, text and blob commands

- `Bot` methods: `create_channel`, `rename_channel`, `set_channel_description`, `move_channel`,
  `set_channel_max_users`, `remove_channel`, `send_text`, `user_comment`, `user_texture`, `channel_description`. The
  matchers, wires, lanes and diagnoses of the plan's table were already in `command.rs`/`correlate.rs` (B5, B10); B12
  removed their dead-code attributes and added the blob routing and the methods. `BotStats::blob_writes_dropped` is new.
- `blob.rs`: `BlobCache` (`HashMap` plus a `VecDeque` of `(hash, tick)` pairs with lazy deletion, compacted when stale
  pairs exceed twice the entries plus 16; an insert larger than the capacity is not stored; capacity 0 disables).
- `blob_store.rs`: the store task owns the file operations. Layout `<dir>/<host>_<port>` (lower-cased, characters
  outside `[a-z0-9._-]` replaced by `_`) `/<hh>/<hash-hex>`; writes go to `<hex>.tmp-<pid>-<n>` and are renamed; a
  read that fails (including a directory in the file's place, or a file over 16 MiB) is a miss; queue of 64 with
  `try_send`, a refused write is counted, a refused read is a miss. tokio gained its `fs` feature for it.
- Blob routing (`actor/commands.rs`): inline and empty fields and memory hits are answered in `accept` without a lane;
  with a store the command is parked (`Lanes::parked`, bounded by `lane_capacity`, part of `Lanes::is_empty` and
  `fail_all`, so the shutdown drain waits for it and a teardown fails it with `ConnectionLost { written: false }`);
  the read result (`blob_read`) answers it, or queues the `RequestBlob` on the unlimited lane on a miss. A cancelled
  caller is dropped at that point. `keep_blobs` in `handle_inbound` puts every `Change::BlobReply` in the memory cache
  and queues the disk write.
- Deviations from the plan:
  - **Read results travel on a channel of their own** (`Live::blob_results`, one per connection; each read request
    carries a sender clone) instead of `Inbound::BlobRead`: the store belongs to the bot and outlives connections,
    while `Inbound` is per connection and its closing is the "tasks ended" signal.
  - `send_text(TextTarget::CurrentChannel, ..)` resolves the channel from the bot's latest published snapshot in the
    `Bot` method, not in the actor at accept time (the plan's `resolve` is called there). A move that is still in
    flight is not seen; a snapshot without the own user gives `NotConnected`.
  - Texts count as `Applied` (`NotRefused`), `Denied` or `NoEffect` (`TargetGone`) in `BotStats::commands`.
  - A blob read that returns after the target left answers `NoEffect(TargetGone)` (the plan only names the window case).
  - The fake backend's privileged bots log in to registered accounts (`admin0`..`admin15`, a shared password):
    `Messages.cpp:1394-1413` refuses a channel creation by a user without registration or certificate with
    `MissingCertificate`, which the fake models, and `conformance.rs` already used a registered admin.
- Tests: unit +21 (`blob` 5, `blob_store` 8, `actor::commands` 8), scenario files
  `scenarios/{channel,text,blob}.rs` (11 + 4 + 1 scenarios, all also registered in `conformance.rs`, ignored),
  `tests/channel_commands.rs` 17 (11 scenarios, 6 fake-only), `tests/text_and_blobs.rs` 24 (5 scenarios, 19
  fake-only). Plan names covered: `over_limit_text_is_rejected_locally`, `empty_text_is_invalid_argument`,
  `text_to_current_channel_resolves_own_channel`, `inline_comment_needs_no_request`, `cached_blob_needs_no_request`,
  `blob_cache_evicts_lru_by_bytes`, `blob_on_disk_is_not_requested_after_restart`, `blob_reply_is_written_atomically`,
  `unreadable_blob_file_is_a_miss`, `blob_dir_is_per_server`, `blob_store_full_drops_write_and_counts`,
  `no_blob_dir_keeps_memory_only`, `w7_concurrent_create_same_name_denies_the_second` (both orders),
  `w8_text_denial_is_reported`, `text_rate_limited_drop_is_indistinguishable` (a fake whose bucket is smaller than the
  bot's configuration instead of a scripted run), `text_to_departed_session_is_target_gone`,
  `w9_blob_of_departed_user_is_target_gone`, `w9_empty_blob_is_empty`, `rename_to_same_name_is_denied_channel_name`,
  `read_only_server_gives_unexplained_for_channel_commands`, `text_burst_of_20_all_delivered`,
  `temporary_channel_create_moves_the_creator_in`; the matcher-level names (m-12 included) were already unit tests.
- Commands and results: `cargo test -p mumble-bot` whole crate, three runs, no flake (268 unit, 17 + 27 ignored
  conformance + 4 + 2 + 45 + 24 + 32 integration); `cargo test -p mumble-bot-fake` 179; clippy
  `-p mumble-bot -p mumble-bot-fake --all-targets -D warnings`, `cargo fmt --check` and
  `RUSTDOCFLAGS='-D warnings' cargo doc -p mumble-bot --no-deps` clean.
- Fail-before (16 mutations on a scratch copy with its own `CARGO_TARGET_DIR`, whole crate with `--no-fail-fast`; all
  caught): inline answered by the server (1), replies not cached in memory (3), LRU `get` not touching (2), disk route
  never taken (3), server directory shared (3), temporary file left behind (1), parked missing from `is_empty` (2),
  cancelled parked command still queued (1), dropped write not counted (1), creation not limited (2), text not limited
  (2), current channel read as the root (2), disk miss not sent to the server (1), parked not failed at teardown (1),
  reply not written to disk (2), disk hit not cached in memory (1).
- Not done, and why:
  - **Atomicity of the write is only tested through its observable side** (no temporary file left, concurrent writers
    of one hash leave one complete file): a write straight to the final name instead of the rename passes every test,
    because a reader cannot be forced into the window of a half-written file.
  - `other_client_remove_in_window_reports_applied` (m-12) stays a unit test of `correlate`: `act_as` cannot send
    channel messages, so no interleaving of two channel removals can be produced on the fake.
  - `invalid_utf8_text_does_not_disconnect` waits for B13, as in the plan.
  - Transcripts and the conformance run are CR1's.

## CR1: conformance gate 1 (Murmur v1.5.939-0)

- Server: `docker.io/mumblevoip/mumble-server:v1.5.939-0`, index digest
  `sha256:2373aaf071dfcea95b0d45bc2ddf6c10318674a313a7e4816e826e9ba4bca942` (D20; the image was present locally as
  `mirror.gcr.io/mumblevoip/mumble-server@sha256:2373...`, the same digest). The server announces `Murmur 1.5.939 running
  on Linux: Ubuntu 24.04.5 LTS`, OpenSSL 3.0.13, SQLite. One disposable container per run, ports on `127.0.0.1`, a
  throw-away `MUMBLE_SUPERUSER_PASSWORD` generated at run time, `MUMBLE_CONFIG_REMEMBERCHANNEL=false` (see below), removed at
  the end. Nothing else was pulled.
- Preparation: `examples/conformance_setup.rs` connects as `SuperUser` (administration only, never voice), creates `Lobby`
  (id 1) and `Music` (id 2), registers the fixture identity under `MUMBLE_BOT_ADMIN_USER` and adds it to the root's `admin`
  group. A registered account is recognised by its certificate (a password cannot be set over the protocol), so the admin
  bot of `conformance.rs` presents the fixture identity; `MUMBLE_BOT_ADMIN_PASSWORD` stays optional.
- Harness: a recording connector (`tests/scenarios/record.rs`) keeps the bytes each bot reads; a scenario's transcript is the
  text of those messages per bot (type and the fields of `render_message`, ids and run-specific names replaced by
  scenario-local ones, `Ping` and the handshake burst left out). `MUMBLE_BOT_RECORD=1` writes
  `tests/transcripts/<scenario>.txt`, otherwise a conformance run compares. `tests/transcripts.rs` runs the same 29 scenarios
  on the fake (`transcript_matches_murmur::<scenario>`) on every build. New scenarios: `handshake_burst` (admin, guest and
  plain bot, whole burst) and `channel_ids_follow_the_highest_stored_id`.
- Results: 29 scenarios (11 user, 12 channel, 4 text, 1 blob, `handshake_burst`) green on Murmur twice (a recording run and
  a comparison run against the committed text: identical, so the transcripts are deterministic), green on the fake against the
  transcripts. A run takes about 13 minutes because the bots go through the default connection budget (8 per 130 s against
  Murmur's autoban of more than 10 in 120 s); no run was banned except through the harness faults listed below.
- What the first runs showed about the harness (fixed in the test code, not divergences of the fake or the bot):
  - `ban_applied` bans the address of the whole test host, so every later connection was refused. The test now keeps a raw
    `SuperUser` connection that was made before the scenario and lifts the ban with an empty `BanList` afterwards (an
    existing connection survives a ban). A run that dies inside it leaves the address banned: restart the container.
  - A registered user who logs in twice from one address kicks the first session as a ghost (`Disconnecting ghost`), so the
    raw administration connection cannot be the admin account; it is `SuperUser`.
  - Murmur puts a registered user back into the channel it left last (`rememberchannel`, default on): a later scenario
    got `NoEffect(AlreadyInState)` for `join_channel(Lobby)`, correct bot behaviour. The container turns the option off so that
    every scenario starts at the root; the fake does not model remembered channels (a bot that reconnects to a real
    server meets this).
  - Commands issued right after another bot connected or created a channel failed with `UserNotPresent`/`ChannelNotPresent`
    on Murmur: the bot's presence check reads its own cache, which learns of the newcomer through the broadcast. Real latency
    is a few milliseconds; the harness now settles (150 ms on Murmur, one tick on the fake) after every connection and where a
    scenario uses what another bot just did. The transcript is taken after one more settle, with the bots still connected.
  - Murmur sends the users of the handshake burst in the iteration order of a hash table; the burst transcript sorts them.
- Divergences of the fake from Murmur, each fixed with a `fix(fake)` commit (evidence in the commit bodies):
  1. Hashes: Murmur sends the 20 raw bytes of the SHA-1 of the UTF-8 text (comment, description) or texture bytes, the fake
     sent 40 hex digits. Checked: the hash of a 300 character comment equals `sha1sum` of its bytes; a 300 byte texture hashes
     to 20 bytes. `8390294`.
  2. `Cached`: `PermissionQuery` and the `ServerSync` of every user but `SuperUser` carry `0x8000000` (guest below the root
     `0x8000b0e`, admin `0x8000fff`); `SuperUser`'s `ServerSync` is the plain `All` (`0x1f0fff`) and it gets no
     `PermissionQuery`. `5feac7b`.
  3. Root-only bits (`Kick`, `Ban`, `Register`, `SelfRegister`, `ResetUserContent`) exist at the root only: the admin holds
     `0x81f0fff` at the root and `0x8000fff` anywhere else. `8f7d22f`.
  4. Default root ACL, as the server answers an ACL query: `admin` group `Write`, `auth` group `MakeTempChannel`, `all`
     `SelfRegister` applied at the root only. A guest holds `0x8080b0e` at the root. The fake's default policy lacked
     `SelfRegister` at the root and `MakeTempChannel` for registered users. `7e3bd3d`.
  5. Channel ids: `SELECT MAX(channel_id)+1` over the stored channels, then upwards past live ids, for persistent and
     temporary channels alike (`Server::addChannel`, `ServerDB.cpp:1818-1832` of v1.5.939). The fake reused a freed id at
     once and counted temporary ids down from `i32::MAX` (the development source, not the pinned image). `4601bbd`.
- Facts confirmed by the transcripts (the fake already matched): burst order (`Version`, `CryptSetup`, `CodecVersion`,
  channels parent first, `PermissionQuery` of the root, own `UserState`, the others, `ServerSync`, `ServerConfig` with
  5000/131072/html/100) and the join broadcast; users already present carry no `channel_id` while a join broadcast names the
  root; the echo of `UserState` with actor and without for a cascade move; kick and ban (`UserRemove` with actor, then
  the actor-less second one to the others); `ChannelRemove` cascade order (children first, users moved to the parent of the
  removed channel, no actor); a temporary channel moves its creator in and goes when empty; `RequestBlob` replies as
  `UserState` with the whole comment; denial types and permission bits of every denied scenario; 20 texts delivered through
  the bot's limiter; hashes replace long comments and descriptions at 128 units.
- Facts left unverified: `HTMLFilter::filter` (texts between the plain and the image limit; the bot refuses over-limit texts
  locally and the raw path of the connection does too), `async_effects` ordering on a loaded server, remembered channels and
  other not-modelled paths of B9/B11, voice, invalid UTF-8 and reconnect storms (CR2).
- Bot-side divergences: none found. Every assertion of the 29 scenarios holds on Murmur.
- Commits: `0f4b40b` feat(fake) permission bits in transcripts, the five `fix(fake)` commits above, `00f4038` test(bot) settle
  before joining a created channel, `2e17589` test(bot) the setup example, `930b137` test(bot) harness and transcripts.
- Gate: `cargo fmt --check`, `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings`, whole
  `cargo test -p mumble-bot` (268 unit, 18 + 29 ignored conformance + 4 + 2 + 45 + 24 + 29 transcripts + 32 integration) and
  `cargo test -p mumble-bot-fake` (184) green.

## B13 - WP-L02 integration

- Already in place from B1 and B7 (pin `d0e8e59`): `ConnectionOptions::with_client_type(ClientType::Bot)` in `establish_with`, the floor
  frame limit during the handshake and `adaptive_frame_limit` (floor 2 MiB, then `max(floor, 3 x image_message_length + 64 KiB)`
  capped at the protocol maximum, the protocol maximum for an unlimited image length), applied once after the first
  `ServerConfig` in `establish` and again by the reader on every later `ServerConfig`. B13 added what was missing.
- `BotStats::repaired_decodes` (`feat(bot)`): `run_reader` takes the shared `StatsAtomics` and adds the growth of its
  `ConnectionReader::repaired_decodes()` before it queues the next message (and once before the first read, which covers the handshake's
  repairs, because the split reader carries the counter). The counter is per connection in librumble and cumulative over
  reconnections in the bot. `Live::start` gained a `stats` parameter (crate-private).
- Fake (`feat(fake)`): `FakeServerBuilder::channel_name_bytes(id, bytes)` announces a channel name with arbitrary bytes in the
  handshake burst (a raw `ChannelState` frame; the model keeps the repaired text; a renamed channel is announced as text).
  Recording the client type needed nothing: `FakeServer::hello` already carries it.
- Tests in `tests/lifecycle.rs`: `client_type_bot_is_sent`, `invalid_utf8_text_does_not_disconnect`,
  `invalid_utf8_channel_name_in_handshake_connects`, `repaired_decodes_add_up_over_reconnections`,
  `frame_limit_floor_before_server_config` (a 64 KiB floor ends a handshake with a 100 KiB welcome text, the default floor does
  not), `frame_limit_raised_from_image_message_length` (3 MiB text delivered under a 1 MiB image length, 3 MiB + 128 KiB ends the
  connection with `Protocol`), `unlimited_image_length_gives_protocol_max` (6 MiB text delivered). The pure
  function is covered by the `io/reader.rs` unit tests of B7.
- Conformance: the scenario `invalid_utf8_text_does_not_disconnect` (`scenarios/text.rs`) runs on the fake (`text_and_blobs.rs`)
  and on Murmur (`conformance.rs`, `#[ignore]`, for CR2). `Backend::raw_text` sends a text with invalid UTF-8 over a raw
  librumble connection (`SuperUser` on Murmur, a throw-away name on the fake). It asserts and records no transcript: the raw
  sender's join would be part of the bots' transcripts, which only a Murmur run can record. The channel-name case is not
  reachable through Murmur (WP-L02 T6: Murmur refuses the name), so it stays a fake test. Murmur is expected to forward
  the text verbatim and the bot to show `h\u{fffd}\u{fffd}` with `repaired_decodes == 1` (WP-L02 T6); CR2 confirms.
- Fail-before (scratch copy, own target directory): counting removed gives 3 of the 7 lifecycle tests failing and the scenario failing
  at `repaired_decodes` (left 0, right 1); `with_client_type` removed fails `client_type_bot_is_sent`;
  `adaptive_frame_limit` returning the floor fails `frame_limit_raised_from_image_message_length` and
  `unlimited_image_length_gives_protocol_max`; `with_frame_limit(PROTOCOL_MAX)` in the handshake fails
  `frame_limit_floor_before_server_config`. Fake: with the raw path disabled the new self-test fails (repaired 0, expected 1).
- Not done: the Opus bitrate ceiling (`MAX_OPUS_PAYLOAD * 8 / frame duration`) belongs to B14 (voice).

## B14 - voice I (tunnel)

- Resumed after a container restart: the uncommitted work of the first run was reviewed against plan rev. 6 §3.8, found complete
  and building, and committed in two steps (`a40d0a9` feat, `75fc978` test) after the gate and the mutation checks below.
- Built (`voice/`): `task.rs` the voice task of a connection (single owner of the `VoiceSession`; select loop over the actor's
  commands, the playback's stop signal, the first frame of a new playback and the next deadline); `source.rs` the source task
  (one 20 ms frame per `read`, 8 pool buffers circulating over two bounded channels, zero padding of a partial last frame, an odd
  trailing byte dropped); `playback.rs` (`Playback`, `PlaybackEnd`, `EndGuard` so that a task that dies reports `Disconnected`);
  `pacer.rs` and `gain.rs` wired in; `bitrate.rs` (`plan_bitrate` with `BandwidthTooLow`, ceiling `MAX_OPUS_PAYLOAD * 8 / 20 ms`);
  `mod.rs` (`PlayError`, `VoiceUnavailable`, `VoiceCommand`, `VoiceToActor`, `VoiceLink`, `start`). The Opus encoder is CBR.
- Wiring: `Bot::play` and `Bot::set_bandwidth` (new `Request` variants); the actor builds the voice of each connection from
  `HandshakeOutcome` (the last handshake `ServerConfig` overrides the bandwidth of `ServerSync`), forwards `CryptSetup` and
  `ServerConfig.max_bandwidth`, sends the voice task's `CryptSetup` replies on the control lane, and on shutdown asks the voice
  task to end the playback and waits up to `shutdown_drain` before the writer closes. `set_bandwidth` is stored in the actor, so
  it also applies to later connections. The writer sends what the voice lane holds before closing, so that a terminator queued
  just before a shutdown is not lost (`WriterJob::CryptSetup`, `VoiceJob::Tunnel(Bytes)`).
- Behaviour choices inside the plan: a playback starts its schedule at the first frame the source delivers (a slow reader is not
  counted as underruns); `Replaced` sends no terminator (the talk spurt continues), every other end after audio does;
  frame numbers keep counting across playbacks of one connection and restart on the next connection; a dropped `play` future
  plays nothing.
- Tests: 68 unit tests with `voice` in the name (task, source, playback, pacer, gain, bitrate, writer), paused time throughout;
  `tests/voice.rs` 12 (the two scenarios and ten fake-only tests); `scenarios/voice.rs` holds the scenarios and a raw
  `Listener` (a librumble connection that never opens UDP, so the server tunnels voice to it); the two scenarios are registered
  `#[ignore]` in `conformance.rs` for CR2 (`Backend::raw_connection`, `on_murmur_unrecorded!`: they record no transcript, since a
  listener's join would be part of the other bots' transcripts).
- Fail-before (scratch copy, own target directory, deleted afterwards): terminator flag never set fails 9 `voice::task` tests;
  tunnel overhead 0 fails 7 `voice` tests; `Replaced` sending a terminator fails `second_play_replaces_first`; underrun after 6 ticks
  fails `underrun_sends_one_terminator_then_resumes`; the writer not draining the voice lane fails
  `close_writes_what_the_voice_lane_holds_first`; not closing the voice before the writer fails
  `shutdown_ends_playback_after_a_terminator_the_server_receives`.
- Gate: fmt, clippy `-p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings`, rustdoc `-D warnings`, whole `cargo test -p mumble-bot`
  (313 unit, 32 ignored conformance, 4 + 2 + 52 + 25 + 29 + 32 + 12 integration/transcripts) and `cargo test -p mumble-bot-fake` (185) green.
  `Cargo.lock` unchanged.
- Not in B14 (by the plan): UDP rows (B15), `tunnel_packets_from_others_are_not_decrypted` and raw receive (B15/B16), crypt counters
  and the resync request (B15). The tunnel's incoming packets are not read yet.
- Findings: the blob-store unit tests leave `mumble-bot-blob-*` and `mumble-bot-it-*` directories in `std::env::temp_dir()` (older
  than B14; not touched here). Not verified on Murmur: the two voice scenarios (CR2).

## Review fixes (code review of B1-B12 and CR1)

Review: `docs/plans/WP-B01-librumble-bot.code-review.md` in the `near` repository (written at `46539f3`; line numbers re-checked at `ede5032`).
Each fix has its own commit with a fail-before test; mutation checks ran on scratch copies with their own target directory.

- **M-1** (`dd84a07`): `Parked` keeps the hash being read; the content is cached under it and the command is routed again against the current
  state (answer when the field still holds the hash, server on a miss, memory/disk/server again when the field changed). Test
  `a_read_is_cached_and_answered_under_the_hash_it_read`.
- **M-2** (`5480d6b`): `Shared` holds a `broadcast::WeakSender`; `subscribe` upgrades it and returns an already closed `Events` on a stopped bot.
  Test `events_end_after_shutdown_while_a_handle_is_held`.
- **M-3 and m-1** (`6916e3e`, ADR-0014 D25 amendment in `near`): `reserve`/`reserve_address` return a `Slot`, pending (counted, undated) until the
  TCP connect completes. `dial` calls `ConnectMark::connected` right after `TcpStream::connect`; dropping the slot dates it at that mark, or at the
  drop when the connect never completed (timeout, failure, abort), so the date is never earlier than Murmur's accept. A waiter with no date to wait
  for is woken when a slot is dated. The budget is keyed by the resolved IP (IPv4-mapped IPv6 folded) and port; `reserve(host)` stays for
  connectors without addresses. Resolution happens in `TcpTlsConnector` (our own `lookup_host`), so the address is known before the first reserve.
  Choice for the owner to confirm: the port is part of the key (as decided), so virtual servers of one Murmur on different ports keep separate
  budgets although Murmur counts them together; documented in the module. Tests: five budget/connect unit tests and
  `reconnect_storm_with_slow_first_connects_respects_attempt_budget` (the fake's autoban counts at connect completion; `FakeConnector::
  delay_next_connects`).
- **M-4** (`ce713ca`): hand-written `Debug` (variant, ids, lengths) for `CommandKind`, `Wire`, `Payload`, `BlobField`, `IncomingText`,
  `ConnectionInfo`, `Event`, `DisconnectReason`, `Kicked`, `Change`, `BlobRead`, blob store jobs and cache entries, `Inbound`; helper module
  `redact.rs`. Audit of the `debug!/warn!/error!/info!` sites: the remaining `?`/`%` fields are ids, hashes, counters, errors, and the server's own
  denial and reject texts (not user content). Tests format every kind of content-bearing value and assert the content is absent.
- **M-5** (`6452e33`, `5212545`): the tap records both directions; a `Ping` written right after a command is a barrier and its pong renders as
  `-- barrier`. Decision: the committed Murmur transcripts have no markers and cannot be re-recorded here, so `check` recognises a committed
  transcript without a marker and compares the run without its markers (every existing comparison stays exactly as strict as before); a
  transcript with markers is compared whole. Known limit of CR1 until CR2 re-records with `MUMBLE_BOT_RECORD=1`: the placement of messages
  relative to the barrier is not compared with Murmur. Visible in the fake's output already: after a kick the actor-less second `UserRemove` is
  inside the actor's window (`async_effects` off); CR2 shows whether Murmur sends it after the barrier. Not done: `ServerSync`'s
  `max_bandwidth` and the welcome text are still not rendered (rendering them changes every committed transcript; do it with the re-recording).
- **m-3** (`b4011da`, scratch-directory cleanup `e70d5f7`): blob files are written, `sync_all`ed and renamed, the directory is synced best-effort,
  and an empty file is a miss. The sync has no observable effect in a test. Stale `*.tmp-*` files are not removed at start: another bot of the
  same server may be writing one at that moment, so removing them needs an age rule; deferred. The unit tests use a `TestDir` guard that removes
  its directory on drop (also on panic); the leftovers in `/tmp` were deleted and the whole suite leaves none.
- **m-2** (`4c6847a`): the messages between `ServerSync` and `ServerConfig` are bounded by `limits.inbound_bytes` as well.
- **m-7** (`7a13c0b`): `error` re-exports `ConnectError`, `RejectKind`, `EventsError`, `DisconnectReason`.
- **m-8** (`43a6fbf`): `event_capacity`, `request_queue` and `lane_capacity` above `MAX_QUEUE_CAPACITY` (2^20) are `InvalidLimit`; before, a huge
  `event_capacity` panicked in `Bot::spawn`.
- **Nit** (`c28363e`): timeless comment in `budget.rs`. The work-log nit in `4fffd50` is history and stays.

Deferred, with the reason:

- **m-4** (`JoinChannel` and `CurrentChannel` resolved in the actor): a new `CommandKind` and a change of the semantics of two public methods;
  schedule with B15-B18 and decide there whether `send_text(CurrentChannel)` keeps its documented deviation.
- **m-5** (dangling channel id on `UserState`): about thirty state tests place users in channels that were never announced; refusing unknown
  channels needs a decision on how the state treats them (keep, root, warn) and a rewrite of those tests.
- **m-6** (unlimited lane starving the limited lane): a scheduling policy (reserved FIFO slot or alternation); needs its own plan and a fairness
  test, not a one-line fix.
- **m-9** (fake reads ahead through unbounded channels): bounding the fake's channels changes the timing of every fake test and risks
  deadlocks in scenarios; do it with the fake's own work package.

Gate: `cargo fmt --check`, `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings`, rustdoc with `-D warnings`, the whole
`mumble-bot` and `mumble-bot-fake` suites and `cargo deny check`. A clippy failure in the tests of `6452e33` was committed by mistake (the gate
step was chained with `;`) and fixed in `5212545`.

## Budget key without the port (`bb56b17`, ADR-0014 D25 amendment in `near`, `9d20211`)

Murmur's autoban is process-wide per source address (`Meta::banCheck`, `qhAttempts[addr]` on the `Meta` singleton, shared by all virtual servers on
any port; v1.5.735, `Meta.cpp:775-797`). The budget is keyed by the resolved IP only, IPv4-mapped IPv6 still folded onto IPv4; the signature of
`reserve_address(SocketAddr)` is unchanged. This resolves the owner question left in the M-3 entry above. Fail-before: `ports_of_one_host_share_a_budget`
fails on a scratch copy with the port in the key.

## B15 - voice II (UDP)

- Built: `voice/datagram.rs` (`DatagramPath`: a connected UDP socket bound to the peer's family, or a `cfg(test)` in-memory pair whose `Link` can be
  cut and healed); `voice/udp.rs` (`UdpPolicy`, pure: optimistic start unless known broken, loss after more than 15 s without a good pong on UDP,
  recovery after two consecutive good pongs, an unanswered ping or an unknown pong resets the run, the last 4 pings outstanding, timestamps in
  milliseconds since the connection and strictly increasing; `ResyncRule`: upstream's 5 s rule); `voice/task.rs` (UDP send, a datagram arm last in
  the select so that incoming voice never delays the pacing, every datagram decrypted, pong handling, switch with bitrate recompute, resync request
  to the actor, crypt counters published); `VoiceCommand::PingTick` sent by the actor with each keep-alive tick; the voice task sends the first
  UDP ping when it starts. `ConnectionVoice` carries `udp_mode`, `udp_peer` and the per-bot `known_broken` flag (an `Arc<AtomicBool>` of the actor,
  in memory only). `UdpMode::TunnelOnly`, a transport without an address and a socket that cannot be bound give no UDP at all.
- Stats feed: `stats::CryptCounters` (per connection, written by the voice task) and `stats::PingSource` build the TCP `Ping` with the crypt counters
  and the TCP and UDP round-trip statistics (`udp_packets` and `tcp_packets` are the numbers of round trips measured, the variances are the squared
  deviations). **Deviation from the plan:** the writer builds the ping from a shared `PingSource` instead of the actor, because the barrier pings
  are built by the writer and Murmur stores what any ping reports (a zeroed barrier ping would overwrite the counters of the keep-alives).
  `WriterJob::Ping` carries the timestamp only. `BotStats::udp_rtt` describes the current connection (reset when the voice task starts).
- Finding while writing the tests: tokio's `UdpSocket::try_send` answers `WouldBlock` on a fresh socket until its driver has reported it writable,
  so the first ping and the first frames could be dropped. The socket therefore sends through a duplicate non-blocking descriptor
  (`try_clone`) and tokio is used for receiving.
- Not done in B15, by decision: `tunnel_packets_from_others_are_not_decrypted`. Incoming tunnel packets do not reach the voice task yet (the actor
  ignores `UdpTunnel`), so nothing could decrypt them; the test belongs with their routing in B16 (raw receive), where it guards the invariant.
  Also not done: a bot-level resync test over a real socket (the 5 s rule needs real seconds); the rule and the path to the actor are tested on
  the voice task (`resync_request_follows_upstream_5s_rule`, `a_long_outage_is_repaired_by_the_resync_through_the_actor`, which plays the server
  and the actor), and the actor's forwarding of `SendCryptSetup` is the B14 path (`an_empty_crypt_setup_from_the_server_is_answered_with_the_decrypt_iv`).
- Residual allocations: librumble's `encode_audio_frame`, `encode_ping` and `decrypt` allocate per datagram (the accepted residual of the plan,
  m-10); this crate allocates nothing per packet on the UDP path (reused receive buffer, no per-datagram `Vec`).
- Tests: `voice::udp` 13 (policy and resync rule), `voice::datagram` 5 (loopback round trip, only the server is heard, family match incl. IPv4-mapped,
  oversized datagram, memory link), `voice::udp_tests` 15 on the voice task under paused time (`udp_used_from_the_start`, `no_fallback_within_15s_grace`,
  `falls_back_after_15s_without_good_pong_at_start`, `mid_connection_break_falls_back_and_recovers`, `udp_pings_continue_while_on_tunnel`,
  `single_pong_on_lossy_path_does_not_switch_back`, `mismatched_pong_resets_consecutive_good`,
  `known_broken_server_starts_on_tunnel_after_reconnect_and_recovers`, `known_broken_is_not_persisted`, `bitrate_recomputed_on_transport_switch`,
  the crypt-counter, resync and outage tests), `io::writer` 1 (`keepalive_and_barrier_pings_carry_the_crypt_and_rtt_statistics`),
  `tests/voice_udp.rs` 3 on a real loopback socket (`udp_loopback_round_trip`, `tunnel_only_has_no_udp_socket_and_no_udp_ping`, a bot without a UDP
  address tunnels). `udp_voice_is_relayed` is registered `#[ignore]` in `conformance.rs` for CR2 (the fake has no UDP path); it waits for a UDP pong
  before the speaker plays. No test leaves files in `/tmp`.
- Fail-before (scratch copy, own target directory, script with `set -euo pipefail` and a check that it runs inside the copy, deleted afterwards): loss
  threshold 10 s fails 4 tests; recovery after one pong fails 7; no reset on an unknown pong fails 2; no reset on an unanswered ping fails 3; no pings
  while on the tunnel fails 7; no bitrate recompute on a switch fails `bitrate_recomputed_on_transport_switch`; the known-broken flag not kept fails 5;
  voice always on the tunnel fails 6; counters not published fails `crypt_counters_and_rtt_are_published_for_the_pings`; resync without spacing,
  without the quiet period or without noting good datagrams fails the resync tests (2 to 4 each); a zeroed ping statistic fails the writer test. A first
  attempt at the bitrate mutation was wrong (the real `replan` call stayed) and passed; the corrected mutation fails as listed.
- Gate: fmt, clippy `-p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings`, rustdoc `-D warnings`, whole `cargo test -p mumble-bot` (364 unit,
  33 ignored conformance, 18 + 4 + 2 + 54 + 25 + 33 + 32 + 12 + 3 integration/transcripts) and `cargo test -p mumble-bot-fake` (185) green. `Cargo.lock`
  unchanged, so no `cargo deny`.
- Not verified on Murmur: `udp_voice_is_relayed` and the whole UDP path against a real server (CR2). In particular the nonce behaviour after a long
  UDP outage during playback rests on the fake crypt peer of the tests.

## B16 - raw voice receive

- Built: `voice/receive.rs` (`VoicePacket { sender: SessionId, frame_number, opus: Bytes, is_terminator, context: u32 }` with a `Debug` that prints the
  audio's length only; `VoicePackets` with `recv`/`try_recv`; the crate-private `RawSink`), `Bot::voice_packets() -> Option<VoicePackets>` (the queue is
  handed out once, `None` when receive is off or already taken), `ResourceLimits::voice_packet_queue` (default 256, validated like the other queues),
  `BotStats::voice_packets_received` and `voice_packets_dropped`. The voice task forwards the audio of both paths to the sink: UDP datagrams (decrypted
  as in B15) and, new, tunnelled packets. The actor now routes `UdpTunnel` messages (it ignored them until B16) to the voice task through a bounded
  queue of its own (`VoiceLink::Running::tunnel`, capacity of the packet queue, drop and count when full); the task parses them with
  `decode_tunnel_packet_raw` (no decryption, crypt state and counters untouched; `tunnel_packets_from_others_are_not_decrypted` guards it, as B15 deferred).
  Without raw receive no tunnel queue exists and the actor queues nothing.
- Known sessions: the sink holds a `watch::Receiver` of the published `ServerState` snapshots (`Actor::state_tx.subscribe()`) and delivers a packet only when
  the sender is in the latest snapshot. Consequence, documented on `RawSink::deliver`: a user whose join the actor has not yet published is unknown, so the
  first packet of a talk spurt that races its `UserJoined` is lost (it needs the server's TCP `UserState` to lose a race against its own UDP voice). A
  dropped unknown-sender packet is not counted as a drop (it was never wanted); a datagram of an unknown sender still decrypts, so the crypt state stays
  in step. A consumer that dropped `VoicePackets` is silent (no count, no log).
- Ordering in the voice task: the datagram arm stays after the pacing arms (command, stop, prime, tick) and the new tunnel arm comes after it, so incoming
  voice never delays pacing and the UDP pongs that steer the transport are served before tunnelled packets. Not testable under paused time (processing
  takes no virtual time, so a wrong order shows no delay); it holds by the arm order and the comment on the select.
- Deviations and choices: the packet's `context` is the raw `u32` of the protocol (0 normal, 1 shout, 2 whisper, 3 channel listener) because the plan names
  no type; `VoicePackets::try_recv` returns `Option` (empty and closed are not told apart); the tunnel queue shares `voice_packet_queue` so that no second
  knob exists. Raw receive needs voice on the connection (a usable `CryptSetup`, a server of Mumble 1.5 or later): without it no packet arrives, as no
  voice session exists (documented on `VoiceReceive::Raw`). `Bot::play`'s doc, stale since B15, now says voice goes over UDP while it works. The fake needed
  no change: it already relays tunnelled voice to the other users of the channel.
- Tests: `voice::receive` 6 (known sessions with later joins and leaves, full queue with drop counts and recovery, the packet's fields, pings are no packets,
  a gone consumer, redacted `Debug`), `voice::receive_tests` 8 on the voice task under paused time (`tunnel_packets_from_others_are_not_decrypted`:
  plaintext tunnel packet delivered with the crypt counters and the resync request untouched, an encrypted datagram delivered and counted, the same plain
  packet as a datagram not delivered; `raw_receive_only_for_known_sessions_on_both_paths`, junk and Opus-less tunnel packets, a tunnelled ping is no UDP
  pong, a consumer that never reads, the task ends with the tunnel, the full tunnel queue counts, no tunnel without raw receive), config limits (zero and
  oversized `voice_packet_queue`), stats, `tests/voice.rs` 5 (the scenario `raw_receive_over_the_tunnel` on the fake and four bot-level tests: off by
  default and handed out once, 4 queued and 22 dropped of 26, a later joiner, reconnect), `tests/voice_udp.rs` 1 (`raw_receive_over_a_real_udp_socket`).
  No test leaves files in `/tmp`.
- Conformance for CR2, `#[ignore]` in `conformance.rs`: `raw_receive_over_the_tunnel` and `raw_receive_over_udp` (module `scenarios::voice`;
  `on_murmur_unrecorded!`, no transcript: they add bots whose joins would change the other scenarios' transcripts). With the three B14/B15 voice scenarios
  CR2 runs: `tunnel_voice_is_relayed`, `stopped_playback_ends_with_a_terminator`, `udp_voice_is_relayed`, `raw_receive_over_the_tunnel`,
  `raw_receive_over_udp` (the last two are the plan's "receiver bot in `VoiceReceive::Raw`" form of the first and third; the receivers use their own
  transport setting: `TunnelOnly` for the first, `Auto` for the second, which waits for a UDP pong before the speaker plays). They assert the session
  numbers against Murmur's (D9).
- Fail-before (scratch copy, own target directory, script with `set -euo pipefail` and a check that it runs inside the copy, deleted afterwards): decrypting
  tunnel packets fails 4 tests; no known-session check 2; a full queue not counted 2; UDP audio not delivered 2 (and the real-socket test); the tunnel
  queue's drops not counted 1; the actor ignoring `UdpTunnel` 4; `Raw` and `Off` swapped in `Bot` 5; a `Debug` that prints the audio 1.
- Gate: fmt, clippy `-p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings`, rustdoc `-D warnings`, whole `cargo test -p mumble-bot` (378 unit,
  35 ignored conformance, 18 + 4 + 2 + 54 + 25 + 33 + 32 + 17 + 4 integration/transcripts) and `cargo test -p mumble-bot-fake` (185) green. `Cargo.lock`
  unchanged, so no `cargo deny`.
- Not verified on Murmur: the two raw receive scenarios and the sender numbering (CR2). Not done: decoded receive, `forget_sender` (no decoder exists).

## CR2: conformance gate 2 (Murmur v1.5.939-0)

- Server: the same image as CR1 (`docker.io/mumblevoip/mumble-server:v1.5.939-0`, index digest `sha256:2373aaf071dfcea95b0d45bc2ddf6c10318674a313a7e4816e826e9ba4bca942`, present locally as
  `mirror.gcr.io/mumblevoip/mumble-server@sha256:2373...`); it announces `Murmur 1.5.939 running on Linux: Ubuntu 24.04.5 LTS`. One disposable container per run, TCP and UDP published on `127.0.0.1`
  only, a throw-away `MUMBLE_SUPERUSER_PASSWORD` generated at run time and removed with the container at the end, `MUMBLE_CONFIG_REMEMBERCHANNEL=false`, prepared by
  `examples/conformance_setup.rs`; the container was restarted before every test process (see the harness findings). Nothing else was pulled.
- Results, all on Murmur: the five voice scenarios (`tunnel_voice_is_relayed`, `stopped_playback_ends_with_a_terminator`, `udp_voice_is_relayed`, `raw_receive_over_the_tunnel`,
  `raw_receive_over_udp`) and `invalid_utf8_text_does_not_disconnect` passed on the first run, unchanged; new: `reconnect_storm_respects_attempt_budget` (12 bots, a cut every 10 s
  for five minutes), its control `reconnect_storm_without_a_budget_is_banned`, `udp_outage_below_the_grace_period_is_repaired` (8 s) and
  `udp_outage_beyond_the_grace_period_is_repaired` (22 s). Then the whole `--ignored` list (38 tests) was run twice: once with `MUMBLE_BOT_RECORD=1` (all 29 transcripts re-recorded in
  the M-5 format) and once comparing against the committed text: 38 of 38 green both times, no transcript changed between the two runs, no `Global ban` in the server log
  of either run. A full run takes about 25 minutes (CR1's 13 plus the storm and the outages). The control storm was run last, alone, on a fresh container.
- Transcripts: the content of every message is identical to CR1's recording; the only differences are the `-- barrier` markers and, in `handshake_burst`, the new `ServerSync` fields
  (`max_bandwidth=558000`, the image's welcome text `<br />Welcome to this server, running the official Mumble Docker image.<br />Enjoy your stay!<br />`). The old-format path of the
  checker is removed: a transcript is always compared whole.
- Divergences of the fake from Murmur, each a fix with evidence in its commit body:
  1. **Posted effects come after the barrier** (`5285bac`). Murmur sends the actor-less second `UserRemove` of a kick or ban, and the `ChannelRemove` of an emptied temporary channel,
     behind the barrier's pong, because the socket close and the removal are handled after the frames already read. The fake ran them inside the window unless `async_effects` was
     set; it is now the default (`async_effects(false)` keeps the synchronous model). Five tests fail on the old default against the re-recorded transcripts (`kick_applied`,
     `ban_applied`, `channel_ids_follow_the_highest_stored_id`, `temporary_channel_create_moves_the_creator_in`, and the new kick-barrier unit test). The M-5 question ("is the second
     `UserRemove` after the barrier?") is answered: yes.
  2. **`ServerSync.max_bandwidth`** (`c2be16c`): 558000, Murmur's own default, not the 72000 of pre-1.4 servers. **Rendering** of `max_bandwidth` and `welcome_text` in transcripts
     (`baba900`, the item deferred by the review fixes).
- Bot-side divergences: none. Murmur's behaviour in every scenario is what the bot expects.
- Facts settled:
  - **D9, session numbering**: confirmed. A tunnelled and a UDP packet carry the speaker's session as the server numbers it; the raw receivers assert it for both paths.
  - **Opus**: stereo packets (`packet_channels == 2`) and the terminator (one packet flagged, the last thing said, also after `stop()`) arrive on Murmur as sent, 25 frames plus the
    terminator, frame numbers `0, 2, 4, ...` over the tunnel and over UDP; Murmur relays them to a tunnel listener and, once its datagrams are known, to a UDP receiver.
  - **Invalid UTF-8**: confirmed. Murmur forwards a text with invalid UTF-8 verbatim; the bot repairs it (`h\u{fffd}\u{fffd}`), counts one repaired decode and keeps its connection.
  - **Nonce after a UDP outage**: observable with a UDP relay (the test drops both directions while the bot speaks). After 8 s (more than 256 lost datagrams, past the one-byte
    window of the IV) and after 22 s (the bot falls back to the tunnel after 15 s, then returns), Murmur logs `Requesting crypt-nonce resync`, the bot answers, UDP pings are answered
    again (three new pongs within 12 s and 18 s of the heal) and voice played afterwards reaches a listener, with no reconnect. The path that rested on the fake crypt peer is confirmed.
  - **Budget and autoban**: confirmed. 12 bots reconnecting through `process_default()` for five minutes stayed under 8 connections in any 120 s window and were never refused; the same
    storm without a budget was refused 76 times within a minute, so the test discriminates.
  - **Still unverified**: `HTMLFilter` for texts between the plain and the image limit, remembered channels (switched off by the container), whisper and shout contexts
    (`VoicePacket::context` is 0 in every scenario), a raw receiver whose first packet races its own `UserJoined`.
- Harness findings (test code, no bot or fake fault):
  - The connection budget is per process while Murmur counts per source address: a second test process started within 130 s of another (here the storm run, 98 s after a run
    with 14 connections) can exceed 10 connections within 120 s and be banned; the ban lasts 300 s and the bots' retries at the budget rate do not lift it. Restart the container between
    runs. The module docs say so.
  - The raw `Listener` never pinged, so Murmur dropped it after 30 s of silence (`Timeout` in the server log) and the 22 s outage test heard nothing afterwards. It pings every 5 s now.
  - The storm's own cut of a connection that is still in its handshake is a failed attempt by design; the test separates those from refusals.
- Commits: `5285bac` fix(fake) effects behind the barrier, `c2be16c` fix(fake) bandwidth default, `baba900` feat(fake) ServerSync rendering, `0ef3c76` test(bot) transcripts
  re-recorded and the old-format path removed, `46dc291` test(bot) storm, control and outage tests.
- Gate: `cargo fmt --check`, `cargo clippy -p mumble-bot -p mumble-bot-fake --all-targets -- -D warnings`, rustdoc with `-D warnings`, whole `cargo test -p mumble-bot` (378 unit, 18 +
  39 ignored conformance + 4 + 2 + 54 + 25 + 31 transcripts + 32 + 17 + 4 integration) and `cargo test -p mumble-bot-fake` (186) green. `Cargo.lock` unchanged.

## B17: live check, README, crate documentation

- `crates/mumble-bot/examples/live_check.rs` (`1465a52`): the manual, read-only check of the plan. Environment `MUMBLE_TEST_HOST` (required), `MUMBLE_TEST_PORT`
  (default 64738), `MUMBLE_TEST_USERNAME` (default `mumble-bot-check`), `MUMBLE_TEST_PASSWORD` (optional, never printed: the configuration is never formatted).
  Steps: `Bot::connect` (default process budget; `BotConfig::validate` refuses `SuperUser`, the example does not duplicate that), snapshot, `send_text` to the bot's own
  session (`NotRefused` expected), `user_comment` of itself (`Applied` or `NoEffect(Empty)` are both fine), `play` of one second of a generated square wave
  (about 436 Hz, amplitude 3000, `PlaybackEnd::SourceEnded` expected), `shutdown`. Every step is bounded by 30 s; a failure prints a message on the standard error stream and
  exits with 1. No `unwrap`/`expect`. Checked without a server only: a missing host and the user name `SuperUser` both fail before any connection is made. It was not run
  against any server (the owner's call).
- `README.md`: overview of `mumble-bot` (the `Bot` handle, configuration, commands and typed outcomes/errors, snapshots and events, playback and raw receive, the UDP/tunnel
  policy, the connection budget and why, the blob cache, statistics) and of `mumble-bot-fake`, how to run the tests, the conformance tests (restart the container between test
  processes, the ban control last and alone) and the live check. Every snippet is a doc test: `crates/mumble-bot/src/lib.rs` includes the README under `#[cfg(doctest)]`, the
  snippets are `no_run` except the fake-server one, which runs. Compiling them caught a real mistake in a first draft (a match on the non-exhaustive `EventsError`).
- `lib.rs` crate documentation lists the modules; the module and item documentation the README relies on was already complete.
- `CLAUDE.md`: commands block gains the rustdoc gate, the live check and the conformance commands.

## B18: integration check

Run at `f904e05` with `CARGO_BUILD_JOBS=2` and `AWS_LC_SYS_USE_SYSTEM=0`, nothing failed, so there are no fix commits.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy -p mumble-bot --all-targets -- -D warnings` | clean |
| `cargo clippy -p mumble-bot-fake --all-targets -- -D warnings` | clean |
| `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` | clean (both crates) |
| `cargo deny check` | exit 0: advisories, bans, licenses, sources ok (one warning: the `MPL-2.0` allowance in `deny.toml` is unused) |
| `cargo test -p mumble-bot` | 378 unit; integration `channel_commands` 18, `connect_loopback` 4, `identity_tls` 2, `lifecycle` 54, `text_and_blobs` 25, `transcripts` 31, `user_commands` 32, `voice` 17, `voice_udp` 4; `conformance` 0 run and 39 ignored (Murmur, done at CR2); 4 doc tests (the README snippets); 0 failed |
| `cargo test -p mumble-bot-fake` | 186 passed, 0 failed, 0 doc tests |
| `cargo test -p mumble-bot --lib --target x86_64-unknown-linux-musl` | the target was already listed by `rustup target list --installed`; 378 passed, 0 failed |

Not run: the Murmur conformance tests (docker; the CR2 log records 38 of 38 green; the file lists 39 ignored tests because the full run `--skip`s the ban control `reconnect_storm_without_a_budget_is_banned`, which CR2 ran on its own, as the module docs of `conformance.rs` require) and the live check (the owner's call).

### Deferred items open at the end of WP-B01

From the review fixes (reasons in the "Review fixes" section):

- **m-4**: `JoinChannel` and `CurrentChannel` are resolved in the handle, not in the actor; a new `CommandKind` and a change of the semantics of two public
  methods. Decide whether `send_text(CurrentChannel)` keeps its documented deviation.
- **m-5**: a dangling channel id on `UserState` is kept as is; needs a decision on how the state treats an unknown channel (keep, root, warn) and a rewrite of about
  thirty state tests.
- **m-6**: the unlimited lane can starve the limited lane; needs a scheduling policy (reserved FIFO slot or alternation) and a fairness test.
- **m-9**: the fake reads ahead through unbounded channels; bounding them changes the timing of every fake test.
- **Stale blob temporary files**: `*.tmp-<pid>-<n>` files left by a crash are never removed at start, because another bot of the same server may be writing one; needs an
  age rule.
- **Unverified Murmur facts (CR2)**: `HTMLFilter` for texts between the plain and the image limit, remembered channels (switched off in the container), whisper and
  shout contexts (`VoicePacket::context` is 0 in every scenario), and a raw receiver whose first packet races its own `UserJoined`. The same run against `v1.6.1001-0`
  (informative, D20) was not made.
- **Owner's call**: the live check against a real server; the choice, recorded at M-3, that the budget key has no port (ADR-0014 D25 amendment) is settled, but the
  unused `MPL-2.0` allowance in `deny.toml` is a warning the owner may want to prune.

## Final review fixes

Findings of `near/docs/plans/WP-B01-librumble-bot.final-review.md`; each fix is one commit with a test that fails without it (scratch copy of `git archive`, own target
directory).

| Finding | Commit | Fix |
| --- | --- | --- |
| F-1 | `5db656b` | Every UDP receive error is transient: a debug log and a one-second pause, then receiving goes on. Test through an error injected on the memory datagram path: the pongs after it are read and voice returns to UDP after two good ones. |
| F-2 | `f450482` | `VoiceTask::play` sends the reply first and ends the previous playback only when it was delivered; a cancelled play changes nothing. |
| F-6 | `9d61c8b` | `canonical` rewrites only an IPv4-mapped peer address, so the scope id and flow info of an IPv6 address survive. |
| F-5 | `9fabb0f` | Two of the 16 slots of the voice command channel are reserved: `Close` (awaited send within the shutdown wait) and `CryptSetup` (`notify_control`) use them, the hot-path commands stay `try_send` and stop two slots early. |
| F-4 | `7f1e030` | A packet that finds the tunnel queue full counts as dropped only if its sender, read from the wire format without decoding, is in the published snapshot. The `voice_packets_dropped` documentation says what it counts. |
| n-2 | `86d34b7` | `VoiceLink::close` and the clean close share one deadline; a shutdown takes at most two `shutdown_drain` (the in-flight drain, then one shared wait). Documented on `Timeouts::shutdown_drain`. |
| Stale blob files | `b4697ef` | The store task removes `*.tmp-*` files last modified more than an hour ago before it serves its queue; stored blobs are never touched. |
| F-3, n-1, n-3 | `1b8d15a` | README, `UdpMode::Auto` and the policy module give the real bound (first 5 s tick more than 15 s after the last good pong: up to 20 s) and the round-trip limitation; the README says the voice, UDP and raw-receive scenarios have no transcripts. Plan §3.8.1 corrected in `near` (`ea23eb2`). |

Not touched, as instructed: m-4, m-5, m-6, m-9.

Fail-before evidence is in each commit body. The F-6 test was run against the old rebuild placed inside `canonical`; the n-2 test against a `close` that restarts its wait at the call.

## Re-review fixes

Findings R-1 to R-4 of the re-review in `near/docs/plans/WP-B01-librumble-bot.final-review.md`.

| Finding | Commit | Fix |
| --- | --- | --- |
| R-1, R-2 | `cc643b8` | The first UDP receive error is retried at once; only an error that follows an error with no datagram in between pauses the receive for one second, and any datagram resets that state. The pause is cleared once it is over, so the receive arm registers no timer afterwards (a cancellation during the sleep keeps it). Tests: one error then immediate pongs, back-off limited to one attempt per second, pause cleared after the wait. |
| R-3 | test commit | Tests for the awaited `Close` on a completely full command channel (slot freed before the deadline, none freed), the single shutdown deadline with a stuck voice task and writer, and the receive back-off. |
| R-4 | docs commit | The README line is wrapped. |
