# WP-B06 — librumble-bot: review fixes, wave 2 (one breaking release, with the move to librumble WP-L07)

**Status:** Accepted (owner, 2026-12-12: every decision as recommended in rev. 2; D-7 (A) approved with `rt-multi-thread` as a dev-dependency feature only; the handshake memory limit is 16 MiB, passed as `inbound_bytes`; a limit refusal follows the rejects policy, maximum wait; D-5 (B); tags placed by the owner). Rev. 2, answering the adversarial review of rev. 1
(`docs/plans/WP-B06-review-fixes-wave-2.review.md`, MJ-1..MJ-4, MN-1..MN-15; answers in §13), for the owner. The decisions are recorded in the amendment of ADR-0014 (T0), as WP-B05 did.
**Target repository:** `librumble-bot`, worktree `librumble-bot-wp-b06` (next to the main checkout), branch
`claude/vibrant-planck-m2scxi-wp-b06`, base `origin/main` at `9591402` (WP-B05 merged; librumble pinned at `27e057e`,
WP-L06). `origin/main` has not moved since (checked when rev. 2 was written), so no merge was needed; the rule for
keeping the base current is in §8.1. Crates: `mumble-bot` (library), `mumble-bot-fake` (test infrastructure,
`publish = false`).
**Upstream package:** librumble WP-L07 (`librumble/porting/plans/WP-L07-review-fixes-wave-2.md`, rev. 2, commit
`560c477` on branch `claude/vibrant-planck-m2scxi-wp-l07`, whose base is librumble `main` `073fd70`), the library's
breaking release. **Order (owner's split):** WP-L07
merges first; this WP moves the pin to it; then near moves its bot pin to this WP's merge, and rumble its librumble pin
to WP-L07's merge (their coordinators, "Near - Principale" and "Rumble - Principale", adapt them).
**Origin:** the bot's Rust review of 2026-12-11 (`docs/reviews/2026-12-11-rust-review.md`, "the review"): M4, B4, B6,
B7, B8; the register `docs/FOLLOW-UPS.md` rows of wave 2 (F-R1-M4, F-R1-B4, F-R1-B6, F-R1-B7, F-R1-B8, F-B05-5) and the
row closed by WP-L07 (F-R1-W1, `CredentialsGuard`); from WP-B05 (`docs/WP-B05.md`): F-B05-8 (an unstable conformance
scenario) and the untested shutdown race of the WP-B05 review's B1, with the proposal of `tokio`'s `rt-multi-thread`
as a dev-dependency feature (D-7, a dependency decision).
**Out of scope:** A1 (shared server-state model; separate librumble plan and ADR after both waves); F-R1-M5 (owner, not
in either wave); F-R1-B9 (additive); the other `upstream` rows (A2-A5, W3-W5) which wait for librumble.
**Rules:** this repository's `CLAUDE.md`; near's `CLAUDE.md` and `docs/process/LESSONS.md` (L5: a breaking API change
is `feat!`/`refactor!`; L6: the whole `mumble-bot` suite before changing a public signature; L12 gate with `&&`; L15:
near's dependent suites before the pin moves there); BeautifulRust `rust-best-practices` where it does not conflict.

## Citation conventions

| Prefix | Revision |
| --- | --- |
| `src/…` | librumble-bot `9591402`, `crates/mumble-bot/src/` |
| `tests/…`, `examples/…` | `crates/mumble-bot/tests/`, `crates/mumble-bot/examples/` |
| `fake/…` | `crates/mumble-bot-fake/src/` |
| `L07 §n` | the WP-L07 plan |
| `near/…` | near `origin/main` `1e50bf7`, `crates/near-mumble/` unless another crate is named (near pins the bot at `4175b21`) |
| `N31/…` | near's branch `claude/tender-turing-yan0p4` (WP-N31, head `4c8207b`, which pins the bot at `9591402`); `N31/plan:n` = line n of its `docs/plans/WP-N31-certificate-acceptance.md` (read, never modified) |
| `review X` | finding X of `docs/reviews/2026-12-11-rust-review.md` |

---

## 1. Goal, scope, non-goals

### Goal

Close the bot's breaking review findings and adopt librumble's breaking release in **one** release of the bot, so near
moves its pin once: no librumble type left in the bot's public API, typed protocol errors instead of strings, API
shapes that can grow without breaking, the connection report folded into `Transport`, and the bot running on
librumble WP-L07 (self-wiping credentials and key material, a bounded handshake, the datagram limit).

### In scope

| Id | Source | Change | Kind |
| --- | --- | --- | --- |
| M4 | review M4, F-R1-M4 | Own `TextLimits` and `LimitRejection`; no `pub use mumble_client::…`; `FrameLimit` replaced (D-2) | breaking |
| B4 | review B4, F-R1-B4 | `ProtocolError` (typed, `#[non_exhaustive]`); `DisconnectReason::Protocol(ProtocolError)`, `ConnectError::Handshake(ProtocolError)`, `ConnectError::Io`; bot defects apart in `DisconnectReason::Internal` and `ConnectError::Internal` (D-5) | breaking |
| B6 | review B6, F-R1-B6 | `UserField::ALL`, `ChannelField::ALL` become `&'static [Self]` | breaking |
| B7 | review B7, F-R1-B7 | `Denial` `#[non_exhaustive]` with `Denial::new`; `Outcome`, `TextOutcome` documented as closed | breaking |
| B8 | review B8, F-R1-B8 | `create_channel(parent, name, ChannelLifetime)`; the `set_*(bool)` setters stay (D-4) | breaking |
| F5 | F-B05-5 | `CheckedTransport` folded into `Transport` (`#[non_exhaustive]`, builder); `Connector::connect_checked` removed | breaking |
| P | WP-L07 | Pin move to WP-L07 and the adaptation (§3.7) | breaking (through the bot's API only where listed) |
| W1 | F-R1-W1 | `CredentialsGuard` removed: librumble's `Credentials` wipes itself | refactor |
| HL | WP-L07 L6 | The bot passes `HandshakeLimits` from `ResourceLimits` **unchanged** (`max_users`, `max_channels`, `inbound_bytes`): librumble counts distinct ids, as the bot's cache does, so its caps apply during the handshake without refusing linked-channel servers | fix |
| RL | review MN-15 | A handshake refused by a limit is retried like a configuration reject (`ReconnectPolicy::on_reject`, default `SlowRetry`), not with the normal backoff (D-11) | behaviour |
| F8 | F-B05-8 | `temporary_channel_create_moves_the_creator_in` accepts the `ChannelRemove` on either side of the last barrier | test |
| R1 | WP-B05 review B1 | A deterministic multi-thread test of the shutdown-during-attempt race, if D-7 allows `rt-multi-thread` in dev-dependencies | test |

### Non-goals

- No change of behaviour visible to near beyond §8.3 (texts, types, the handshake caps, the retry of a limit refusal).
- No new runtime dependency. The only dependency question is a dev-dependency feature (D-7).
- `set_mute(user, bool)` and the other setters keep `bool` (D-4); `kick`/`ban` keep `Option<String>`.

---

## 2. Evidence

### 2.1 The bot at `9591402`

| Topic | Fact | Source |
| --- | --- | --- |
| librumble types in the API | `pub use mumble_client::limits::{LimitExceeded, ServerTextLimits}` (`src/state/mod.rs:9`); `pub use mumble_client::tcp::FrameLimit` (`src/config.rs:15`); `CommandError::Rejected(LimitExceeded)` (`src/command.rs:328`); `ConnectionInfo::text_limits: ServerTextLimits` (`src/state/mod.rs:221`); `ResourceLimits::frame_limit: FrameLimit` (`src/config.rs:296`) | as cited |
| `ServerTextLimits` as domain logic | the cache calls `apply_server_config` (`src/state/apply.rs:510`) and the correlation checks with `check_limits` (`src/command.rs:605`) | as cited |
| String errors | `ConnectError::Handshake(String)` (`src/connect.rs:188-190`), filled from `HandshakeError::Message` (`:428`), from `MessageError` after `ServerSync` (`:642-646`), from `StateError` (`src/actor/mod.rs:548-550`), from a panicked task (`src/actor/mod.rs:283`); `DisconnectReason::Protocol(String)` (`src/event.rs:226-228`) filled from `ReaderEnd::Protocol`/`WriterEnd::Protocol` (strings of `MessageError`, `src/io/reader.rs:20-31`, `src/io/writer.rs:38-57`), from `StateError` (`src/actor/live.rs:446`), from a panicked or lost task (`src/actor/live.rs:290-296, 662-673`) | as cited |
| `StateError` | `TooManyUsers { limit }`, `TooManyChannels { limit }`, `pub(crate)` | `src/state/apply.rs:55-68` |
| `ALL` arrays | `UserField::ALL: [Self; 13]`, `ChannelField::ALL: [Self; 9]` on `#[non_exhaustive]` enums; used internally with `into_iter()` | `src/event.rs:52, 90, 131, 165` |
| `Denial` | `pub struct Denial { pub kind, pub reason }`, not `#[non_exhaustive]`; `Outcome<T>` and `TextOutcome` exhaustive enums, the contract's three results | `src/command.rs:26-37, 94-113` |
| Positional `bool` | `create_channel(parent, name, temporary: bool)`; `set_mute(user, bool)`, `set_deaf`, `set_self_mute`, `set_self_deaf` | `src/bot.rs:301-366` |
| `CheckedTransport` | `#[non_exhaustive] struct CheckedTransport { transport, certificate }`; `Connector::connect_checked` with a default that reports nothing; "a connector that wraps another must forward this method" | `src/connect.rs:200-230`, `:233-255` |
| `Transport` | `pub struct Transport { pub stream, pub udp_peer }`, not `#[non_exhaustive]`; built with a literal by every test connector | `src/connect.rs:49-56`; 8 literals in this repository |
| `CredentialsGuard` | copies the `Secret`s into librumble's plain `Credentials` and wipes them on drop, username included | `src/connect.rs:481-521` |
| Handshake caps | the `max_users`/`max_channels` caps apply when the `HandshakeOutcome` (already in memory) is applied | `src/actor/mod.rs:548-550`, `src/state/apply.rs:55-68`; librumble review 6 |
| Resync mapping | `Err(_) => udp.resync.on_decrypted(now)` after `Decrypt(Rejected)` and `Decrypt(TooShort)` arms | `src/voice/task.rs:555-574` |
| Unstable scenario | `temporary_channel_create_moves_the_creator_in` compares a transcript where the `ChannelRemove` of the emptied temporary channel follows the last `-- barrier`; Murmur sometimes sends it before that pong (3/5, 2/3, 4/5 green) | `tests/scenarios/channel.rs:111-133`, `tests/transcripts/temporary_channel_create_moves_the_creator_in.txt`; WP-B05 review B5 |
| Shutdown race | the shutdown path of `step_connecting` aborts and awaits the connect task before `Stopped`; untested because the crate's tests run on a current-thread runtime | `docs/WP-B05.md`, "Independent review", B1 |
| `tokio` features | normal: `rt`, `net`, `time`, `sync`, `macros`, `io-util`, `fs`; dev: `test-util`; `rt-multi-thread` nowhere | `crates/mumble-bot/Cargo.toml:15, 21` |

### 2.2 near (consumer of the public API)

| Bot item | near sites (`origin/main`) |
| --- | --- |
| `ServerTextLimits` | `src/convert.rs:22, 147, 154-160` (`allow_html()`, `message_length()`, `image_message_length()`); test `src/convert/tests.rs:619` (`ServerTextLimits::CLIENT_DEFAULT`, MN-12) |
| `LimitExceeded` | `src/convert.rs:306` (`CommandError::Rejected(limit) => …limit.to_string()`); test `src/convert/tests.rs:13, 309, 322-323` |
| `DisconnectReason::Protocol(String)` | `src/convert.rs:184` (`text.clone()`); test `src/convert/tests.rs:130` |
| `UserField::ALL` | test `src/convert/tests.rs:199` |
| `Denial { .. }` literal | test `src/convert/tests.rs:262-267` |
| `create_channel(.., temporary)` | `src/session.rs:243` (the only call of the bot's method; `tests/conformance.rs:530` and `tests/fake.rs:780, 906` call near's **port**, which keeps its `bool`, MN-12) |
| `set_mute`/`set_deaf`/`set_self_*` | `src/convert/tests.rs:657-715` and near-mps through near's own port (`near-mps/src/server/users.rs:392, 407`) |
| `Transport { .. }` literal | tests `src/convert/tests.rs:401`, `src/pump/tests.rs:36`, `tests/stack.rs:77`, `tests/support/rig.rs:89` |
| `Outcome`, `TextOutcome` exhaustive matches | `src/convert.rs:274-276, 291-296` |
| `FrameLimit`, `ConnectError` variants | none in `src/` (`ConnectError` only as a type in test connectors) |

**WP-N31** (near, accepted, in flight on `claude/tender-turing-yan0p4`; its code has started with `near-domain`, its
`near-mumble` code is not written yet) is built on exactly what F5 removes (MJ-1):

| WP-N31 item | Source |
| --- | --- |
| `Connector::connect_checked`, `CheckedTransport::new(..).with_certificate(..)`, "a connector that wraps another must forward this method" | `N31/plan:147-149` |
| The rustdoc of near's `ConnectorFactory` gains the forwarding rule; near's test connectors that report implement `connect_checked` and return `CheckedTransport::new(transport).with_certificate(ServerCertificate::new(pin, basis))`; the in-memory connectors (`pump/tests.rs:28`, `convert/tests.rs:390`, `tests/stack.rs:69`, `tests/support/rig.rs:78`) keep `connect` only | `N31/plan:763-769` |
| `tests/tls_trust.rs`: the acceptance case "fails if the factory's connector stops forwarding `connect_checked`" | `N31/plan:770, 1338-1344` |
| `tests/stack.rs` connectors that implement `connect_checked` (refusal, acceptance, `Pkix` report) | `N31/plan:1333-1337` |
| N31-7 *open (bot wave 2)*: "if `CheckedTransport` is folded into `Transport` (F-B05-5), near's test connectors follow" | `N31/plan:1434` |

near's coordinator has been told (by this WP's coordinator, 2026-12-12) that folding `CheckedTransport` into
`Transport` touches WP-N31, so WP-N31 can write its connectors against `connect` returning
`Transport::new(..).with_certificate(..)` from the start if the owner accepts D-1 (A). The migration rows are in §8.3.

---

## 3. Design

### 3.1 M4 — no librumble type in the public API

```rust
// src/state/mod.rs (re-exported where `ServerTextLimits` was)
/// The text and image limits the server announced (`ServerConfig`), or the client defaults until then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextLimits { /* private: allow_html, message_length, image_message_length */ }
impl TextLimits {
    pub const CLIENT_DEFAULT: Self;
    pub fn allow_html(&self) -> bool;
    pub fn message_length(&self) -> Option<NonZeroU32>;
    pub fn image_message_length(&self) -> Option<NonZeroU32>;
}

// src/command.rs
/// A message over a limit the server announced; nothing was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum LimitRejection {
    TextTooLong { length: usize, limit: u32 },
    MessageTooLong { length: usize, limit: u32 },
    TextureTooLarge { length: usize, limit: u32 },
    FrameTooLarge { length: usize },
    /// A limit of librumble this version of the bot does not know; the library's text is logged at `debug`.
    #[error("the message is over a limit of the server")]
    Unknown,
}
pub enum CommandError { /* … */ Rejected(LimitRejection), /* … */ }
```

- The same method names as librumble's `ServerTextLimits`, so near's `convert.rs:154-160` changes only the type name.
- Internally the bot keeps librumble's `ServerTextLimits` (the cache applies `ServerConfig` with it, the correlation
  checks texts with it) and converts at the boundary: `ConnectionInfo::text_limits` is filled with
  `TextLimits::from(&ServerTextLimits)` (`pub(crate)` conversion) when the snapshot is built; `LimitRejection` from
  librumble's `LimitExceeded` in `correlate.rs` and `io/inbound.rs`. librumble's enum is `#[non_exhaustive]`, so the
  conversion needs a wildcard arm for a limit the bot does not know yet; mapping it to one of the four known variants
  would misreport it, so **D-3** (A) adds `LimitRejection::Unknown`. **Without a payload (rev. 2, MN-1):** the enum stays
  `Copy` (dropping `Copy` later would be another breaking change), `CommandError::Rejected` stays cheap, and the
  library's `Display` text, a log concern, is logged at `debug!` where the conversion happens. Unreachable at WP-L07,
  which adds no limit variant.
- **`FrameLimit` (D-2).** (A) recommended: `ResourceLimits::frame_limit` becomes `frame_limit_bytes: u32`, validated by
  `BotConfig::validate` (`ConfigError::FrameLimit { bytes }` when outside librumble's accepted range). The bounds are
  **derived** from librumble, not copied (MN-13): `pub const FRAME_LIMIT_MIN: u32 = FrameLimit::MIN.max_payload_len();`
  and `pub const FRAME_LIMIT_MAX: u32 = FrameLimit::PROTOCOL_MAX.max_payload_len();` (`max_payload_len` is a `const fn`,
  librumble `tcp.rs:94`), so they cannot drift; the conversion after `validate` is then infallible and written with
  the documented fallback the crate already uses (`src/config.rs:335`). Then no librumble type remains in the API
  (rustls' `RootCertStore` in `ServerTrust::roots` is a deliberate, separate dependency, ADR-0014). (B) keep the
  re-export and declare it part of the API.

### 3.2 B4 — typed protocol errors, and bot defects apart (D-5 (B), rev. 2)

```rust
// src/error.rs (re-exported in `error` like the others)
/// Why the server's traffic could not be accepted.
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub enum ProtocolError {
    #[error("the server sent a frame of {length} bytes, above the limit")]
    FrameTooLarge { length: u32 },
    /// The source is librumble's error, opaque; its text is part of the message (near forwards `Display` only).
    #[error("a message of the server could not be decoded: {source}")]
    Decode { #[source] source: Arc<dyn std::error::Error + Send + Sync> },
    #[error("the server announced more than {limit} users")]
    TooManyUsers { limit: usize },
    #[error("the server announced more than {limit} channels")]
    TooManyChannels { limit: usize },
    #[error("the server sent more than {limit} bytes of state before its sync")]
    TooMuchState { limit: usize },
    #[error("the server's sync named no session")]
    MissingSession,
    #[error("the server closed the connection before it sent its configuration")]
    ClosedBeforeConfiguration,
}

pub enum DisconnectReason {
    /* … */
    Protocol(ProtocolError),
    /// A task of the bot failed (a panic, a lost channel, an outgoing message the bot should not have built): a defect
    /// of the bot, not of the server.
    Internal,
    /* … */
}
pub enum ConnectError {
    /* … */
    /// The Mumble handshake failed on the server's traffic.
    #[error("the Mumble handshake failed: {0}")]
    Handshake(ProtocolError),
    /// The transport failed during the Mumble handshake.
    #[error("the connection failed during the Mumble handshake: {0}")]
    Io(Arc<io::Error>),
    /// The connection attempt failed inside the bot (a panicked or cancelled task).
    #[error("the connection attempt failed inside the bot")]
    Internal,
    /* … */
}
```

- **The source is opaque** (`Arc<dyn Error + Send + Sync>`) so no librumble type enters the API (M4) while `source()`
  still reaches librumble's error. `Clone` holds (`Arc`). **Its text is in `Display` (MN-5):** near renders
  `error.to_string()` and does not walk `source()` (`near/src/convert.rs:184`), so a `Display` without the detail would
  lose the prost decode error near logs at `9591402`. The sentence stays plain (WP-B05 M3): "a message of the server
  could not be decoded: {source}".
- **Bot defects are not protocol errors (D-5 (B), MN-2).** A panicked or cancelled connect task
  (`src/actor/mod.rs:278-284`) becomes `ConnectError::Internal`; a panicked or lost task after the handshake
  (`src/actor/live.rs:290-296, 662-673`) and the `Detached` ends of reader and writer become
  `DisconnectReason::Internal`. Rev. 1's `ProtocolError::TaskFailed` is withdrawn: it read "on the server's traffic"
  and near would have shown it as `Reason::Protocol`, blaming the server. Both enums are `#[non_exhaustive]` and near's
  `disconnect_reason` already has `other => Reason::Other(..)` (`near/src/convert.rs:188`), so near compiles unchanged
  for the new variant.
- **Mapping table** (every site, MN-4):

| Source | Site | Becomes |
| --- | --- | --- |
| `StateError::TooManyUsers/TooManyChannels` | `src/actor/mod.rs:548-550`, `src/actor/live.rs:446` | `ProtocolError::TooManyUsers/TooManyChannels` |
| librumble `HandshakeError::LimitExceeded(Users/Channels/StateBytes)` | `ConnectError::from_establish` (`src/connect.rs:419-430`) | `Handshake(TooManyUsers/TooManyChannels/TooMuchState)` |
| `HandshakeError::MissingSession` | same | `Handshake(MissingSession)` |
| `HandshakeError::Message(MessageError::Framing(FramingError::Io(e)))` | same | `ConnectError::Io(e)` |
| `HandshakeError::Message(.. PayloadTooLarge(n))` | same | `Handshake(FrameTooLarge { length: n })` |
| any other `HandshakeError::Message(e)`, and the `#[non_exhaustive]` wildcard | same | `Handshake(Decode { source: e })` |
| `link::ConnectError::Handshake(e)` | `src/connect.rs:474` ("does not run in this call") | `ConnectError::Internal`, with a comment that the arm is unreachable through `link::connect`'s contract (a wrong mapping would blame the server) |
| early-loop `Ok(Err(error))` after `ServerSync` | `src/connect.rs:646` | `FramingError::Io` → `ConnectError::Io`; `PayloadTooLarge` → `Handshake(FrameTooLarge)`; other → `Handshake(Decode)`. The `Io` case changes what a reset before `ServerConfig` produces (rev. 1 string → `Io`); a reset is not a protocol fault. Tested by B4-4 |
| early-loop `Event::Closed` | `src/connect.rs:642-645` | `Handshake(ClosedBeforeConfiguration)` |
| connect task panicked or cancelled | `src/actor/mod.rs:278-284` | `ConnectError::Internal` |
| `ReaderEnd::Protocol(MessageError)` | `src/io/reader.rs:20-34` | `DisconnectReason::Protocol(..)` by the same rules (`FrameTooLarge`, `Decode`) |
| `WriterEnd::Protocol(MessageError)` (outgoing) | `src/io/writer.rs:38-57` | `DisconnectReason::Internal` (MN-3): an outgoing payload above the protocol maximum is a bot defect, since `LimitRejection::FrameTooLarge` refuses it before it is queued; a comment says the case is unreachable |
| `ReaderEnd::Detached`, `WriterEnd::Detached`, a lost task | `src/io/reader.rs:27`, `src/io/writer.rs:48`, `src/actor/live.rs:290-296, 662-673` | `DisconnectReason::Internal` |

- The internal `ReaderEnd::Protocol(String)`/`WriterEnd::Protocol(String)` become `Protocol(ProtocolError)` and
  `Internal` respectively.
- The `Debug` of `DisconnectReason` (`src/event.rs:344`) prints the variant; `ProtocolError` carries no user content
  (no message text), so its derived `Debug` is safe; the opaque source is librumble's error, which prints sizes and
  decode errors, never payloads (checked in T5 by reading `MessageError`'s `Display`).
- `Display` texts are plain sentences (the WP-B05 M3 rule): near forwards them (`convert.rs:184` after migration).

### 3.3 B6, B7, B8

- **B6:** `pub const ALL: &'static [Self] = &[…]` for both field enums; internal `into_iter()` becomes
  `iter().copied()`. near's test `UserField::ALL` call (`convert/tests.rs:199`) takes `&[UserField]`? It passes it to
  `session_changes_of`, which takes an `IntoIterator` or an array: near adapts (§8.3).
- **B7:** `#[non_exhaustive]` on `Denial`; `pub fn new(kind: DenialKind, reason: Option<String>) -> Self`. `Outcome<T>`
  and `TextOutcome` stay exhaustive, with a rustdoc sentence: "the contract has exactly these results; a new one would
  be a breaking change on purpose, so `match` stays exhaustive" (near matches them exhaustively, `convert.rs:274-296`).
- **B8 (D-4 (A)):** `pub enum ChannelLifetime { Permanent, Temporary }` (exhaustive: the protocol has a boolean);
  `create_channel(parent, name, lifetime: ChannelLifetime)`; `CommandKind::CreateChannel` keeps a `bool` internally.
  `set_mute(user, bool)` and the other setters keep `bool`: the name states what the `bool` means, as in std's
  `TcpStream::set_nodelay(bool)`, and near passes its own `bool` through (`near-mps/src/server/users.rs:392`).

### 3.4 F5 — `Transport` carries the certificate report (F-B05-5)

```rust
#[derive(Debug)]
#[non_exhaustive]
pub struct Transport {
    pub stream: BoxStream,
    pub udp_peer: Option<SocketAddr>,
    /// The certificate the server presented and why it was accepted; `None` when the connector does not report one.
    pub certificate: Option<ServerCertificate>,
}
impl Transport {
    pub fn new(stream: BoxStream) -> Self;
    #[must_use] pub fn with_udp_peer(self, peer: SocketAddr) -> Self;
    #[must_use] pub fn with_certificate(self, certificate: ServerCertificate) -> Self;
}
pub trait Connector: Send + Sync + 'static {
    fn connect<'a>(&'a self, server: &'a ServerAddress, budget: &'a ConnectionBudget)
        -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>>;
}
```

`CheckedTransport` and `connect_checked` are removed: a wrapping connector that forwards `connect` forwards the report
automatically, which removes the trap the rustdoc warns about (`src/connect.rs:244-247`). Sites: `src/connect.rs`,
`examples/conformance_setup.rs`, `tests/scenarios/record.rs:117-140`, `tests/server_trust.rs`, the fake's connector if
any, near's four test connectors and WP-N31's planned connectors, factory rustdoc and `tls_trust.rs` case (§8.3).
F5-1 is this WP's counterpart of WP-N31's "a wrapper that drops `connect_checked`" case: after F5 such a wrapper
cannot be written, because there is no second method to forget.

### 3.5 F8 — the unstable conformance scenario (F-B05-8)

The order is genuinely not fixed: Murmur removes the emptied temporary channel while handling the move, either before or
after it answers the barrier ping. The scenario keeps recording, and the comparison accepts both orders: the recorder
gets a scenario-local normaliser (the module already allows scenario-local replacements, `tests/scenarios/record.rs:6`)
that moves a `ChannelRemove channel=temp` line found just before the last `-- barrier` to just after it, so the stored
transcript stays as it is. Alternatives: stop recording this scenario (loses the check of the order of the other
lines); `settle()` before the barrier (does not help: the removal is caused by the move the barrier closes). D-6.

Proof: the normaliser has a unit test over both orders and a third input (the line elsewhere) that it must not move; the
reviewer's conformance run repeats the scenario five times (it failed 2/5, 1/3, 2/5 before).

### 3.6 R1 — a deterministic multi-thread test for the shutdown race (D-7, rev. 2 after MJ-4)

The WP-B05 fix (abort and await the connect task before `Stopped`) cannot be observed on a current-thread runtime: an
abort and a poll never overlap there. With `tokio`'s `rt-multi-thread` feature in **dev-dependencies only**
(`tokio = { workspace = true, features = ["test-util", "rt-multi-thread"] }`) the test builds its own runtime with
`tokio::runtime::Builder::new_multi_thread().worker_threads(3)` and drives it from the test thread with `block_on`
(the test thread is not a worker).

Rev. 1's design (release a parked connector "roughly at the same time" as the shutdown, 200 iterations) is withdrawn:
the outcome is published synchronously right after the connector's future returns (`src/connect.rs:597-608`,
`send_modify` in the same poll), so the mutant's window is a part of one poll, and 200 loose attempts would most likely
miss it. The rev. 2 design holds that window open on purpose:

1. The test connector's future, on the poll that follows a release signal, signals "inside poll" over a
   `std::sync::mpsc` channel and then **blocks its worker thread synchronously** on a second `std::sync::mpsc`
   receive (test code; it blocks one worker of three on purpose) before returning a `Transport` with a certificate.
2. The test, on its own thread: starts the bot; waits for "inside poll"; spawns `bot.shutdown()` as a task on the
   runtime; waits up to 200 ms (wall clock) for `status() == Stopped`; then unblocks the poll; then waits for the
   shutdown task.
3. Assertion: no `CertificateOutcome` with a `seq` above the last one before the shutdown is visible after `status()`
   reported `Stopped`; and with the fix, `Stopped` is **not** observed during the 200 ms window (the shutdown is
   waiting for the connect task, whose poll is blocked).

With the mutant (no await of the aborted task, the WP-B05 code before `cd1b9bb`), the actor reports `Stopped` while the
poll is blocked, and the outcome follows when it is released: the test fails on every run, not by chance. Three workers
make sure that the blocked worker never holds the actor's task in its non-stealable LIFO slot (the actor runs on another
worker). One iteration is enough. The 200 ms wait is a bound on a negative observation (that `Stopped` does not come
early), so it cannot make the test flaky in the passing direction: a slow machine can only delay `Stopped` further.

Dependency facts: `rt-multi-thread = ["rt"]` in `tokio` 1.54.1 (no new package; `cargo tree` unchanged), MIT, pure
Rust, musl unaffected. With resolver 3 the dev-dependency feature does not reach the library's normal build. near's
binary already uses the multi-thread runtime, so near is unaffected either way.

### 3.7 P — the move to librumble WP-L07 (adaptation)

| librumble change (L07 §4) | Bot change |
| --- | --- |
| `Credentials` builder, self-wiping, private fields | `establish_with` builds `Credentials::new(config.username.clone()).with_password(Zeroizing::new(secret.expose().to_owned()))` and the tokens likewise, per attempt, owned by the future, and **drops it explicitly right after `Connection::establish` returns** (`drop(credentials)`, as `drop(guard)` does at `src/connect.rs:628`), so the secrets do not live through the early-message loop. `CredentialsGuard` builds librumble's `Credentials` with a struct literal (`src/connect.rs:481-521`), which cannot compile once the fields are private, so **it goes in this commit** (MN-6, rev. 1 put it in T10), with its `wiped` probe test (`src/connect.rs:1075-1096`); D-9 (B): no replacement test in the bot (the wiping is librumble's, asserted at compile time there, WP-L07 L3-2) |
| `HandshakeError` typed, `#[non_exhaustive]` | `ConnectError::from_establish` (`src/connect.rs:419-430`): `Rejected(reject)` → `ConnectError::Rejected { kind: RejectKind::from(reject.kind), reason }` (the bot keeps its own `RejectKind` and its `is_configuration`, M4 and WP-L07 R7-15; its `from_raw` becomes a `From<mumble_client::handshake::RejectKind>`); the rest by the mapping table of §3.2 |
| `HandshakeLimits` (distinct ids, estimated bytes) | `ConnectionOptions::with_handshake_limits(HandshakeLimits::default().with_max_users(limits.max_users).with_max_channels(limits.max_channels).with_max_state_bytes(limits.inbound_bytes))`, **the values as they are** (HL; D-8 on the byte value). No doubling: librumble counts distinct `channel_id`s and `session`s (WP-L07 §3.4, after MJ-2/R7-17), which is what the cache counts (`src/state/apply.rs:311-316, 371-373`); Murmur's second `ChannelState` per linked channel (`fake/handshake.rs:462-470`) does not count again. A state without an id counts as a new entity in librumble, while the cache ignores it (`src/state/apply.rs:311`): the library is stricter by at most the number of such states, which a conforming server never sends |
| `SecretCryptSetup` | `VoiceCommand::CryptSetup(Box<SecretCryptSetup>)`, `VoiceStart::crypt_setup: Option<&SecretCryptSetup>`, `build_session`, `VoiceTask::crypt_setup`; the manual `zeroize()` calls (`src/actor/mod.rs:521-523`, `src/actor/live.rs:434`, `src/voice/task.rs:426-450`, `src/voice/mod.rs:356-357`) still compile (`SecretCryptSetup: Zeroize`) and are removed in a separate `refactor` commit after the move (T10); outgoing `SendCryptSetup` stays prost |
| `DecryptError::TooLong` | `src/voice/task.rs:555-574` uses `ResyncRule::observe_datagram(&result, now)` in the same commit as the pin move (never an intermediate commit that counts `TooLong` as good) |
| `SendError`, `MessageError` non-exhaustive | wildcards in `src/io/writer.rs:117-120, 179-182` (treated as `Failed`) |
| `Channels`, `set_vbr(Vbr::Off)` | `src/voice/mod.rs:295-303`: `Channels::from(AudioChannels)` (`pub(crate)`), `set_vbr(Vbr::Off)`; tests `src/voice/task.rs:974`, `tests/voice.rs:81`; `codec::packet_channels` compared with integers at `src/voice/task.rs:799, 1621, 1635`, `tests/scenarios/voice.rs:14, 151, 241` |
| `on_udp_ping_sent()` | `src/voice/task.rs:482` |
| `HandshakeOutcome` non-exhaustive | 9 test literals (`src/command.rs:1280, 1447`, `src/actor/commands.rs:564, 839`, `src/actor/mod.rs:573`, `src/state/apply.rs:798, 1756, 1798`, `src/correlate.rs:412`) |
| Removed `ping::send_ping`, `perform_handshake`, `UdpFallbackPolicy`, features | no use in this repository |
| `Message::CryptSetup(SecretCryptSetup)` in the fake | the fake encodes `Message` values: `fake/wire.rs:66` becomes `Message::CryptSetup(m) => typed!(CryptSetup, m.as_proto())`; `fake/handshake.rs:415` and `fake/transcript.rs:422` wrap their prost value with `SecretCryptSetup::from(..)`; where the fake reads a client-sent `CryptSetup` it uses the accessors. The bytes the fake encodes are test buffers, not wiped (WP-L07 §3.3). near's tests reach this only through `FakeServer` (§8.3) |
| `ServerSync` without session is an error | test `src/connect.rs:1065` (`closing_before_the_server_config_is_a_handshake_error`) sends `ServerSync::default()`: it gets `session: Some(..)`, so it still fails on the close before `ServerConfig` and not on `MissingSession` (WP-L07 R7-03); its assertion becomes `Handshake(ClosedBeforeConfiguration)`, which pins the reason. The other `ServerSync` literals of the repository (`src/connect.rs:979, 1020`, `tests/lifecycle.rs:129`) set a session |
| Kept exact-read functions | the fake (`fake/conn.rs`, `wire.rs`, `selftest*.rs`) and `tests/scenarios/mod.rs` unchanged |

The pin move and the adaptation are **one commit** (`build(deps)!: move librumble to <rev> (WP-L07)`). **This is a
deliberate deviation** from `CLAUDE.md`, "Co-developing with librumble" ("move the `rev` in a dedicated commit"), which
WP-B03, WP-B04 and WP-B05 followed (`5cde38e`, `a558c3d`, `580f75c`): a breaking library release leaves no
intermediate state that compiles, and a commit that does not build cannot pass the gate (MN-10). The commit body names
the deviation and the reason. It is the largest commit of the WP; the gate and the whole suites run before it (L6).
Its body lists the breaking items it adds (MN-9): the handshake refusals of HL, the `ServerSync` check, and the error
mappings of the librumble variants; `ConnectError::Io` and `ConnectError::Internal` are T5's.

### 3.8 Ownership, concurrency, cancellation

No new task, channel or lock. `Credentials` now lives inside the connect future as a librumble value that wipes itself
when the future completes or is dropped (abort included), as `CredentialsGuard` did. `ProtocolError` is `Clone +
Send + Sync` (`Arc` source). The R1 test runs on its own multi-thread runtime; the crate's other tests stay
current-thread.

### 3.9 RL — a limit refusal is not retried with the normal backoff (D-11, new in rev. 2 after MN-15)

`retry_delay` (`src/actor/mod.rs:475-491`) sends every error it does not name to `_ => Some(self.backoff.next_delay())`,
including `TooManyUsers`, `TooManyChannels` and `TooMuchState`. These refusals are deterministic: the same server
refuses again until its state or the bot's configuration changes, and each retry spends a slot of the connection
budget (Murmur bans an address after more than 10 connections in 120 s, `CLAUDE.md`). HL makes them more likely, since
the caps act during the handshake. D-11 (A): `ConnectError::Handshake(TooManyUsers | TooManyChannels | TooMuchState)`
follows `ReconnectPolicy::on_reject` like a configuration reject (`RejectPolicy::Stop` → no retry, `SlowRetry`, the
default → the maximum delay, `Retry` → the normal backoff). A live connection that ends with
`DisconnectReason::Protocol(TooManyUsers | TooManyChannels)` (a cap hit after the sync) is rescheduled by the same rule;
T5 checks which function schedules that reconnect and applies the rule there too. Test RL-1.

---

## 4. Public API: before → after (for near)

| Before | After |
| --- | --- |
| `mumble_bot::state::{LimitExceeded, ServerTextLimits}` (librumble re-exports) | `mumble_bot::state::TextLimits`, `mumble_bot::command::LimitRejection` (`Copy`, with `Unknown` without payload) |
| `ConnectionInfo::text_limits: ServerTextLimits` | `text_limits: TextLimits` (same methods) |
| `CommandError::Rejected(LimitExceeded)` | `CommandError::Rejected(LimitRejection)` (same `Display` wording, checked by a test) |
| `mumble_bot::config::FrameLimit`, `ResourceLimits::frame_limit` | D-2 (A): `ResourceLimits::frame_limit_bytes: u32`, `FRAME_LIMIT_MIN/MAX` derived from librumble |
| `DisconnectReason::Protocol(String)` | `DisconnectReason::Protocol(ProtocolError)`; new `DisconnectReason::Internal` |
| `ConnectError::Handshake(String)` | `ConnectError::Handshake(ProtocolError)`; new `ConnectError::Io`, `ConnectError::Internal` |
| `UserField::ALL: [Self; 13]`, `ChannelField::ALL: [Self; 9]` | `&'static [Self]` |
| `Denial { kind, reason }` literal | `Denial::new(kind, reason)` (`#[non_exhaustive]`) |
| `create_channel(parent, name, bool)` | `create_channel(parent, name, ChannelLifetime)` |
| `Transport { stream, udp_peer }`, `CheckedTransport`, `Connector::connect_checked` | `Transport::new(stream).with_udp_peer(..).with_certificate(..)` (`#[non_exhaustive]`); `connect` only |

Behaviour visible to near: a server whose state before its sync passes the caps (distinct users or channels, or the
estimated bytes of `inbound_bytes`) is refused during the handshake (`ConnectError::Handshake(TooManyUsers)` and
siblings), not after, and that refusal is retried by the `on_reject` policy, not the normal backoff (D-11); a
`ServerSync` without a session is refused; `Display` texts of protocol failures change wording (they were librumble's
`Display` strings; `Decode` keeps librumble's text after a colon); bot defects read as `Internal`, not as protocol
errors; oversize UDP datagrams are dropped before decryption.

---

## 5. Cryptographic primitives (RFC 7696)

None added or changed. The bot's pins and trust configuration (ADR-0014 as amended by WP-B05) are untouched; OCB2 key
material arrives in librumble's self-wiping `SecretCryptSetup` (a `Zeroizing` field, WP-L07 §3.3), so the bot's own
wiping code shrinks. `zeroize` stays a direct dependency (the bot's `Secret`). The copies of key material that stay
unwiped are librumble's known limits (WP-L07 §3.3, register row F-L07-2); the bot adds none (its voice path keeps the
`SecretCryptSetup` by reference or in a `Box`).

---

## 6. Tests

Mutants on a scratch copy with its own `CARGO_TARGET_DIR`, deleted afterwards (LESSONS L9, L10, L16, L18); fail-before
for every fix, in the commit body.

| Row | Task | Test | Fail-before / mutant |
| --- | --- | --- | --- |
| M4-1 | T4 | `text_limits_mirror_the_library` (conversion over default, a partial `ServerConfig`, zeros as unlimited) | mutant: `allow_html` constant |
| M4-2 | T4 | `limit_rejection_display_matches_the_library_text` (near forwards the text), and `Unknown`'s sentence | mutant: a variant's wording |
| M4-3 | T4 | a doc test that uses only `mumble_bot` paths for limits (compiles without naming `mumble_client`) | — |
| M4-4 | T4 | `frame_limit_bytes_outside_the_range_is_a_config_error` (D-2 (A)), at `FRAME_LIMIT_MIN - 1`, `MIN`, `MAX`, `MAX + 1` | mutant: no validation; mutant: an off-by-one bound |
| B4-1 | T5 | `a_bad_frame_after_sync_disconnects_with_decode` (fake sends an undecodable `UserState`): `DisconnectReason::Protocol(ProtocolError::Decode { .. })` with a `source()`, and `Display` contains the source's text | fail-before: `Protocol(String)` (adapted assertion in the scratch copy); mutant: `Display` without the source |
| B4-2 | T5 | `too_many_users_is_typed` (state cap after the handshake) | mutant: maps to `Decode` |
| B4-3 | T5 | `a_panicked_connect_task_is_internal` and `a_detached_reader_is_internal` | mutant: maps to `Protocol(..)` |
| B4-4 | T5 | `a_reset_before_the_configuration_is_io` (early loop, `src/connect.rs:646`): the scripted server resets the stream after `ServerSync` → `ConnectError::Io`; closes cleanly → `Handshake(ClosedBeforeConfiguration)` | fail-before: both are `Handshake(String)`; mutant: `Io` mapped to `Decode` |
| B6-1 | T1 | `all_lists_every_variant_once` (length and uniqueness against a `match` that names each variant) | mutant: a variant left out |
| B7-1 | T2 | `denial_new_round_trips` | — |
| B8-1 | T3 | existing channel tests with `ChannelLifetime::Temporary`/`Permanent` | mutant: lifetime inverted (killed by the temporary scenarios in `tests/channel_commands.rs`) |
| F5-1 | T6 | `a_wrapping_connector_forwards_the_certificate` (wraps `TcpTlsConnector`, forwards `connect` only) | fail-before: with `connect_checked`, the wrapper loses the report (this is the trap the old rustdoc warns about, and WP-N31's `tls_trust.rs` mutant) |
| F8-1 | T7 | `the_normaliser_accepts_both_orders_and_moves_nothing_else` | mutant: normaliser moves any `ChannelRemove` |
| R1-1 | T8 | `no_certificate_outcome_after_stopped` (`tests/shutdown_race.rs`, own runtime, 3 workers, the blocked-poll design of §3.6, one iteration) | mutant: no await on shutdown fails it on every run (recorded in the commit body with the scratch run) |
| RL-1 | T5 | `a_limit_refusal_follows_the_reject_policy` (`retry_delay` unit test): `TooManyUsers`/`TooManyChannels`/`TooMuchState` with `Stop` → `None`, `SlowRetry` → maximum delay, `Retry` → backoff | fail-before: the normal backoff for all three |
| P-1 | T9 | `oversize_datagrams_are_dropped_without_counting` (voice task, UDP fake): a 1029-byte datagram leaves the resync clock and `good` unchanged | fail-before: with the old wildcard and WP-L07, `TooLong` counts as decrypted |
| P-2 | T9 | `the_handshake_refuses_more_users_than_the_cap_before_the_sync` (MJ-3): the scripted server of `src/connect.rs`'s tests sends `max_users + 1` distinct `UserState`s and then **never** sends `ServerSync` (stream open), paused clock: the attempt ends at once with `ConnectError::Handshake(TooManyUsers { limit })` | fail-before (old pin): the attempt waits for `ServerSync` and ends in `ConnectError::Timeout` at the handshake bound. A `T9` that forgets `with_handshake_limits` also times out, so the test kills that mutant too |
| P-3 | T9 | `the_handshake_refuses_more_state_bytes_than_inbound_bytes` (MJ-3, D-8): a small `inbound_bytes`, a few `UserState`s with long comments → `Handshake(TooMuchState { limit })` | mutant: `with_max_state_bytes` not called (the library's 16 MiB default lets it pass) |
| P-4 | T9 | `linked_channels_at_the_exact_cap_connect` (MJ-2): the fake with exactly `max_channels` channels, some linked (the fake's second `ChannelState` per linked channel, `fake/handshake.rs:462-470`), connects | mutant: pass `max_channels` to a message-counting library, or count links: refused |
| P-5 | T9 | `a_reject_keeps_its_kind_and_reason` (existing `src/connect.rs:780-790` adapted) | — |
| P-6 | T9 | `closing_before_the_server_config_is_a_handshake_error` (existing, `src/connect.rs:1065`) with a session and the assertion `Handshake(ClosedBeforeConfiguration)` | mutant: `ServerSync` without session (then it fails on `MissingSession`, which the precise assertion catches) |
| ALL | every task | gate §6.1 | — |

D-9 (B): no credentials test in the bot (MN-7). `needs_drop` is true for any `String`, so rev. 1's W1-1 could not fail,
and a compile-time `ZeroizeOnDrop` assertion on `Credentials` is not available: librumble does not mark `Credentials`
`ZeroizeOnDrop`, because its username is a plain `String` (WP-L07 D-3 (A)). The property is asserted in librumble on
the secret fields (WP-L07 L3-2).

### 6.1 Gate (every task)

One command joined with `&&` (LESSONS L12), `CARGO_BUILD_JOBS=2`: `cargo fmt --check` && `cargo clippy -p mumble-bot
--all-targets -- -D warnings` && `cargo clippy -p mumble-bot-fake --all-targets -- -D warnings` && `timeout 1800 cargo
test -p mumble-bot` (all test binaries and the README doc tests; LESSONS L6, L14) && `timeout 600 cargo test -p
mumble-bot-fake` && `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` && for T9 and T12 (lock change) `cargo deny check`
(not installed on this machine during WP-B05: if still absent, the reviewer runs it).

### 6.2 Verification at the end

- **Murmur conformance** (reviewer): required, because the pin move touches the connection (handshake limits, session
  check, credentials), voice (key container, datagram limit) and the keep-alive path is rebuilt on the same connection
  (`CLAUDE.md`, "Conformance tests against Murmur"). The suite with `--test-threads=1 --skip
  reconnect_storm_without_a_budget_is_banned`, then the ban control alone; `temporary_channel_create_moves_the_creator_in`
  five times (F8).
- **Handshake caps against Murmur (MN-14, new step).** *As built, the test creates, links and removes its own pair of
  channels; the shared fixture is not linked, because the link adds two `ChannelState` messages to every handshake and
  breaks the `handshake_burst` transcript (review 2026-12-12, A2). The plan's first wording follows.*
  `examples/conformance_setup.rs` creates two fixture channels and
  links them: it sends `ChannelState { channel_id, links_add: [other] }` through its librumble connection as
  `SuperUser` (the setup already connects with librumble directly, `examples/conformance_setup.rs:68`; the container is
  disposable, so this is not a live-server action). A conformance test `handshake_caps_accept_linked_channels_at_the_exact_count`
  reads the fixture's channel count from a first connection's snapshot, then connects with `max_channels` set to that
  exact count and expects `Connected`; with `max_channels = count - 1` it expects `Handshake(TooManyChannels)`, and the
  refusal is not retried at once (D-11). Murmur sends the second `ChannelState` for the linked pair, so this is the
  real-server check of MJ-2. If the reviewer cannot create the link in the container, the review says so and P-4 plus
  WP-L07 L6-4 stand in.
- **near consumer check** (LESSONS L15), before the merge: a scratch worktree of near at its current `main`, the bot pin
  patched to this WP's head, the migration of §8.3 applied in the scratch, then `scripts/check.sh near-mumble near-mps`
  && `scripts/full-test.sh --no-db near-mumble near-mps near-clients` (each under its timeout). **If WP-N31 has not
  merged into near's `main` by then (MJ-1), the same check also runs on a scratch worktree of WP-N31's branch head**,
  with its connectors migrated by the WP-N31 rows of §8.3; that is the only way this API is compiled against WP-N31's
  code before both land. Nothing committed in near; the scratch diffs go into the work log for near's coordinator.
  Scratch targets deleted, `df -h /` reported (LESSONS L16).

---

## 7. Tasks

One implementer, one worktree, in order; Conventional Commits; explicit paths; push after every commit (LESSONS L8).
**Lane 1** (T1-T8) needs only the current pin and can run while WP-L07 is implemented; **lane 2** (T9-T12) needs
WP-L07's head commit **after WP-L07's code review is closed** (MN-11), so that the tree T9 adapts to is the tree that
merges. Column C: connection, voice or keep-alive (conformance needed, §6.2).

| # | Task | Files | Tests | Commit | C | Depends |
| --- | --- | --- | --- | --- | --- | --- |
| T0 | ADR-0014 amendment with the owner's answers; plan "Accepted" | `docs/decisions/ADR-0014-librumble-bot.md`, this plan | — | `docs(decisions): record the WP-B06 decisions in ADR-0014` | | owner |
| T1 | B6 `ALL` slices | `src/event.rs` | B6-1 | `refactor(event)!: expose the field lists as slices` | | T0 |
| T2 | B7 `Denial` non-exhaustive, `Denial::new`; closed-enum rustdoc | `src/command.rs` | B7-1 | `feat(command)!: make Denial non-exhaustive with a constructor` | | T1 |
| T3 | B8 `ChannelLifetime` | `src/bot.rs`, `src/command.rs`, tests, README if it shows `create_channel` | B8-1 | `feat(bot)!: name the lifetime of a created channel` | | T2 |
| T4 | M4 `TextLimits`, `LimitRejection` (with `Unknown`), re-exports removed, `FrameLimit` (D-2) | `src/state/mod.rs`, `src/state/apply.rs`, `src/command.rs`, `src/correlate.rs`, `src/io/inbound.rs`, `src/config.rs`, `src/redact.rs`, tests | M4-1..4 | `feat!: keep librumble's limit types out of the public API` | | T3 |
| T5 | B4 `ProtocolError`, `DisconnectReason::{Protocol, Internal}`, `ConnectError::{Handshake, Io, Internal}`; the mapping table of §3.2 for today's librumble variants; RL (D-11) | `src/error.rs`, `src/event.rs`, `src/connect.rs`, `src/actor/{mod,live}.rs`, `src/io/{reader,writer}.rs`, tests | B4-1..4, RL-1 | `feat!: type the protocol failures and tell bot defects apart`; `feat(actor): retry a limit refusal by the reject policy` | yes | T4 |
| T6 | F5 `Transport` with the certificate; `CheckedTransport`, `connect_checked` removed | `src/connect.rs`, `src/trust.rs` (if it names it), `examples/conformance_setup.rs`, `tests/scenarios/record.rs`, `tests/server_trust.rs`, other test connectors, fake | F5-1 | `feat(connect)!: carry the certificate report in Transport` (new public API, LESSONS L5; MN-9) | yes | T5 |
| T7 | F8 normaliser | `tests/scenarios/record.rs`, `tests/scenarios/channel.rs` | F8-1 | `test(conformance): accept either order of a temporary channel's removal and the barrier` | | T6 (shares `record.rs`) |
| T8 | R1 (only under D-7 (A)): dev-dependency feature, the race test | `crates/mumble-bot/Cargo.toml`, `Cargo.lock` (no package change expected), `tests/shutdown_race.rs` (own binary) | R1-1 | `build(deps): enable tokio's multi-thread runtime for tests`; `test(actor): no certificate outcome after Stopped` | yes | T6 (it uses the folded `Transport`, MN-8) |
| T9 | P: pin to WP-L07's head; the whole adaptation of §3.7, `CredentialsGuard` removal included; HL | `Cargo.toml`, `Cargo.lock`, `src/**`, `tests/**`, `examples/**`, fake | P-1..6 | `build(deps)!: move librumble to <rev> (WP-L07)` (deviation named in the body, §3.7) | yes | T1-T8, WP-L07 head after its code review |
| T10 | Manual `CryptSetup` wipes removed | `src/actor/{mod,live}.rs`, `src/voice/{mod,task}.rs` | gate | `refactor: rely on librumble's self-wiping key material` | yes | T9 |
| T11 | `conformance_setup` links two channels; the conformance test of §6.2; verification §6.2 (reviewer's conformance; near scratch checks on `main` and, if not merged, on WP-N31's head) | `examples/conformance_setup.rs`, `tests/conformance.rs`, `docs/WP-B06.md` | §6.2 | `test(conformance): check the handshake caps with linked channels` | yes | T10 |
| T12 | After WP-L07 merges: pin `rev` to its merge commit; the gate; if that tree differs from the one T9-T11 used, the column-C checks of §6.2 again (MN-11) | `Cargo.toml`, `Cargo.lock` | gate (+ §6.2 if the tree differs) | `build(deps): pin librumble to the WP-L07 merge` | | T11, WP-L07 merged |
| T13 | Work log `docs/WP-B06.md`, register rows, README and `src/lib.rs` docs (review B11 if still stale) | docs | — | `docs: record WP-B06` | | T12 |

**Parallelism (corrected, MN-8).** T2, T3 and T4 all touch `src/command.rs`, and T7 and T6 share
`tests/scenarios/record.rs`, so the lane-1 tasks are not disjoint and run in order, as the table's dependencies say.
The plan recommends one implementer (both compile slots are shared with WP-L07). T8 is dropped if D-7 is (B).

**Commit types (LESSONS L5, MN-9):** `feat!` where new public API comes with the break (T2, T3, T4, T5 first, T6),
`feat` for T5 second (behaviour, no API break), `refactor!` where only the shape changes (T1), `build(deps)!` for T9
(its body lists the breaking items it adds: HL refusals, the `ServerSync` check, the mappings of librumble's new
variants), `test` for T7, T8 second and T11, `build(deps)` for T8 first and T12.

---

## 8. Consumer impact and migration

### 8.1 Order and the base

1. WP-L07 implemented and code-reviewed; its head commit is on `claude/vibrant-planck-m2scxi-wp-l07`.
2. This WP: lane 1 any time; T9-T11 against WP-L07's reviewed head; the reviewer's conformance passes.
3. WP-L07 merges; T12 moves the `rev` to the merge commit. That tree equals the one T9-T11 tested only when WP-L07's
   head already contained librumble's `main` at its merge (WP-L07 header, "Keeping the base current"); rev. 1's "same
   tree" argument is withdrawn. If the trees differ, T12 reruns the gate and the column-C checks. **This WP never
   merges while its pin points to a commit that exists only on a branch.**
4. Before this WP's pull request merges, its branch takes this repository's `main` by merge if `main` moved, and the
   gate reruns (and the conformance, if the merged-in commits touch a column-C file).
5. near (its coordinator) moves the bot pin to this WP's merge and migrates (§8.3), with WP-N31's connectors if WP-N31 is
   still in flight.
6. rumble (its coordinator) moves its librumble pin to WP-L07's merge (L07 §8.2). rumble does not depend on the bot.

### 8.2 rumble

None: rumble does not depend on librumble-bot.

### 8.3 near (`crates/near-mumble`, `crates/near-mps` tests)

| Change | Sites | Migration |
| --- | --- | --- |
| `ServerTextLimits` → `TextLimits` | `src/convert.rs:22, 147, 154-160`, test `src/convert/tests.rs:619` (`CLIENT_DEFAULT`) | rename the parameter type and `TextLimits::CLIENT_DEFAULT`; the method calls stay. `convert.rs` already imports `near_clients::...::TextLimits`, so the bot's type is imported as `TextLimits as BotTextLimits` (a plain rename conflicts) |
| `LimitExceeded` → `LimitRejection` | `src/convert.rs:306` (unchanged code: `limit.to_string()`), test `src/convert/tests.rs:13, 309` | rename; the `Display` text is the same (M4-2) |
| `DisconnectReason::Protocol` | `src/convert.rs:184`, test `src/convert/tests.rs:130` | `Protocol(error) => Reason::Protocol(error.to_string())`; the test builds `DisconnectReason::Protocol(ProtocolError::TooManyUsers { limit: 1 })` |
| `DisconnectReason::Internal` (new) | `src/convert.rs:188` (`other => Reason::Other(..)`) | compiles unchanged; near may map it to its own reason later |
| `UserField::ALL` | test `src/convert/tests.rs:199` | pass `UserField::ALL.iter().copied()` (`session_changes_of` takes `impl IntoIterator<Item = UserField>`, `src/convert.rs:217`) |
| `Denial` literal | test `src/convert/tests.rs:262-267` | `Denial::new(DenialKind::SuperUser, reason.map(str::to_owned))` |
| `create_channel(.., bool)` | `src/session.rs:243` (only; the conformance and fake tests call near's port, MN-12) | `if temporary { ChannelLifetime::Temporary } else { ChannelLifetime::Permanent }` |
| `Transport` literal | tests `src/convert/tests.rs:401`, `src/pump/tests.rs:36`, `tests/stack.rs:77`, `tests/support/rig.rs:89` (the two `Transport` literals of `tests/stack.rs:77` and `tests/support/rig.rs:89` are counted in the test target's 9 errors below) | `Transport::new(Box::new(stream))` (+ `with_udp_peer` where set) |
| Connect errors | none in `src/` | — |
| Error count of the unmigrated check (near `f92d1d9`, `cargo check -p near-mumble --all-targets`) | 3 in the lib target (`src/convert.rs:22`, `src/session.rs:243`, `src/convert.rs:184`) and 9 in the test targets (`src/convert/tests.rs:13, 130, 199, 263, 401`, `src/pump/tests.rs:36`, `tests/stack.rs:77`, `tests/support/rig.rs:89` and the `LimitExceeded`/`ServerTextLimits` sites that follow the first errors) | every one is covered by a row above; with the rows applied the check is clean |
| Behaviour | §4, last paragraph | the handshake caps come from `ResourceLimits` near already sets (or the defaults); a limit refusal follows `on_reject`; plugin-facing texts are unaffected (denial texts are WP-B05's) |
| **WP-N31: test connectors that report** (MJ-1) | planned: `tests/stack.rs` connectors implementing `connect_checked` (`N31/plan:1333-1337`), the reporting connectors of `N31/plan:765-767` | implement `connect` only and return `Transport::new(stream).with_certificate(ServerCertificate::new(pin, basis))`; a refusal stays `Err(ConnectError::UntrustedCertificate { .. })` |
| **WP-N31: `ConnectorFactory` rustdoc** | planned rule "a factory that wraps a connector forwards `Connector::connect_checked`" (`N31/plan:763-765`) | dropped: a wrapper that forwards `connect` forwards the report by construction (F5) |
| **WP-N31: `tests/tls_trust.rs` acceptance case** | "fails if the factory's connector stops forwarding `connect_checked`" (`N31/plan:770, 1343-1344`) | the mutant cannot be written any more; the case keeps its assertion (the outcome is `Accepted(Pinned)`) and its fail-before becomes "a factory that drops the certificate of the `Transport`" (for example `Transport::new(inner.stream)`), the counterpart of this WP's F5-1 |
| **WP-N31: N31-7 row** | `N31/plan:1434`, *open (bot wave 2)* | becomes real under D-1 (A): near's test connectors follow F5, as the row already anticipates |

rev. 1 said WP-N31's code "migrates only through the rows above"; that was false (MJ-1): WP-N31 is built on
`connect_checked` and `CheckedTransport`, which F5 removes. The rows above are its migration, and §6.2 compiles it.

---

## 9. Release and version

- This repository has no release tag either. The worktree is a shallow clone, so `next_version.py` refuses (it needs
  `git fetch --unshallow --tags`); the tagging step computes the version with full history. Without a tag the major
  does not move with this WP's `!` commits.
- Recommendation, like WP-L07 D-10 (rev. 2): the owner tags the **head of `main` at the time of tagging** (today the
  WP-B05 merge `9591402`) with the version computed there, then tags this WP's merge, which computes to the next major;
  its minor is then 1 (this WP contains plain `feat` commits: T5 second) and its patch the count of other commits. The
  numbers are computed at tagging time. Tags are made by the owner, never pushed by an agent. The workspace version
  stays `0.0.0` in `Cargo.toml` (this repository's rule).

---

## 10. Interactions

- **A1.** The bot's `state/apply.rs` is the bot's half of A1. This WP does not touch the reducer except the cap mapping;
  `TextLimits` and `LimitRejection` are bot types A1 would not change.
- **WP-L07.** Every librumble change the bot sees is in §3.7; WP-L07 §8.1 lists the same sites from the library side.
  A WP-L07 option the owner declines changes rows of §3.7 (for example D-8 of WP-L07: without `#[non_exhaustive]`
  `HandshakeOutcome`, the 9 test literals stay; D-7 (C) of WP-L07: no `MissingSession`).
- **WP-N31 (near).** Built on `connect_checked`/`CheckedTransport` (§2.2); F5 changes its connectors, its factory
  rustdoc and one test case (§8.3); §6.2 compiles its head against this WP if it has not merged.
- **F-B05-3** (librumble verifier helpers) stays `upstream`: WP-L07 leaves it out (L07 §10.2).

---

## 11. Register rows (T13)

Closed: F-R1-M4, F-R1-B4, F-R1-B6, F-R1-B7, F-R1-B8, F-B05-5, F-B05-8 (if the five repetitions pass), F-R1-W1. New if
declined: D-7 (B) "the shutdown race has no test" as `accepted`; D-2 (B) "`FrameLimit` stays a re-export" as
`accepted`; D-11 (B) "a limit refusal is retried with the normal backoff" as `accepted`. New in any case, if the
reviewer cannot link channels in the conformance container: "the handshake caps are not checked against Murmur with
linked channels" (`open`).

---

## 12. Decisions for the owner

Rev. 2 changes the recommendation of D-5 (now (B)), D-9 (now (B)), the content of D-3 (no payload), D-7 (deterministic
test), D-8 (distinct ids, estimated bytes) and D-10 (tag target), and adds D-11. Every recommendation was re-read
against the review's positions.

### D-1 — One breaking release of the bot, scope as in §1
- (A) **Recommended:** everything in §1, with the pin move in the same release. near migrates once, and WP-N31 can write
  its connectors against the folded `Transport` from the start.
- (B) The bot-only items now (lane 1) as one release, the pin move as a second: near migrates twice.

### D-2 — `FrameLimit` in `ResourceLimits`
- (A) **Recommended:** a `u32` byte count validated by the bot, with the bounds derived from librumble's constants, so no
  librumble type is left in the API.
- (B) Keep the librumble re-export, declared as intended API (near does not use it).

### D-3 — A librumble limit the bot does not know
- (A) **Recommended:** `LimitRejection::Unknown` **without payload**, the library's text logged at `debug`; the enum stays
  `Copy` (unreachable at WP-L07).
- (A') `Unknown(String)` with the library's text: drops `Copy` now, in the breaking window.
- (B) Map to the closest variant (misreports).

### D-4 — Positional `bool` parameters (review B8)
- (A) **Recommended:** `ChannelLifetime` for `create_channel` only; the `set_*` setters keep `bool` (named by the method,
  std precedent).
- (B) Enums for every setter (`Mute::{On, Off}` …): more churn in near for little clarity.
- (C) Nothing; document the argument.

### D-5 — Bot defects in `DisconnectReason` and `ConnectError`
- (A) A `ProtocolError::TaskFailed` variant (rev. 1): the server reads as at fault for a bot defect.
- (B) **Recommended (rev. 2):** `DisconnectReason::Internal` and `ConnectError::Internal`. Only a server defect reads as
  "protocol" in near; near's wildcard arm absorbs the new variant without a code change.

### D-6 — F-B05-8
- (A) **Recommended:** normalise the order in the transcript comparison.
- (B) Stop recording the scenario.

### D-7 — `tokio` `rt-multi-thread` as a dev-dependency feature (a dependency decision)
- (A) **Recommended:** enable it in `[dev-dependencies]` only, for the deterministic race test of §3.6 (no new package,
  MIT, musl unaffected; the library's normal build is unchanged under resolver 3). The test kills its mutant on every
  run by construction.
- (B) No: the race stays reviewed by reading (register row, `accepted`).

### D-8 — The byte bound of the handshake state
- (A) **Recommended:** `ResourceLimits::inbound_bytes` (default 16 MiB), the bound the bot already applies to queued
  messages, passed as librumble's `max_state_bytes`. librumble counts it as an estimate of the decoded size, not wire
  bytes (WP-L07 §3.4), and its own default is 16 MiB as well, so the two agree. The rustdoc of `inbound_bytes` says it
  also bounds the state before the sync.
- (B) librumble's default without passing a value (the same 16 MiB today, but no longer tied to the bot's setting).
- (C) A new `ResourceLimits::handshake_bytes` field (only if near wants to tune the two apart; nothing says it does).

### D-9 — The credentials test after `CredentialsGuard` goes
- (A) A `needs_drop` and redaction test (rev. 1): it cannot fail (MN-7).
- (B) **Recommended (rev. 2):** no test in the bot; the wiping is librumble's, asserted at compile time there (WP-L07
  L3-2).

### D-10 — Version tag
- (A) **Recommended:** tag the head of `main` at tagging time (the WP-B05 merge `9591402` if nothing lands first), then
  this WP's merge (the next major), with the versions computed then, as WP-L07 D-10.
- (B) No tag.

### D-11 — Retry after a limit refusal (new in rev. 2, MN-15)
- (A) **Recommended:** `TooManyUsers`, `TooManyChannels`, `TooMuchState` follow `ReconnectPolicy::on_reject` (default
  `SlowRetry`: the maximum delay), like a configuration reject: a deterministic refusal does not spend the connection
  budget at the normal backoff.
- (B) Unchanged: the normal backoff (register row).

---

## 13. Response to review (Risposte alla revisione, rev. 2)

The review is `docs/plans/WP-B06-review-fixes-wave-2.review.md` (`11f0199`). Every finding is adopted.

| Finding | Answer | Where |
| --- | --- | --- |
| MJ-1 WP-N31 left out of the near migration | **Adopted.** WP-N31's plan was read on its branch (`4c8207b`, read only): §2.2 lists what it builds on; §8.3 has rows for its reporting connectors, the `ConnectorFactory` rustdoc, the `tls_trust.rs` case (its fail-before restated) and N31-7; §6.2 runs the near check on WP-N31's head too if it has not merged; §10 corrected. near's coordinator was told by this WP's coordinator | §2.2, §3.4, §6.2, §8.3, §10 |
| MJ-2 the second `ChannelState` per linked channel | **Adopted, in librumble.** WP-L07 rev. 2 counts distinct ids (its R7-17 answer), so the bot passes its caps unchanged, without doubling (doubling would push a Murmur detail into every consumer and is only a guess). Users: the same distinct-session rule; a sessionless `UserState` counts in librumble and is ignored by the cache, a difference only a non-conforming server can reach (§3.7). Tests P-4 and, against Murmur, the new conformance step | §1, §3.7, §6 P-4, §6.2 |
| MJ-3 P-2 cannot fail before the change | **Adopted**, first option: the server never sends `ServerSync`; old pin → `Timeout`, new → immediate `Handshake(TooManyUsers)`. Byte bound tested by P-3 | §6 P-2, P-3 |
| MJ-4 the R1 race test is probabilistic | **Adopted** as designed by the review: a blocked poll, `Stopped` awaited with a bound, three workers, one iteration | §3.6, R1-1, D-7 |
| MN-1 `Copy` versus `Unknown(String)` | **Adopted:** `Unknown` without payload, text logged at `debug` | §3.1, D-3 |
| MN-2 `TaskFailed` blames the server | **Adopted:** `DisconnectReason::Internal`, `ConnectError::Internal` (D-5 (B)) | §3.2, D-5 |
| MN-3 writer-side `PayloadTooLarge` | **Adopted:** writer errors map to `Internal`, with the unreachability comment | §3.2 table |
| MN-4 two sites missing | **Adopted:** `src/connect.rs:474` and `:646` in the table; B4-4 covers the second | §3.2, B4-4 |
| MN-5 `Decode` loses the detail | **Adopted:** the source's text is in `Display` | §3.2, B4-1 |
| MN-6 `CredentialsGuard` cannot survive T9 | **Adopted:** removed in T9, with an explicit `drop(credentials)` after `establish` | §3.7, §7 |
| MN-7 W1-1 cannot fail | **Adopted:** D-9 (B), no bot test; the compile-time alternative is not available because librumble's `Credentials` is not `ZeroizeOnDrop` as a whole (plain username) | §6, D-9 |
| MN-8 disjointness claim false; T8 after T6 | **Adopted** | §7 |
| MN-9 commit types | **Adopted:** T6 is `feat(connect)!`; T9's body lists only what T9 adds | §7, §3.7 |
| MN-10 the single pin commit deviates from `CLAUDE.md` | **Adopted:** the deviation and its reason are written in §3.7 and in the commit body | §3.7 |
| MN-11 T9 against a moving WP-L07 head | **Adopted:** T9 waits for WP-L07's code review; T12 reruns the gate and the column-C checks if the tree differs; no merge on a branch-only pin | §7, §8.1 |
| MN-12 near sites | **Adopted:** only `src/session.rs:243` calls the bot's `create_channel`; `convert/tests.rs:619` added | §2.2, §8.3 |
| MN-13 derive the frame bounds | **Adopted** | §3.1, M4-4 |
| MN-14 conformance does not exercise HL | **Adopted:** `conformance_setup` links two channels, a conformance test connects at the exact count and one below; fallback stated | §6.2, T11 |
| MN-15 a deterministic limit refusal retried forever | **Adopted** as an owner decision (D-11 (A), recommended): the `on_reject` policy | §3.9, RL-1, D-11 |

**Positions on the decisions.** The review's positions are taken over: D-2 with derived bounds, D-3 without payload,
D-5 (B), D-7 with the deterministic test, D-8 with the corrected counting, D-9 (B), D-10.
