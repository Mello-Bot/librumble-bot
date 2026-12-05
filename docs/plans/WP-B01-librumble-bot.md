> Moved from the `near` repository (`docs/plans/WP-B01-librumble-bot.md` at `b6a213c`) on 2026-12-05: plans and decisions live in the repository they are about. Paths inside the text are the original ones in `near`; ADR numbers are kept as stable names.

# WP-B01 — librumble-bot: the deterministic bot layer over librumble

**Status:** Revision 6, **decided** (ADR-0014, amended after ADR-0015). Rev. 2 answered the adversary review
`WP-B01-librumble-bot.review.md` (§11); rev. 3 applied the owner's answers; rev. 4 applied the WP-L02 outcome and the
owner's change of D11; rev. 5 applied the owner's UDP-recovery rule, the bot's frame limit and the librumble pin
`d0e8e59`; rev. 6 replaces the UDP loss criterion with pymumble-typed's recent-pong rule (§0, §3.8.1). Decision ids are stable; where §10 and §0 differ, §0 wins.
**Target repository:** `librumble-bot` (`Mello-Bot/librumble-bot`), branch `claude/tender-turing-yan0p4`, empty at
the start of the WP. Licence `MIT OR Apache-2.0` (ADR-0006).
**Upstream dependency:** `librumble` pinned at `d0e8e59` (crate `mumble-client`, WP-L01 + WP-L02 merged, ADR-0012,
ADR-0015); citations below that name `67c1594` refer to code WP-L02 did not change.
**Inputs:** ADR-0001, 0006, 0007, 0010-0013; `docs/analysis/mumble-bot-layer.md` (all), `backend-inventory.md`
§5.3-5.4, `protocol-and-plugins.md` §1.3, §3.1-3.3; `librumble/porting/WP-L01.md`; WP-L01 code review F8.

## 0. Owner decisions (rev. 3, recorded in ADR-0014)

| Id | Answer | Effect on this plan |
| --- | --- | --- |
| D1-D6 | accepted as recommended | — |
| D7 | accepted (watch snapshots) | — |
| D8 | broadcast; the actor is never back-pressured by consumers (avoid disconnections) | §3.5.4 unchanged |
| **D9** | **changed: no epoch.** User ids are the plain Mumble session numbers near, Mello and the MPS already use; other users keep their sessions across a reconnect of the bot, so an epoch would desynchronise near and the MPS. A command for a session absent from the current state returns a definite "user not present" | `SessionId(u32)` replaces rev. 2's `UserId`; `StaleUser` removed; `CommandError::UserNotPresent`/`ChannelNotPresent` (§3.4.1); the connection counter stays only as a diagnostic `ConnectionSeq` |
| **D10** | **(b)**: lazy fetch only on request (Python's eager fetch existed only because it had no awaitable requests) + in-memory cache + **persistent on-disk cache** under the data directory, keyed by the hash Mumble announces, so known blobs are never re-requested after a restart; no new dependency; the directory is a configuration value | §3.6 rewritten, `BotConfig::blob_dir`, blob store task, tests |
| **D11** | **changed in rev. 4: behave like the official client** — UDP from the start, fall back to the TCP tunnel after the official client's 20 s rule on failed UDP pings; rumble's confirm-first `UdpPolicy` is wrong and is not reused. **Rev. 5 (owner):** "UDP broken" is remembered in memory only (never persisted, the probe is fast), and UDP pings **continue while on the tunnel** so that recovery is detected and the bot switches back, unless TCP is forced (`UdpMode::TunnelOnly`); a deliberate deviation from the official client, which stops UDP pings once on the tunnel **Rev. 6 (owner):** the bot must also detect a UDP path that breaks mid-connection and keep probing to recover UDP whenever possible, after pymumble-typed: loss = no valid UDP pong for 15 s, recovery = two consecutive UDP pongs, replacing the official client's cumulative counters | §3.8.1 rewritten, tests, B15 |
| Frame limit (rev. 5) | the bot's incoming frame limit is set well below the protocol maximum (§3.12) | `ResourceLimits::frame_limit` |
| librumble pin (rev. 5) | `d0e8e59` (WP-L02 merged) from B1 on | §7 B1, B13 |
| D12-D14 | accepted | — |
| D15 | no self-deafen; also, Murmur and the official client treat a deafened user as muted, so a deafened bot could not play | D15 text |
| D16 | accepted; the owner verified upstream `ServerHandler.cpp:333-345, 674-684` (tunnelled voice is plaintext) | — |
| D17 | accepted: `zeroize`, direct `bytes` ≥ 1.12.1 | — |
| D18, D19 | accepted | — |
| D20 | accepted: official `mumblevoip/mumble-server:v1.5.939-0` by digest; Docker Hub reachability through the proxy to be checked (`mirror.gcr.io` mirrors only library images) | checked for rev. 3: reachable (§8) |
| **D21** | **changed**: the owner owns rumble and permits reusing rumble code in librumble-bot under librumble-bot's `MIT OR Apache-2.0` licence | §3.1.1, §3.8.1 |
| **D22** | **deferred**: legacy (pre-1.5) voice sending becomes a later WP; B01 keeps "control works, voice unavailable" | unchanged behaviour, noted as follow-up |
| **D23** | **align to the official client** (`Settings.h:486-509`, loaded in `Settings.cpp:925-927`): ping interval 5000 ms, at most 4 TCP pings in flight, connection timeout 30 000 ms | §3.3 liveness and timeouts rewritten |
| D24, D25, D27 | accepted; D24 amended in rev. 4 (precise premise: Murmur discards unknown fields, `Server.cpp:1864, 1878`) | §3.11 |
| D3, D13 (rev. 4) | amended after WP-L02 (ADR-0015, D-L1…D-L10 all as recommended, D-L3 = B): lenient decoding as the C++ runtime, counter `repaired_decodes()`; Opus payload ≤ 960 bytes, so the bitrate ceiling is `MAX_OPUS_PAYLOAD × 8 / frame duration` (384 kb/s at 20 ms) | §2.3, §3.8.3, §3.11 |
| **D26** | keep `set_own_comment`; **never report anything upstream in the owner's name**: the upstream behaviour is only documented | §3.4.3 notes, D26 |

## Citation conventions

| Prefix | Revision |
| --- | --- |
| `librumble/…` | `67c1594`; `src/` means `crates/mumble-client/src/` |
| `rumble/…` | `96284a6`; `net/` means `crates/rumble/src/net/` |
| `mello-backend/…` | `f8091d9`; `mumble/` means `mello/backend/clients/mumble/` |
| `pymumble@efc27cd:…` | `pymumble-typed` branch `feat/awaitable-commands`, the commit `mello-backend/pyproject.toml:32` pins |
| `mumble@08ac9b7:…` | upstream `mumble-voip/mumble` at `08ac9b7ee87ad996eb7b4238bc57f160d0b01fce` (server = Murmur), fetched and read for this plan |

"Verified" means read in source for this plan. Nothing was compiled for this plan.

---


### Evidence from the WP-L02 real-Murmur check (librumble `porting/WP-L02.md`, Murmur 1.5.939)

- A connection authenticated as `SuperUser` cannot transmit voice: Murmur neither relays nor loops back its
  audio. The bot must never connect as `SuperUser`; the configuration validation should refuse that username.
- Autoban confirmed: more than 10 connections from one address in 120 s ban it (D25 budget is necessary).
- Murmur refuses a channel rename containing invalid UTF-8 (`PermissionDenied`, type `ChannelName`) and strips
  foreign protobuf fields before relaying; invalid UTF-8 in texts and comments is relayed verbatim (D24).

## 1. Scope and non-goals

### 1.1 In scope (owner-decided, ADR-0006 and the WP brief)

- A separate repository and workspace holding the bot layer above librumble; near depends on it by git rev.
- Supported servers: those librumble supports (upstream ≥ 1.5, ADR-0012 D11).
- **Deterministic commands**: every command returns a definite, typed outcome; nothing is fire-and-forget,
  there is no per-command timeout. Command correlation is *proposed* as the trailing-Ping barrier (C2); this plan
  confirms it with evidence (§2.1) and leaves the final word to the owner (D1).
- **Many bots in one process** on the caller's tokio runtime: a handful of tasks per bot, no thread or process
  per bot (ADR-0001).
- Voice receive is off for Mello; raw receive is implemented (B16) because the voice conformance scenarios need it, off by default.
- The TLS client certificate is the bot's registered identity, loaded from the existing PEM files (PKCS#1 RSA key
  plus certificate in one file, `mello-backend/mumble/client.py:38-75,100-103`).

### 1.2 Deliverables

- Workspace `librumble-bot` with crate `mumble-bot` (the library) and crate `mumble-bot-fake` (an in-process
  fake Murmur for tests, `publish = false`, reusable by near's tests), repository `CLAUDE.md`, lint/format/deny
  configuration consistent with near.
- Public API: `BotConfig`, `Bot` (cloneable handle), typed commands and outcomes, an event stream, state
  snapshots, a playback API.
- Internals: actor, reader, writer and voice tasks per connection; state cache; correlation engine; client-side
  rate limiter; blob cache; reconnection; voice over UDP with TCP-tunnel fallback.
- Internals (rev. 2): a provably drop-free rate limiter (§2.4.1) and a process-wide connection-attempt budget (D25).
- Tests: unit tables and a limiter property test, scenarios run against the fake (paused time) **and** against a
  pinned real Murmur at two mandatory conformance gates with recorded transcripts, a TLS identity test, a manual
  read-only live check.
- Requirements of the librumble prerequisite WP-L02 (§2.3), planned as its own work package.

### 1.3 Non-goals (B01)

- ACL query/update, voice targets/whisper, user registration, texture upload, listening channels (listen
  add/remove), user stats, ban list, context actions, plugin data, access tokens beyond passing them through,
  user rename. Mello uses none of them (`mumble-bot-layer.md` §3.5 last row; `mello-backend/mumble/common/sessions.py:128-129`
  `rename` is a no-op).
- Decoded voice receive, jitter buffer, mixing. Raw receive is optional (B16).
- Legacy (pre-1.5) voice sending (deferred to a later WP, D22); a pre-1.5 server keeps control features but voice
  reports `VoiceUnavailable(LegacyServer)`.
- Server certificate pinning (Python does not verify either; Mumble's trust model, `librumble/src/tls.rs:1-16`).
- Generating identity certificates (near's job, rcgen is approved there); persisting blobs.
- Mello-specific mapping (HTML ⇄ `Chunk`, MPS notifications, player queue): near's Mumble work package.
- Frame sizes other than 20 ms.

### 1.4 What Mello uses from pymumble, mapped to the API

From `mumble-bot-layer.md` §3.5 and `backend-inventory.md` §5.3, re-checked in `mello-backend/mumble/`.

| Mello use | Python source | `mumble-bot` API | Notes |
| --- | --- | --- | --- |
| Connect host/port/user/password, cert PEM, auto-reconnect, application string | `client.py:100-119,150` | `BotConfig::new(..).with_password(..).with_identity(Identity::from_pem(..)?).with_release(..)`; `Bot::spawn`/`Bot::connect` | `BotConfig::blob_dir` replaces the SQLite path (D10) |
| `start()`, `is_ready()`, `connect()` raising on first failure | `client.py:148-170` | `Bot::connect(config).await` (first attempt must succeed) or `Bot::spawn` (retry from the start) | D5 |
| `set_receive_sound(False)` | `client.py:121,151` | `VoiceConfig::receive = VoiceReceive::Off` (default) | |
| `set_bandwidth(bandwidth)` | `client.py:156` | `VoiceConfig::bandwidth`, `Bot::set_bandwidth` | §3.8.3 |
| `stop()`, `is_connected()` | `client.py:202-234` | `Bot::shutdown().await`, `Bot::status()` | |
| `on_connect`/`on_disconnect` | `client.py:187-200` | `Event::Connected { state, .. }`, `Event::Disconnected { reason, .. }` | |
| `on_user_created/updated/removed` (actor, changed fields, ban, reason) | `client.py:286-334` | `Event::UserJoined`, `UserUpdated { previous, changes, actor }`, `UserLeft { actor, reason, ban }` | absent actor = `None` (§3.5.4) |
| `on_channel_created/updated/removed` | `client.py:266-284` | `Event::ChannelCreated/Updated/Removed` | |
| `on_message` (author, html, channels, trees, sessions) | `client.py:336-351` | `Event::TextMessage(Arc<IncomingText>)` | |
| `on_sound_received` + Opus decode | `client.py:236-258` | not used (receive off); raw packets optional (B16) | |
| `users` / `users.myself` / user fields (`session, hash, name, channel_id, mute, self_mute, deaf, self_deaf, recording, comment_hash, avatar_hash`) | `common/sessions.py:33-91` | `Bot::state()` → `ServerState::{users, user, own_user}`; `User` fields | |
| `channels` / channel fields (`id, name, parent, temporary, max_users, description_hash, users`) | `common/channels.py:25-36` | `ServerState::{channels, channel, users_in, children}`; `Channel` fields | |
| `channels.current().send_text_message`, `users[s].send_text_message`, `channels[c].send_text_message` | `client.py:205-222`, `common/sessions.py:94-97` | `Bot::send_text(TextTarget::{CurrentChannel, User, Channel}, html)` → `TextOutcome` | denials visible (W8); delivery not observable (M-1) |
| `kick(False, reason)`, `ban(reason)` | `common/sessions.py:99-107` | `Bot::kick`, `Bot::ban` | |
| `mute(myself=is_me, action)`, `deafen(myself=is_me, action)` | `common/sessions.py:109-120` | `Bot::set_mute/set_deaf` (others), `Bot::set_self_mute/set_self_deaf` (self) | near maps `is_me` |
| `move_in(channel)` (other user / self) | `common/sessions.py:122-126`, `common/channels.py:112-124` | `Bot::move_user`, `Bot::join_channel` | |
| `set_comment(text)` | `common/sessions.py:131-135` | `Bot::set_own_comment(text)` | own user only: on others Murmur denies a non-empty comment (`mumble@08ac9b7:src/murmur/Messages.cpp:918-930`) and applies a reset to the requester (`:1036-1037`) (D26) |
| `get_description()`, `get_avatar()` | `common/sessions.py:137-158` | `Bot::user_comment`, `Bot::user_texture` | texture bytes raw; image conversion is near's |
| `new_channel(parent, name, temporary)`, `remove_channel(id)` | `common/channels.py:66-85` | `Bot::create_channel`, `Bot::remove_channel` | |
| `rename`, `set_description`, `move`, `set_max_users` (one future each) | `common/channels.py:88-109` | `Bot::rename_channel`, `set_channel_description`, `move_channel`, `set_channel_max_users` | one command each (D2b) |
| channel `get_description()` | `common/channels.py:131-139` | `Bot::channel_description` | |
| `voice.add_pcm(bytes)`, `encoder.samples/bandwidth/sample_rate` | `player.py:118-138,155-173` | `Bot::play(pcm_reader, gain) → Playback` | pull model (D12) |
| `command_limit = 15` (never read by pymumble) | `client.py:127` | `RateLimitConfig` | real limiter (D4) |
| `await_result(future, timeout=10)` | `utils.py:23-44` | gone: outcomes are definite | |

---

## 2. Evidence gathered for this plan

### 2.1 The Ping barrier (C2) is sound for Murmur — confirmed, with two refinements

Checked in `mumble@08ac9b7`:

1. **In-order, run-to-completion processing per client.** `Connection::socketRead` loops over every complete frame
   in the socket buffer and emits `message()` for each in order (`src/Connection.cpp:128-158`); the signal is
   connected directly to `Server::message` (`src/murmur/Server.cpp:1523-1524`), which dispatches to the `msg*`
   handler synchronously (`Server.cpp:1761-1778`). A handler's `sendMessage`/`sendAll`/`sendExcept` calls queue
   bytes on the recipients' sockets in call order.
2. **Ping is always answered, in order, with the client's timestamp**, as long as the client is authenticated, and
   is not rate-limited (`src/murmur/Messages.cpp:2127-2156`, `MSG_SETUP_NO_UNIDLE`). Therefore, for our sequence
   `cmd₁ ping₁ cmd₂ ping₂ …`, every message the server sends *because of* `cmdₖ` synchronously is on our socket
   after `pongₖ₋₁` and before `pongₖ`.
3. **`PermissionDenied` is only ever sent to the requester of the message being processed**: all `PERM_DENIED*`
   macros call `sendMessage(uSource, …)` (`Messages.cpp:60-95`); the only other site is the ACL user-rename branch
   (`Messages.cpp:2299-2305`, also `uSource`). Since every message the bot sends that can trigger a denial is a
   command followed by its own barrier (§3.4), **every denial in window *k* belongs to command *k*.** This removes
   W1 (wrong `session` in denials), W7 (type-only denials) and W8 (text denials invisible).
4. **Our own echoes always carry `actor = our session`**: `msgUserState` sets it before any check
   (`Messages.cpp:808-809`), `msgUserRemove` too (`:1264`). Actor-less `UserState`s (channel removal moves,
   temporary-channel move-in, blob replies: `Server.cpp:2025-2029`, `Messages.cpp:1456-1462`, `:2517-2536`) are never
   attributed. This removes W4/W5.

Refinement 1 — **windows may contain other clients' effects.** Our command and its barrier may reach the server in
different TCP reads; the server then processes other clients' messages between them. Attribution inside a window
therefore keeps content rules: actor for user commands; channel id plus the fields we set for channel edits;
"new id with our name and parent" for creates (§3.4.4). Two cross-client races were checked:
- Channel creation with the same name under the same parent by another client (W7): whichever is processed second is
  denied (`ChannelName`, `Messages.cpp:1369-1377`). If ours is second, the window holds their `ChannelState` *and*
  our denial: denial precedence (§3.4.5) gives the right answer. If ours is first, theirs is denied to them and our
  window holds only our echo.
- A silent no-op of ours plus another client's edit of the same channel in the same window: rejected by field
  matching (§3.4.4); the residual case (they set the same field to the value we asked) reports `Applied`, which is
  materially true.

Refinement 2 — **asynchronous side effects arrive after the window.** Temporary-channel removal is posted as an
event (`Server.cpp:2184-2187`) and the second `UserRemove` after a kick comes from the socket close
(`Server.cpp:1705-1707`). They are not part of any outcome; the state cache applies them idempotently (§3.5.2).

Costs: one ~15-byte `Ping` per command, one RTT of latency per outcome, no per-command timer (the only timer is
connection liveness). Caveats kept from the analysis: each barrier carries our real ping statistics because every
TCP `Ping` overwrites the server's copy (`Messages.cpp:2134-2144`); soundness for non-upstream servers is
unverified (not supported, ADR-0006).

Alternatives (C1 pymumble heuristic, C3 hybrid with early resolution, C4 `PermissionQuery` barrier, one command in
flight) are compared in D1.

### 2.2 Silent paths that become `NoEffect` (and how they are diagnosed)

Verified list of server paths that send nothing for commands in scope:

| Command | Silent path | Source |
| --- | --- | --- |
| any | unknown target session (`VICTIM_SETUP`) | `Messages.cpp:52-58` |
| any rate-limited | leaky bucket overflow (`RATELIMIT` returns) | `Messages.cpp:37-40`, uses at `:817`, `:1329`, `:1646` |
| `UserState`, `UserRemove`, `ChannelState`, `ChannelRemove` | server database read-only: dropped before the handler (`Ping`, `TextMessage`, `RequestBlob` still pass) | `Server.cpp:1815-1855` |
| move user | channel unknown, or user already there | `Messages.cpp:827-830` |
| self-only fields on another user | silent return | `Messages.cpp:972-978` |
| texture store failure | silent return | `Messages.cpp:989-991` |
| kick/ban | ban with no method | `Messages.cpp:1285-1288` (unreachable for us: we leave both methods at their default) |
| channel edit/move/remove | unknown channel or parent, move to the same parent, move into own subtree | `Messages.cpp:1323-1337`, `:1490-1500`, `:1617-1620` |
| channel create | missing parent or name | `Messages.cpp:1394-1395` |
| text | filter drop, empty text after filtering, unknown channel/tree | `Messages.cpp:1648-1662`, `:1671-1673`, `:1696-1699`, `:1727-1730` |
| text | target session not on the server: skipped, other targets still delivered | `Messages.cpp:1764-1775` |
| blob request | target gone or blob empty | `Messages.cpp:2506-2536` |

For every command except text, the bot diagnoses a `NoEffect` **after** the barrier, from the cache, which at that
point reflects every message the server sent before processing the barrier: `TargetGone` (target absent),
`AlreadyInState` (target already as requested), `Empty` (blob), else `Unexplained` (rate limit, read-only database,
filter). Before sending, only the presence of the target is checked (D9); state preconditions are never checked
locally (W10).

**Text is different (review M-1).** A delivered text has no echo, because the sender is removed from the recipients
(`Messages.cpp:1777-1781`); a delivered, a rate-limited, a filter-dropped and an emptied text all produce the same
empty window. The bot can report only a denial, a target that is gone after the barrier, or "not refused". `send_text`
therefore returns its own `TextOutcome { NotRefused, Denied, TargetGone }` (D2) instead of an `Applied` that would
claim delivery. The only lever against silent text loss is a client-side limiter that provably never overflows the
server's bucket (§2.4.1).

### 2.3 Gaps found in librumble: requirements of WP-L02 (D3, **changed in rev. 2**)

> **Rev. 4:** the authoritative specification is `WP-L02-librumble-tunnel-and-decoding.md` (rev. 2) and ADR-0015.
> Differences from the text below: L02-3 is **lenient decoding as the C++ protobuf runtime** (invalid UTF-8 → U+FFFD,
> known fields with an unexpected wire type ignored, unknown groups skipped; only after a strict failure), counted by
> `repaired_decodes()`; `decode_tunnel_packet_raw` takes `&self` and rejects payloads ≤ 1 byte and empty `opus_data`;
> both encoders cap the Opus payload at 960 bytes (`MAX_OPUS_PAYLOAD`, `MAX_UDP_PACKET_SIZE` = 1024). Murmur discards
> unknown fields before forwarding (`Server.cpp:1864, 1878`), so through upstream Murmur only invalid UTF-8 can arrive
> from another user; the handshake burst is re-encoded by Murmur and carries no invalid UTF-8 (WP-L02 §2.3).

WP-L02 is a librumble work package of its own (own plan, review and ADR under `WORKFLOW.md`). This section fixes its
requirements; every item is additive and non-breaking for rumble under the ADR-0006 contract (rumble at `96284a6`,
library and tests, compiles unchanged; only `Err` results turn into `Ok` in L02-3).

**L02-1 — Plaintext TCP-tunnel voice (bug).** Upstream client: `ServerHandler::sendMessage` copies the plain packet
into a `UDPTunnel` frame and encrypts only for UDP (`mumble@08ac9b7:src/mumble/ServerHandler.cpp:334-353`); server:
decodes `UDPTunnel` payloads without decryption (`src/murmur/Server.cpp:1780-1800`) and sends voice to TCP-only users
unencrypted (`Server.cpp:1180-1183`, `tcpTransmit`). librumble's `VoiceSession::encode_audio_frame` always encrypts and
`decode_packet[_raw]` always decrypts (`librumble/src/voice.rs:470-529`), and `Connection::send_udp_tunnel` is
documented as "byte-for-byte identical to what would go out over a real UDP socket"
(`librumble/src/connection.rs:448-468`). rumble has the same bug (`rumble/net/bridge.rs:930-933`, `:1048-1056`).
Required API:
- `VoiceSession::encode_tunnel_audio_frame_into(&mut self, pcm: &[i16], target: u32, frame_number: u64,
  is_terminator: bool, out: &mut BytesMut) -> Result<(), VoiceSessionError>`: the plain `udp::encode` of the
  `Audio` message appended to `out` (caller-owned buffer, no allocation per frame once `out` has grown; review
  m-10); the crypto state is not touched.
- `VoiceSession::decode_tunnel_packet_raw(&mut self, payload: &[u8]) -> Result<RawVoiceEvent, VoiceSessionError>`:
  `parse_plaintext` without decryption; the crypto counters are not touched.
- Doc fix on `send_udp_tunnel` and on the module docs of `voice`.
- Tests: tunnel encode → `udp::decode` round trip; crypt state (`good`, encrypt IV) unchanged by both calls.

**L02-2 — `Authenticate.client_type` (parity).** Never set (`librumble/src/handshake.rs:150-162`); pymumble sends
`BOT` (`pymumble@efc27cd:src/pymumble_typed/network/control.py:104-111`); Murmur counts bots separately and leaves
them out of the published user count (`Messages.cpp:673-677`, `Server.cpp:702-703`). Required API:
`pub enum ClientType { Regular, Bot }` (`#[non_exhaustive]`) and `ConnectionOptions::with_client_type(ClientType)`
(`ConnectionOptions` is `#[non_exhaustive]`, `librumble/src/connection.rs:94-109`; `Credentials` cannot take a field
because rumble builds it by struct literal, `rumble/net/bridge.rs:671`). Test: the `Authenticate` the handshake
writes carries `client_type = 1`.

**L02-3 — Lenient decoding fallback (robustness, review B-2; rev. 4: scope per ADR-0015 D-L3 B).** Evidence:
- Murmur forwards a client's original bytes. `msgTextMessage` converts the text into a `QString` but writes it back
  into `msg` only `if (changed)` (`Messages.cpp:1664-1676`), and `changed` stays false with HTML allowed and the
  length within limits; `msg` is then serialised to every recipient (`:1781-1786`). The same holds for short
  comments and channel names/descriptions. `Mumble.proto` is `syntax = "proto2"` (`src/Mumble.proto:6`), and proto2
  `string` fields are not UTF-8-validated by C++ protobuf in release builds.
- prost rejects invalid UTF-8 in every `string` field: the adversary's scratch binary decoding a `TextMessage` with
  bytes `68 ff fe` through `mumble_client::message::read_message` prints
  `Err(Decode(DecodeError { description: InvalidString, stack: [("TextMessage", "message")] }))`.
- The handshake decodes through the same path (`librumble/src/handshake.rs`, `collect_outcome`), so one channel named
  with invalid UTF-8 makes **every** connection attempt fail, and one text makes every bot in the channel drop.
- Murmur itself reads such bytes lossily: `u8()` is `QString::fromUtf8` (`src/QtUtils.h:107-109`), which replaces
  invalid sequences with U+FFFD.
- Python (verified for this plan, scratch `planner-WP-B01/utf8_py.py`, protobuf 7.36.1 upb; mello-backend pins 7.35.1,
  `uv.lock:1824-1825`) parses the same `TextMessage` and returns the field as `bytes` (`b'h\xff\xfe'`) instead of
  failing: the Python backend stays connected.

Required behaviour: `message::decode_frame` (used by `read_message`, `next_event` and the handshake) first decodes
strictly; only on a `DecodeError` it rewrites the payload with every invalid UTF-8 sequence of a `string` field
replaced by U+FFFD (`String::from_utf8_lossy`), recursing into nested message fields, and decodes again. If the
payload is structurally malformed the rewrite fails and the original error is returned. The schema (which field
numbers are `string`, which are nested messages, per message type) is generated at build time by `mumble-proto` from
the `FileDescriptorSet` its build script already compiles with protox (`librumble/crates/mumble-proto/build.rs:7-9`)
— preferred over a hand-maintained table, which would drift when the `.proto` moves. Zero cost on the normal path.
Tests: invalid UTF-8 in `TextMessage.message`, `UserState.name`/`comment`, `ChannelState.name`/`description`, and in
a nested field decode with U+FFFD; a truncated payload still fails; a valid payload decodes byte-identically through
both paths. No public type changes; the documented behaviour change is "decode errors caused only by invalid UTF-8 are
gone".

Alternatives (D3/D24): (B) the bot composes the voice primitives itself and keeps `client_type` unset; (C) the bot
skips undecodable frames — not possible reliably, because `MessageError::Decode` does not carry the message type and
librumble's `MessageError` is an exhaustive public enum (adding a field or variant would break rumble); a skipped
`UserState`/`ChannelState` would also make the cache diverge silently.

Rev. 5: WP-L02 is merged and the bot pins `d0e8e59` from B1, so B-2 is closed from the start; B13 wires the client
type, the repair counter and the adaptive frame limit.

### 2.4 Server rate limiter

`LeakyBucket::ratelimit` (`mumble@08ac9b7:src/murmur/ServerUser.cpp:166-228`): with `d(Δ) = ⌊Δ_ms × rate / 1000⌋`
(integer division), a call at time `a` drains `d(a − r)` tokens, where `r` is the time of the last timer restart; the
timer restarts only when at least one token drained (the remainder is lost); the message is dropped when
`current > burst − 1` (defaults rate 1/s, burst 5, `Meta.cpp:148-149`). The bucket is touched **only** when the server
processes one of our rate-limited messages: `Version` (`Messages.cpp:2212`, so the handshake consumes one token), own
`UserState` (`:816-818`), channel creation (`:1328-1330`), `TextMessage` (`:1646`), `ACL` (`:1873`). The values are
server configuration (`messagelimit`, `messageburst`, `Meta.cpp:421-422`), **not announced** to clients
(`ServerConfig`, `Messages.cpp:624-631`).

The review (B-1) showed that a client-side copy of this bucket driven by **send** times, even with a token margin,
drops 12-26 % of messages under sustained load and some in most bursts once the network adds jitter, because the server
drains on **arrival** times.

#### 2.4.1 A client limiter that provably never overflows the server bucket (D4, **changed in rev. 2**)

State kept by the actor (`ratelimit.rs::BucketBound`): `bound` (an upper bound of the server's level right after it
processed our last limited message), `anchor` (the time we **received the pong** of the barrier that followed that
message), `in_flight` (limited messages sent whose barrier pong has not arrived).

Rule: limited commands are sent only in **groups** and only when `in_flight == 0`. At time `t`, let
`U = bound ⊖ d(t − anchor)` (saturating); send `k ≤ burst − U` limited commands back to back; then `bound := U + k`,
`in_flight := k`; when the last pong of the group arrives at `p`, `anchor := p`. Start: `bound = 1` (the handshake
`Version`), `anchor` = the time `ServerSync` was received.

Proof that no message of a group is dropped, assuming the server processes our messages in order (§2.1) and its
`(rate, burst)` are at least the configured ones: let `a₀` be the server's processing time of the previous group's
last message and `r ≤ a₀` its last timer restart. Any message of the next group is processed at `a > t > anchor > a₀`
(we send after receiving the pong, which the server produced after processing it). The drain at the first message is
`d(a − r) ≥ d(t − anchor)` (`d` is monotone and `a − r > t − anchor`), so the level before it is
`≤ max(0, bound − d(t − anchor)) = U` (induction hypothesis `level ≤ bound`). The `j`-th message of the group
(0-based) sees a level `≤ U + j ≤ burst − 1`, so it is not limited; afterwards the level is `≤ U + k = bound`. The base
case holds because the server processed `Version` before it sent `ServerSync`. Limited messages that the server
rejects earlier (e.g. a `SuperUser` denial before `RATELIMIT`) or that the writer refuses locally only make `bound`
an over-estimate. Elapsed times are measured in whole milliseconds rounded down, which is conservative.

Cost: a burst of up to `burst` messages after idleness; at saturation one message per `1000/rate ms + RTT`.
Simulation against an exact copy of Murmur's bucket (adversary's model `adversary-WP-B01/sim/bucket.py`, planner
scratch `planner-WP-B01/sim/bound.py`, one-way delay 30 ms plus jitter, TCP order kept): **0 drops** in every run —
saturating load with jitter 0/5/40/200 ms and 20-30 % of packets delayed by 400 ms, bursts of 12 at random intervals,
parameters (1, 5), (1, 1), (2, 10), (4, 15); throughput 0.96 msg/s at 60 ms RTT, 0.86 msg/s with heavy spikes,
0.73 msg/s with 200 ms jitter (the plan's rev. 1 mirror: 1 msg/s with drops).

The proof turns into a property test (§6.3 `limiter_never_overflows_murmur_bucket`). Residual risks, documented: a
server configured stricter than `RateLimitConfig` (drops become `NoEffect(Unexplained)` for user/channel commands and
invisible for text), and a limited message sent by a non-bot path (none exists: the bot sends `ACL` and `Version`
never after the handshake).

### 2.5 Other server facts the design relies on

- Echo to the requester only for clients ≥ 1.2.2 (`Messages.cpp:1234-1236`); librumble sends 1.5.0 in both
  version fields (`librumble/src/handshake.rs:115-127`).
- `ServerSync` carries `max_bandwidth` (`Messages.cpp:579`); a live bandwidth change arrives as a partial
  `ServerConfig { max_bandwidth }` (`Server.cpp:527-534`); the post-sync `ServerConfig` carries text limits,
  `max_users`, `recording_allowed` (`Messages.cpp:624-631`).
- Comments, descriptions and textures shorter than 128 units are sent inline, longer ones as a SHA-1 hash
  (`Server.cpp:2481-2495`), and a `RequestBlob` reply carries the full content without `actor`
  (`Messages.cpp:2506-2536`).
- Channel removal removes children first, moves users with actor-less `UserState`s, then sends `ChannelRemove`
  (`Server.cpp:1996-2055`).
- Bandwidth: the server drops voice packets over `bandwidth` (`Server.cpp:1217`); the upstream client budgets
  `(20+8+4+1+2 + 12 if TCP + frames) × 800/frames` bits/s of overhead (`src/mumble/AudioInput.cpp:745-752`).
- Upstream client liveness: a TCP ping every 5 s and disconnect at 4 unanswered pings
  (`src/mumble/Settings.h:486,509`, `ServerHandler.cpp:624-627`); server idle timeout 30 s (`Meta.cpp:95`).
- **Autoban** (review M-2): `Meta::banCheck` records every TCP connection per source address, successful ones
  included by default (`autobanSuccessfulConnections = true`), across all virtual servers of the process
  (`Server.cpp:1434`, `Meta.cpp:131-134,987-1020`); more than 10 connections within 120 s ban the address for 300 s.
- Upstream client crypt resync: on a UDP decryption failure, if the last good packet is older than 5 s and the last
  request older than 5 s, send an empty `CryptSetup` (`ServerHandler.cpp:270-279`).
- The upstream 1.5 client decodes every speaker with a stereo Opus decoder (`src/mumble/AudioOutputSpeech.cpp:83-84`),
  so a stereo bot stream is played as stereo.

### 2.6 Python behaviour this plan relies on or diverges from

- Commands awaited with a 10 s bound, failures only logged (`mello-backend/mumble/utils.py:23-44`); text sends not
  awaited (`client.py:205-222`).
- Reconnect: pymumble backoff 1 → 64 s, doubling while < 60, no jitter
  (`pymumble@efc27cd:src/pymumble_typed/network/control.py:280-322`).
- Audio: 20 ms frames; pymumble's encoder is always stereo (`pymumble@efc27cd:src/pymumble_typed/sound/__init__.py:3-9`,
  `sound/encoder.py:10-19`) while ffmpeg emits mono when `stereo=false` (`mello-backend/mumble/player.py:163`):
  the mono bug of `backend-inventory.md` §5.3; queue of 2 s with drop on overflow
  (`sound/voice.py:16,46-51`); pacing by `sleep` in the sending thread (`sound/voice.py:73-94`); no terminator;
  bitrate = bandwidth − pymumble's overhead (`sound/encoder.py:61-71`); `add_pcm` raises when disconnected
  (`sound/voice.py:34-35`), which ends playback.
- Volume curve 0..100 → gain (`mello-backend/mumble/player.py:37-50`), applied with a saturating `audioop.mul`
  (`:132`). The curve stays in near; the bot takes a linear gain.
- Defaults per client: `stereo = true`, `bandwidth = 72000` (`mello-backend/mello/backend/models.py:179-187`).
- Unknown removal actor falls back to the removed user (`pymumble@efc27cd:src/pymumble_typed/users.py:356-365`).
- Invalid UTF-8 in a string field is parsed as `bytes` by the pinned protobuf (§2.3 L02-3): Python stays connected.
- pymumble is built with `blob_greedy_update=True` (`client.py:113`): it requests every missing comment, texture and
  description eagerly and fires `on_user_updated` when they arrive (review m-14).

---

## 3. Design

### 3.1 Repository and crate layout

```
librumble-bot/
├── Cargo.toml              workspace: members crates/*, resolver 3, [workspace.package] edition 2024,
│                           rust-version 1.97, version 0.0.0, license "MIT OR Apache-2.0";
│                           [workspace.dependencies]; [workspace.lints] = near's set (D18)
├── rustfmt.toml            near's file (edition 2024, max_width 120, stable options only)
├── clippy.toml             allow-unwrap/expect/panic-in-tests (as near)
├── deny.toml               near's policy (licences, bans, sources: crates.io + github Mello-Bot)
├── CLAUDE.md               see 3.1.1
├── README.md               purpose, API overview, supported servers, librumble co-development
├── LICENSE-MIT, LICENSE-APACHE   copied from librumble
├── docs/WP-B01.md          work log (as librumble/porting/WP-L01.md)
└── crates/
    ├── mumble-bot/
    │   ├── Cargo.toml
    │   ├── src/
    │   │   ├── lib.rs           crate docs, re-exports
    │   │   ├── ids.rs           SessionId, ChannelId, ConnectionSeq, BlobHash, Permissions
    │   │   ├── config.rs        BotConfig and sub-configs, ConfigError
    │   │   ├── secret.rs        Secret (zeroizing, redacted)
    │   │   ├── identity.rs      Identity (PEM → Arc<rustls::ClientConfig>), IdentityError
    │   │   ├── error.rs         re-exports only; each error enum lives in its own module (review m-16)
    │   │   ├── state/mod.rs     ServerState, User, Channel, BlobField, ConnectionInfo (public snapshot types)
    │   │   ├── state/apply.rs   StateMut: apply rules, invariants, caps (crate-private)
    │   │   ├── event.rs         UserChanges, ChannelChanges, IncomingText (B3); Event, EventEnvelope, Events (B8)
    │   │   ├── command.rs       Outcome, TextOutcome, NoEffectReason, Denial, DenialKind, TextTarget, CommandError,
    │   │   │                    crate-private CommandKind and per-command matchers
    │   │   ├── correlate.rs     PingFifo, InFlight, window observation, finalize/diagnose
    │   │   ├── ratelimit.rs     BucketBound (§2.4.1), Lanes
    │   │   ├── backoff.rs       Backoff with jitter
    │   │   ├── budget.rs        ConnectionBudget (process-wide attempts per server host, D25)
    │   │   ├── blob.rs          BlobCache (in memory, bounded by bytes, LRU)
    │   │   ├── blob_store.rs    BlobStore task: on-disk cache under `blob_dir` (D10)
    │   │   ├── stats.rs         BotStats, Welford RTT, atomics
    │   │   ├── connect.rs       Connector trait, Transport, TcpTlsConnector, establish(), ConnectError
    │   │   ├── io/reader.rs     reader task
    │   │   ├── io/writer.rs     writer task, WriterJob, WriterReport
    │   │   ├── io/inbound.rs    Inbound (reader messages and writer reports, one channel), byte budget
    │   │   ├── actor/mod.rs     Actor, Phase, main loop
    │   │   ├── actor/live.rs    per-connection wiring (Live), teardown
    │   │   ├── actor/commands.rs dispatch of commands, lanes, presence checks, limit pre-checks
    │   │   ├── bot.rs           Bot handle (public methods), ConnectionStatus
    │   │   └── voice/{mod.rs, pacer.rs, source.rs, playback.rs (PlayError), bitrate.rs, gain.rs, udp.rs,
    │   │                    datagram.rs (UDP socket or in-memory pair for tests), receive.rs}
    │   ├── tests/               integration tests (fake server), tests/support/mod.rs, tests/fixtures/,
    │   │                    tests/scenarios/ (scenarios run against the fake and against Murmur),
    │   │                    tests/conformance.rs (Murmur backend, `#[ignore]`), tests/transcripts/ (recorded)
    │   └── examples/live_check.rs
    └── mumble-bot-fake/
        ├── Cargo.toml           publish = false; depends on mumble-client and tokio only (not on mumble-bot)
        └── src/{lib.rs, world.rs (several connections, one shared state), conn.rs, handshake.rs, script.rs,
                 model.rs, perms.rs, ratelimit.rs, transcript.rs,
                 users.rs, channels.rs, text.rs, blobs.rs, voice.rs}
```

Why two crates: the fake server is a test asset for this repository *and* for near's later Mumble work package
(near can drive a `Bot` against it); keeping it out of `mumble-bot` keeps test code out of the published API (L5).
`mumble-bot-fake` does not depend on `mumble-bot` (no dev-dependency cycle, so types never exist twice): the
15-line adapter that implements `mumble_bot::Connector` over the fake lives in `crates/mumble-bot/tests/support/`.

`mumble-bot` dependencies (D17): `mumble-client` (git, `default-features = false, features = ["rustls"]`; no
`legacy-udp`, servers < 1.5 are not supported for voice), `tokio` (`rt`, `net`, `time`, `sync`, `macros`,
`io-util`), `rustls` (`default-features = false`, `aws_lc_rs`, `std`, `tls12`; its `pki_types` re-export gives the
PEM API), `thiserror`, `tracing`, `bytes`, `zeroize`. Dev: `tokio` + `test-util`, `tokio-rustls`,
`mumble-bot-fake` (path). Every new module file is created empty (doc header only) by B1 so that later tasks touch
disjoint files.

#### 3.1.1 Repository `CLAUDE.md` (outline written by B1)

- What the crate is, where plans live (`near/docs/plans/WP-B01-librumble-bot.md`), that `near/CLAUDE.md` applies.
- Commands: `CARGO_BUILD_JOBS=2 cargo test -p mumble-bot <filter>`, `cargo clippy -p <crate> --all-targets -- -D warnings`,
  `cargo fmt --check`, `cargo deny check` on lockfile changes; run the whole crate suite before committing a change
  to a public signature (LESSONS L6).
- Local co-development with librumble through an uncommitted `.cargo/config.toml` `[patch]` (same scheme as rumble's
  `CLAUDE.md`), never committed; pin moves are dedicated commits.
- Rules: owner decides dependencies; Conventional Commits; versions stay `0.0.0`; timeless comments; privacy
  (`example.org`, `alice`); rumble code may be reused under this crate's `MIT OR Apache-2.0` licence by the owner's
  permission (ADR-0014, D21), with a comment naming the rumble source file — except rumble's TCP-tunnel voice code
  (it encrypts the tunnel, D16); the rumble
  code-style lessons (redacting `Debug` on secrets, `zeroize` for secret buffers, depth caps on server-shaped trees,
  no dangling ids after removal, scratch buffers in hot paths, convert external types at the boundary).
- Live-server constraints copied from `librumble/porting/COMPAT_TESTING.md` (read-only actions only).

### 3.2 Tasks, ownership and shared state

Per bot, on the caller's runtime (`tokio::spawn`, never a thread):

```
 Bot (Clone) ──Request mpsc(256)──►  ACTOR task (one per bot, lives across reconnects)
   ▲  watch<Arc<ServerState>> ◄──────  owns: StateMut, PingFifo, Lanes, BucketBound, BlobCache, Phase
   │  watch<ConnectionStatus> ◄──────  never awaits anything but its select! arms; never blocks on a consumer
   │  broadcast<Arc<EventEnvelope>> ◄─  (published only after the snapshot of the same batch, §3.5.3)
   │                                    │ per connection (Live):
   │       Inbound mpsc(256) ◄──────────┤◄── READER task: ConnectionReader::next_event loop (+ byte permits)
   │       (one channel, two producers) ◄┤◄── WRITER task: ConnectionWriter; Written/Rejected reports
   │                                    │      control lane mpsc(256) and voice lane mpsc(16), actor is the
   │                                    │      only producer of the control lane
   │       VoiceCommand mpsc(16) ───────┼──► VOICE task: VoiceSession (single owner), datagram path, pacer
   │       VoiceToActor mpsc(16) ◄──────┤◄── (resync request, decrypt-IV reply, stats changes)
   │                                    │      └─ SOURCE task per playback: AsyncRead → PCM frames (buffer pool)
   └─ Playback handle ◄─ watch<PlaybackEnd>, Arc<PlaybackShared> (atomics: gain, frames_sent, stop flag)
```

| State | Owner | Sharing |
| --- | --- | --- |
| Server state cache (`StateMut`) | actor | published as `Arc<ServerState>` through `tokio::sync::watch` (copy of two maps of `Arc` entries per publish, D7) |
| Events | actor | `tokio::sync::broadcast<Arc<EventEnvelope>>` (bounded, `Lagged` on overflow, D8) |
| Connection status | actor | `watch<ConnectionStatus>`; a drop guard in the actor publishes `Stopped` even if the actor panics (review m-17) |
| Pending commands, ping FIFO, `BucketBound`, in-memory blob cache, connection counter | actor | not shared |
| Tracked text limits | actor (own copy) and librumble (`SharedLimits` inside the halves) | the actor applies the same `ServerConfig`s to its copy (§3.7) |
| `ConnectionReader` / `ConnectionWriter` | reader / writer task | moved in, dropped with the task |
| Inbound byte budget | reader acquires, actor releases | `Arc<tokio::sync::Semaphore>` with `ResourceLimits::inbound_bytes` permits (default 16 MiB); each `Inbound::Message` holds an `OwnedSemaphorePermit` for its payload size (a frame above the budget takes the whole budget), so a hostile server cannot make the bot queue 256 × 8 MiB (review m-17) |
| `VoiceSession`, datagram path, `Encoder` | voice task | single owner (L01 review m10) |
| Ping statistics for TCP pings | voice task | `watch<VoiceStats>` read by the actor when it builds a ping |
| Connection-attempt budget | process | `Arc<ConnectionBudget>` (`std::sync::Mutex<HashMap<host, VecDeque<Instant>>>`, critical section without `.await`), shared by every bot that uses the same budget object (D25) |
| Counters | all | `Arc<StatsAtomics>` (`AtomicU64`, f32 as `AtomicU32` bits), read by `Bot::stats()` |

Ordering rule (review m-2): the reader's messages and the writer's `Written`/`Rejected` reports travel through **one**
`Inbound` channel. The writer enqueues a command's report (its `send().await` completes) before it writes the
barrier ping, and the reader can only enqueue that ping's pong later, so a report always precedes its pong in the
channel, whatever the actor's batching.

Single producer of the control lane (review m-3): only the actor sends to the writer's control lane. The voice task
asks the actor for resync requests and decrypt-IV replies through `VoiceToActor`. The actor pushes a FIFO entry only
after `try_send` succeeded; on `Full` the command stays at the head of its lane.

Deadlock rule: the actor only ever `try_send`s to the writer and voice task and gates dispatch on capacity; the
reader, writer and voice task may `send().await` to the actor because the actor always drains its inputs. No lock
guard is held across an `.await`; the only locks are librumble's limit tracker and the connection budget, both held for
a few instructions.

### 3.3 Connection lifecycle, reconnection, commands while disconnected

`Phase` of the actor: `Waiting { attempt, until }` → `Connecting { attempt, task: JoinHandle<Result<Established, ConnectError>> }`
→ `Connected(Box<Live>)` → (`Waiting` | `Stopping` → `Stopped`).

Establishment (`connect.rs::establish`, run as a spawned task so the actor keeps serving requests):
1. `Connector::connect(&ServerAddress, &ConnectionBudget)`; production `TcpTlsConnector`: `tokio::net::lookup_host`,
   then for each address in order: **reserve one attempt in the connection budget** (waiting for a free slot, D25),
   `TcpStream::connect` + TLS under a **per-address timeout** of `timeouts.connect` = 30 000 ms, the official
   client's `iConnectionTimeoutDurationMsec` (`Settings.h:492`), which also covers one address's TCP connect and TLS
   handshake and is restarted for the next address (`ServerHandler.cpp:443-550,791-797,817`; D23, rev. 3 — this
   replaces rev. 2's 5 s), `set_nodelay(true)` (barrier pings and tunnelled voice are small), then
   `mumble_client::tls::connect_with_config(tcp, server_name, Arc<ClientConfig>)` with the identity config (one
   `Arc<ClientConfig>` per bot, built once from `Identity`, ADR-0012 D10). Returns `Transport { stream: BoxStream,
   udp_peer: Some(peer_addr) }`.
2. `Connection::from_stream_with_options(stream, &client_info, &credentials, options)` with
   `ConnectionOptions::default().with_frame_limit(cfg.limits.frame_limit)` (+ `.with_client_type(ClientType::Bot)`
   after WP-L02). `Credentials` is held in a `CredentialsGuard` whose `Drop` zeroizes the password and tokens, so they
   are wiped on success, on error **and** when the establish task is aborted (review m-7); librumble zeroizes its own
   `Authenticate` copy.
3. **Wait for the post-sync `ServerConfig`** (review m-5): Murmur sends it in the same handler right after
   `ServerSync` (`Messages.cpp:624-631`). `establish` keeps reading with `Connection::next_event` until the first
   `ServerConfig`, applying every message to the initial
   state, so `Connected` is never emitted while the stricter client-default text limits apply. A server that sends none
   is accepted after the wait with a warning.
4. Steps 2-3 (the Mumble handshake up to the first `ServerConfig`) are bounded like the official client bounds them:
   it starts pinging once TLS is up and drops the connection when a ping tick finds `iMaxInFlightTCPPings` pings
   unanswered (`ServerHandler.cpp:610-627`); Murmur answers no ping before authentication (`MSG_SETUP_NO_UNIDLE`,
   `Messages.cpp:2131`). librumble's handshake cannot send pings while it runs, so the bot applies the equivalent
   bound `ping_interval × (max_in_flight_pings + 1)` = 25 s (D23).
5. On success the actor increments the connection counter (`ConnectionSeq`, diagnostic only, never part of an id), builds `StateMut` from `HandshakeOutcome` plus the messages of step 3,
   splits the connection, spawns reader/writer/voice into a `JoinSet<TaskExit>`, publishes the snapshot, sets the
   status, emits `Connected { connection, own, state, welcome_text }`. `BucketBound` starts at `bound = 1`,
   `anchor = ServerSync` reception (§2.4.1). Pre-sync users and channels produce **no** join/create events (parity:
   `client.py:286-289` ignores users until `myself` is known).

Teardown (any task exits, liveness timeout, fatal state error, shutdown): abort the remaining tasks of the
`JoinSet` (both halves get dropped, so the stream closes, `librumble/src/connection.rs:486-493`). Then the **front
window is finalised from its matcher when it already holds an echo or a denial** (review m-4: e.g. `kick` of a user
whose echo arrived before Murmur closed our socket); every other command in the FIFO or the lanes fails with
`ConnectionLost { written }`. Playback ends with `Disconnected`, the state is cleared (an empty disconnected
snapshot is published), `Disconnected { connection, reason }` is emitted, and a retry is scheduled.

Reconnection (D6, **changed in rev. 2**): exponential backoff `1 s × 2ⁿ`, capped at 60 s, **equal jitter** (a delay
drawn in `[d/2, d]`) from a per-bot `RandomState`-seeded hasher (no RNG crate); the delay resets after a connection
that stayed up ≥ 60 s. Rejects:
- `RejectPolicy::SlowRetry` (default): configuration rejects (`WrongServerPW`, `WrongUserPW`, `InvalidUsername`,
  `NoCertificate`, `WrongVersion`, `AuthenticatorFail`) retry at the maximum delay straight away; transient ones
  (`UsernameInUse` — typically our previous session not yet timed out —, `ServerFull`, `NoNewConnections`, `None`)
  use the normal backoff. `Stop` (end the bot on a configuration reject) and `Retry` (Python parity, everything with
  the normal backoff) are available.
- Every TCP attempt, whatever its outcome, is also charged to the connection budget (D25), so neither a reconnect
  storm of many bots nor a misconfigured bot can trigger Murmur's autoban (§2.5).

No state is re-applied after a reconnect (registered users get their last channel back from the server itself); near
re-applies what it wants on `Connected` (D6).

Keepalive and liveness (D23, aligned in rev. 3 with the official client, `Settings.h:486-509`, loaded at
`Settings.cpp:925-927`): a keepalive ping every `timeouts.ping_interval` = 5 000 ms (`iPingIntervalMsec`). At each tick,
if `max_in_flight_pings` = 4 keepalive pings have been sent since the last pong of **any** ping was received, the
connection is dropped with `DisconnectReason::LivenessTimeout` instead of sending a fifth
(`iMaxInFlightTCPPings`, `ServerHandler.cpp:624-627,669`); every received pong resets the count, as upstream does
(`:695`). Barrier pings neither count towards the limit nor replace keepalives, so a burst of commands does not shorten
the liveness window; an unresponsive server is detected after about 20-25 s, as by the official client. A value of 0
disables the check, as upstream.

Commands while not connected fail fast with `CommandError::NotConnected` (D5); `Bot::wait_connected()` lets a
caller wait. Commands accepted while connected but not yet written when the connection drops fail with
`ConnectionLost { written: false }` (safe to retry); written ones with `ConnectionLost { written: true }` (unknown).

### 3.4 Command pipeline and correlation

#### 3.4.1 Flow of one command

1. `Bot::<method>` builds a `CommandKind`, sends `Request::Command { kind, reply: oneshot }` (awaits mpsc capacity),
   then awaits `reply`. Dropping the future drops the receiver.
2. Actor `accept`: phase must be `Connected` (`NotConnected`); every target session must be present in the current
   state (`UserNotPresent(SessionId)`) and every target channel too (`ChannelNotPresent(ChannelId)`), D9: a definite
   local answer, nothing sent; the check reads the state as of the last message received, so a user whose join is
   still in flight is reported absent, consistently with what `Bot::state()` shows; arguments are validated (`InvalidArgument::EmptyText` — the server drops empty text silently,
   `Messages.cpp:1671-1673`); text-carrying messages are checked with `OutgoingMessage::check_limits` against the
   actor's limits (`Rejected(LimitExceeded)`); `TextTarget::CurrentChannel` is resolved to the own channel. The
   command goes to the **limited lane** if it is rate-limited (§2.4: own `UserState`, channel creation, text), else
   to the **unlimited lane**; a full lane ⇒ `QueueFull`.
3. Dispatch (each loop iteration), skipping and dropping commands whose `reply` is closed (cancelled before
   sending: never sent):
   - unlimited lane: while `fifo.len() < max_in_flight`, `try_send` `WriterJob::Command { id, message, barrier }`;
     on success push `InFlight { ts, queued_at, command }`; on `Full` stop and leave the command at the head;
   - limited lane: only when `BucketBound::in_flight == 0`; take `k = min(lane.len(), BucketBound::available(now),
     max_in_flight − fifo.len())` commands and send them as one group as above (§2.4.1); if `available` is 0, arm
     `sleep_until(BucketBound::next_available())`.
4. Writer: `send_raw(type, &message)`; then it enqueues `Inbound::Written { id }`, or `Inbound::Rejected { id, e }`
   on `SendError::Rejected(e)` (backstop for a limit lowered by a `ServerConfig` still in the reader pipeline); then
   it sends the barrier ping in both cases (keeps the FIFO aligned); `SendError::Failed` ends the writer (fatal).
   Because reports and pongs share the `Inbound` channel (§3.2), a report is always processed before its pong.
5. Reader → actor: every message is applied to the state; then, if the FIFO front carries a command, the message is
   offered to that command's matcher (`observe`).
6. On `Ping { timestamp }`: it must equal the FIFO front's `ts` → pop, record RTT, update `BucketBound` if the entry
   was limited, end the batch (§3.5.3: publish snapshot, broadcast events), then `finalize` and reply. A pong
   matching a later entry fails the skipped entries with `CorrelationLost` (non-conformant server; logged at
   `error`); an unknown timestamp is ignored with a warning.

All pings (keepalive and barrier) come from one `u64` counter, so every pong closes exactly one window. Ordering
guarantee: commands of one lane are written in submission order; there is no order between lanes (D4). The limited
lane has no deadline: near wraps calls in its own timeout where it needs one (Python used 10 s); a call cancelled before
its command is written sends nothing (review m-17).

#### 3.4.2 Outcome model (D2)

```rust
pub type CommandResult<T> = Result<Outcome<T>, CommandError>;

#[must_use]
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome<T> {
    /// The server applied the command; `T` is read from the state right after the barrier.
    Applied(T),
    /// The server refused it with a `PermissionDenied` (the first one of the window).
    Denied(Denial),
    /// The server processed the barrier without any attributable effect.
    NoEffect(NoEffectReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoEffectReason { TargetGone, AlreadyInState, Empty, Unexplained }

impl<T> Outcome<T> {
    pub fn applied(self) -> Result<T, NotApplied>;   // for `?` in callers that only accept success
    pub fn is_applied(&self) -> bool;
}

/// `send_text` only (review M-1): a delivered text has no echo, so delivery is never claimed.
#[must_use]
#[derive(Debug, Clone, PartialEq)]
pub enum TextOutcome {
    /// No denial in the window and the target still exists. Delivery itself is not observable: a text dropped
    /// silently by the server (rate limit, filter, emptied by filtering) also ends here.
    NotRefused,
    Denied(Denial),
    /// The target session or channel was absent after the barrier.
    TargetGone,
}
```

`Ok` always means "the server's definite answer", `Err` means "no answer": refused locally, never sent, or
connection lost.

#### 3.4.3 Per-command wire message, lane and outcome rules

`own` = own session, `u` = target session, `c` = target channel. "Echo" = attributable message in the window.

| Method | Message sent | Lane | `Applied` when the window holds | `Applied(T)` | `NoEffect` diagnosis |
| --- | --- | --- | --- | --- | --- |
| `move_user(u, c)` / `join_channel(c)` | `UserState { session: u, channel_id: c }` | limited iff `u == own` | `UserState` with `session == u`, `actor == own`, `channel_id == c` | `Arc<User>` | `u` or `c` absent → `TargetGone`; `u` in `c` → `AlreadyInState`; else `Unexplained` |
| `set_mute(u, b)` / `set_deaf(u, b)` | `UserState { session: u, mute or deaf: b }` | limited iff `u == own` | `UserState`, `session == u`, `actor == own`, field present | `Arc<User>` | `u` absent → `TargetGone`; else `Unexplained` |
| `set_self_mute(b)` / `set_self_deaf(b)` | `UserState { session: own, self_mute or self_deaf: b }` | limited | as above with `u = own` | `Arc<User>` | `Unexplained` |
| `set_own_comment(s)` | `UserState { session: own, comment: s }` | limited | `session == own`, `actor == own`, `comment` or `comment_hash` present | `Arc<User>` | `Unexplained` |
| `kick(u, r)` / `ban(u, r)` | `UserRemove { session: u, reason: r, ban }` | unlimited | `UserRemove` with `session == u`, `actor == own` | `()` | `u` absent → `TargetGone`; else `Unexplained` |
| `create_channel(p, name, temp)` | `ChannelState { parent: p, name, temporary }` | limited | `ChannelState` creating an id unknown at window start with `name` and `parent == p` | `Arc<Channel>` | `p` absent → `TargetGone`; else `Unexplained` |
| `rename_channel(c, name)` | `ChannelState { channel_id: c, name }` | unlimited | `ChannelState`, `channel_id == c`, `name` equal | `Arc<Channel>` | `c` absent → `TargetGone`; else `Unexplained` |
| `set_channel_description(c, s)` | `ChannelState { channel_id: c, description: s }` | unlimited | `channel_id == c` with `description` or `description_hash` (not a blob reply, §3.5.2) | `Arc<Channel>` | as above |
| `move_channel(c, p)` | `ChannelState { channel_id: c, parent: p }` | unlimited | `channel_id == c`, `parent == p` | `Arc<Channel>` | `c`/`p` absent → `TargetGone`; parent already `p` → `AlreadyInState`; else `Unexplained` |
| `set_channel_max_users(c, n)` | `ChannelState { channel_id: c, max_users: n }` | unlimited | `channel_id == c`, `max_users == n` | `Arc<Channel>` | as rename |
| `remove_channel(c)` | `ChannelRemove { channel_id: c }` | unlimited | `ChannelRemove` with `channel_id == c` | `()` | `c` absent → `TargetGone`; else `Unexplained` |
| `send_text(t, html)` → `TextOutcome` | `TextMessage { session or channel_id or tree_id: [t], message }` | limited | — (no echo exists, `Messages.cpp:1777-1786`): `NotRefused` when no denial and the target is present after the window | — | target absent → `TextOutcome::TargetGone` |
| `user_comment(u)` / `user_texture(u)` | none if the field is inline, cached or empty; else `RequestBlob { session_comment or session_texture: [u] }` | unlimited | actor-less `UserState`, `session == u`, carrying `comment`/`texture` | `Arc<str>` / `Bytes` | `u` absent → `TargetGone`; else `Empty` |
| `channel_description(c)` | none if inline, cached or empty; else `RequestBlob { channel_description: [c] }` | unlimited | `ChannelState`, `channel_id == c`, carrying `description` | `Arc<str>` | `c` absent → `TargetGone`; else `Empty` |

Notes on the table (review m-1, m-12, m-13):
- **Comments only on the bot itself** (D26, **new in rev. 2**). On another user Murmur denies a non-empty comment
  (`Messages.cpp:918-930`), and an empty one (reset) is applied by `setComment(*uSource, …)`, i.e. to the
  **requester's** comment (`:1036-1037`), while the broadcast says the target's comment was cleared: the server state
  and every client's view diverge. The bot does not offer comments on other users; Mello's `ChangeDescription` for
  another user becomes an error in near (§5).
- Channel messages carry no actor, so a channel command's `Applied` means "the window contains a change of that
  channel matching every field we sent", not "our message caused it". For `remove_channel`, `rename_channel`,
  `move_channel` and `set_channel_max_users`, another client's (or a posted cleanup's, `Server.cpp:2184-2187`) change
  with the same content inside our window is reported as `Applied`; the state is then as requested either way.
- Renaming a channel to its current name is `Denied(ChannelName)`: the sibling check includes the channel itself
  (`Messages.cpp:1369-1377`); it is not a permission problem.
- On a server whose database is read-only, every user and channel command ends `NoEffect(Unexplained)` (§2.2).

Channel edits are one command per field (D2b): bundling fields in one `ChannelState` would make a rename silently
fail whenever `parent` equals the current parent (`Messages.cpp:1490-1491` returns before anything is applied), and
Python sends one message per field as well (`common/channels.py:92-101`). Callers pipeline them; latency stays
one RTT.

#### 3.4.4 Matchers

`command.rs` defines a crate-private `enum Matcher` (one variant per row above) with
`fn observe(&mut self, msg: &Message, changes: &[Change], own: u32)` and `fn finalize(self, state: &StateMut) -> Outcome<Payload>`.
A matcher records: the first `Denial` (and counts further ones), the echo (`Arc<User>`/`Arc<Channel>` from the
change, used if the target is gone after the window), and nothing else. `PermissionDenied` handling is shared:
every denial in the window is the command's.

#### 3.4.5 Precedence and anomalies

`Rejected` (writer backstop) > `Denied` > `Applied` > `NoEffect`. For the commands in scope Murmur never sends both a
denial and an echo (every `PERM_DENIED` path of `msgUserState`, `msgUserRemove`, `msgChannelState`,
`msgChannelRemove` and `msgTextMessage` returns; only listen requests `continue`, `Messages.cpp:851-883`, not used);
seeing both is logged at `warn` and reported as `Denied`. A denial in a window without a command (keepalive) or with
an empty FIFO is emitted as `Event::UnattributedDenial` and logged.

#### 3.4.6 Weakness regression map (each has a named test, §6.3)

| Weakness (`mumble-bot-layer.md` §3.4) | Fixed by |
| --- | --- |
| W1 denial `session` is the requester | window attribution; `DenialKind::Permission { subject }` exposes it |
| W2 silent rejections hang | barrier ⇒ `NoEffect(reason)`; client-side limiter avoids rate-limit drops |
| W3 timed-out command poisons the FIFO | no timeouts; dropped futures leave the window bookkeeping intact |
| W4 actor-less `UserState` about us | `actor == own` required |
| W5 actor premise | upstream always sets actor (§2.1) |
| W6 listen partial results | out of scope; first denial wins, rest counted |
| W7 create by name / type-only denials | window + denial precedence (§2.1 refinement 1) |
| W8 text cannot fail | barrier makes denials visible; delivery stays unobservable (`TextOutcome::NotRefused`, M-1) and the limiter of §2.4.1 prevents rate-limit drops |
| W9 blob futures hang | barrier ⇒ `Empty`/`TargetGone` |
| W10 local precondition race | only presence is checked before sending (D9); state preconditions are diagnosed after the barrier |
| W11 version dependency | librumble sends both version fields (ADR-0012 D11) |

### 3.5 State cache

#### 3.5.1 Model (public snapshot types, `state/mod.rs`)

```rust
#[derive(Debug, Clone)]
pub struct ServerState { /* seq, connection: Option<Arc<ConnectionInfo>>,
                            users: HashMap<u32, Arc<User>>, channels: BTreeMap<u32, Arc<Channel>> */ }
impl ServerState {
    pub fn seq(&self) -> u64;                        // seq of the last event included
    pub fn connection(&self) -> Option<&ConnectionInfo>;
    pub fn own_user(&self) -> Option<&Arc<User>>;
    pub fn user(&self, session: SessionId) -> Option<&Arc<User>>;
    pub fn users(&self) -> impl Iterator<Item = &Arc<User>>;
    pub fn channel(&self, id: ChannelId) -> Option<&Arc<Channel>>;
    pub fn channels(&self) -> impl Iterator<Item = &Arc<Channel>>;
    pub fn users_in(&self, id: ChannelId) -> impl Iterator<Item = &Arc<User>>;
    pub fn children(&self, id: ChannelId) -> impl Iterator<Item = &Arc<Channel>>;
}

#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "independent UserState flags of the protocol")]
pub struct User {
    pub session: SessionId, pub name: String, pub registered_id: Option<u32>, pub cert_hash: Option<String>,
    pub channel: ChannelId, pub mute: bool, pub deaf: bool, pub suppress: bool, pub self_mute: bool,
    pub self_deaf: bool, pub priority_speaker: bool, pub recording: bool,
    pub comment: BlobField, pub texture: BlobField,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub id: ChannelId, pub parent: Option<ChannelId>, pub name: String, pub description: BlobField,
    pub temporary: bool, pub position: i32, pub max_users: u32, pub links: BTreeSet<ChannelId>,
    pub is_enter_restricted: bool, pub can_enter: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobField { Empty, Inline(Arc<[u8]>), Hash(BlobHash) }   // text blobs are UTF-8; accessors give &str
#[derive(Debug, Clone)]
pub struct ConnectionInfo {
    pub connection: ConnectionSeq, pub own_session: SessionId, pub welcome_text: Option<String>, pub max_bandwidth: Option<u32>,
    pub root_permissions: Option<Permissions>, pub server_version: Option<ServerVersion>,
    pub text_limits: ServerTextLimits, pub max_users: Option<u32>, pub recording_allowed: Option<bool>,
}
```

Only the bot's own types are public; `mumble_proto` structs never appear in the API. Re-exported from librumble:
`LimitExceeded`, `ServerTextLimits`, `FrameLimit` (small, stable, `non_exhaustive` where it matters).

#### 3.5.2 Apply rules (`state/apply.rs`)

`StateMut::apply(&mut self, msg: &Message) -> Result<Changes, StateError>` (single writer: the actor). Each change
carries the new and previous `Arc`s.

- `UserState`: `session` missing → ignore (warn). Unknown session → create (missing `channel_id` = root) →
  `UserJoined`. Known → merge present fields only. `comment`/`texture` handling: a field present with content of
  ≥ 128 units/bytes and no `actor` while the user's field is `Hash(h)` is a **blob reply**: the content goes to the
  `BlobCache` under `h`, the field stays `Hash(h)`, no event (§2.5). Otherwise `comment` sets `Inline` (or `Empty`
  if empty), `comment_hash` sets `Hash` (or `Empty`). Changes are computed by value; a message that changes nothing
  emits nothing (Python handlers ignore empty diffs, `client.py:272-274,307-334`).
- `UserRemove`: known → remove → `UserLeft { actor, reason, ban }`; unknown → ignore (idempotent, second
  `UserRemove` after a kick, `Server.cpp:1705-1707`). Own session → remember `Kicked { actor, reason, ban }` as the
  disconnect reason.
- `ChannelState`: `channel_id` missing → ignore (warn). Unknown → create (`ChannelCreated`). Known → merge: name,
  description/description_hash (blob-reply rule as above), temporary, position, max_users, `links` (full list
  replaces; `links_add`/`links_remove` deltas), `is_enter_restricted`, `can_enter`, `parent` (rejected with a
  warning when it would create a cycle: walk up from the new parent with a depth cap).
- `ChannelRemove`: known → remove → `ChannelRemoved`; children still pointing at it are reparented to its parent and
  users still in it are moved to its parent, each with a warning (Murmur sends those moves first,
  `Server.cpp:2007-2031`; this only guards against a misbehaving server — no dangling ids). Unknown → ignore.
- `TextMessage` → `Change::Text(IncomingText)`; `ServerConfig` → limits (`ServerTextLimits::apply_server_config`),
  `max_bandwidth`, `max_users`, `recording_allowed` → `InfoChanged`; `CryptSetup` and `UdpTunnel` never reach the
  state (routed to the voice task); every other type is ignored at `debug`.
- Invariants for an untrusted server: every walk over the channel tree is iterative with a depth cap of 1024;
  `users.len()` and `channels.len()` are capped (`ResourceLimits`, default 65 536 each) — exceeding a cap is a
  `StateError` that tears the connection down (`DisconnectReason::Protocol`).
- Initial state: `HandshakeOutcome.channel_states` then `user_states` through the same rules, no events.

#### 3.5.3 Snapshots, batches and event ordering (D7, D8, **changed in rev. 2**)

The actor processes the `Inbound` channel in **batches**. A batch ends at a pong, after 64 messages, or when the
channel is empty. At the end of a batch, in this order:
1. publish the `Arc<ServerState>` (if anything changed) through `watch`;
2. broadcast the batch's events, in message order;
3. if the batch ended at a pong: finalise that command and send its reply.

Ending a batch at each pong makes the diagnosis and the `Applied(T)` payload of command *k* read the state exactly
after window *k*, never after messages of window *k+1*.

**Invariant (review M-3):** every event a subscriber receives has `event.seq ≤ bot.state().seq()` at the time it is
received, so a consumer that resolves ids of an event through `Bot::state()` (e.g. the channel of a `UserUpdated`)
always finds them. `ServerState::seq` is the seq of the last event the snapshot reflects. A caller that reads
`Bot::state()` after a command reply sees at least the state after that command's barrier. Publishing clones two maps
of `Arc`s (O(n) pointer copies), not the users and channels.

#### 3.5.4 Events (D8)

```rust
pub struct EventEnvelope { pub seq: u64, pub connection: Option<ConnectionSeq>, pub event: Event }
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Event {
    Connecting { attempt: u32 },
    ConnectFailed { attempt: u32, error: Arc<ConnectError>, retry_in: Option<Duration> },
    Connected { connection: ConnectionSeq, own: SessionId, state: Arc<ServerState>, welcome_text: Option<String> },
    Disconnected { connection: ConnectionSeq, reason: DisconnectReason },
    UserJoined { user: Arc<User> },
    UserUpdated { user: Arc<User>, previous: Arc<User>, changes: UserChanges, actor: Option<SessionId> },
    UserLeft { user: Arc<User>, actor: Option<SessionId>, reason: Option<String>, ban: bool },
    ChannelCreated { channel: Arc<Channel> },
    ChannelUpdated { channel: Arc<Channel>, previous: Arc<Channel>, changes: ChannelChanges },
    ChannelRemoved { channel: Arc<Channel> },
    TextMessage(Arc<IncomingText>),
    ServerInfoChanged { info: Arc<ConnectionInfo> },
    UnattributedDenial(Denial),
}
pub struct Events { /* broadcast::Receiver<Arc<EventEnvelope>> */ }
impl Events { pub async fn recv(&mut self) -> Result<Arc<EventEnvelope>, EventsError>; } // Lagged(u64) | Closed
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UserChanges(u16);   impl UserChanges { pub fn contains(self, f: UserField) -> bool; pub fn is_empty(self) -> bool; }
pub struct IncomingText { pub actor: Option<SessionId>, pub sessions: Vec<SessionId>, pub channels: Vec<ChannelId>,
                          pub trees: Vec<ChannelId>, pub html: String }
```

`seq` is strictly increasing per bot; `ServerState::seq` is the seq of the last event already reflected in the
snapshot, so a consumer that subscribes, then reads a snapshot, skips events with `seq ≤ snapshot.seq()`. A consumer
that lags gets `EventsError::Lagged(n)` and resynchronises from `Bot::state()` (near: full reload towards the MPS).
The actor never waits for consumers.

Lagging loses what no snapshot contains (review m-9): `TextMessage` events (chat commands for the plugins),
`UserLeft` reasons and actors, `UnattributedDenial`. near must therefore consume the stream in a task that never
awaits an MPS RPC inline (it fans events out to its own queues); `ResourceLimits::event_capacity` (default 1024) is
configurable, and `BotStats::events_lagged` counts losses.

### 3.6 Blobs (D10, decided in rev. 3)

Fetching is **lazy**: a blob is requested only when a caller asks for it (Python fetched eagerly only because it had no
awaitable requests). Lookup order for `user_comment`/`user_texture`/`channel_description`:
1. the field is `Inline` or `Empty` → answer at once;
2. in-memory `BlobCache` (`blob.rs`): `HashMap<BlobHash, Arc<[u8]>>` plus an LRU order (`VecDeque` with lazy deletion),
   bounded by total bytes (`ResourceLimits::blob_cache_bytes`, default 8 MiB per bot);
3. on-disk cache (`blob_store.rs`), if `BotConfig::blob_dir` is set: the actor hands a read to the bot's `BlobStore`
   task (it owns all `tokio::fs` calls, so the actor never awaits file I/O) and parks the command; the result comes back
   through `Inbound::BlobRead`; a hit fills the memory cache and answers;
4. otherwise `RequestBlob` with its barrier (§3.4.3); a reply fills the memory cache and is queued for writing to disk.

On-disk layout: `<blob_dir>/<server>/<hh>/<hash-hex>`, where `<server>` is the lower-cased `host_port` with every
character outside `[a-z0-9._-]` replaced by `_`, and `<hh>` the first two hex digits. The key is the hash Mumble
announces (`comment_hash`, `texture_hash`, `description_hash`; SHA-1 of the content, `Server.cpp:2481-2495`), so a
known blob is never requested again, also after a restart. Hashes are **not verified** (that would need a SHA-1
implementation, i.e. a direct dependency on `aws-lc-rs`, and the owner asked for none); the per-server directory keeps a
server from poisoning another server's entries, and a server can only lie about its own blobs, which it controls
anyway. Writes go to `<file>.tmp-<pid>-<n>` and are renamed into place (atomic on one filesystem), so bots of the same
server may share the directory; a file that cannot be read counts as a miss and is overwritten by the next fetch. The
store's queue is bounded (64); a write that does not fit is dropped and counted (the blob is fetched again later). The
directory is not size-bounded (like Python's SQLite file); it grows with the distinct blobs seen. near passes its data
directory (`DATA_PATH/blobs`, the place of Python's `mello-<id>.sqlite`, `client.py:101`); `None` keeps the cache in
memory only (tests, tools).

### 3.7 Text messages and limits

The actor keeps its own `ServerTextLimits` starting at `CLIENT_DEFAULT` and applies every `ServerConfig` it
receives (the same values librumble tracks, `librumble/src/limits.rs`); `send_text`, `set_own_comment` and
`set_channel_description` are checked with `OutgoingMessage::check_limits` before queueing and fail with
`CommandError::Rejected(LimitExceeded)` (nothing sent). The writer's own check stays as a backstop (§3.4.1).
Splitting long messages is the caller's job (`ConnectionInfo::text_limits` is exposed). One target per call:
a multi-target `TextMessage` is dropped entirely on the first denied target (`Messages.cpp:1701-1704`), and Python
sends one message per target (`client.py:210-221`).

### 3.8 Voice

#### 3.8.1 Transport (D11)

- The voice task owns `VoiceSession` (built from `HandshakeOutcome.crypt_setup` and `server_version` with an
  `Encoder::new(channels, 48_000, Preset::Audio)`). No `crypt_setup` or a `WireFormat::Legacy` server ⇒ voice is
  unavailable for that connection (`PlayError::VoiceUnavailable`), control continues.
- UDP (`UdpMode::Auto`, default): one `UdpSocket` bound to the unspecified address **of the peer's family**
  (`[::]:0` for IPv6, `0.0.0.0:0` for IPv4) and `connect`ed to the TCP peer address (only the server's datagrams
  are received). **Transport choice (D11, rev. 6)** — `voice/udp.rs::UdpPolicy`. It starts like the official client
  and detects loss and recovery after pymumble-typed, by recent UDP pongs rather than cumulative counters:
  - **What pymumble-typed does** (`pymumble@efc27cd`, branch `feat/awaitable-commands`):
    - at `ServerSync` it sends one UDP ping and waits up to 3 s (`network/voice.py:26,82-94`, called at
      `mumble.py:315`);
    - with every ping tick (`Ping.DELAY` = 10 s, `network/ping.py:65`) it sends a UDP ping **whether or not UDP is
      active** (`ping.py:124-127`);
    - a UDP pong whose timestamp matches the last ping counts as good, and re-enables UDP when inactive
      (`voice.py:176-190`); a mismatch counts as lost (`:177-180`);
    - when no good UDP pong has arrived for more than 15 s, it falls back to TCP if UDP was active, or re-probes if it
      was already on TCP (`ping.py:129-143`);
    - `origin/main` (`6e42d40`) has the same 15 s fallback but no re-probe (`ping.py:108-110`), so recovery exists only
      on the branch Mello pins.
  - **Bot policy:**
    - **start of each connection:** UDP optimistically (D11 rev. 4, as the official client,
      `ServerHandler.cpp:120, 830`), unless `known_broken` says UDP was lost at the end of an earlier connection of
      this bot. That flag is kept in memory per server address, for the bot's runtime only, never persisted (rev. 5).
      `last_good_pong` is set to the connection start, which gives a 15 s grace. pymumble's confirm-first start is not
      taken: the owner chose the official client's optimistic start.
    - **probing:** with every keepalive tick (`ping_interval`, 5 000 ms) the actor sends `VoiceCommand::PingTick`, and
      the voice task sends one UDP ping, on UDP **and** on the tunnel. The ping carries a monotonic timestamp
      (milliseconds since connect). The last 4 outstanding timestamps are kept.
    - **good pong:** a decrypted UDP ping whose timestamp is outstanding. It updates `last_good_pong` and the UDP RTT
      statistics, and counts as `consecutive_good += 1`. A missed or unknown timestamp resets `consecutive_good` to 0
      (as pymumble's lost count, `voice.py:177-180`).
    - **loss (mid-connection included):** at each tick, if on UDP and `now − last_good_pong > 15 s`, switch to the
      tunnel and set `known_broken = true`. That is about three consecutive unanswered pings at 5 s, and pymumble's
      15 s threshold (`ping.py:129`).
    - **recovery:** on the tunnel, after **two consecutive good pongs** (about 5-10 s), switch back to UDP and set
      `known_broken = false`. pymumble switches on the first good pong (`voice.py:181-184`). The second pong is added
      so that a lossy path does not flap between the transports every 15 s.
    - **counters:** the official client's cumulative good counters are no longer used to choose the transport. They
      are still reported in every TCP ping.
    - **transport:** voice goes over UDP while on UDP and through the TCP tunnel otherwise. The bitrate is recomputed
      on each switch (§3.8.3).
    - **`UdpMode::TunnelOnly`** (forced TCP): no UDP socket, no UDP ping, always the tunnel.
  - **Server side:** UDP pings are not audio, so Murmur keeps sending our voice by tunnel until we send UDP audio again
    after recovering (`Server.cpp:1032, 1789`). Pings let it learn or refresh our UDP address.
  - **Deviations from the official client, documented in the API docs:**
    - UDP pings continue while on the tunnel; the official client stops them (`ServerHandler.cpp:631-644`);
    - loss and recovery are decided on recent pongs, not on cumulative counters (`ServerHandler.cpp:704-727`), so a
      path that breaks mid-connection is detected and a recovered path is used again.
  - **Cost:** the rule is checked at each 5 s keep-alive tick, so the fallback comes at the first tick more than 15 s
    after the last good pong: up to 20 s of voice (15 s plus one tick) can be lost when UDP breaks, at the start or
    mid-connection. A path whose round trip exceeds the tick never recovers UDP (the unanswered ping resets the count).
- The UDP socket sits behind `voice/datagram.rs`: `enum DatagramPath { Udp(UdpSocket), #[cfg(test)] Memory(..) }`,
  so the UDP policy tests run on an in-memory datagram pair under paused time instead of real sockets with a clock
  that tokio auto-advances while waiting on I/O (review m-8). One real loopback round trip, without long timers,
  checks the socket path.
- TCP tunnel: plaintext packets (WP-L02 `encode_tunnel_audio_frame_into`, into a reused `BytesMut`) on the writer's voice lane (`try_send`,
  dropped and counted when full); incoming tunnel packets go reader → voice task (`try_send`) and are parsed with
  `decode_tunnel_packet_raw` (no decryption).
- Crypt maintenance: `CryptSetup` from the server is forwarded by the actor; `apply_crypt_setup_update`;
  `UnexpectedShape` (an empty request from the server) is answered with `build_decrypt_iv_reply`. On a UDP
  decryption failure the upstream rule applies: last good packet older than 5 s and last request older than 5 s ⇒
  ask the actor (`VoiceToActor::ResyncRequest`) to send `build_resync_request()` on the control lane
  (`ServerHandler.cpp:270-279`); the decrypt-IV reply goes the same way (§3.2, single producer). The resync rule follows
  upstream (rumble's `ResyncPolicy` counts failures differently and is not reused).
- Statistics: crypt counters (`good/late/lost/resync`), UDP RTT (Welford) and packet count are published in
  `watch<VoiceStats>`; the actor builds every TCP ping (keepalive and barrier) as a full `mumble_proto::tcp::Ping`
  with these plus its TCP RTT statistics and sends it with `send_raw(MessageType::Ping, ..)` (the path WP-L01 kept
  for this, `WP-L01-librumble-bot-readiness.md` §1 non-goals).

#### 3.8.2 Playback API and pacing (D12, D13)

```rust
impl Bot {
    pub async fn play<R>(&self, pcm: R, gain: Gain) -> Result<Playback, PlayError>
    where R: tokio::io::AsyncRead + Send + Unpin + 'static;          // s16le, 48 kHz, VoiceConfig::channels
    pub async fn set_bandwidth(&self, bits_per_second: u32) -> Result<(), CommandError>;
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gain(f32);          // Gain::new(f32) -> Option<Gain> (finite, ≥ 0); Gain::UNITY; Gain::SILENT
#[derive(Debug)]
pub struct Playback { /* Arc<PlaybackShared>, watch::Receiver<Option<PlaybackEnd>> */ }
impl Playback {
    pub fn stop(&self);                         // terminator, then PlaybackEnd::Stopped
    pub fn set_gain(&self, gain: Gain);
    pub fn frames_sent(&self) -> u64;
    pub fn position(&self) -> Duration;         // frames_sent × 20 ms
    pub async fn finished(&mut self) -> PlaybackEnd;
}
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum PlaybackEnd { SourceEnded, SourceError(Arc<std::io::Error>), Stopped, Replaced, Disconnected, BandwidthTooLow,
                       Shutdown }
```

- Pull model: a source task reads exactly one 20 ms frame (`960 × channels × 2` bytes) at a time from the reader
  (`read_exact`; it is the task's only await, so cancellation by abort is harmless) into buffers from a small pool
  (8 frames ≈ 160 ms) circulating between the source task and the voice task through two bounded channels: no
  PCM allocation per frame (rumble hot-path rule). Encoding: the tunnel path writes into a reused `BytesMut`
  (WP-L02); the UDP path keeps librumble's three allocations per frame in `encode_audio_frame`
  (`librumble/src/voice.rs:483-494`), an accepted residual (review m-10): their cost is negligible next to the
  Opus encode (0.11-0.16 ms per frame measured by the review), and removing them needs an `encrypt_into` in
  `voice_crypto`, left to a later librumble change. EOF with a partial frame pads it with zeros (pymumble pads too,
  `sound/encoder.py:43-45`).
- Pacer (`voice/pacer.rs`): absolute deadlines `start + n × 20 ms` with `sleep_until`; if more than 100 ms late it
  resynchronises to `now` and counts the skipped ticks. `frame_number` advances by 2 per tick (10 ms units, also over
  skipped ticks and underrun ticks, so receivers see real gaps) and is monotonic per connection.
- Per tick: take a filled frame (`try_recv`); apply the gain (saturating `i16` multiply, `audioop.mul` semantics);
  encode; send by the current transport. Underrun: after 5 consecutive empty ticks (100 ms) send one terminator
  (encoded silence with `is_terminator`), resume normally when frames return. Source end or `stop()`: one terminator
  frame, then `PlaybackEnd`. pymumble sends no terminator (divergence, D13): without it clients keep showing the
  bot as talking until their own timeout.
- One playback per bot: a second `play` ends the first with `Replaced`. Dropping the `Playback` handle does not stop
  it (near's player keeps the handle). Playback ends with `Disconnected` when the connection drops (Python parity,
  `sound/voice.py:34-35`).
- Channels come from `VoiceConfig::channels` (Mello's per-client `stereo`), fixed per connection: this fixes the
  Python mono bug (§2.6).

#### 3.8.3 Bitrate (D13)

`voice/bitrate.rs`: `opus_bitrate(requested_total, server_max, transport, frame_10ms = 2) -> i32 =
clamp(min(requested_total, server_max) − overhead, 8_000, MAX_OPUS_PAYLOAD * 8 * 1000 / frame_ms)` (rev. 4: the ceiling is librumble's 960-byte Opus
payload, `MAX_OPUS_PAYLOAD × 8 / 0.02 s`, ADR-0015 D-L9, so the encoder is never asked for more than it may emit) with
`overhead = (20 + 8 + 4 + 1 + 2 + (12 if tunnel) + frame_10ms) × 800 / frame_10ms` bits/s (upstream formula,
`AudioInput.cpp:745-752`; 14 800 b/s on UDP, 19 600 b/s tunnelled at 20 ms). Recomputed on transport switch,
`ServerConfig.max_bandwidth`, and `set_bandwidth`. VBR off (`Encoder::toggle_vbr(false)`, upstream client uses CBR,
`AudioInput.cpp:248`) so that peaks never cross the server's per-user bandwidth check (`Server.cpp:1217`).

Too little bandwidth (review m-15): the server charges `20 + 8 + 4 + payload` bytes per packet against
`max_bandwidth / 8` per second (`Server.cpp:1212-1217`), so at 8 kb/s Opus (20-byte payloads, 50 packets/s) it needs
about 20.8 kb/s. When `min(configured, server_max)` is below `overhead + 8 000` (22.8 kb/s on UDP, 27.6 kb/s
tunnelled), `play` fails with `VoiceUnavailable(BandwidthTooLow)` and a running playback ends with
`PlaybackEnd::BandwidthTooLow`; aggregating several frames per packet (upstream's answer, `AudioInput.cpp:691-704`) is
out of scope. Also documented: the server silently drops the audio of a muted, suppressed or self-muted bot
(`Server.cpp:1207-1208`); playback runs, nobody hears it.

#### 3.8.4 Receive and the decoder cap (WP-L01 review F8)

`VoiceReceive::Off` (default): UDP and tunnel packets are decrypted/parsed with the raw functions only (pings and
crypt counters), audio is discarded, librumble creates no decoder (`decode_packet_raw` creates none,
`librumble/src/voice.rs:519-529`), so F8 cannot occur. `VoiceReceive::Raw` (task B16, **required in rev. 2**: it is the
oracle of the voice conformance scenarios, §6.2; off by default): audio packets from
sessions present in the state are forwarded as `VoicePacket { sender: SessionId, frame_number, opus: Bytes,
is_terminator, context }` on a bounded channel (drop when full, counted); packets from unknown sessions are dropped.
No decoder is ever created in this WP; a later decoded mode must call `forget_sender` on `UserLeft` and cap
decoders by the state's session set.

### 3.9 Observability

- `tracing` only. One span per bot (`mumble_bot{bot = %config.label}`), a child span per connection
  (`connection{seq}`), the command id in command-level events.
- Levels: `info` connect/disconnect/reconnect schedule; `warn` anomalies (unattributed denial, denial plus echo,
  reparenting, unknown pong, rejected parent cycle, decode errors); `error` correlation loss, fatal I/O; `debug`
  per command outcome and ignored message types; `trace` per message type and size.
- Never logged: password, tokens, key material, message text, comments, descriptions (user content; lengths only).
  Every type holding a secret has a hand-written redacting `Debug` (`Secret`, `Identity`, `BotConfig`).
- `Bot::stats() -> BotStats`: reconnects, command outcomes by kind, rate-limiter waits, in-flight high-water mark,
  TCP and UDP RTT average/deviation, voice frames sent/dropped/underruns, events lagged (no metrics crate).

### 3.10 Cancellation and shutdown

- Every `Bot` method future is cancel-safe: dropped before the command is written ⇒ never sent; after ⇒ the
  command completes on the server and its window is still consumed (no poisoning, W3).
- All `select!` arms of the actor and voice task are cancel-safe (`mpsc::recv`, `watch::changed`,
  `JoinSet::join_next`, `sleep_until`, `UdpSocket::recv`, librumble's `next_event`). The writer is never cancelled
  in the middle of a send (it only selects between its two receive queues, then awaits the send to completion).
- `Bot::shutdown(&self)` (idempotent, awaitable): stop accepting commands (`Terminated`), let in-flight windows
  finish for up to `timeouts.shutdown_drain` (default 2 s), stop playback with a terminator, `WriterJob::Close`
  (writer flushes then `shutdown()`, i.e. TLS `close_notify`), abort the reader, end the actor; resolves when the
  actor has exited. Dropping the last `Bot` handle triggers the same sequence (the request channel closes); internal
  tasks never hold a `Bot`.
- `Bot::spawn` requires a runtime: it uses `tokio::runtime::Handle::try_current()` and returns
  `ConfigError::NoRuntime` instead of panicking.
- If the actor task panics, a drop guard publishes `ConnectionStatus::Stopped`; pending and later requests fail
  with `Terminated` (their reply senders are dropped). Nothing restarts the actor: the owner of the `Bot` (near)
  decides (review m-17).

### 3.11 Error model (`thiserror`, all `#[non_exhaustive]`, each enum in its module, re-exported by `error.rs`)

```rust
pub enum ConfigError { NoRuntime, InvalidHost(String), InvalidTimeout(&'static str), InvalidLimit(&'static str) }
pub enum IdentityError { NoCertificate, NoPrivateKey, Pem(rustls::pki_types::pem::Error), Tls(rustls::Error) }
pub enum ConnectError {
    Resolve(Arc<io::Error>), NoAddress, Tcp(Arc<io::Error>), Tls(Arc<io::Error>), Timeout,
    Rejected { kind: RejectKind, reason: Option<String> }, Handshake(String /* MessageError text, no secrets */),
    Shutdown,
}
pub enum CommandError {
    NotConnected, UserNotPresent(SessionId), ChannelNotPresent(ChannelId), InvalidArgument(InvalidArgument),
    Rejected(LimitExceeded), QueueFull, ConnectionLost { written: bool }, CorrelationLost, Terminated,
}
pub enum PlayError { NotConnected, VoiceUnavailable(VoiceUnavailable), Terminated }
pub enum VoiceUnavailable { NoCryptSetup, LegacyServer, BandwidthTooLow { available: u32, needed: u32 } }
pub enum DisconnectReason { ServerClosed, Kicked { actor: Option<SessionId>, reason: Option<String>, ban: bool },
    Io(Arc<io::Error>), Protocol(String), LivenessTimeout, CorrelationLost, Shutdown }
```

Decode errors (D24, **amended in rev. 4**, review B-2, ADR-0015): Murmur parses every client message, discards its
unknown fields (`msg.DiscardUnknownFields()`, `Server.cpp:1864, 1878`; wrong-wire-type fields and unknown groups are
unknown fields to the C++ runtime) and forwards the result, so through upstream Murmur only invalid UTF-8 in a string
field can reach the bot from another user. After WP-L02, librumble repairs it to U+FFFD exactly as Murmur reads it and,
as hardening, also ignores wrong-wire-type fields and skips unknown groups as the C++ runtime does — only when strict
decoding fails, each repair counted by `repaired_decodes()` (exposed in `BotStats`). A decode error that remains is a
structural error (truncation, bad varint, unbalanced group) that Murmur's own parser rejects (`Server.cpp:1863`).
Such an error therefore comes from a broken server; it ends the connection (`DisconnectReason::Protocol`) because a skipped
`UserState`/`ChannelState` would make the cache diverge silently, and the reconnect is charged to the connection
budget, so it can never trigger an autoban. Before the WP-L02 pin (B13) the bot must not be deployed (§2.3).

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial { pub kind: DenialKind, pub reason: Option<String> }
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DenialKind {
    Permission { permission: Permissions, channel: ChannelId, subject: Option<u32> },
    SuperUser, ChannelName { name: Option<String> }, TextTooLong, H9K, TemporaryChannel,
    MissingCertificate { session: Option<u32> }, UserName { name: Option<String> }, ChannelFull, NestingLimit,
    ChannelCountLimit, ChannelListenerLimit, UserListenerLimit, Text, Unknown(i32),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Permissions(u32);   // in ids.rs; consts WRITE 0x1 … RESET_USER_CONTENT 0x100000 (mumble@08ac9b7:src/ACL.h:22-41)
```

### 3.12 Untrusted-input hygiene (rumble lessons)

Depth caps on channel walks, cycle rejection, entity caps, no dangling ids after removal (§3.5.2); the frame limit
is set well below the protocol maximum (rev. 5, `ResourceLimits::frame_limit`, ADR-0012 D1):
- **floor 2 MiB** (2 097 152 bytes) until the post-sync `ServerConfig`, which covers the handshake burst (textures and
  long comments arrive there as hashes);
- then the reader raises it to `max(floor, 3 × image_message_length + 64 KiB)`, capped at the protocol maximum, with
  `ConnectionReader::set_frame_limit`. The largest legitimate frames are an image message of up to
  `image_message_length` UTF-16 units (≤ 3 UTF-8 bytes each) and a texture blob of up to `image_message_length` bytes;
  Murmur enforces both bounds (`Server.cpp:2511-2515` for texts, `Messages.cpp:943` for textures);
- with Murmur's default `imagemessagelength` of 1 MiB (`Meta.cpp:106`) this gives 3.06 MiB instead of 8 MiB;
- an announced `0` (unlimited) gives the protocol maximum;
- the floor is configurable, and a server that sends a frame above the limit ends the connection (`PayloadTooLarge`),
  as ADR-0012 D1 documents.

Raw voice only for
sessions in the state; per-frame buffers reused; inbound queue bounded in bytes (16 MiB, §3.2); secrets redacted
and zeroized (`Secret` wraps `zeroize::Zeroizing<String>`, `CredentialsGuard` wipes on drop and on abort); invalid
UTF-8 decoded lossily (WP-L02).

---

## 4. Public API summary

```rust
// ids.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)] pub struct SessionId(pub u32);   // Mumble session number, as near/MPS use it (D9)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)] pub struct ConnectionSeq(u32);  // diagnostic counter of the bot's connections
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)] pub struct ChannelId(pub u32);
#[derive(Clone, PartialEq, Eq, Hash)] pub struct BlobHash(/* Arc<[u8]> */);   // Debug prints hex

// config.rs (all #[non_exhaustive], built with new()/Default + with_* methods)
pub struct BotConfig { pub server: ServerAddress, pub username: String, pub password: Option<Secret>,
    pub access_tokens: Vec<Secret>, pub identity: Option<Identity>, pub release: String, pub label: String,
    pub voice: VoiceConfig, pub reconnect: ReconnectPolicy, pub rate_limit: RateLimitConfig,
    pub timeouts: Timeouts, pub limits: ResourceLimits, pub connection_budget: Arc<ConnectionBudget>,
    pub blob_dir: Option<PathBuf> }
impl BotConfig { pub fn new(host: impl Into<String>, port: u16, username: impl Into<String>) -> Self; /* with_* */ }
pub struct ServerAddress { pub host: String, pub port: u16 }
pub struct VoiceConfig { pub channels: AudioChannels, pub bandwidth: u32, pub udp: UdpMode, pub receive: VoiceReceive }
pub enum AudioChannels { Mono, Stereo }  pub enum UdpMode { Auto, TunnelOnly }  pub enum VoiceReceive { Off, Raw }
pub struct ReconnectPolicy { pub enabled: bool, pub initial_delay: Duration, pub max_delay: Duration,
    pub reset_after: Duration, pub on_reject: RejectPolicy }
pub enum RejectPolicy { SlowRetry, Retry, Stop }                                // default SlowRetry (§3.3)
pub struct RateLimitConfig { pub enabled: bool, pub messages_per_second: u32, pub burst: u32 }  // §2.4.1, no margin
pub struct Timeouts { pub connect: Duration /* per address, TCP+TLS: 30 000 ms */,
    pub ping_interval: Duration /* 5 000 ms */, pub max_in_flight_pings: u32 /* 4; 0 disables */,
    pub shutdown_drain: Duration }      // handshake bound = ping_interval × (max_in_flight_pings + 1), D23
pub struct ResourceLimits { pub frame_limit: FrameLimit, pub max_users: usize, pub max_channels: usize,
    pub blob_cache_bytes: usize, pub event_capacity: usize, pub request_queue: usize, pub lane_capacity: usize,
    pub max_in_flight: usize, pub inbound_bytes: usize }

// budget.rs (D25)
pub struct ConnectionBudget { /* std Mutex<HashMap<String /* lower-cased host */, VecDeque<Instant>>> */ }
impl ConnectionBudget {
    pub fn new(max_attempts: u32, window: Duration) -> Arc<Self>;
    pub fn process_default() -> Arc<Self>;   // one per process (OnceLock), 8 attempts per 120 s per host
    pub fn unlimited() -> Arc<Self>;
    pub async fn reserve(&self, host: &str);  // waits (tokio::time::sleep_until) for a free slot, then records it
}

// identity.rs / secret.rs
#[derive(Clone)] pub struct Identity { /* Arc<rustls::ClientConfig> */ }      // Debug redacted
impl Identity { pub fn from_pem(pem: &[u8]) -> Result<Self, IdentityError>;
    pub fn from_der(chain: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>) -> Result<Self, IdentityError>; }
#[derive(Clone)] pub struct Secret(/* Zeroizing<String> */);                   // Debug "<redacted>", no Display
impl Secret { pub fn new(value: String) -> Self; pub fn expose(&self) -> &str; }

// connect.rs
pub trait AsyncStream: AsyncRead + AsyncWrite + Send + Unpin + 'static {}       // blanket impl
pub type BoxStream = Box<dyn AsyncStream>;
pub struct Transport { pub stream: BoxStream, pub udp_peer: Option<SocketAddr> }
pub trait Connector: Send + Sync + 'static {
    fn connect<'a>(&'a self, server: &'a ServerAddress, budget: &'a ConnectionBudget)
        -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>>;
}
pub struct TcpTlsConnector { /* Arc<rustls::ClientConfig>, timeout */ }

// bot.rs
#[derive(Clone)] pub struct Bot { /* Arc<Shared> */ }                           // Debug: label + status
impl Bot {
    pub fn spawn(config: BotConfig) -> Result<(Bot, Events), ConfigError>;
    pub fn spawn_with(config: BotConfig, connector: Arc<dyn Connector>) -> Result<(Bot, Events), ConfigError>;
    pub async fn connect(config: BotConfig) -> Result<(Bot, Events), ConnectError>;
    pub async fn connect_with(config: BotConfig, connector: Arc<dyn Connector>) -> Result<(Bot, Events), ConnectError>;
    pub fn status(&self) -> ConnectionStatus;
    pub async fn wait_connected(&self) -> Result<ConnectionSeq, CommandError>;
    pub fn state(&self) -> Arc<ServerState>;
    pub fn watch_state(&self) -> tokio::sync::watch::Receiver<Arc<ServerState>>;
    pub fn subscribe(&self) -> Events;
    pub fn stats(&self) -> BotStats;
    pub async fn shutdown(&self);
    // commands (§3.4.3): user, channel and blob commands return CommandResult<T>;
    // pub async fn set_own_comment(&self, html: String) -> CommandResult<Arc<User>>;
    // pub async fn send_text(&self, target: TextTarget, html: String) -> Result<TextOutcome, CommandError>;
    // voice (§3.8.2); raw voice (B16): pub fn voice_packets(&self) -> Option<VoicePackets>;
}
pub enum ConnectionStatus { Connecting { attempt: u32 }, Connected { connection: ConnectionSeq, own: SessionId },
    Waiting { attempt: u32, retry_at: tokio::time::Instant }, Stopped }
pub enum TextTarget { CurrentChannel, User(SessionId), Channel(ChannelId), Tree(ChannelId) }
```

`Bot` is `Send + Sync + Clone`; all methods take `&self`.

---

## 5. Divergences from the Python backend (deliberate)

| Python | near / mumble-bot | Why |
| --- | --- | --- |
| Commands bounded by 10 s, failure = log (`utils.py:23-44`) | definite `Outcome`; no timeout; liveness only | determinism (W1-W10) |
| Text sends not confirmed (`client.py:205-222`) | `send_text` returns `TextOutcome::{NotRefused, Denied, TargetGone}`; delivery itself is not observable | W8, M-1 |
| No client-side pacing, `command_limit` unused (`client.py:127`) | a proven upper bound of the server bucket (§2.4.1) delays limited commands | silent server drops avoided (D4, B-1) |
| SQLite blob DB per client (`client.py:101`), eager fetch | lazy fetch, in-memory cache plus an on-disk content-addressed directory per server under `blob_dir` | no SQLite in the binary; known blobs survive restarts (D10) |
| Encoder always stereo (mono bug) | encoder channels = configuration | bug fix (D13) |
| No terminator; pacing by `sleep` | terminator at end/underrun/stop; deadline pacer | receivers stop "talking" state promptly; no drift |
| Bitrate overhead 12 800/18 400 b/s (`sound/encoder.py:61-71`) | upstream formula 14 800/19 600 b/s | matches the server's accounting |
| Backoff 1 → 64 s, no jitter | 1 → 60 s with jitter, reset after a stable connection | many bots to one server (D6) |
| Every reject retried | same by default; `RejectPolicy::Stop` available | D6 |
| TLS 1.2 only (pymumble) | rustls TLS 1.2/1.3 | library default, same identity |
| Avatar converted with Pillow (`common/sessions.py:147-158`, probably broken) | raw texture bytes | conversion is near's |
| Session ids as plain ints | the same numbers in a `SessionId` newtype; an absent session is a definite `UserNotPresent` | type safety without changing the ids near and the MPS exchange (D9) |
| Absent removal actor → the user itself (`users.py:356-365`) | `actor: None` | no invented actor; near maps `None` to "left" |
| `set_comment` on any user (`common/sessions.py:131-135`) | only `set_own_comment`; near answers `ChangeDescription` on another user with an error | upstream applies a reset to the requester (`Messages.cpp:1036-1037`, D26) |
| Eager blob fetch (`blob_greedy_update=True`, `client.py:113`) with `on_user_updated` on arrival | lazy fetch on request, no event for a blob reply | traffic; the hash change already produced the event (m-14) |
| Invalid UTF-8 parsed as `bytes`, connection kept | decoded lossily with U+FFFD (WP-L02), connection kept | same outcome as Murmur's own `QString::fromUtf8` (B-2) |
| Every bot reconnects on its own (restore at boot sequential) | process-wide connection budget per server host | Murmur autoban (M-2, D25) |

---

## 6. Test strategy

### 6.1 Pyramid and tools

- **Unit tests** (pure, in-module): state apply rules, matchers/finalize, `BucketBound` with its property test,
  connection budget, backoff, bitrate, gain, pacer arithmetic, blob cache, identity parsing, denial mapping, redaction.
- **Scenario tests** (`crates/mumble-bot/tests/scenarios/`): each scenario is written once against a small
  `Backend` abstraction (connect N bots with given privileges, run, observe) and runs against two backends:
  - the **fake** (`mumble-bot-fake`, over `tokio::io::duplex`, `#[tokio::test(start_paused = true)]`, always run);
  - **real Murmur** (`tests/conformance.rs`, `#[ignore]`, enabled by `MUMBLE_BOT_MURMUR_ADDR` and
    `MUMBLE_BOT_SUPERUSER_PASSWORD`), against the pinned image of D20. A conformance run is **mandatory** before the
    review of B10/B12 is accepted (gate CR1) and before B14-B16 (gate CR2) (review M-4).
- **Transcripts**: the Murmur run records, per scenario, the server→bot messages of each window (type and the fields
  the matchers read, ids normalised to scenario-local names, no user content beyond the test strings) into
  `tests/transcripts/<scenario>.txt`; the fake run of the same scenario compares its windows with the committed
  transcript (`transcript_matches_murmur_<scenario>`). A divergence of the fake from Murmur therefore fails a test
  that runs on every build, not only on conformance runs.
- **Fake-only tests**: interleavings Murmur cannot be forced into (another client processed between our command and
  its barrier, pong anomalies, structurally broken frames, entity caps, lag) use the fake's scripted mode.
- **TLS test**: a rustls server (dev-dependency `tokio-rustls`) over duplex requiring a client certificate checks
  that `Identity::from_pem` presents the fixture certificate.
- **Loopback sockets**: `TcpTlsConnector` against a `127.0.0.1` listener; one real UDP loopback round trip without
  long timers; every UDP *policy* test uses the in-memory datagram pair under paused time (review m-8).
- **Live check** (manual, optional): `examples/live_check.rs` with `MUMBLE_TEST_HOST`/`PORT`/`USERNAME`/`PASSWORD`,
  read-only actions only (connect, snapshot, `send_text` to its own session, `user_comment` of itself, one second of
  generated tone, shutdown), per `librumble/porting/COMPAT_TESTING.md`.

### 6.2 The fake server (`mumble-bot-fake`) and the conformance backend

- `FakeServer` is a **world** accepting several connections that share one state (users, channels, ACL oracle), so a
  scenario connects a privileged bot, an unprivileged bot and a target bot exactly as it does against Murmur.
  Builder: channels, pre-existing users, `PermissionPolicy` (closure `Fn(actor, channel, perm) -> bool`; SuperUser
  semantics for the privileged account as in Murmur), server rate limit (its own copy of the bucket of §2.4), text
  limits, `max_bandwidth`, server version, autoban parameters, read-only database flag, reject/hang next handshake.
- Each connection: reads `Version` + `Authenticate` (records `client_type`), sends `Version`, `CryptSetup` (valid key
  and nonces), `ChannelState`s, `UserState`s, `ServerSync`, `ServerConfig`; then processes frames **strictly in
  order, to completion, before reading the next** (the Murmur property under test).
- Semantics after the cited upstream paths: `Ping` echo (`Messages.cpp:2127-2156`); `UserState` incl. echo with
  actor, silent paths, self-only fields and the `setComment(*uSource)` quirk (`:790-1245`); `UserRemove`
  (`:1258-1308`) and the later actor-less second `UserRemove`; `ChannelState` create/edit (`:1315-1611`) incl.
  temporary move-in and the sibling-name check that includes the channel itself; `ChannelRemove` with cascade
  (`Server.cpp:1996-2055`); `TextMessage` (`:1632-1790`, original bytes forwarded verbatim); `RequestBlob`
  (`:2495-2538`); read-only database filter (`Server.cpp:1815-1855`); autoban (`Meta.cpp:1000-1020`);
  `UDPTunnel` decoded as plaintext and relayed to the other connections as Murmur does for TCP-only users.
- Test controls: `before_frame(conn, n, action)` (another client's action processed between two of the bot's
  frames), `push(conn, message)`, `push_raw(conn, type, bytes)` (e.g. invalid UTF-8), `stall_pings(conn)`,
  `drop_connection(conn)`, `received(conn)`, `async_effects(true)` (posted effects after the next pong), transcript
  capture.
- Scripted mode (`script.rs`) for byte-exact sequences the model cannot produce (unknown pong, denial plus echo, pong
  out of order, malformed protobuf, oversized entity counts).
- Conformance backend: privileged bot = `SuperUser` (password from the container's `MUMBLE_SUPERUSER_PASSWORD`),
  unprivileged bots = unregistered certificates (expected to lack `MuteDeafen`, `Move`, `Kick`, `MakeChannel`
  under Murmur's default ACL; the first run's transcripts are authoritative), raw librumble connections for byte-level injection (invalid UTF-8). Assertions are on outcome
  categories; exact denial details come from the recorded transcripts.

Scenarios run on both backends (at least): every row of §3.4.3 with `Applied` (privileged), `Denied`
(unprivileged), `NoEffect` (no-op move, unknown/departed target), W1, W2, W4, W7 (sequential same-name create), W8
(server-side `TextTooLong` on an HTML text longer than `message_length`), W9, temporary-channel create, cascade
removal, rename to the same name, `set_own_comment`, kick of a third bot (incl. the second `UserRemove`),
`text_burst_of_20_all_delivered` (receiver bot counts, real bucket), `invalid_utf8_text_does_not_disconnect` (after
B13), `reconnect_storm_respects_attempt_budget` (12 bots, default autoban, no ban), and in CR2:
`tunnel_voice_is_relayed` and `udp_voice_is_relayed` (receiver bot in `VoiceReceive::Raw` counts frames, checks
increasing frame numbers and the terminator).

### 6.3 Test list (named; each task in §7 lists its subset)

State (`state::apply` unit): `user_state_creates_unknown_session`, `partial_user_state_merges_present_fields_only`,
`no_change_emits_no_event`, `user_remove_unknown_is_ignored`, `blob_reply_fills_cache_without_event`,
`short_comment_is_inline`, `comment_hash_replaces_inline`, `channel_parent_cycle_is_rejected`,
`channel_remove_reparents_orphans`, `deep_channel_chain_walk_is_capped`, `user_cap_exceeded_is_protocol_error`,
`server_config_updates_limits_and_bandwidth`, `initial_state_from_handshake_emits_no_events`.

Correlation (unit on synthetic windows, plus scenarios): `w1_denial_for_mute_of_other_user_is_attributed`,
`w1_denial_subject_is_requester`, `w2_noop_move_is_no_effect_already_in_state`, `w2_target_leaving_in_window_is_target_gone`,
`w2_rate_limited_drop_is_unexplained` (scripted, server stricter than config),
`w3_cancelled_command_does_not_shift_later_results`, `w4_actorless_move_of_self_is_not_an_echo`,
`w7_concurrent_create_same_name_denies_ours` (both orders, fake), `w7_type_only_denial_is_attributed`,
`w8_text_denial_is_reported`, `text_rate_limited_drop_is_indistinguishable` (scripted: `NotRefused`, documents the
limit), `w9_blob_of_departed_user_is_target_gone`, `w9_empty_blob_is_empty`,
`w10_noop_detected_after_barrier_not_before`, `other_client_edit_in_window_is_not_our_echo`,
`other_client_remove_in_window_reports_applied` (documents m-12), `rename_to_same_name_is_denied_channel_name`,
`read_only_server_gives_unexplained`, `text_to_departed_session_is_target_gone`,
`denial_and_echo_reports_denied_and_warns`, `unattributed_denial_is_an_event`, `pong_mismatch_is_correlation_lost`,
`pipelined_commands_resolve_in_order`, `async_second_user_remove_after_kick_is_idempotent`,
`temporary_channel_create_moves_creator_in_window`, `report_precedes_pong_across_batches` (m-2),
`writer_full_keeps_command_at_lane_head` (m-3), `echo_before_teardown_is_reported` (m-4),
`diagnosis_reads_state_after_own_window_only` (batch ends at pong).

Lifecycle: `connect_publishes_snapshot_and_connected_event`, `connected_waits_for_server_config` (m-5, within the handshake bound),
`connect_returns_rejected`, `blackholed_first_address_falls_back_to_next_after_connect_timeout` (m-6, D23), `spawn_retries_with_backoff_and_equal_jitter_bounds`,
`backoff_resets_after_stable_connection`, `config_reject_retries_at_max_delay`, `reject_policy_stop_stops`,
`reconnect_storm_respects_attempt_budget` (fake, 20 bots, paused time), `budget_counts_every_address_attempt`,
`four_unanswered_keepalives_disconnect_at_fifth_tick`, `any_pong_resets_in_flight_count`,
`barrier_pings_do_not_count_towards_liveness`, `handshake_bounded_by_ping_budget`, `keepalive_every_five_seconds`, `commands_when_disconnected_fail_fast`,
`command_for_absent_session_is_user_not_present`, `command_for_absent_channel_is_channel_not_present`,
`sessions_unchanged_across_bot_reconnect` (D9), `in_flight_command_lost_reports_written`, `queued_command_lost_reports_not_written`,
`shutdown_drains_then_closes`, `drop_last_handle_shuts_down`, `actor_panic_publishes_stopped` (m-17),
`event_never_ahead_of_snapshot` (M-3: a subscriber resolving every event's ids through `Bot::state()` always finds
them, over random batch boundaries), `events_seq_and_snapshot_seq_align`, `lagged_subscriber_gets_lagged_then_continues`,
`inbound_byte_budget_backpressures_reader` (m-17), `frame_limit_floor_before_server_config`,
`frame_limit_raised_from_image_message_length`, `unlimited_image_length_gives_protocol_max` (rev. 5), `client_type_bot_is_sent` (after B13),
`invalid_utf8_text_does_not_disconnect` and `invalid_utf8_channel_name_in_handshake_connects` (after B13, B-2),
`malformed_frame_tears_down_within_budget`, `credentials_are_zeroized_after_handshake`,
`credentials_are_zeroized_on_abort` (m-7).

Rate limiting: `limiter_never_overflows_murmur_bucket` (property test, B-1: a reference copy of Murmur's
`LeakyBucket` in test code is fed by arrival times = send times + random one-way delays with TCP order kept,
pongs = arrival + random return delay; demand patterns saturating, bursts of 1-30 at random intervals, and adversarial
spacing around 999/1000/1001 ms; parameters (1, 5), (1, 1), (2, 10), (4, 15); 1 000 seeds × 300 messages with a small
deterministic xorshift generator in the test; asserts **zero drops**, and throughput ≥ 0.8 × rate when rate × RTT ≤ 0.25, otherwise ≥ 0.8 × rate / (1 + rate × RTT) (the bound re-anchors on the pong, so the saturated period is 1/rate + RTT; corrected during B4) so
an over-conservative regression is caught too), `handshake_version_counts_one_token`,
`burst_after_idle_sends_burst_at_once`, `limited_group_waits_for_its_pongs`, `unlimited_lane_not_blocked_by_limited_lane`,
`self_move_is_limited_other_move_is_not`, `burst_of_texts_is_delayed_not_dropped` (fake with server limiter and
injected per-frame delays).

Text and blobs: `over_limit_text_is_rejected_locally`, `empty_text_is_invalid_argument`,
`text_to_current_channel_resolves_own_channel`, `inline_comment_needs_no_request`, `cached_blob_needs_no_request`,
`blob_cache_evicts_lru_by_bytes`, `blob_on_disk_is_not_requested_after_restart`, `blob_reply_is_written_atomically`,
`unreadable_blob_file_is_a_miss`, `blob_dir_is_per_server`, `blob_store_full_drops_write_and_counts`,
`no_blob_dir_keeps_memory_only` (temporary directories under `std::env::temp_dir()` with pid and counter).

Voice: `pacer_keeps_20ms_deadlines`, `pacer_resyncs_after_100ms_stall`, `frame_numbers_step_by_two`,
`terminator_at_end_of_source_with_padding`, `underrun_sends_one_terminator_then_resumes`,
`stop_sends_terminator_and_ends_stopped`, `second_play_replaces_first`, `disconnect_ends_playback`,
`gain_saturates`, `tunnel_payload_is_plaintext` (fake decodes it), `mono_config_encodes_mono_opus`,
`bitrate_follows_server_max_and_transport` (incl. the 384 kb/s ceiling), `too_low_bandwidth_is_voice_unavailable` (m-15),
`udp_used_from_the_start`, `no_fallback_within_15s_grace`, `falls_back_after_15s_without_good_pong_at_start`,
`mid_connection_break_falls_back_and_recovers` (UDP works, the in-memory pair then drops every datagram: tunnel after
15 s with no audio frame lost after the switch; the pair heals: back to UDP after two good pongs; rev. 6),
`udp_pings_continue_while_on_tunnel`, `single_pong_on_lossy_path_does_not_switch_back`,
`mismatched_pong_resets_consecutive_good`, `known_broken_server_starts_on_tunnel_after_reconnect_and_recovers`,
`known_broken_is_not_persisted` (a fresh `Bot` starts on UDP), `tunnel_only_has_no_udp_socket_and_no_udp_ping`,
`bitrate_recomputed_on_transport_switch` (all in-memory datagrams, paused time), `resync_request_follows_upstream_5s_rule`,
`resync_request_goes_through_actor`, `ping_carries_crypt_and_rtt_stats`, `udp_bind_matches_peer_family`,
`udp_loopback_round_trip` (real socket, short), `tunnel_packets_from_others_are_not_decrypted`,
`raw_receive_only_for_known_sessions`.

Identity: `identity_from_mello_pem_layout` (key then certificate, PKCS#1, fixture built from
`librumble/crates/mumble-client/tests/fixtures/client_rsa_{pkcs1_key,cert}.der`), `identity_cert_then_key`,
`identity_without_key_fails`, `identity_key_mismatch_fails`, `secret_and_identity_debug_are_redacted`,
`tls_server_sees_client_certificate`.

Coverage target: every public command × every reachable outcome on both backends, every row of §3.4.6, every
lifecycle transition. Not tested: rustls/tokio internals, Opus quality.

## 7. Tasks

Rules for every task: follow the plan or stop and report; only dependencies of §3.1/D17 once accepted;
`CARGO_BUILD_JOBS=2`; run the listed tests (`cargo test -p <crate> <filter>`); before committing a public-signature
change run the whole affected crate suite (L6); gate `cargo fmt --check` and
`cargo clippy -p <crate> --all-targets -- -D warnings`; Conventional Commits, one logical change per commit, stage
by explicit path (L4); scratch files only under the brief's scratch subdirectory (L2). **Compile budget: one slot
for this repository** — "parallel-capable" marks tasks with disjoint files that may run concurrently only if the
orchestrator grants a second slot. Every error enum lives in its own module (review m-16), so no two tasks share
`error.rs` (B1 writes it once as re-exports).

| # | Task | Files | Tests | Depends | Parallel |
| --- | --- | --- | --- | --- | --- |
| B1 | Workspace scaffold: manifests, `rustfmt.toml`, `clippy.toml`, `deny.toml`, `.gitignore`, `CLAUDE.md` (§3.1.1), `README.md` (stub), licences, `docs/WP-B01.md`; every module file of §3.1 created empty with a `//!` header and declared in `lib.rs`; `error.rs` (re-exports); `ids.rs` implemented in full (incl. `Permissions`); `mumble-bot-fake` skeleton. Pin `mumble-client` to `d0e8e59` (rev. 5). | all of §3.1 (empty), `ids.rs`, `error.rs` | `cargo check --workspace`, `cargo deny check`, fmt, clippy; `ids` unit tests | owner decisions | — |
| B2 | `secret.rs`, `identity.rs` (+ `IdentityError`), `config.rs` (+ `ConfigError`), PEM fixture `tests/fixtures/identity_pkcs1.pem` | those + fixture | Identity tests, config defaults, `InvalidHost` | B1 | with B3, B4, B6 |
| B3 | State model and apply rules (crate-private `Change` list), change-set types in `event.rs` (`UserChanges`, `ChannelChanges`, `UserField`, `ChannelField`, `IncomingText`); the `Event` enum itself is B8 | `state/mod.rs`, `state/apply.rs`, `event.rs` | State list | B1 | with B2, B4, B6 |
| B4 | Pure helpers: `ratelimit.rs` (`BucketBound`, §2.4.1, with its property test and a test-only reference copy of Murmur's bucket), `budget.rs`, `backoff.rs`, `stats.rs`, `voice/bitrate.rs`, `voice/gain.rs`, `voice/pacer.rs` (pure parts) | those | rate-limiting list, budget unit tests, backoff bounds, bitrate incl. `BandwidthTooLow` threshold, gain, pacer arithmetic | B1 | with B2, B3, B6 |
| B5 | `command.rs` (Outcome, TextOutcome, Denial, DenialKind, TextTarget, CommandKind, matchers, `CommandError`), `correlate.rs` (PingFifo, finalize incl. teardown finalisation, diagnose) | those | correlation unit list on synthetic windows | B3 | with B2, B4, B6 |
| B6 | Fake I (**large**): `world.rs` (several connections, shared state), `conn.rs`, `handshake.rs`, `script.rs`, `transcript.rs`, ping echo, recording, controls (`push`, `push_raw`, `stall_pings`, `drop_connection`, reject/hang handshake, autoban) | `mumble-bot-fake/src/*` (those) | fake self-tests with raw `mumble_client::Connection`s | B1 | with B2-B5 |
| B7 | `connect.rs` (Connector, Transport, TcpTlsConnector with per-address timeout and budget reservation, establish incl. `ServerConfig` wait and `CredentialsGuard`, `ConnectError`), `io/reader.rs`, `io/writer.rs`, `io/inbound.rs` (shared channel, byte budget) | those | writer lane order, report-before-ping in one channel, rejected command still sends barrier, close → EOF, reader routing, byte budget backpressure, malformed frame fatal, connect timeout, blackholed first address, credentials zeroized (normal and abort), TLS client-cert test, loopback TCP | B2, B4, B6 | — |
| B8 | Actor core and `Bot` lifecycle (**large**, may split as B8a lifecycle / B8b reconnection+liveness+keepalive): `actor/mod.rs`, `actor/live.rs`, `bot.rs` (spawn/connect/status/state/subscribe/stats/shutdown/wait_connected), `Event`/`EventEnvelope`/`Events`/`DisconnectReason` in `event.rs`, batches and the publish-before-broadcast invariant, drop guard, reject policy, budget use; `tests/support/mod.rs` (FakeConnector adapter) | those + `tests/lifecycle.rs` | Lifecycle list (except the B13 rows) | B3, B4, B5, B7 | — |
| B9 | Fake II (**large**): model, permission policy, server limiter, `UserState`/`UserRemove` semantics incl. the `setComment` quirk, read-only flag, `before_frame`, async effects | `mumble-bot-fake/src/{model,perms,ratelimit,users}.rs` | fake self-tests per cited path | B6 | with B8 (other crate) |
| B10 | User commands: `actor/commands.rs` (accept, lanes, `BucketBound` groups, presence checks, limit pre-check, dispatch), `Bot` user methods; scenario harness `tests/scenarios/` with the fake backend, `tests/conformance.rs` (Murmur backend, `#[ignore]`), transcript recording/comparison | `actor/commands.rs`, `bot.rs` (user methods), `tests/scenarios/*`, `tests/conformance.rs`, `tests/user_commands.rs`, `tests/correlation.rs` | user-command scenarios, W1-W5, W10, pipelining, cancellation, lost, m-2/m-3/m-4 tests, rate-limit integration tests | B8, B9 | — |
| B11 | Fake III (**large**): `ChannelState`/`ChannelRemove`/`TextMessage` (verbatim bytes)/`RequestBlob` semantics, tunnel voice relay | `mumble-bot-fake/src/{channels,text,blobs,voice}.rs` | fake self-tests | B9 | with B10 (other crate) |
| B12 | Channel, text and blob commands; `blob.rs`, `blob_store.rs` (on-disk cache, D10); their scenarios | `blob.rs`, `blob_store.rs`, `actor/commands.rs`, `bot.rs` (channel/text/blob methods), `tests/scenarios/*` (channel/text/blob), `tests/channel_commands.rs`, `tests/text_and_blobs.rs` | W6-W9, text and blob lists, m-12/m-13 tests, LRU unit | B10, B11 | — |
| CR1 | **Conformance gate 1** (agent with Docker, image approved in D20): `docker pull` the pinned digest (stop and report if the daemon cannot reach Docker Hub), start it, run `cargo test -p mumble-bot --test conformance -- --ignored`, record `tests/transcripts/*`, commit them; every divergence is fixed (in the fake or the bot) by a follow-up task before the reviews of B10/B12 are accepted | `tests/transcripts/*`, `docs/WP-B01.md` (run log: image digest, versions) | all scenarios of §6.2 except voice and UTF-8 | B12, D20 | — |
| L02 | (librumble, **own WP**: `WP-L02-librumble-tunnel-and-decoding.md`, own review and ADR) L02-1 plaintext tunnel encode-into/decode, L02-2 `ClientType`, L02-3 lenient decoding fallback (§2.3) | librumble (`crates/mumble-proto/build.rs` + generated schema, `crates/mumble-client/src/{connection,handshake,message,voice}.rs`), `porting/WP-L02.md` | as listed in §2.3 | owner D3 | parallel with B1-CR1 (other repo, its own compile slot) |
| B13 | WP-L02 integration (the pin is already `d0e8e59` from B1, rev. 5): wire `with_client_type(ClientType::Bot)`, expose `repaired_decodes()` in `BotStats`, adaptive frame limit (§3.12); invalid-UTF-8 tests | `connect.rs`, `io/reader.rs`, `stats.rs`, `tests/lifecycle.rs` | `client_type_bot_is_sent`, `invalid_utf8_text_does_not_disconnect`, `invalid_utf8_channel_name_in_handshake_connects`, frame-limit tests (§6.3) | L02, B8 | — |
| B14 | Voice I (tunnel): voice task, source task with buffer pool, playback handle (+ `PlayError`), bitrate wiring incl. `BandwidthTooLow`, `play`/`set_bandwidth`, `VoiceToActor` | `voice/{mod,source,playback,pacer}.rs`, `bot.rs` (voice methods), `actor/live.rs` (voice wiring) | voice list except UDP and raw rows | B13, B12 | — |
| B15 | Voice II (UDP): `voice/datagram.rs`, `voice/udp.rs` (`UdpPolicy`: optimistic start as the official client, loss/recovery on recent pongs after pymumble-typed, D11 rev. 6; rumble's policy not reused), resync rule through the actor (upstream rule), stats feed into pings | `voice/{datagram,udp,mod}.rs`, `actor/live.rs` (ping building) | UDP rows of the voice list | B14 | — |
| B16 | Raw voice receive (**required in rev. 2**: conformance oracle, D14) | `voice/receive.rs`, `bot.rs` (`voice_packets`) | `raw_receive_only_for_known_sessions`, drop when full | B15 | — |
| CR2 | **Conformance gate 2**: voice scenarios, `invalid_utf8_text_does_not_disconnect`, `reconnect_storm_respects_attempt_budget` against the pinned image | `tests/transcripts/*`, `docs/WP-B01.md` | §6.2 CR2 list | B16, CR1 | — |
| B17 | `examples/live_check.rs`, `README.md` API overview, `docs/WP-B01.md` log, `CLAUDE.md` commands | those | builds; manual run is the owner's call | B16 | — |
| B18 | Integration check: whole `mumble-bot` and `mumble-bot-fake` suites, clippy all targets, `cargo test -p mumble-bot --lib --target x86_64-unknown-linux-musl` only if that target is already installed (never install it, L3), `cargo deny check`, `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` | `docs/WP-B01.md` | all | all | — |

Task sizing: B6, B8, B9 and B11 are the largest (the fake is about as large as the actor, review M-4); each has its own
file set. B8 splits into B8a/B8b if needed. The fake stays a semantic, multi-connection model rather than a pure
transcript player because the lifecycle, interleaving and rate-limit tests need a stateful peer; its fidelity is
enforced by the transcripts of CR1/CR2 (§6.1).

Commit types (L5): B1 `build:`; B2-B5, B7-B8, B10, B12, B14-B16 `feat:` (public API); B6, B9, B11 `feat:` in the
fake crate (a library other repositories use); CR1/CR2 `test:` (transcripts only); B13 `build(deps):` + `test:`;
B17 `docs:`/`feat(examples)`; B18 `docs:`.

## 8. Verification commands

```
CARGO_BUILD_JOBS=2 cargo fmt --check
CARGO_BUILD_JOBS=2 cargo clippy -p mumble-bot --all-targets -- -D warnings
CARGO_BUILD_JOBS=2 cargo clippy -p mumble-bot-fake --all-targets -- -D warnings
CARGO_BUILD_JOBS=2 cargo test -p mumble-bot <filter>          # iteration
CARGO_BUILD_JOBS=2 cargo test -p mumble-bot                   # before a public-signature commit (L6)
cargo deny check                                              # when Cargo.lock changes
MUMBLE_TEST_HOST=… MUMBLE_TEST_PASSWORD=… cargo run -p mumble-bot --example live_check   # manual, owner
```

Conformance gates CR1/CR2 (only after the owner approved the image, D20; the password is a throw-away value
generated for the run and never committed):

```
docker run -d --rm --name mumble-bot-conformance \
  -p 127.0.0.1:64738:64738/tcp -p 127.0.0.1:64738:64738/udp \
  -e MUMBLE_SUPERUSER_PASSWORD="$PW" \
  docker.io/mumblevoip/mumble-server@sha256:2373aaf071dfcea95b0d45bc2ddf6c10318674a313a7e4816e826e9ba4bca942
MUMBLE_BOT_MURMUR_ADDR=127.0.0.1:64738 MUMBLE_BOT_SUPERUSER_PASSWORD="$PW" \
  CARGO_BUILD_JOBS=2 cargo test -p mumble-bot --test conformance -- --ignored --test-threads=1
docker stop mumble-bot-conformance
```

The digest is the `v1.5.939-0` tag (D20); the same run against `v1.6.1001-0`
(`sha256:5955fdc77ef9f34d078a21f4d109be36da2e52a986da750c731b86b724c76c32`) is informative.

---

## 9. Risks

| Risk | Mitigation |
| --- | --- |
| A server variant that does not process in order breaks correlation | supported servers are upstream ≥ 1.5 (ADR-0006); pong mismatch detected → `CorrelationLost` + reconnect, never a wrong outcome silently |
| Server bucket stricter than `RateLimitConfig` (its values are not announced) | §2.4.1 is proven only for a server at least as permissive as configured; drops then show as `NoEffect(Unexplained)` for user/channel commands and are invisible for text (`TextOutcome::NotRefused`); defaults are Murmur's |
| Fake server diverges from Murmur and tests pass against a wrong model | scenarios run on both backends; mandatory gates CR1/CR2; transcripts recorded from Murmur checked by every fake run (§6.1) |
| Docker daemon not configured for the proxy (the registry itself is reachable, D20) | CR1/CR2 block acceptance of B10/B12 and B14-B16; alternatives in D20 (local build from source, Alpine package) |
| Many bots on one server and Murmur's autoban | process-wide connection budget (D25), `SlowRetry` for configuration rejects; restore at boot is paced by the budget (near documents a boot of N > 8 bots taking up to N/8 × 120 s) |
| A user sends invalid UTF-8 (B-2) | lenient decoding in WP-L02 (ADR-0015); no deployment before B13 |
| State snapshot copy cost on very large servers | O(n) pointer copies per batch; batch publishing; entity caps |
| broadcast lag drops events for slow consumers | `Lagged` is explicit; snapshot resync path documented |
| WP-L02 delayed | B1-B12 do not depend on it; voice tasks wait; fallback is composing primitives in the bot (D3 option B) |
| Large blob/image frames on many bots | frame limit configurable; blob cache bounded |
| Opus encode CPU with many playing bots | 0.11-0.16 ms per 20 ms frame measured by the review (≈ 0.75 core for 100 playing bots), inline in the voice task; checked again in near's load test (WP-N17); `spawn_blocking` rejected for its overhead |
| Tunnelled voice from other speakers through each bot's TLS reader when UDP is blocked | measured in the load test; D15 (self-deafen) is the lever if it matters |

---

## 10. Decisions for the owner

Each item: options, recommendation. Nothing here is implemented before an answer; accepted items become an ADR.
Ids are stable across revisions; **(changed in rev. 2)** and **(new in rev. 2)** mark what moved after the review.

### D1 — Command correlation strategy (confirms or replaces ADR-0006's proposal)

| Option | Pros | Cons |
| --- | --- | --- |
| **C2 Ping barrier, pipelined, window attribution with denial precedence** (§3.4) | definite outcomes for every command, denials visible for text, blobs never hang; no timeouts; fixes W1-W10 (§3.4.6); sound for Murmur (§2.1, confirmed by the review) | one ping per command, one RTT latency; relies on in-order processing |
| C2 with one command in flight | simplest bookkeeping | serialises all commands; no gain in correctness |
| C3 hybrid (content matchers resolve early, barrier ends the wait) | resolves ~½ RTT earlier on success | two code paths; negligible gain |
| C1 pymumble heuristic | no extra traffic | W1-W10 by construction |
| C4 `PermissionQuery` barrier | — | no correlation token, no reply for SuperUser, side effects (`Server.cpp:2207-2221`) |

**Recommendation: C2 pipelined**, `max_in_flight` 32.

### D2 — Outcome model **(changed in rev. 2)**

`Result<Outcome<T>, CommandError>` for user, channel and blob commands: `Outcome::{Applied(T), Denied(Denial),
NoEffect(NoEffectReason)}` is the server's answer, `Err` is "no answer" (§3.4.2). **Text** returns
`Result<TextOutcome, CommandError>` with `TextOutcome::{NotRefused, Denied, TargetGone}`, because a delivered text
has no echo and cannot be told apart from a silently dropped one (review M-1). Alternative: `NoEffect`/`Denied` as
error variants. **Recommendation: Ok-variants; `TextOutcome` for text.**

**D2b — Channel edits**: one command per field (Python parity; avoids the silent `parent` no-op of
`Messages.cpp:1490-1491`) vs one atomic `ChannelState`. **Recommendation: per field.**

### D3 — librumble prerequisite WP-L02 **(changed in rev. 2: grows, becomes its own WP)**

(A) A librumble work package with its own plan, review and ADR, all additive and non-breaking for rumble (§2.3):
L02-1 plaintext TCP-tunnel voice (`encode_tunnel_audio_frame_into`, `decode_tunnel_packet_raw`, doc fix), L02-2
`ClientType` + `ConnectionOptions::with_client_type`, **L02-3 lenient decoding fallback in `decode_frame`** (field table generated
by `mumble-proto` from the descriptor pool; decided in ADR-0015). (B) The bot composes librumble's voice primitives
itself and leaves `client_type` unset; B-2 then has no fix at all (§2.3 "Alternatives"). **Recommendation: A**; B1-CR1
do not wait for it, B13 moves the pin, no deployment before B13. *(Rev. 5: WP-L02 is merged; the pin `d0e8e59` is used
from B1.)*

### D4 — Client-side rate limiting **(changed in rev. 2)**

| Option | Drops (simulated against Murmur's exact bucket, §2.4) | Throughput at saturation |
| --- | --- | --- |
| rev. 1: mirror of the bucket on send times, margin 1 | 12-26 % sustained, most bursts lose ≥ 1 (review B-1) | 1 msg/s |
| mirror with a slowed clock (5-10 %) | still drops after delay spikes (review) | ≈ 0.9-0.95 msg/s |
| **upper bound anchored on barrier pongs, groups only when nothing is in flight (§2.4.1)** | **0, proven** (and 0 in every simulation incl. 400 ms spikes) | 0.96 msg/s at 60 ms RTT, lower with heavy jitter |
| no client limiter (Python) | every message beyond the server burst lost silently | — |

Two lanes (limited commands wait, others pass) vs one FIFO; parameters configurable per bot (servers do not announce
theirs), defaults Murmur's (1/s, burst 5), on by default. **Recommendation: the proven bound, two lanes.** Behaviour
change vs Python: messages beyond the burst are delayed instead of silently dropped (guaranteed when the server is not
stricter than configured).

### D5 — Commands while disconnected

Fail fast (`NotConnected`) plus `wait_connected()` vs queue until connected (queued commands would carry stale
session ids). **Recommendation: fail fast.** `Bot::connect` (first attempt must succeed) and `Bot::spawn` (retries
from the start) are both offered.

### D6 — Reconnect policy **(changed in rev. 2)**

Backoff 1 s × 2ⁿ capped at 60 s with equal jitter, reset after 60 s of stable connection (Python: 1 → 64 s, no
jitter); every attempt charged to the connection budget (D25); rejects: `SlowRetry` default (configuration rejects
retry at the maximum delay, transient ones with normal backoff) vs `Retry` (Python parity) vs `Stop`; no automatic
re-application of channel, comment or mute (near does it on `Connected`). **Recommendation: as stated.**

### D7 — State sharing

`watch<Arc<ServerState>>` with `Arc` entries, published per batch vs `Arc<RwLock<…>>` vs queries through the actor.
**Recommendation: watch + Arc snapshots.**

### D8 — Event delivery **(changed in rev. 2)**

`tokio::sync::broadcast` (bounded 1024, multiple subscribers, explicit `Lagged`, never blocks the actor) with the
invariant that a batch's snapshot is published before its events (§3.5.3, review M-3) vs bounded mpsc with
backpressure (a slow consumer would stall pings) vs unbounded. Lagging loses text messages, which no snapshot holds
(review m-9): near consumes events in a task that never awaits RPCs inline. **Recommendation: broadcast.**

### D9 — User ids **(decided in rev. 3: no epoch)**

Plain Mumble session numbers in a `SessionId(u32)` newtype, identical to the ids near, Mello and the MPS use; other
users keep their sessions across a reconnect of the bot, so an epoch would desynchronise near and the MPS. A command
for a session (or channel) absent from the current state returns `CommandError::UserNotPresent` /
`ChannelNotPresent` without sending anything. A session number reused by the server for a later user (only after
the earlier user's `UserRemove`, `Server.cpp:1749-1750`) is indistinguishable, as in Python.

### D10 — Blob cache **(decided in rev. 3: option b)**

Lazy fetch on request + in-memory LRU cache + persistent on-disk cache under `BotConfig::blob_dir`, keyed by the hash
Mumble announces, one subdirectory per server, atomic writes, no new dependency (§3.6). Hash verification is left out
(it would need `aws-lc-rs` as a direct dependency); it can be added later by an ADR if wanted.

### D11 — Voice transport

**Decided in rev. 4 (changed):** UDP with TCP-tunnel fallback (`UdpMode::Auto`) behaving like the official client
(optimistic UDP, 20 s rule on the UDP good counters, `ServerHandler.cpp:634-644, 704-727`; §3.8.1), socket of the
peer's family; `TunnelOnly` available. rumble's confirm-first policy is not used.

**Rev. 5 (owner):** "UDP broken" is remembered in memory for the bot's runtime only, never persisted, because the probe is
fast. UDP pings continue while the bot is on the tunnel. `UdpMode::TunnelOnly` (forced TCP) sends no UDP at all.

**Rev. 6 (owner):** the bot also detects a UDP path that breaks mid-connection, and probes continuously to recover UDP
whenever possible, after pymumble-typed (`network/ping.py:124-143`, `network/voice.py:176-190` at `efc27cd`):
- loss = no valid UDP pong for 15 s while on UDP;
- recovery = two consecutive valid UDP pongs while on the tunnel;
- the official client's cumulative good counters (`ServerHandler.cpp:704-727`) are not used for the choice;
- the start stays optimistic, as the official client.

Deviations from the official client: probing on the tunnel, and recent-pong criteria (§3.8.1).

### D12 — Audio API

Pull from an `AsyncRead` of s16le 48 kHz PCM with a `Playback` handle vs a push sink; one playback per bot; ends on
disconnect; dropping the handle detaches. **Recommendation: pull model.**

### D13 — Audio encoding parameters **(changed in rev. 2)**

20 ms frames; `Preset::Audio`; channels from configuration (fixes the mono bug); bitrate = min(configured, server)
minus the upstream overhead, floor 8 kb/s, and `VoiceUnavailable`/`PlaybackEnd::BandwidthTooLow` below
22.8 kb/s (UDP) / 27.6 kb/s (tunnel) instead of sending packets the server drops (review m-15); CBR; terminator at
end, on stop and after 100 ms underrun; deadline pacer; UDP path keeps librumble's per-frame allocations (accepted
residual, review m-10). **Recommendation: as stated.**

### D14 — Voice receive **(changed in rev. 2)**

`Off` by default; `Raw` implemented in B16 because the voice conformance scenarios need a receiving bot; no decoding,
so the decoder cap (F8) does not arise. **Recommendation: accept.**

### D15 — Self-deafen when receive is off **(decided: no)**

Not done. Besides being visible to users, a deafened user is also muted in Murmur and in the official client
(`Messages.cpp:1003-1007` sets `self_mute` with `self_deaf`), and Murmur drops a self-muted user's audio
(`Server.cpp:1207-1208`): a deafened bot could not play.

### D16 — rumble tunnel bug

Open a rumble work item after WP-L02. **Recommendation: yes, separate.**

### D17 — Dependencies of `librumble-bot` **(changed in rev. 2: `bytes` floor)**

| Crate | Use | Status | Licence | musl | Maintenance | Alternatives |
| --- | --- | --- | --- | --- | --- | --- |
| `mumble-client` (git `Mello-Bot/librumble`, rev) | protocol | ADR-0006/0012 | MIT OR Apache-2.0 | verified (WP-L01 L13) | own | — |
| `tokio` ≥ 1.54.1 (`rt, net, time, sync, macros, io-util`; dev `test-util`) | runtime | ADR-0011 | MIT | pure Rust | very active | — |
| `rustls` ≥ 0.23.46 (`aws_lc_rs, std, tls12`, `pki_types` PEM API) | identity config, PEM | ADR-0007/0011 | Apache-2.0/MIT/ISC | aws-lc-sys (approved C) | active | — |
| `thiserror` 2, `tracing` 0.1 | errors, logs | ADR-0011 | MIT/Apache | pure | active | — |
| `bytes` ≥ 1.12.1 (librumble's floor) | tunnel payloads, blobs, encode buffers | in ADR-0011's floors, already in the tree; **confirm direct use** | MIT | pure | tokio project | `Vec<u8>`/`Arc<[u8]>` with copies |
| `zeroize` 1.9 | `Secret`, `CredentialsGuard` | **new decision**; already in the tree (librumble direct dependency, `rustls-pki-types` `alloc`) | MIT OR Apache-2.0 | pure | RustCrypto, active | no zeroing (violates the secret rule); `unsafe` volatile writes (forbidden) |
| dev: `tokio-rustls` 0.26.6 | TLS identity test | ADR-0011 | MIT/Apache | pure + rustls | active | skip the TLS test |

Not used: `rand`, `tokio-util`, `futures`, `async-trait`, `arc-swap`, `im`, `lru`, `sha1`, `parking_lot`, metrics
crates. The fake crate uses only `mumble-client`, `tokio`, `bytes`. **Recommendation: approve `zeroize` and direct
`bytes`.**

### D18 — Repository conventions

Edition 2024, `rust-version = "1.97"`, resolver 3, versions `0.0.0` with commit-versioning, near's lint set, near's
`rustfmt.toml` and `deny.toml` policy, vs librumble's conventions. **Recommendation: near's conventions.**

### D19 — Public `Connector` trait and the fake-server crate

Public `Connector` trait (takes the connection budget) and an unpublished multi-connection `mumble-bot-fake` crate
near can reuse vs test seams behind a feature. **Recommendation: public trait + separate crate.**

### D20 — Tests against real Murmur **(decided: mandatory, image pinned)**

A conformance run against a disposable Murmur is **mandatory** at gates CR1 and CR2 (review M-4); the read-only live
check stays optional. The run needs an external container image and Docker on the work machine (Docker is present).

| Option | Provenance | Cost |
| --- | --- | --- |
| **`docker.io/mumblevoip/mumble-server:v1.5.939-0`, pinned by index digest `sha256:2373aaf071dfcea95b0d45bc2ddf6c10318674a313a7e4816e826e9ba4bca942`** (plus `v1.6.1001-0`, `sha256:5955fdc77ef9f34d078a21f4d109be36da2e52a986da750c731b86b724c76c32`, informative) | official image of the Mumble project, built from `github.com/mumble-voip/mumble-docker`; tags and digests read from the Docker Hub API on 2026-11-06 | one pull (~100 MB); whether the proxy lets Docker Hub through, or a mirror is needed, must be checked by the orchestrator |
| Image built locally from upstream source at a tag in a Dockerfile kept in this repository | source only, no third-party binary | long build (Qt, protobuf, Boost), one-off |
| Alpine `murmur` package in a locally built Alpine image | Alpine-signed packages | version not checked (the package site was not reachable through the proxy); may lag upstream |

**Decided (rev. 3): the official image `mumblevoip/mumble-server:v1.5.939-0` pinned by digest**, run only on the
work machine, never in an image near ships; the digest and the server version are recorded in `docs/WP-B01.md` at each
run.

Reachability, checked for rev. 3 (no image pulled): through the agent proxy, `registry-1.docker.io` answers (token from
`auth.docker.io` 200; `HEAD` of the index digest above 200; its platforms include `amd64` and `arm64`; a ranged `GET`
of an `amd64` layer 206, redirected to `production.cloudfront.docker.com`; `amd64` layers total about 84 MB
compressed). `mirror.gcr.io` answered 429 for this repository (it mirrors library images only), so it is not a path.
Not checked: whether the Docker **daemon** itself is configured with the proxy and its CA (it pulled near's builder
image through `mirror.gcr.io`); CR1 starts with `docker pull docker.io/mumblevoip/mumble-server@sha256:2373…`, and if the
daemon cannot reach Docker Hub the orchestrator configures its proxy before CR1 (a host change, outside agents).

### D21 — Code from rumble **(decided in rev. 3: reuse permitted)**

The owner owns rumble and permits reusing rumble code in librumble-bot under librumble-bot's `MIT OR Apache-2.0`
licence. Reuse is marked with a comment naming the source file. Not reused: rumble's tunnel voice path (encrypts the
tunnel, D16), its `ResyncPolicy` and its `UdpPolicy` (confirm-first, judged wrong by the owner, D11 rev. 4); upstream's
rules are used (§3.8.1). No specific reuse is planned in B01.

### D22 — Pre-1.5 servers **(deferred in rev. 3)**

Legacy (pre-1.5) voice sending becomes a later work package. B01 keeps: control works, voice reports
`VoiceUnavailable(LegacyServer)`.

### D23 — Timeouts and limits defaults **(decided in rev. 3: aligned with the official client)**

From upstream `Settings.h:486-509` (loaded by `Settings.cpp:925-927`): ping interval 5 000 ms; at most 4 TCP pings in
flight, checked at each tick, reset by any pong; connection timeout 30 000 ms per address for TCP + TLS. Derived: the
Mumble handshake (up to the first `ServerConfig`) is bounded by 5 000 ms × (4 + 1) = 25 s. Rev. 2's 5 s per address,
5 s `ServerConfig` wait and 20 s ping-age liveness are withdrawn. Other defaults unchanged: shutdown drain 2 s; frame
limit 2 MiB floor raised from `ServerConfig` (rev. 5, §3.12); inbound byte budget 16 MiB; entity caps 65 536; blob cache 8 MiB in memory; event capacity
1024; lanes 256; in flight 32. All configurable.

### D24 — Decode errors **(changed in rev. 2)**

Rev. 1 tore the connection down on any decode error, which let any user disconnect every bot with one invalid UTF-8
text (review B-2). Rev. 2: invalid UTF-8 is decoded lossily in librumble (L02-3), as Murmur and the pinned Python
protobuf do not fail either; a remaining decode error (a structurally malformed protobuf, which Murmur cannot forward
from another user because it re-serialises parsed messages) tears down and reconnects within the connection budget.
Alternative rejected: skipping undecodable frames in the bot (the type is unknown to it, and skipping state messages
corrupts the cache). **Recommendation: lossy UTF-8 in WP-L02 + teardown for the remaining errors.**

**Amended in rev. 4** (ADR-0014 D24, ADR-0015): Murmur discards unknown fields of every parsed message before
handling or forwarding it (`msg.DiscardUnknownFields()`, `Server.cpp:1864, 1878`), so through upstream Murmur only
invalid UTF-8 can arrive from another user. librumble repairs it, and as hardening also tolerates wrong wire types and
unknown groups as the C++ runtime does; remaining structural errors cannot be forwarded by Murmur (`Server.cpp:1863`)
and still tear down within the connection budget.

### D25 — Connection-attempt budget **(new in rev. 2)**

Murmur bans an address after more than 10 TCP connections in 120 s, successful ones included (§2.5). Options: (A) a
process-wide budget per server host shared by all bots (default `ConnectionBudget::process_default()`: 8 attempts per
120 s, every TCP attempt counted, waiting for a slot instead of connecting); (B) per-bot backoff only (rev. 1: 11 bots
or two misconfigured bots ban the near host, review M-2); (C) longer per-bot backoff (does not bound N bots).
**Recommendation: A**, configurable (`ConnectionBudget::new`, `unlimited()` for servers with autoban off); near
documents that restoring N > 8 bots on one server takes up to ⌈N/8⌉ × 120 s.

### D26 — Comments only on the bot itself **(decided in rev. 3)**

Only `set_own_comment`; near answers Mello's `ChangeDescription` for another user with an error. Upstream's behaviour
(a reset for another user is applied to the requester, `Messages.cpp:1036-1037`; a non-empty comment for another user
is denied, `:918-930`) is **documented only**; nothing is reported upstream in the owner's name.

### D27 — `Connected` after the first `ServerConfig` **(new in rev. 2)**

Emit `Connected` only after the post-sync `ServerConfig` (at most 5 s later) so that the server's text limits apply
from the first command (review m-5), vs at `ServerSync` (sends in between may be refused locally under the stricter
client defaults, ADR-0012 "Negative"). **Recommendation: after `ServerConfig`.**

## 11. Response to review

Review: `WP-B01-librumble-bot.review.md` (rev. 1). Every point is accepted unless the "Response" says otherwise.

| Point | Severity | Response | Where |
| --- | --- | --- | --- |
| B-1 rate-limit mirror drops | blocker | **Accepted.** Replaced by an upper bound anchored on barrier pongs with groups sent only when nothing limited is in flight; proof in §2.4.1 (stronger than the review's simulated variant: it needs no jitter assumption), 0 drops in simulation including 400 ms spikes; property test `limiter_never_overflows_murmur_bucket` against a reference copy of Murmur's bucket with arrival-time semantics; D4 and §9 corrected; "delayed, not dropped" is now claimed only for a server not stricter than configured. | §2.4.1, §3.4.1, §6.3, D4 |
| B-2 decode error tears down | blocker | **Accepted**, option "lossy UTF-8 in WP-L02" chosen with evidence: Murmur forwards original bytes and reads them with `QString::fromUtf8` (U+FFFD); the handshake is also exposed (an invalid channel name blocks every connect); Python's pinned protobuf parses such fields as `bytes` and stays connected (verified). Skipping in the bot rejected: `MessageError::Decode` carries no type, and skipping state messages corrupts the cache. Remaining errors (malformed protobuf) cannot come from other users and still tear down, within the connection budget. Tests `invalid_utf8_text_does_not_disconnect`, `invalid_utf8_channel_name_in_handshake_connects`; Python behaviour in §2.6/§5. | §2.3 L02-3, §3.11, D3, D24 |
| M-1 text `Applied` on silent drops | major | **Accepted.** `send_text` returns `TextOutcome::{NotRefused, Denied, TargetGone}`; §2.2 corrected; test `text_rate_limited_drop_is_indistinguishable`; the B-1 limiter is the lever. | §2.2, §3.4.2-3, D2 |
| M-2 autoban | major | **Accepted.** Process-wide `ConnectionBudget` per server host (8 per 120 s, every TCP attempt counted, wait for a slot), `SlowRetry` default for configuration rejects; test `reconnect_storm_respects_attempt_budget` on the fake and in CR2 on Murmur. The review's "Stop by default" is not taken: with the budget, retrying configuration rejects at the maximum delay cannot ban the host, and it lets a bot recover once an administrator fixes the server side without a near restart (Python retried too); `Stop` remains available. | §2.5, §3.3, D6, D25 |
| M-3 events ahead of snapshot | major | **Accepted.** Batches end at a pong; publish snapshot, then broadcast the batch's events, then reply; invariant `event.seq ≤ state().seq()`; test `event_never_ahead_of_snapshot`. | §3.5.3 |
| M-4 home-made Murmur | major | **Accepted in substance, partly rebutted.** Conformance against a real Murmur is mandatory (gates CR1, CR2) with a pinned image put to the owner (D20); scenarios run unchanged on both backends; transcripts recorded from Murmur are checked on every fake run. Rebutted: reducing the fake to a transcript player — lifecycle, interleaving, rate-limit and multi-bot tests need a stateful peer, and the transcripts now pin its fidelity. B6/B8/B9/B11 are sized as the largest tasks. | §6.1-6.2, §7, D20 |
| m-1 `setComment(*uSource)` | minor | **Accepted** (D26): only `set_own_comment`; divergence in §5; upstream behaviour documented only. | §3.4.3, §5, D26 |
| m-2 report-before-pong under batching | minor | **Accepted**, solved structurally: reports and messages share one `Inbound` channel. Test `report_precedes_pong_across_batches`. | §3.2, §3.4.1 |
| m-3 several control-lane producers | minor | **Accepted**: the actor is the only producer; voice task requests go through `VoiceToActor`; FIFO push only after a successful `try_send`. | §3.2, §3.8.1 |
| m-4 definite answer lost at teardown | minor | **Accepted**: the front window is finalised from its matcher when it holds an echo or a denial. | §3.3 |
| m-5 `Connected` before `ServerConfig` | minor | **Accepted** (D27). | §3.3 |
| m-6 one timeout for all addresses | minor | **Accepted** in rev. 2 with 5 s per address; rev. 3 aligns with the official client (D23): 30 s per address, addresses tried in order, as upstream does. Happy Eyeballs not adopted. | §3.3, D23 |
| m-7 credentials on abort | minor | **Accepted**: `CredentialsGuard` zeroizes on drop; test `credentials_are_zeroized_on_abort`. | §3.3 |
| m-8 paused time with sockets | minor | **Accepted**: `DatagramPath` with an in-memory pair for policy tests; one short real round trip. | §3.8.1, §6.1 |
| m-9 lagged texts | minor | **Accepted as documentation** (D8); a separate text queue is not added: one ordered stream keeps text and state events in server order, and near's consumer must not block in either case. | §3.5.4, D8 |
| m-10 per-frame allocations | minor | **Partly accepted**: the tunnel encode writes into a reused buffer (L02-1); the UDP path's allocations are an accepted, documented residual (cost negligible next to Opus, measured by the review). | §3.8.2, D13 |
| m-11 silent-path table incomplete | minor | **Accepted**: read-only database and text to a missing session added, with scenarios. | §2.2 |
| m-12 content attribution for channel commands | minor | **Accepted as documentation** + test `other_client_remove_in_window_reports_applied`. | §3.4.3 notes |
| m-13 rename to the same name | minor | **Accepted**: documented, test `rename_to_same_name_is_denied_channel_name`. | §3.4.3 notes |
| m-14 eager blob fetching dropped | minor | **Accepted**: listed in §2.6/§5. | §5, D10 |
| m-15 low bandwidth | minor | **Accepted**: `BandwidthTooLow` (play and running playback); also documented that a muted/suppressed/self-muted bot is silently not relayed. | §3.8.3, D13 |
| m-16 parallel edits of `error.rs` | minor | **Accepted**: each error enum in its own module, `error.rs` only re-exports (written once by B1). | §3.1, §7 |
| m-17 actor panic | minor | **Accepted**: drop guard publishes `Stopped`; test `actor_panic_publishes_stopped`. | §3.2, §3.10 |
| m-17 "full jitter" wording | minor | **Accepted**: equal jitter. | §3.3 |
| m-17 inbound memory | minor | **Accepted**: 16 MiB byte budget with semaphore permits; test `inbound_byte_budget_backpressures_reader`. The default frame limit stays the protocol maximum (large avatars and image messages must not kill the connection, ADR-0012 D1). | §3.2, D23 |
| m-17 no deadline on the limited lane | minor | **Accepted as documentation**: near wraps calls; cancellation before writing sends nothing. | §3.4.1 |
| m-17 `bytes` floor | minor | **Accepted**: 1.12.1. | D17 |
| m-17 WP-L02 needs its own WP | minor | **Accepted**: §2.3 is its requirement list; L02 gets plan, review, ADR. | §2.3, §7, D3 |
| m-17 tunnelled voice load / D15 | minor | **Partly accepted**: recorded as a risk and a load-test item; D15 is "no" (owner, rev. 3), because self-deafening is visible to users. | §9, D15 |
