> Moved from the `near` repository (`docs/decisions/0014-librumble-bot.md` at `b6a213c`) on 2026-12-05: plans and decisions live in the repository they are about. Paths inside the text are the original ones in `near`; ADR numbers are kept as stable names.

# ADR-0014: librumble-bot, the deterministic bot layer (WP-B01)

**Status:** Accepted
**Date:** 2026-11-06
**Deciders:** Project owner
**Plan:** `docs/plans/WP-B01-librumble-bot.md` (rev. 6), review `WP-B01-librumble-bot.review.md`
**Amended:** 2026-11-06 after WP-L02 (ADR-0015): D3, D11, D13, D21, D24; D11 again for UDP recovery (plan rev. 5) and for loss detection after pymumble-typed (plan rev. 6)

## Context

ADR-0006 put the bot layer in a separate repository, `librumble-bot` (`MIT OR Apache-2.0`), on top of librumble,
which near uses by git rev. It proposed a trailing `Ping` barrier for command correlation and left the final strategy
to this plan. ADR-0012 recorded what librumble offers after WP-L01. The plan proposed the design decision by decision
(D1-D27). The adversary review found 2 blockers and 4 majors: a rate-limit mirror that still dropped messages, decode
errors that let any user disconnect the bots, text outcomes that claimed delivery, Murmur's autoban, events ahead of
snapshots, and tests resting on a home-made Murmur model. Rev. 2 answered them and rev. 3 applies the owner's answers.
Evidence (upstream Murmur and client at `08ac9b7`, simulations, protobuf checks) is in §2 of the plan.

## Decision

**Correlation and outcomes**
- **D1** Each command is followed by a `Ping` barrier. Commands are pipelined, up to 32 in flight. Every message
  between two pongs is attributed to the window's command: any `PermissionDenied` in the window is that command's and
  takes precedence; echoes are matched on the actor and on content. There are no per-command timeouts.
- **D2** User, channel and blob commands return `Result<Outcome<T>, CommandError>`, with
  `Outcome::{Applied, Denied, NoEffect(reason)}`. `NoEffect` is diagnosed from the state after the barrier. Text
  returns `TextOutcome::{NotRefused, Denied, TargetGone}`, because delivery itself is not observable.
- **D2b** Channel edits are sent as one command per field.
- **D5** Commands fail fast while disconnected; `wait_connected()` is offered; `connect` and `spawn` are both offered.
- **D9** User ids are the plain Mumble session numbers (`SessionId(u32)`), the same ones near, Mello and the MPS use.
  There is no epoch: other users keep their sessions across a reconnect of the bot. A command for a session or channel
  absent from the current state returns a definite `UserNotPresent` / `ChannelNotPresent`, and nothing is sent.

**Rate limit and connections**
- **D4** Client-side limiting uses an upper bound of the server's leaky bucket, anchored on barrier pongs. Groups of
  rate-limited commands are sent only when none is in flight. The bound is proven never to overflow a server that is
  configured no stricter than the client (defaults 1/s, burst 5). There are two lanes, rate-limited and unlimited.
- **D6** Backoff runs from 1 s to 60 s with equal jitter and resets after 60 s of stable connection. `SlowRetry` is
  the default for rejects. No state is re-applied after a reconnect.
- **D25** A process-wide connection-attempt budget applies per server host: 8 attempts per 120 s by default, every TCP
  attempt counted, waiting for a slot instead of connecting. It keeps Murmur's autoban from triggering.
- **D23** Timeouts follow the official client (`Settings.h:486-509`):
  - ping every 5 000 ms;
  - disconnect when a tick finds 4 keepalive pings unanswered; any pong resets the count;
  - connection timeout 30 000 ms per address (TCP + TLS);
  - handshake bounded by 5 000 ms × (4 + 1).

**State and events**
- **D7** State is published as `watch<Arc<ServerState>>` snapshots made of `Arc` entries.
- **D8** Events go out on `tokio::sync::broadcast`, which is bounded and reports `Lagged`. The actor is never
  back-pressured by consumers. A batch's snapshot is published before its events.
- **D27** `Connected` is emitted after the first post-sync `ServerConfig`.
- **D10** Blobs are fetched lazily, only on request. They are cached in memory (LRU, 8 MiB) and on disk under
  `BotConfig::blob_dir`, keyed by the hash Mumble announces, one subdirectory per server, written atomically. Known
  blobs are never requested again after a restart. Hashes are not verified, and no dependency is added.

**Voice**
- **D11** *(amended twice)* The bot starts like the official client and detects loss and recovery after
  pymumble-typed:
  - UDP is used optimistically from the start of each connection, as the official client does
    (`ServerHandler.cpp:120, 830`). The exception is a server where UDP was lost at the end of an earlier connection
    in the bot's runtime; that fact is kept in memory only and never persisted, because the probe is fast.
  - A UDP ping goes with every TCP ping (every 5 000 ms), on UDP and also on the TCP tunnel.
  - **Loss**, including a break mid-connection: while on UDP, no valid UDP pong for 15 s switches to the tunnel.
  - **Recovery**: while on the tunnel, two consecutive valid UDP pongs switch back to UDP.
  - With `UdpMode::TunnelOnly` (forced TCP) there is no UDP at all.

  The deviation from the official client is modelled **after pymumble-typed** (`network/ping.py:124-143`,
  `network/voice.py:176-190` at `efc27cd`), which tries to detect a failure mid-connection so as to always recover UDP
  when possible. The official client stops UDP pings once on the tunnel (`ServerHandler.cpp:631-644`) and decides on
  cumulative good counters (`:704-727`), so it neither notices a mid-connection break nor recovers. The bot adds a
  second pong before recovering, where pymumble switches on the first, so that a lossy path does not flap.
  rumble's confirm-first `UdpPolicy` is not used.
- **D12** Playback pulls 48 kHz s16le PCM from an `AsyncRead`, behind a `Playback` handle. One playback runs per bot,
  and it ends on disconnect.
- **D13** Encoding uses 20 ms frames, `Preset::Audio` and CBR. The channel count comes from configuration. The
  bitrate is the configured or server value minus upstream's overhead, with a floor of 8 kb/s and a ceiling of
  `MAX_OPUS_PAYLOAD × 8 / frame duration` (384 kb/s at 20 ms, 192 kb/s at 40 ms, 128 kb/s at 60 ms; librumble caps the Opus payload at 960 bytes, ADR-0015 D-L9). Below the minimum,
  playback reports `BandwidthTooLow`. A terminator is sent at the end, on stop and after an underrun.
- **D14** Voice receive is `Off` by default. `Raw` is implemented as the oracle of the conformance tests; nothing is
  decoded.
- **D15** The bot does not self-deafen: a deafened user is also muted, so the bot could not play.
- **D22** Legacy (pre-1.5) voice sending is deferred to a later work package. On such servers control works and
  voice reports `VoiceUnavailable(LegacyServer)`.

**Comments**
- **D26** The bot only offers `set_own_comment`. Murmur applies a comment reset sent for another user to the
  requester; that upstream behaviour is documented only, and nothing is reported upstream in the owner's name.

**Dependencies, repository, code reuse**
- **D17**
  - Approved for librumble-bot: `zeroize` 1.9 (a new decision) and direct `bytes` ≥ 1.12.1.
  - Already approved: `mumble-client` (git rev), `tokio`, `rustls` with its PEM API, `thiserror`, `tracing`; for tests,
    `tokio-rustls` and tokio's `test-util`.
  - Not used: `rand`, `tokio-util`, `futures`, `arc-swap`, `lru`, `sha1`.
- **D18** The repository follows near's conventions: edition 2024, Rust 1.97, version `0.0.0`, near's lints,
  `rustfmt.toml` and `deny.toml`.
- **D19** The `Connector` trait is public. The unpublished `mumble-bot-fake` crate (a multi-connection in-process
  Murmur) is reusable by near.
- **D21** The owner owns rumble and permits reusing rumble code in librumble-bot under librumble-bot's
  `MIT OR Apache-2.0` licence. Reused code names its rumble source. Not reused: the tunnel voice path,
  `ResyncPolicy`, and `UdpPolicy` (confirm-first; the owner judges it wrong compared with the official client, D11).

**librumble prerequisite**
- **D3** WP-L02 is a librumble work package with its own plan (`WP-L02-librumble-tunnel-and-decoding.md`). It is
  additive and non-breaking for rumble:
  - plaintext TCP-tunnel voice encode and decode;
  - `ClientType` (BOT) through `ConnectionOptions`;
  - lenient decoding as the C++ protobuf runtime does, only when strict decoding fails:
    - invalid UTF-8 in string fields becomes U+FFFD;
    - known fields with an unexpected wire type are ignored;
    - unknown groups are skipped;
    - the field table is generated from the proto descriptors;
    - repairs are counted by `repaired_decodes()`.

  Decided in ADR-0015.
- **D16** rumble's encrypted-tunnel bug and its confirm-first UDP policy get their own work item, WP-R02, planned
  after WP-L02.
- **D24** *(amended)* Murmur discards unknown fields of every parsed message before handling or forwarding it
  (`msg.DiscardUnknownFields()`, `Server.cpp:1864, 1878` at `08ac9b7`, present since at least 1.4.230). Through an
  upstream server, therefore, the only malformed input another user can get to the bot is invalid UTF-8 in a string
  field.
  - After WP-L02, librumble repairs that invalid UTF-8 to U+FFFD, as Murmur's `QString::fromUtf8` reads it. As
    hardening it also ignores wrong-wire-type fields and skips unknown groups, like the C++ runtime. Both only happen
    when strict decoding fails, and each repair is counted by `repaired_decodes()`.
  - A decode error that remains (truncation, bad varint, unbalanced group) cannot be forwarded by Murmur, whose own
    parser rejects such a message (`Server.cpp:1863`). It ends the connection, and the reconnect is charged to the
    connection budget.
  - The bot must not be deployed before its pin includes WP-L02 (task B13).

**Verification**
- **D20** A conformance run against a real Murmur is mandatory at gates CR1 (after B12) and CR2 (after B16). It uses
  the official image `docker.io/mumblevoip/mumble-server:v1.5.939-0` pinned by digest
  `sha256:2373aaf071dfcea95b0d45bc2ddf6c10318674a313a7e4816e826e9ba4bca942`, run only on the work machine.
  - Scenarios run unchanged against the fake and against Murmur, and transcripts recorded from Murmur are checked on
    every fake run.
  - The read-only live check stays optional.
  - Docker Hub is reachable through the agent proxy; the Docker daemon's proxy configuration is checked at CR1.

## Consequences

**Positive**
- Every command has a definite answer: no hanging futures and no FIFO poisoning. Denials are visible for every
  command, text included.
- Server-side rate-limit drops are prevented by construction. Reconnect storms of many bots cannot ban the near host.
- One user can no longer disconnect every bot with invalid UTF-8 (once WP-L02 is in).
- Session ids stay those of near and the MPS. Blobs survive restarts without SQLite.
- Real-server conformance is part of the acceptance, not optional.

**Negative**
- One extra `Ping` and one RTT per command. At saturation, rate-limited commands run slightly below the server's rate
  (≈ 0.96 msg/s at 60 ms RTT).
- Text delivery remains unobservable (a Mumble protocol limit).
- A session number reused by the server for a later user is indistinguishable, as in Python.
- The on-disk blob cache is not size-bounded and its hashes are not verified (per-server directories limit poisoning).
- An external container image enters the test process (work machine only). The fake server is a large test asset to
  keep aligned through the transcripts.
- The bot depends on WP-L02 before production use.

## Alternatives considered

The plan's §10 lists the options of every decision. Rejected among others:
- C1/C3/C4 correlation and one-command-in-flight;
- the rev. 1 bucket mirror with a token margin;
- epoch-scoped user ids;
- in-memory-only blobs;
- per-bot backoff without a shared budget;
- skipping undecodable frames;
- `clear_user_comment` for other users;
- self-deafening.

## Open

- Legacy (pre-1.5) voice sending: a later work package (D22).
- rumble tunnel bug and UDP policy: WP-R02, planned after WP-L02 (D16).
- ~~Remembering "UDP broken" across process restarts~~ — resolved (owner): memory only, never persisted; UDP pings
  continue on the tunnel, so loss and recovery are detected at runtime (D11).
- SHA-1 verification of on-disk blobs: would need `aws-lc-rs` as a direct dependency; not planned.

**Owner confirmation (2026-11-06):** switching back to UDP requires two consecutive good pongs (deviation from pymumble-typed's single pong, to avoid flapping on lossy paths).

**Amendment (D25, found during B8/B9):** the default budget is 8 attempts per **130 s**, i.e. Murmur's autoban timeframe (120 s, counted inclusively, `Meta.cpp:131-134, 1001-1020`) plus a 10 s margin for jitter; with exactly 120 s two back-to-back bursts of 8 reach 16 > 10 inside Murmur's window (reproduced against the fake server). librumble-bot `b5c7a33`.

**Amendment (D25, review fixes M-3 and m-1):** a slot is dated when the TCP connect completes, not when it is reserved. Murmur counts an attempt when it accepts the connection, which a lost SYN can delay by up to the 30 s connect timeout, and the accept is never later than the completion of our connect; a connect that fails or is abandoned is dated when it ends. Until then the slot is pending: it counts against the limit and has no date. The budget is keyed by the resolved IP address alone, the port left out (IPv4-mapped IPv6 folded onto IPv4), instead of the host string: Murmur's autoban is process-wide per source address (`Meta::banCheck` keeps `qhAttempts[addr]` on the `Meta` singleton, shared by all virtual servers on any port), so bots that connect to several ports of one host share one budget. A connector without addresses keys by host name. The default stays 8 attempts per 130 s.

**Amendment (2026-11-08, accepted; WP-B02, ADR-0023):** before near's Mumble work package depends on the crate,
`join_channel` and `send_text(CurrentChannel)` resolve the bot's own session and current channel in the actor when the
command is accepted (review item m-4: no command built from a previous connection's session can act on another user),
and up to the bucket's burst of the 32-command window is reserved for the rate-limited lane while it holds a live command (waiting for its bucket included), and the limited lane is dispatched before the unlimited one (m-6: blob
requests can no longer delay texts and the bot's own moves without bound). WP-B02 also fixes a request dropped
when more than 64 arrive at once (the request read past the batch limit). Public signatures are unchanged.

**Amendment (2026-12-06, accepted; WP-B03, `docs/plans/WP-B03-librumble-l03-alignment.md`):** the owner gave the go on
2026-12-05 ("ci sono potenziali conflitti coi lavori in corso? altrimenti per me puoi procedere anche ora"; ADR-0050
D-10 of librumble: the bot aligns to WP-L03 only when the owner says so) and answered the six decisions of the plan on
2026-12-06.

- **D23, time rules.** The connect window, the handshake bound and the keep-alive are librumble's from WP-B03 on
  (`mumble_client::connect::connect_address`, `Connection::establish`, `ping::KeepAlive`; ADR-0050 D-1 A). The bot
  keeps its DNS timeout, its address loop with the per-address outer window, the budget reservation and the rule "next
  address after any error". The bot leaves librumble's overall deadline `Timeouts::deadline` unset (ADR-0050 D-7).
  The bot's public API is unchanged.
- **B03-1 C** ("correggi la libreria se è un difetto della libreria": fix the library if it is a defect of the
  library). The defect is the bot's own, so it is fixed in the bot: every deadline computed from a configured duration
  goes through one private helper, `clock::deadline`, which limits the duration to `MAX_WAIT` (30 years). A duration of
  30 years or more means "never", as it does for every tokio timer and every librumble timer, whose constants are
  private; the bot keeps its own `MAX_WAIT`. `validate` is unchanged and refuses no value it accepted before.
- **B03-2 A.** near sets no timeout and no overall deadline.
- **B03-3 B.** `dial` and `establish_with` log the library's error, with its stage, at debug level before mapping it.
- **B03-4 A.** A configurable closed set of TLS key-exchange groups is librumble work, done by the rumble session with
  the owner's go; recorded as F-B03-4 (`docs/FOLLOW-UPS.md`). WP-B03 does not change librumble.
- **B03-5 A, split.** D13: the UDP voice path no longer allocates per datagram (WP-L04's `_into` and `_raw_ref`
  functions, with allocation-count tests). The copy a delivered raw packet owns stays as residual R-3, follow-up
  F-B03-7: it reaches zero only through a change of the public API.
- **B03-6 B.** The librumble pin moves to `6132f2e` (WP-L03 and WP-L04) in one move.
- Register of the bot's open items: `docs/FOLLOW-UPS.md`, in the columns and status legend of near's register.

**Amendment (2026-12-06, WP-B03; corrects the D25 amendment above, which is kept as written):** Murmur counts an
attempt in `Meta::banCheck`, called from `Server::newClient` on the queued `newConnection` signal, before the TLS
handshake. For a completed connect the client's TCP completion comes first, then the server's accept, then the queued
`newClient`: Murmur's date is slightly *later* than the moment the bot marks, not "never later". The 130 s window (the
timeframe plus 10 s) absorbs the lag; behaviour is unchanged. A connect that failed or was abandoned has no accept after
its end, so dating it at its end stays safe. The texts of `budget`, `ConnectMark::connected` and the README are
corrected in the same change.

**Amendment (2026-12-06, accepted; WP-B04, `docs/plans/WP-B04-librumble-l05-alignment.md`; amends D11):** the owner
chose on 2026-12-06 to align the bot to librumble WP-L05 as a package of its own (ADR-0052 D-9 of librumble: the bot
aligns only when the owner says so) and answered the decisions of the plan with "Come raccomandato" (as recommended).

- **B04-1 A, D11's own rule is replaced by librumble's.** The voice task runs
  `mumble_client::transport::TransportPolicy` and `mumble_client::voice::ResyncRule` (ADR-0052). The bot's `UdpPolicy`,
  its resync rule and the thresholds of 15 s and two consecutive pongs go; the owner's confirmation of 2026-11-06 (two
  consecutive pongs) is superseded. The rule is the official client's counters, read at the keep-alive pongs, with the
  two additions of ADR-0052 (detection of a break mid-connection, and the ping gate):
  - the connection starts on UDP, or on the tunnel when the in-memory mark is set;
  - loss: a direction whose count has not risen for more than 20 s with at least four UDP pings attempted, which is
    about 20 s into a path broken from the start and 15-30 s after a break (one tick of slack: whether the server has
    counted a tick's UDP ping when it answers that tick's TCP ping is a race, and the voice task reads a pong before
    a datagram that is ready in the same poll, a second source of the same lag);
  - return: at least four datagrams each way since the fallback, 15-25 s after the server decrypts the bot's datagrams
    again; a server may take longer to resume after a break (Murmur 1.5.939 answered no UDP ping for about 20 s after
    the heal in two runs, so there the return came about 30 s after the heal);
  - a stall or a suspend is no loss (the ping gate); a UDP round trip longer than a tick still returns;
  - the thresholds do not scale with `ping_interval`.
  The documented behaviour of `UdpMode::Auto` changes; the bot's public API does not.
- **The mark.** The mark stays in memory only, with a changed premise: it is set only when a direction never rose in a
  connection, is cleared at a return, and a break mid-connection does not set it. The probe from a remembered-broken
  start takes 15-25 s (5-10 s before). Only the first connection of a process pays the 20 s loss (ADR-0052 R-3); a
  mistaken mark costs one probe. Persisting it needs a key and a store the bot does not have, and would be a new
  decision.
- **B04-2 A, keep-alive pongs only.** The actor hands the server's `good` count of the keep-alive pongs to the voice
  task (barrier, unknown and lost pongs are not handed over, so a burst of barrier pongs cannot crowd out the control
  reserve of the voice channel). The UDP ping is asked for before the TCP ping of the same tick, as the official client
  and the library's integration note do.
- **B04-3 A, `TunnelOnly` and connections without a UDP path have no policy.** There is no UDP ping, voice goes through
  the tunnel and Murmur, which never learns a UDP address for such a bot, already sends its voice over TCP.
- **P-1, no tunnelled ping.** The tunnelled ping is the consumer's choice (ADR-0052 D-10, amended by the owner in
  librumble, #7). The bot never sends it, whatever its configuration, and ignores `PingPlan::tunnel`: it behaves as the
  official client. The limitation that follows is the official client's: when UDP fails only from the server to the bot,
  Murmur keeps sending incoming voice to the dead UDP path until the bot sends a tunnelled message. A bot that plays
  moves the downstream to TCP with its first tunnelled frame; a listen-only bot (`VoiceReceive::Raw`, never plays)
  receives no raw packets during such a fallback. near's bots receive no voice and are not affected. Follow-up F-B04-2.
- **Conformance.** The relay outage that must be repaired goes from 22 s to 35 s, since the fallback takes 15-30 s.
- **Follow-ups.** F-B04-1 (the transport state is not exposed) and F-B04-2 (the limitation above), both *watch*, in
  `docs/FOLLOW-UPS.md`.

**Amendment (2026-12-12, accepted; WP-B05, `docs/plans/WP-B05-review-fixes-wave-1.md`, revision 2):** the owner accepted
the plan of the bot's wave 1 of the 2026-12-11 review fixes and answered its decisions on 2026-12-12. The plan is the
detailed record; this amendment names what binds later work.

- **Server certificate (owner, 2026-12-11 and 2026-12-12).** The bot verifies the server certificate like the official
  Mumble client: a valid PKIX chain is accepted, otherwise a pinned certificate; pins are `sha256:<hex>` over the DER of
  the leaf (librumble ADR-0058 D-1 (d), D-14 (B): librumble decides no policy, the bot does). The bot stores nothing on
  disk: it receives pins and roots in `BotConfig::trust` (`Option<ServerTrust>`) and reports the presented fingerprint
  in the outcome of a connection (`ConnectionInfo::server_certificate`) and in the error of a refused one
  (`ConnectError::UntrustedCertificate`), so that near stores it per instance.
- **B05-1.** A changed certificate (a pin is known, the chain is not valid, the fingerprint differs) is refused with the
  presented fingerprint, and the bot **stops**: no retry, whatever `ReconnectPolicy` says, and no restart by itself. A
  person accepts the new fingerprint in near and restarts the bot by hand; the next start passes the new pin.
- **B05-2.** A per-instance first-use policy, `FirstUse::Accept` or `FirstUse::Refuse`; `Refuse` refuses before the
  password leaves and reports the fingerprint. near will choose `Refuse`.
- **B05-11.** Without a trust configuration the bot behaves as before (accepts, reports the fingerprint as
  `TrustBasis::NotChecked`) and remembers nothing; the pin is remembered in memory only when a `ServerTrust` is passed.
  Reason (owner): nothing is built or deployed until librumble, librumble-bot, near and rumble are all done, so the
  interim does not matter.
- **B05-12.** A PKIX-valid renewed certificate is accepted (PKIX first) and the remembered pin is replaced and reported,
  so that near stores it.
- **The latch and its limit.** A connector remembers in memory, per server, the pin it accepted as first use or by a
  valid chain, and from then on refuses a different invalid certificate. The memory lasts as long as the connector:
  after a restart of near the protection rests only on the pins near passes. `FirstUse::Accept` trusts the first
  certificate a connector sees (accepted residual).
- **B05-3, B05-4.** PKIX roots come from near's configuration; no new dependency. The report is a field of
  `ConnectionInfo` and a provided `Connector::connect_checked`; a connector that wraps another must forward it.
- **B05-5, B05-9, B05-10.** A `UserState` or a link to an unknown channel never leaves a dangling id (the rule of
  channels); the fake's channels are justified and offer an opt-in bounded queue; the small WP-L06 helpers are adopted.
- **B05-6.** The actor's `select!` is `biased`: requests, tasks, keep-alive, timers first, then inbound, voice and blob
  reads; a dead tick first drains the inbound already queued.
- **B05-8.** The bandwidth reaches the voice task through a `watch` channel (latest value, never queued, never dropped).
- **B05-7.** The blob directory of each server is capped (default 256 MiB, 90 % hysteresis), and server directories
  unused for 30 days are removed; the bound is per server directory times the servers used in the last 30 days
  (accepted residual).
- **Wave 2.** M4, B4, B6-B8 stay for wave 2 (breaking); `CheckedTransport` may be folded into `Transport` then.

**Amendment (2026-12-12, WP-B05 revision 3):** the owner added four requests of near's WP-N31: a lossless certificate
outcome (`Bot::watch_certificate`, a `watch` channel written before the matching event), a generic failure record
without the fingerprint (details under the target `mumble_bot::trust`), a pin remembered from a valid chain that only
classifies (the next attempt needs a valid chain; `UntrustedReason::NoLongerValid` when the same leaf no longer
validates; a first-use pin keeps accepting its leaf), and the server pin printed by the conformance setup. This replaces
the part of the 2026-12-12 amendment that held a server to the pin of an earlier valid chain.

**Amendment (2026-12-12, accepted; WP-B06, `docs/plans/WP-B06-review-fixes-wave-2.md`, revision 2):** the owner accepted the
plan and every decision as recommended in revision 2 (D-1 (A), D-2 (A), D-3 (A), D-4 (A), D-5 (B), D-6 (A), D-8, D-9 (B),
D-11 (A)), with these additions and clarifications.

- **One breaking release of the bot** (D-1 (A)): the bot-only items first (lane 1), then the move to librumble WP-L07 (lane 2).
  Version tags are placed by the owner, never by an agent (D-10).
- **No librumble type in the public API** (M4, D-2 (A), D-3 (A)): the bot's own `TextLimits` and `LimitRejection` (`Unknown`
  without payload, so the enum stays `Copy`); `ResourceLimits::frame_limit_bytes` replaces `FrameLimit`, its bounds derived
  from librumble's constants.
- **Typed protocol errors, and bot defects apart** (B4, D-5 (B)): `ProtocolError` (`#[non_exhaustive]`, opaque source);
  `DisconnectReason::Internal` and `ConnectError::Internal` are separate variants, so a defect of the bot never reads as
  a fault of the server.
- **`Transport` carries the certificate report** (F5, D-1): `CheckedTransport` and `Connector::connect_checked` are removed,
  which supersedes B05-3/B05-4 on that point: a connector that wraps another forwards `connect` and so forwards the report.
- **`create_channel` takes a `ChannelLifetime`** (B8, D-4 (A)); the `set_*(bool)` setters keep `bool`.
- **Dependency decision (D-7 (A)):** `tokio`'s `rt-multi-thread` feature, in `[dev-dependencies]` only, for the
  deterministic test of the shutdown race. No new package; the lockfile does not gain one.
- **Handshake limits** (HL, D-8): the bot passes `HandshakeLimits` built from `ResourceLimits` unchanged (`max_users`,
  `max_channels`, and `inbound_bytes` as the byte bound of the state before the sync); the memory limit stays 16 MiB.
- **Retry after a limit refusal** (RL, D-11 (A)): a handshake refused by a limit follows `ReconnectPolicy::on_reject`
  (default `SlowRetry`, the maximum delay), like a configuration reject.
- **No credentials test in the bot** (D-9 (B)): the wiping is librumble's.
