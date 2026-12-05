> Moved from the `near` repository (`docs/plans/WP-B01-librumble-bot.review.md` at `b6a213c`) on 2026-12-05: plans and decisions live in the repository they are about. Paths inside the text are the original ones in `near`; ADR numbers are kept as stable names.

# WP-B01 — adversarial review (revision 1 of the plan)

**Reviewer:** adversary, fresh context. **Plan reviewed:** `docs/plans/WP-B01-librumble-bot.md`, revision 1.
**Sources checked:** upstream Murmur at `08ac9b7` (`Messages.cpp`, `Server.cpp`, `ServerUser.cpp`, `Connection.cpp`,
`Meta.cpp`, `ServerHandler.cpp`, in the planner's scratch copy), librumble `67c1594`, rumble `96284a6`, pymumble-typed
`efc27cd`, `mello-backend` `mello/backend/clients/mumble/`, ADR-0006/0011/0012, `mumble-bot-layer.md`,
`backend-inventory.md` §5.3-5.4, `protocol-and-plugins.md` §3.
**Experiments** (scratch `…/scratchpad/adversary-WP-B01/`, nothing installed, `CARGO_BUILD_JOBS=2`):
- `sim/bucket.py`, `sim/burst.py`, `sim/fix.py`, `sim/anchor.py`: an exact Python copy of Murmur's
  `LeakyBucket::ratelimit` (`ServerUser.cpp:166-228`) driven by the plan's client-side mirror with network jitter.
- `opusbench/` (release build against librumble `mumble-client`, `default-features = false`): Opus encode cost per
  20 ms frame, and decoding a `TextMessage` with invalid UTF-8 through `mumble_client::message::read_message`.

Summary: **2 blockers, 4 majors, 17 minors.** The Ping barrier itself holds up against Murmur (see "Checked and
found sound"). The problems are around it: the rate-limit mirror, what `Applied` means for text, the decode-error
policy, reconnect behaviour towards Murmur's autoban, snapshot/event ordering, and how much the tests rely on a
home-made model of Murmur.

---

## Blockers

### B-1 — The rate-limit mirror with a 1-token margin does not stop server drops; bursts of texts lose messages

**Claim (plan §2.4, §3.4.1 step 3, D4, §9 risk row 2):** an exact copy of Murmur's leaky bucket, with a safety
margin of 1 token, turns server drops into delays ("messages beyond the burst are **delayed** instead of silently
dropped"); any drop left over is reported as `NoEffect(Unexplained)`.

**Evidence:** Murmur's bucket depends on **arrival** times. It drains `elapsed_ms × rate / 1000` with integer
division, and restarts its timer only when at least one token drained (`ServerUser.cpp:197-212`). The mirror runs on
**send** times. Under steady load the mirror sends at the exact millisecond its own bucket frees a token. If the
server sees that interval 1 ms shorter (999 ms), it drains 0 tokens and its bucket is still full. A token margin
only shifts the level where both buckets sit; it does not stop the gap from growing. Simulation (`sim/bucket.py`,
`sim/burst.py`: one-way delay 30 ms + uniform jitter, TCP order kept, exact Murmur algorithm on both sides):

| Load | Jitter | Server drops |
| --- | --- | --- |
| burst of 10 texts after an idle minute | 0-5 ms | ≥ 1 drop in 56 % of runs |
| burst of 10 | 0-40 ms | ≥ 1 drop in 70 % of runs |
| burst of 20 | 0-40 ms | 3.5 drops on average, every run |
| sustained at the mirror's maximum rate | 1 ms | 12 % of messages |
| sustained at the mirror's maximum rate | 0-40 ms | 26 % of messages, the same with margin 2 |
| any, zero jitter (sanity check) | 0 | 0 |

**Failure scenario:** a plugin answers `!queue` with 12 text messages (typical once a listing is split to fit
`message_length`). Four go out at once and the rest are paced at exactly 1/s. On a normal Internet path one or more
are dropped silently by Murmur (`Messages.cpp:1646`, `RATELIMIT` returns without a reply). Because of M-1, each one
is reported as `Applied`.

**Resolution:**
- Make the mirror conservative in **time**, not in tokens. Simulated options (`sim/fix.py`, `sim/anchor.py`):
  - Rate padding (e.g. drain as if the clock ran 5-10 % slower) removes drops caused by jitter. It still drops
    after delay spikes (8/200 with 5 % of packets delayed by 400 ms).
  - **Pong-anchored** mirror: apply each limited message to the mirror at the time its barrier pong is
    **received** (the latest time the server can have processed it), and send a new limited message only if
    `level(now) + in_flight_limited + 1 ≤ burst`. Result: 0 drops in all runs, including 20 % spikes of 400 ms
    and no token margin. Throughput was about 0.93 msg/s, against 1 msg/s for the plan's mirror. The barrier
    already gives the data this needs.
- Add a property test: the Murmur bucket fed by arrival times = send times + random delays (order kept) must see
  zero drops under saturating load. The test row `burst_of_texts_is_delayed_not_dropped` uses the fake over
  `duplex` with no delay, so it cannot catch this.
- Correct D4 and the risk table. Until a conservative mirror is proven, they must not claim delayed-not-dropped.

### B-2 — D24 ("decode error ⇒ tear down") lets any user on the server disconnect every bot, and with B-3/M-2 get the host IP-banned

**Claim (§3.11 last paragraph, D24):** a frame that does not decode ends the connection, and the reconnect rebuilds
the cache.

**Evidence:**
- Murmur forwards client bytes verbatim. In `msgTextMessage` the text goes into a `QString`, but
  `msg.set_message` is called only `if (changed)` (`Messages.cpp:1664-1676`). `changed` stays `false` when HTML is
  allowed (the default) and the length is within limits (`Server.cpp:2497-2520`). The `msg` object, with the
  sender's original bytes, is then sent to every recipient (`:1781-1786`). `Mumble.proto` is `proto2`, and in a
  release build C++ protobuf does not reject invalid UTF-8 in proto2 `string` fields. The same verbatim forwarding
  applies to a short `UserState.comment` (`:913-930`, `msg` forwarded at `:1210-1228`) and to a `ChannelState.name`
  or `description` (`:1342-1358`, `:1600-1605`).
- librumble decodes with prost, which rejects invalid UTF-8 in every `string` field. Verified:
  `opusbench/src/bin/utf8.rs` prints
  `Err(Decode(DecodeError { description: InvalidString, stack: [("TextMessage", "message")] }))` for a
  `TextMessage` with the bytes `68 ff fe`.

**Failure scenario:** a user with a modified client (or any library that sends raw bytes) posts one `TextMessage`
with invalid UTF-8 to the bot's channel. Every Mello bot in that channel decodes the frame, fails, and tears down
with `DisconnectReason::Protocol`. Playback ends, all in-flight commands fail, near reloads the MPS. Repeating it
every few seconds keeps the bots offline. Each reconnect is a new TCP connection that counts towards Murmur's
autoban (M-2): more than 10 connections from the Mello host in 120 s ban that IP for 300 s, for every bot on that
server. A channel renamed to invalid UTF-8 does the same through a broadcast `ChannelState`.

**Resolution:** a decode error must not be fatal by default.
- Preferred: a librumble change (fold it into WP-L02) that decodes `string` fields lossily (U+FFFD), as Qt does on
  the server, or that falls back to a lossy decode when strict decoding fails. The state then stays exact and
  nothing is skipped.
- Alternatively, at minimum: skip and count undecodable frames whose type carries no cache state (`TextMessage`,
  `PermissionDenied`, `Ping`, `ServerConfig`, …). For `UserState`/`ChannelState` that fail to decode, prefer a
  lossy fallback over teardown.
- Add a scripted-fake test `invalid_utf8_text_does_not_disconnect`. Record the Python behaviour, which was not
  checked here, under §5.

---

## Majors

### M-1 — `send_text` reports `Applied` for every silent server drop (rate limit, filter, unknown target)

**Claim (§2.2 table row "text", §3.4.3 row `send_text`, §9):** the silent text paths yield `NoEffect`, and
"a residual drop is reported as `NoEffect(Unexplained)`, not hidden".

**Evidence:** the `send_text` rule in §3.4.3 is "`Applied` when no denial and target still present after the
window", and the only `NoEffect` it gives is `TargetGone`. A successful text has no echo: Murmur removes the sender
from the recipients (`Messages.cpp:1777-1778`). Delivered, rate-limited (`:1646`), filter-dropped
(`textMessageFilterSig` result 2, `:1659-1661`) and empty-after-filtering (`:1671-1673`) produce the same empty
window. §2.2 and §3.4.3 contradict each other, and the W8 row of §3.4.6 ("barrier makes denials visible") only
covers denials.

**Failure scenario:** together with B-1, a plugin's reply is lost and near logs it as delivered. near cannot
retry what it believes succeeded.

**Resolution:**
- State that text delivery cannot be confirmed: name the success variant for text something like
  `NotRefused`/`Accepted` (or document that `Applied` means "not refused" for text), and remove the text row from
  §2.2's `NoEffect` list.
- Make B-1's mirror conservative enough that rate-limit drops do not happen. That is the only lever, because no
  self-echo exists.
- Add a test `text_rate_limited_drop_is_indistinguishable` that documents the limit.

### M-2 — Reconnection ignores Murmur's autoban; with more than 10 bots per server, or 2 rejected bots, the Mello host bans itself

**Claim (§3.3, D6):** per-bot exponential backoff 1 → 60 s with jitter, `RejectPolicy::Retry` by default.

**Evidence:**
- `Meta::banCheck` records **every** TCP connection per source IP (`Server.cpp:1434`, `Meta.cpp:1001-1020`).
  Successful connections count by default (`bBanSuccessful = true`, `Meta.cpp:134`; `successfulConnectionFrom`
  clears the list only when it is `false`, `:987-998`).
- More than `autobanAttempts = 10` connections within `autobanTimeframe = 120` s ban the IP for `autobanTime = 300`
  s (`Meta.cpp:131-133`), across all virtual servers.

**Failure scenarios:**
1. 11 or more bots on one Murmur (the plan's goal is many bots per process). After a server restart or a network
   blip they all reconnect within about 1 s, which bans the host for 5 min. When the ban expires they all retry
   within the 60 s cap and are banned again: a loop.
2. Two bots with a wrong server password under `RejectPolicy::Retry` make about 7 attempts each in 120 s, which
   also bans the host.
3. B-2 used as a trigger.

Python has the same weakness (and restores bots sequentially at boot), but near's goal is more bots per process.

**Resolution:**
- Add a **process-wide connection-attempt budget per server address** (shared by all bots of a `BotConfig`
  host/port, e.g. a small limiter passed through `BotConfig` or a `BotGroup`). Default ≤ 8 connections per 120 s,
  configurable.
- Make `RejectPolicy::Stop` the default for the configuration rejects (`WrongServerPW`, `WrongUserPW`,
  `InvalidUsername`, `NoCertificate`), or back off to the cap immediately after a reject.
- Document the constraint for near's restore-on-boot.
- Add a test `reconnect_storm_respects_attempt_budget` (many bots against one fake, paused time).

### M-3 — Events can be ahead of the published snapshot; "event, then `Bot::state()`" sees older state

**Claim (§3.5.3, §3.5.4):** the snapshot is published "at the end of each inbox batch (up to 64 messages)" and
before a command resolves. Events carry `seq`, and `ServerState::seq` is the seq of the last event reflected in the
snapshot.

**Evidence:** events are produced per message while the snapshot is published per batch. The plan never says the
batch's events are held back until the batch's snapshot is published. A `broadcast` receiver can therefore get
`ChannelCreated{c}` (seq 101) and `UserUpdated{channel: c}` (seq 102) while `Bot::state().seq()` is still 100.

**Failure scenario:** near's MPS projection handles `UserUpdated` by resolving the user's channel through
`bot.state().channel(c)` and gets `None`. The sends to the MPS then become non-deterministic (they depend on batch
boundaries). Paused-time tests run deterministically and will not show it.

**Resolution:** within a batch, apply all messages, publish the snapshot, then broadcast the batch's events. State
the invariant: every event a receiver sees satisfies `event.seq ≤ bot.state().seq()`. Add a test
`event_never_ahead_of_snapshot`.

### M-4 — The tests check the bot against a home-made Murmur model; real-server conformance is optional

**Claim (§6.2, §7 B6/B9/B11, D20):** `mumble-bot-fake` reimplements Murmur's semantics: permissions, the rate
limiter, `UserState`, `UserRemove`, `ChannelState`/`ChannelRemove` cascade, text, blobs, tunnel voice. Each
behaviour cites its upstream line. Container tests are "opt-in only".

**Evidence:** three tasks (B6, B9, B11) build what amounts to a second Murmur, written from the same reading of the
source as the plan. If that reading is wrong, the plan and the fake are wrong in the same way and the tests pass.
This review found three places where the reading was incomplete:
- B-2: verbatim byte forwarding.
- `setComment(*uSource, …)` at `Messages.cpp:1037`: clearing another user's comment clears the **requester's**
  comment (m-1).
- The arrival-time semantics of the bucket (B-1).

The live check is read-only, so it cannot test any denial, echo or no-op rule. `docker` is installed on the work
machine, so a disposable `mumblevoip/mumble-server` is a practical option, subject to the owner's approval of the
external image.

**Failure scenario:** a correlation rule that is wrong against real Murmur (for example a field the server
normalises, or a silent path missed) ships green. The cost of the fake (likely as large as the library) keeps
growing in tech debt.

**Resolution:**
- Make a real-Murmur conformance suite **mandatory** before B10/B12 are accepted: the §6.3 correlation list against
  a container, run once by the owner or an agent with the image approved.
- Reduce the fake to a scripted transcript player plus the few stateful pieces the lifecycle tests need. Where
  possible, record transcripts from the real server.
- If the semantic fake is kept, size B6/B9/B11 explicitly and treat them as the largest tasks.

---

## Minors

**m-1 — `set_comment(other, "")` clears the bot's own comment on upstream Murmur.** `Messages.cpp:1036-1037` calls
`setComment(*uSource, comment)`, not `*pDstServerUser`. The broadcast still says the target's comment was cleared
(`msg.session = pDst`). Under the plan's matcher (§3.4.3) the outcome is `Applied`. The cache then diverges: the
target is shown without a comment it still has, and the bot's own comment is gone on the server without the cache
knowing. Mello reaches this through `UserService.ChangeDescription` (`common/sessions.py:131-135`). Resolution:
document it in §1.4 and §5. Either refuse `set_comment` on other users or, after `Applied`, mark the bot's own
comment as unknown; report it upstream.

**m-2 — The report-before-pong guarantee depends on batching.** §3.4.1 step 4 relies on a `biased` select that
polls writer reports before the inbox. §3.5.3 drains up to 64 inbox messages per wake. A drain loop using
`try_recv` can pick up a pong that arrived after the batch started, while the report enqueued just before it waits
in the other channel. The outcome then becomes `NoEffect(Unexplained)` instead of `Rejected`, and a stray report
arrives for a popped id. Resolution: drain the report channel before taking each inbox message, or have the writer
record `Written`/`Rejected` in a per-entry cell. Add a test.

**m-3 — The control lane has more than one producer.** §3.8.1 sends `build_resync_request()` and
`build_decrypt_iv_reply` "on the control lane", which suggests the voice task holds a control-lane sender. The
actor's "gate on capacity, then `try_send`" (§3.2) then races with it. A `Full` after the FIFO push would
misalign the FIFO. Resolution: route every control-lane job through the actor, or push to the FIFO only after
`try_send` succeeds and put the command back at the head of its lane on `Full`.

**m-4 — A definite answer seen before a connection loss is thrown away.** If the window already holds the echo or
the denial when the connection drops, the outcome is known. Example: `kick(own)` applies, then Murmur sets
`Rejected` and ignores the barrier ping (`Server.cpp:1765-1768`). The plan reports `ConnectionLost{written:true}`.
Resolution: on teardown, finalise the front window from its matcher when it holds an echo or a denial.

**m-5 — `Connected` is emitted before the post-sync `ServerConfig`.** Murmur always sends `ServerConfig` right
after `ServerSync`, in the same handler (`Messages.cpp:624-631`). Emitting `Connected` at `ServerSync` exposes the
stricter client-default text limits (ADR-0012 "Negative"), so a long text sent on `Connected` is refused locally.
Resolution: `establish()` also reads up to that `ServerConfig`, or the actor holds `Connected` until it arrives.

**m-6 — One connect timeout covers all addresses.** §3.3 step 1 tries each address in order under one 30 s timeout.
A blackholed first address (typically AAAA on a host without working IPv6) uses the whole budget
(`TcpStream::connect` waits for the kernel SYN timeout), so IPv4 is never tried. Resolution: a per-address timeout
(e.g. 5 s), or Happy Eyeballs-style staggering.

**m-7 — Credential zeroizing is skipped on abort.** §3.3 step 2 zeroizes the `Credentials` "right after" the
handshake. If the establish task is aborted (shutdown, timeout), that code never runs. `Credentials` holds plain
`String`s (`librumble/src/handshake.rs:99-104`). Resolution: hold them in a drop guard (`Zeroizing`). Test
`credentials_are_zeroized_on_abort`.

**m-8 — Paused time mixed with real sockets.** §6.1 runs "UDP path against a loopback UDP peer (real time,
short)", while `udp_confirm_first_then_fallback_after_15s` needs 15 s. Under `start_paused` tokio auto-advances the
clock whenever the runtime is idle, including while it waits on real socket I/O, so timeouts fire early and tests
become flaky. Resolution: put the UDP socket behind a small trait (as `Connector` does for TCP) and use an in-memory
datagram pair with paused time, or make the voice timing constants configurable for real-time tests.

**m-9 — Lagged text messages cannot be recovered.** D8's resync after `Lagged` rebuilds users and channels from
the snapshot, but lost `TextMessage` events (chat commands to plugins) are gone. Resolution: document it in D8.
Tell near not to await MPS RPCs inline in the event loop, or give text its own bounded queue with a drop counter.

**m-10 — "No allocation per frame" is not true end to end.** The PCM side uses a pool, but
`VoiceSession::encode_audio_frame` allocates on every frame: `opus_data.to_vec()`, `udp::encode` into `Bytes`,
`crypt.encrypt` into a `Vec`, then `.into()` (`librumble/src/voice.rs:483-494`). That breaks the rumble hot-path
rule the plan cites. Resolution: accept it explicitly, or add an `encode_audio_frame_into(&mut BytesMut)` to WP-L02.

**m-11 — The §2.2 silent-path table is incomplete.**
- When the server's database is read-only, Murmur drops `UserState`, `UserRemove`, `ChannelState`, `ChannelRemove`
  and `ACL` silently, while `Ping`, `TextMessage` and `RequestBlob` still pass (`Server.cpp:1813-1855`).
- Text to a session that is not on the server is skipped silently, and other targets in the same message are still
  delivered (`Messages.cpp:1764-1775`).

Both are diagnosable after the barrier; add them so the fake and the tests cover them.

**m-12 — Attribution by content gives `Applied` for other clients' effects.** `ChannelState` and `ChannelRemove`
carry no `actor`. If another client (or the server's posted temporary-channel cleanup, `Server.cpp:2184-2187`)
removes channel *c*, or a parent cascade removes it, in our `remove_channel(c)` window, our command hits a missing
channel and is silent, but the matcher sees `ChannelRemove{c}` and reports `Applied`. The plan argues this for
edits ("materially true") but not for removal. Resolution: document it for `remove_channel`, `rename_channel`,
`move_channel` and `set_channel_max_users`.

**m-13 — Renaming a channel to its own name is `Denied(ChannelName)`.** The sibling check includes the channel
itself (`Messages.cpp:1368-1375`), so this is not `AlreadyInState`. Resolution: add a test and a doc line so callers
do not treat it as a permission problem.

**m-14 — Eager blob fetching is dropped without saying so.** Python constructs pymumble with
`blob_greedy_update=True` (`client.py:112`), which requests every missing comment, texture and description at
`ServerSync` (`pymumble mumble.py:295-305`) and again on each hash change (`users.py:83-95`). It also fires
`on_user_updated` when the blob arrives. The plan is lazy and emits no event for a blob reply. That is probably
better, but it is a behaviour change. Add it to §5.

**m-15 — Low server bandwidth is not handled.** `opus_bitrate` floors at 8 kb/s. With `max_bandwidth` below about
21 kb/s, the server's own accounting (32 B per packet × 50/s + payload, `Server.cpp:1209-1217`) exceeds the limit
and Murmur drops every packet. Upstream adds frames per packet in that case. Resolution: report
`VoiceUnavailable(BandwidthTooLow)` or document it.

**m-16 — Two parallel tasks edit `error.rs`.** B2 runs "with B3, B4, B6", and B5 depends only on B3, so B2 and B5
can run at the same time; both edit `error.rs`. Resolution: create the error enums in B1 as empty
`#[non_exhaustive]` shells, or serialise B5 after B2.

**m-17 — Smaller points.**
- If the actor task panics, nothing restarts it: `status()` keeps its last value (possibly `Connected`) and commands
  fail with `Terminated`. Publish `Stopped` from a drop guard.
- §3.3 calls `[d/2, d]` "full jitter"; it is "equal jitter".
- The inbound queue is bounded by message count (256), not bytes; with the protocol-maximum frame limit, a hostile
  server can make the bot buffer about 2 GiB. Cap the bytes, or lower the default frame limit for bots.
- No deadline on the limited lane: a text can wait minutes. Tell near to wrap calls in its own timeout (Python
  used 10 s).
- The `bytes` floor is listed as 1.11.1 while librumble already requires 1.12.1.
- WP-L02 is a separate librumble WP and needs its own plan, review and ADR under WORKFLOW, not only a task row.
- With UDP blocked, tunnelled voice from every other speaker goes through the bot's TLS reader (Murmur clears
  `aiUdpFlag` on every tunnel packet, `Server.cpp:1784`). That supports revisiting D15 early.

---

## Checked and found sound

- **Ping barrier ordering in Murmur:**
  - `Connection::socketRead` emits the complete frames in order (`Connection.cpp:126-157`).
  - The signal uses a direct connection (`Server.cpp:1522-1523`).
  - Control replies are written synchronously (`Server.h:375-376` → `Connection::sendMessage`,
    `Connection.cpp:200-206`).
  - Only tunnelled voice to TCP clients goes through a queued signal (`Server.cpp:258-259`, `1183`, `1929-1944`),
    and voice carries no command result.
- **Ping is never rate-limited.** `msgPing` has no `RATELIMIT` (`Messages.cpp:2127-2156`). The only users of
  `RATELIMIT` are lines 817, 1329, 1646, 1873 and 2212, exactly the plan's list. In read-only database mode `Ping`
  is still allowed (`Server.cpp:1827-1840`). A Ping is dropped only once the user is `Rejected`, which ends the
  connection anyway.
- **`PermissionDenied` goes only to the requester.** Every `PERM_DENIED*` macro calls `sendMessage(uSource, …)`
  (`Messages.cpp:60-95`). No `PermissionDenied` is sent from `Server.cpp`, `RPC.cpp` or `MurmurIce.cpp`.
- **The actor is set before any check:** `msgUserState` at `:808-809`, `msgUserRemove` at `:1264`. Kick and ban
  echo with the actor through `sendAll` (`:1302`). The second `UserRemove` comes from `connectionClosed`, without
  an actor (`Server.cpp:1705-1707`). Session ids are reused only after that message (`:1749-1750`).
- **Keepalive and barrier pings share one counter and one queue,** so each pong closes exactly one window. Tunnel
  voice on the separate voice lane does not disturb windows.
- **Blob replies:** they carry the current content even when it is short (`Messages.cpp:2506-2536`), and hashes are
  only produced for content of length ≥ 128 (`Server.cpp:2481-2495`). A reply is sent synchronously before any
  later change, so the "store under the hash the target carries on arrival" rule is right in every race checked.
- **Channel creation race:** Murmur denies the second creation (`:1368-1375`). The temporary-channel move-in is
  sent without an actor in the same window (`:1456-1462`).
- **TCP-tunnelled voice is plaintext in both directions,** so this is a real librumble bug, and rumble has it too.
  - Upstream client: `ServerHandler.cpp:334-347` copies the plain packet into the tunnel and encrypts only for UDP.
  - Server: `Server.cpp:1780-1800` decodes tunnel packets without decryption; `:1180-1183` and `:1929-1944` send
    plaintext.
  - librumble: `voice.rs:470-494` always encrypts and `:527-530` always decrypts.
  - rumble: `bridge.rs:930-933` tunnels the encrypted packet; `:1048-1056` decrypts tunnel payloads and even sends
    resync requests on failure.
  - The WP-L02 fix (additive plaintext encode and decode) is the right one.
- **`client_type` is never set by librumble,** and Murmur reads it (`Messages.cpp:673-680`). The fix through
  `#[non_exhaustive] ConnectionOptions` (`connection.rs:94-109`) is non-breaking.
- **Opus encode cost inline on the runtime** (`opusbench`, Xeon 2.1 GHz, CBR, `Preset::Audio`):
  - stereo at 57.2 kb/s: 0.145 ms mean, 0.72 ms maximum;
  - mono: 0.107 ms mean;
  - stereo at 105 kb/s: 0.155 ms mean.

  100 playing bots take about 0.75 core. Rejecting `spawn_blocking` is justified. A shared encoder thread pool is
  not needed at this scale; keep the load-test checkpoint.
- **Pacer:** absolute `sleep_until` deadlines do not drift. Tokio's 1 ms timer granularity is negligible against
  20 ms frames.
- **Deadlock rule:** the actor only uses `try_send` towards the writer and voice task; the reader and writer
  `send().await` towards an actor that always drains. No lock is held across an `.await`. Liveness still fires
  when the writer is stalled, because pings enter the FIFO when queued, not when written.
- **API coverage against `backend-inventory.md` §5.3 and `protocol-and-plugins.md` §3.1/3.3:** every pymumble call
  Mello makes has a counterpart (§1.4 of the plan), including `cert_hash`, the comment and avatar hashes, the
  kick/ban flag and actor for `OnUserKicked`/`OnUserBanned`, and the actor of `OnMessage`. `Rename` and `Leave`
  are no-ops in Python as well.
- **Python parity of backoff:** reset after a successful connect, doubling while below 60 s
  (`pymumble control.py:283-322`). Unknown removal actor → removed user (`users.py:356-365`).
- **Dependencies:** `zeroize` 1.9 is already a direct librumble dependency (`mumble-client/Cargo.toml:18-20`).
  Direct `bytes` needs approval, as the plan says. `tokio-rustls` is already in librumble's tree. Nothing adds C
  code beyond the approved aws-lc and opusic-sys. The repository's deny `allow-org` for `Mello-Bot` matches
  near's (`deny.toml:56-57`).
- **Licence boundary:** the plan reads rumble (GPLv3) only for line citations, and D21 forbids copying.
  Reimplementing behaviour from upstream Murmur (BSD-3) is unproblematic.
- **librumble API claims verified:** `send_raw`, `into_split`, `ConnectionReader::next_event`, `SendError`
  semantics, `client_config_with_client_auth` / `connect_with_config`, `HandshakeOutcome` fields,
  `decode_packet_raw` creating no decoder, `Message::Other` for unknown types (so unknown message types are not
  decode errors), and `Encoder::toggle_vbr`. There is no complexity setter, so CPU cannot be tuned through
  librumble; the measurements above make that acceptable.
