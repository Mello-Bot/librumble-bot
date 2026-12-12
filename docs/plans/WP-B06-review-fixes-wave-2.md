# WP-B06 — librumble-bot: review fixes, wave 2 (one breaking release, with the move to librumble WP-L07)

**Status:** Draft, rev. 1 (2026-12-12), for the adversarial review and then the owner. Nothing here is decided until
the owner answers §12 and an amendment of ADR-0014 records it (T0), as WP-B05 did.
**Target repository:** `librumble-bot`, worktree `/home/user/librumble-bot-wp-b06`, branch
`claude/vibrant-planck-m2scxi-wp-b06`, base `origin/main` at `9591402` (WP-B05 merged; librumble pinned at `27e057e`,
WP-L06). Crates: `mumble-bot` (library), `mumble-bot-fake` (test infrastructure, `publish = false`).
**Upstream package:** librumble WP-L07 (`librumble/porting/plans/WP-L07-review-fixes-wave-2.md`, commit `af4d23d` on
branch `claude/vibrant-planck-m2scxi-wp-l07`), the library's breaking release. **Order (owner's split):** WP-L07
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
| `near/…` | near `origin/main` `1e50bf7`, `crates/near-mumble/` unless another crate is named (near pins the bot at `4175b21`; WP-N31, in flight on near's branch `claude/tender-turing-yan0p4`, moves it to WP-B05) |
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
| B4 | review B4, F-R1-B4 | `ProtocolError` (typed, `#[non_exhaustive]`); `DisconnectReason::Protocol(ProtocolError)`, `ConnectError::Handshake(ProtocolError)`, `ConnectError::Io` | breaking |
| B6 | review B6, F-R1-B6 | `UserField::ALL`, `ChannelField::ALL` become `&'static [Self]` | breaking |
| B7 | review B7, F-R1-B7 | `Denial` `#[non_exhaustive]` with `Denial::new`; `Outcome`, `TextOutcome` documented as closed | breaking |
| B8 | review B8, F-R1-B8 | `create_channel(parent, name, ChannelLifetime)`; the `set_*(bool)` setters stay (D-4) | breaking |
| F5 | F-B05-5 | `CheckedTransport` folded into `Transport` (`#[non_exhaustive]`, builder); `Connector::connect_checked` removed | breaking |
| P | WP-L07 | Pin move to WP-L07 and the adaptation (§3.7) | breaking (through the bot's API only where listed) |
| W1 | F-R1-W1 | `CredentialsGuard` removed: librumble's `Credentials` wipes itself | refactor |
| HL | WP-L07 L6 | The bot passes `HandshakeLimits` from `ResourceLimits`, so its user and channel caps apply during the handshake | fix |
| F8 | F-B05-8 | `temporary_channel_create_moves_the_creator_in` accepts the `ChannelRemove` on either side of the last barrier | test |
| R1 | WP-B05 review B1 | A multi-thread test of the shutdown-during-attempt race, if D-7 allows `rt-multi-thread` in dev-dependencies | test |

### Non-goals

- No change of behaviour visible to near beyond §8.3 (texts, types, the handshake caps).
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
| `ServerTextLimits` | `src/convert.rs:22, 147, 154-160` (`allow_html()`, `message_length()`, `image_message_length()`) |
| `LimitExceeded` | `src/convert.rs:306` (`CommandError::Rejected(limit) => …limit.to_string()`); test `src/convert/tests.rs:13, 309, 322-323` |
| `DisconnectReason::Protocol(String)` | `src/convert.rs:184` (`text.clone()`); test `src/convert/tests.rs:130` |
| `UserField::ALL` | test `src/convert/tests.rs:199` |
| `Denial { .. }` literal | test `src/convert/tests.rs:262-267` |
| `create_channel(.., temporary)` | `src/session.rs:243`; test `tests/conformance.rs:530` |
| `set_mute`/`set_deaf`/`set_self_*` | `src/convert/tests.rs:657-715` and near-mps through near's own port (`near-mps/src/server/users.rs:392, 407`) |
| `Transport { .. }` literal | tests `src/convert/tests.rs:401`, `src/pump/tests.rs:36`, `tests/stack.rs:77`, `tests/support/rig.rs:89` |
| `Outcome`, `TextOutcome` exhaustive matches | `src/convert.rs:274-276, 291-296` |
| `FrameLimit`, `ConnectError` variants | none in `src/` (`ConnectError` only as a type in test connectors) |

WP-N31 (near, accepted, in flight) changes `crates/near-mumble` heavily (trust, pump) on the WP-B05 pin; near's
migration to this WP comes after it, by near's coordinator.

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
}
pub enum CommandError { /* … */ Rejected(LimitRejection), /* … */ }
```

- The same method names as librumble's `ServerTextLimits`, so near's `convert.rs:154-160` changes only the type name.
- Internally the bot keeps librumble's `ServerTextLimits` (the cache applies `ServerConfig` with it, the correlation
  checks texts with it) and converts at the boundary: `ConnectionInfo::text_limits` is filled with
  `TextLimits::from(&ServerTextLimits)` (`pub(crate)` conversion) when the snapshot is built; `LimitRejection` from
  librumble's `LimitExceeded` in `correlate.rs` and `io/inbound.rs`. librumble's enum is `#[non_exhaustive]`, so the
  conversion needs a wildcard arm for a limit the bot does not know yet; mapping it to one of the four known variants
  would misreport it, so **D-3** (A) adds `LimitRejection::Unknown` carrying the library's `Display` text (unreachable
  at WP-L07, which adds no limit variant).
- **`FrameLimit` (D-2).** (A) recommended: `ResourceLimits::frame_limit` becomes `frame_limit_bytes: u32`, validated by
  `BotConfig::validate` (`ConfigError::FrameLimit { bytes }` when outside librumble's accepted range), with consts
  `FRAME_LIMIT_MIN`, `FRAME_LIMIT_MAX` re-stated in the bot. Then no librumble type remains in the API (rustls'
  `RootCertStore` in `ServerTrust::roots` is a deliberate, separate dependency, ADR-0014). (B) keep the re-export and
  declare it part of the API.

### 3.2 B4 — typed protocol errors

```rust
// src/error.rs (re-exported in `error` like the others)
/// Why the server's traffic could not be accepted.
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub enum ProtocolError {
    #[error("the server sent a frame of {length} bytes, above the limit")]
    FrameTooLarge { length: u32 },
    #[error("a message of the server could not be decoded")]
    Decode { #[source] source: Arc<dyn std::error::Error + Send + Sync> },  // librumble's MessageError, opaque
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
    #[error("a connection task of the bot failed")]
    TaskFailed,
}

pub enum DisconnectReason { /* … */ Protocol(ProtocolError), /* … */ }
pub enum ConnectError {
    /* … */
    /// The Mumble handshake failed on the server's traffic.
    #[error("the Mumble handshake failed: {0}")]
    Handshake(ProtocolError),
    /// The transport failed during the Mumble handshake.
    #[error("the connection failed during the Mumble handshake: {0}")]
    Io(Arc<io::Error>),
    /* … */
}
```

- **The source is opaque** (`Arc<dyn Error + Send + Sync>`) so no librumble type enters the API (M4) while `source()`
  still reaches librumble's error for logs. `Clone` holds (`Arc`).
- `StateError` maps to `TooManyUsers`/`TooManyChannels`; librumble's `HandshakeError::LimitExceeded(ChannelStates |
  UserStates | StateBytes)` maps to `TooManyChannels`/`TooManyUsers`/`TooMuchState` (§3.7), `MissingSession` to
  `MissingSession`, `FramingError::Io` to `ConnectError::Io`, `PayloadTooLarge(n)` to `FrameTooLarge`, the rest to
  `Decode`.
- The internal `ReaderEnd::Protocol(String)`/`WriterEnd::Protocol(String)` become `Protocol(ProtocolError)`; the
  `Detached` cases and panicked tasks become `TaskFailed` (they are bot defects, not the server's: D-5 asks whether a
  separate `DisconnectReason::Internal` is wanted instead).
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
any, and near's four test connectors (§8.3).

### 3.5 F8 — the unstable conformance scenario (F-B05-8)

The order is genuinely not fixed: Murmur removes the emptied temporary channel while handling the move, either before or
after it answers the barrier ping. The scenario keeps recording, and the comparison accepts both orders: the recorder
gets a scenario-local normaliser (the module already allows scenario-local replacements, `tests/scenarios/record.rs:6`)
that moves a `ChannelRemove channel=temp` line found just before the last `-- barrier` to just after it, so the stored
transcript stays as it is. Alternatives: stop recording this scenario (loses the check of the order of the other
lines); `settle()` before the barrier (does not help: the removal is caused by the move the barrier closes). D-6.

Proof: the normaliser has a unit test over both orders and a third input (the line elsewhere) that it must not move; the
reviewer's conformance run repeats the scenario five times (it failed 2/5, 1/3, 2/5 before).

### 3.6 R1 — a multi-thread test for the shutdown race (D-7)

The WP-B05 fix (abort and await the connect task before `Stopped`) cannot be observed on a current-thread runtime: an
abort and a poll never overlap there. With `tokio`'s `rt-multi-thread` feature in **dev-dependencies only**
(`tokio = { workspace = true, features = ["test-util", "rt-multi-thread"] }`), a test with
`#[tokio::test(flavor = "multi_thread", worker_threads = 2)]` can run the connect task on another worker while the actor
handles `shutdown`, through a test connector that parks inside `connect` until released, then writes a certificate
outcome; the assertion is that no outcome with a `seq` greater than the last one is written after `status()` reports
`Stopped`, over 200 iterations. Mutant: the shutdown path without the await (the WP-B05 code before `cd1b9bb`'s B1
fix) must fail it at least once in 200 runs; if it does not, the test is not kept (a race test that cannot kill its
mutant proves nothing) and the log says so.

Dependency facts: `rt-multi-thread = ["rt"]` in `tokio` 1.54.1 (no new package; `cargo tree` unchanged), MIT, pure
Rust, musl unaffected. With resolver 3 the dev-dependency feature does not reach the library's normal build. near's
binary already uses the multi-thread runtime, so near is unaffected either way.

### 3.7 P — the move to librumble WP-L07 (adaptation)

| librumble change (L07 §4) | Bot change |
| --- | --- |
| `Credentials` builder, self-wiping | `establish_with` builds `Credentials::new(config.username.clone()).with_password(Zeroizing::new(secret.expose().to_owned()))` and the tokens likewise, per attempt, owned by the future; `CredentialsGuard` and its test helpers go (W1). The `wiped` probe test (`src/connect.rs:1075-1096`) is replaced by a test that the attempt future holds no plain copy (`needs_drop`, redaction) or dropped with a sentence in the log |
| `HandshakeError` typed, `#[non_exhaustive]` | `ConnectError::from_establish` (`src/connect.rs:419-430`): `Rejected(reject)` → `ConnectError::Rejected { kind: RejectKind::from(reject.kind), reason }` (the bot keeps its own `RejectKind`, M4; its `from_raw` becomes a `From<mumble_client::handshake::RejectKind>`); `LimitExceeded`, `MissingSession`, `Message` → `Handshake(ProtocolError)` or `Io`; wildcard → `Handshake(ProtocolError::Decode{..})` |
| `HandshakeLimits` | `ConnectionOptions::with_handshake_limits(HandshakeLimits::default().with_max_user_states(limits.max_users).with_max_channel_states(limits.max_channels).with_max_state_bytes(limits.inbound_bytes))` (HL; D-8 on the byte value) |
| `SecretCryptSetup` | `VoiceCommand::CryptSetup(Box<SecretCryptSetup>)`, `VoiceStart::crypt_setup: Option<&SecretCryptSetup>`, `build_session`, `VoiceTask::crypt_setup`; the manual `zeroize()` calls (`src/actor/mod.rs:521-523`, `src/actor/live.rs:434`, `src/voice/task.rs:426-450`, `src/voice/mod.rs:356-357`) are removed in a separate `refactor` commit after the move; outgoing `SendCryptSetup` stays prost |
| `DecryptError::TooLong` | `src/voice/task.rs:555-574` uses `ResyncRule::observe(&result, now)` in the same commit as the pin move (never an intermediate commit that counts `TooLong` as good) |
| `SendError`, `MessageError` non-exhaustive | wildcards in `src/io/writer.rs:117-120, 179-182` (treated as `Failed`) |
| `Channels`, `set_vbr(Vbr::Off)` | `src/voice/mod.rs:295-303`: `Channels::from(AudioChannels)` (`pub(crate)`), `set_vbr(Vbr::Off)`; tests `src/voice/task.rs:974`, `tests/voice.rs:81` |
| `on_udp_ping_sent()` | `src/voice/task.rs:482` |
| `HandshakeOutcome` non-exhaustive | 9 test literals (`src/command.rs:1280, 1447`, `src/actor/commands.rs:564, 839`, `src/actor/mod.rs:573`, `src/state/apply.rs:798, 1756, 1798`, `src/correlate.rs:412`) |
| Removed `ping::send_ping`, `perform_handshake`, `UdpFallbackPolicy`, features | no use in this repository |
| Kept exact-read functions | the fake (`fake/conn.rs`, `wire.rs`, `selftest*.rs`) and `tests/scenarios/mod.rs` unchanged; where the fake reads a client-sent `CryptSetup` it uses the accessors |

The pin move and the adaptation are **one commit** (`build(deps)!: move librumble to <rev> (WP-L07)`): no intermediate
commit compiles otherwise. It is the largest commit of the WP; the gate and the whole suites run before it (L6).

### 3.8 Ownership, concurrency, cancellation

No new task, channel or lock. `Credentials` now lives inside the connect future as a librumble value that wipes itself
when the future completes or is dropped (abort included), as `CredentialsGuard` did. `ProtocolError` is `Clone +
Send + Sync` (`Arc` source). The R1 test runs on its own multi-thread runtime; the crate's other tests stay
current-thread.

---

## 4. Public API: before → after (for near)

| Before | After |
| --- | --- |
| `mumble_bot::state::{LimitExceeded, ServerTextLimits}` (librumble re-exports) | `mumble_bot::state::TextLimits`, `mumble_bot::command::LimitRejection` |
| `ConnectionInfo::text_limits: ServerTextLimits` | `text_limits: TextLimits` (same methods) |
| `CommandError::Rejected(LimitExceeded)` | `CommandError::Rejected(LimitRejection)` (same `Display` wording, checked by a test) |
| `mumble_bot::config::FrameLimit`, `ResourceLimits::frame_limit` | D-2 (A): `ResourceLimits::frame_limit_bytes: u32`, `FRAME_LIMIT_MIN/MAX` |
| `DisconnectReason::Protocol(String)` | `DisconnectReason::Protocol(ProtocolError)` |
| `ConnectError::Handshake(String)` | `ConnectError::Handshake(ProtocolError)`; new `ConnectError::Io` |
| `UserField::ALL: [Self; 13]`, `ChannelField::ALL: [Self; 9]` | `&'static [Self]` |
| `Denial { kind, reason }` literal | `Denial::new(kind, reason)` (`#[non_exhaustive]`) |
| `create_channel(parent, name, bool)` | `create_channel(parent, name, ChannelLifetime)` |
| `Transport { stream, udp_peer }`, `CheckedTransport`, `Connector::connect_checked` | `Transport::new(stream).with_udp_peer(..).with_certificate(..)` (`#[non_exhaustive]`); `connect` only |

Behaviour visible to near: a server that sends more users or channels than the caps before its sync is refused during
the handshake (`ConnectError::Handshake(TooManyUsers)`), not after; `Display` texts of protocol failures change wording
(they were librumble's `Display` strings); oversize UDP datagrams are dropped before decryption.

---

## 5. Cryptographic primitives (RFC 7696)

None added or changed. The bot's pins and trust configuration (ADR-0014 as amended by WP-B05) are untouched; OCB2 key
material now arrives in librumble's self-wiping `SecretCryptSetup`, so the bot's own wiping code shrinks. `zeroize`
stays a direct dependency (the bot's `Secret`).

---

## 6. Tests

Mutants on a scratch copy with its own `CARGO_TARGET_DIR`, deleted afterwards (LESSONS L9, L10, L16, L18); fail-before
for every fix, in the commit body.

| Row | Task | Test | Fail-before / mutant |
| --- | --- | --- | --- |
| M4-1 | T4 | `text_limits_mirror_the_library` (conversion over default, a partial `ServerConfig`, zeros as unlimited) | mutant: `allow_html` constant |
| M4-2 | T4 | `limit_rejection_display_matches_the_library_text` (near forwards the text) | mutant: a variant's wording |
| M4-3 | T4 | a doc test that uses only `mumble_bot` paths for limits (compiles without naming `mumble_client`) | — |
| M4-4 | T4 | `frame_limit_bytes_outside_the_range_is_a_config_error` (D-2 (A)) | mutant: no validation |
| B4-1 | T5 | `a_bad_frame_after_sync_disconnects_with_decode` (fake sends an undecodable `UserState`): `DisconnectReason::Protocol(ProtocolError::Decode { .. })` with a `source()` | fail-before: `Protocol(String)` (adapted assertion in the scratch copy) |
| B4-2 | T5 | `too_many_users_is_typed` (state cap) | mutant: maps to `Decode` |
| B4-3 | T5 | `a_panicked_task_is_task_failed` | mutant: maps to `Decode` |
| B6-1 | T1 | `all_lists_every_variant_once` (length and uniqueness against a `match` that names each variant) | mutant: a variant left out |
| B7-1 | T2 | `denial_new_round_trips` | — |
| B8-1 | T3 | existing channel tests with `ChannelLifetime::Temporary`/`Permanent` | mutant: lifetime inverted (killed by the temporary scenarios in `tests/channel_commands.rs`) |
| F5-1 | T6 | `a_wrapping_connector_forwards_the_certificate` (wraps `TcpTlsConnector`, forwards `connect` only) | fail-before: with `connect_checked`, the wrapper loses the report (this is the trap the old rustdoc warns about) |
| F8-1 | T7 | `the_normaliser_accepts_both_orders_and_moves_nothing_else` | mutant: normaliser moves any `ChannelRemove` |
| R1-1 | T8 | `no_certificate_outcome_after_stopped` (multi-thread, 200 iterations) | mutant: no await on shutdown; the test is kept only if it kills it |
| P-1 | T9 | `oversize_datagrams_are_dropped_without_counting` (voice task, UDP fake): a 1029-byte datagram leaves the resync clock and `good` unchanged | fail-before: with the old wildcard and WP-L07, `TooLong` counts as decrypted |
| P-2 | T9 | `the_handshake_refuses_more_users_than_the_cap` (fake with `max_users + 1` `UserState`s before `ServerSync`): `ConnectError::Handshake(TooManyUsers)` | fail-before: on the old pin the outcome is accepted and the cap fires after |
| P-3 | T9 | `a_reject_keeps_its_kind_and_reason` (existing `src/connect.rs:780-790` adapted) | — |
| W1-1 | T10 | `the_attempt_holds_no_plain_secret` (`needs_drop` and redacted `Debug` of the future's credentials) or none (D-9) | — |
| ALL | every task | gate §6.1 | — |

### 6.1 Gate (every task)

One command joined with `&&` (LESSONS L12), `CARGO_BUILD_JOBS=2`: `cargo fmt --check` && `cargo clippy -p mumble-bot
--all-targets -- -D warnings` && `cargo clippy -p mumble-bot-fake --all-targets -- -D warnings` && `timeout 1800 cargo
test -p mumble-bot` (all test binaries and the README doc tests; LESSONS L6, L14) && `timeout 600 cargo test -p
mumble-bot-fake` && `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps` && for T9 (lock change) `cargo deny check` (not
installed on this machine during WP-B05: if still absent, the reviewer runs it).

### 6.2 Verification at the end

- **Murmur conformance** (reviewer): required, because the pin move touches the connection (handshake limits, session
  check, credentials), voice (key container, datagram limit) and the keep-alive path is rebuilt on the same connection
  (`CLAUDE.md`, "Conformance tests against Murmur"). The suite with `--test-threads=1 --skip
  reconnect_storm_without_a_budget_is_banned`, then the ban control alone; `temporary_channel_create_moves_the_creator_in`
  five times (F8).
- **near consumer check** (LESSONS L15), before the merge: a scratch worktree of near at its current `main` (or at
  WP-N31's merge if it has landed), the bot pin patched to this WP's head, the migration of §8.3 applied in the scratch,
  then `scripts/check.sh near-mumble near-mps` && `scripts/full-test.sh --no-db near-mumble near-mps near-clients` (each
  under its timeout). Nothing committed in near; the scratch diff goes into the work log for near's coordinator. Scratch
  target deleted, `df -h /` reported (LESSONS L16).

---

## 7. Tasks

One implementer, one worktree, in order; Conventional Commits; explicit paths; push after every commit (LESSONS L8).
**Lane 1** (T1-T8) needs only the current pin and can run while WP-L07 is implemented; **lane 2** (T9-T12) needs WP-L07's
head commit on its branch. Column C: connection, voice or keep-alive (conformance needed, §6.2).

| # | Task | Files | Tests | Commit | C | Depends |
| --- | --- | --- | --- | --- | --- | --- |
| T0 | ADR-0014 amendment with the owner's answers; plan "Accepted" | `docs/decisions/ADR-0014-librumble-bot.md`, this plan | — | `docs(decisions): record the WP-B06 decisions in ADR-0014` | | owner |
| T1 | B6 `ALL` slices | `src/event.rs` | B6-1 | `refactor(event)!: expose the field lists as slices` | | T0 |
| T2 | B7 `Denial` non-exhaustive, `Denial::new`; closed-enum rustdoc | `src/command.rs` | B7-1 | `feat(command)!: make Denial non-exhaustive with a constructor` | | T0 |
| T3 | B8 `ChannelLifetime` | `src/bot.rs`, `src/command.rs`, tests, README if it shows `create_channel` | B8-1 | `feat(bot)!: name the lifetime of a created channel` | | T0 |
| T4 | M4 `TextLimits`, `LimitRejection`, re-exports removed, `FrameLimit` (D-2) | `src/state/mod.rs`, `src/state/apply.rs`, `src/command.rs`, `src/correlate.rs`, `src/io/inbound.rs`, `src/config.rs`, `src/redact.rs`, tests | M4-1..4 | `feat!: keep librumble's limit types out of the public API` | | T0 |
| T5 | B4 `ProtocolError`, `DisconnectReason::Protocol`, `ConnectError::{Handshake, Io}` | `src/error.rs`, `src/event.rs`, `src/connect.rs`, `src/actor/{mod,live}.rs`, `src/io/{reader,writer}.rs`, tests | B4-1..3 | `feat!: type the protocol failures instead of describing them in strings` | yes | T4 |
| T6 | F5 `Transport` with the certificate; `CheckedTransport`, `connect_checked` removed | `src/connect.rs`, `src/trust.rs` (if it names it), `examples/conformance_setup.rs`, `tests/scenarios/record.rs`, `tests/server_trust.rs`, other test connectors, fake | F5-1 | `refactor(connect)!: carry the certificate report in Transport` | yes | T5 |
| T7 | F8 normaliser | `tests/scenarios/record.rs`, `tests/scenarios/channel.rs` | F8-1 | `test(conformance): accept either order of a temporary channel's removal and the barrier` | | T0 |
| T8 | R1 (only under D-7 (A)): dev-dependency feature, the race test | `crates/mumble-bot/Cargo.toml`, `Cargo.lock` (no package change expected), `tests/shutdown_race.rs` (own binary) | R1-1 | `build(deps): enable tokio's multi-thread runtime for tests`; `test(actor): no certificate outcome after Stopped` | yes | T0 |
| T9 | P: pin to WP-L07's head; the whole adaptation of §3.7 except the wipes clean-up | `Cargo.toml`, `Cargo.lock`, `src/**`, `tests/**`, `examples/**`, fake | P-1..3 | `build(deps)!: move librumble to <rev> (WP-L07)` | yes | T1-T7, WP-L07 head |
| T10 | W1 `CredentialsGuard` removed; manual `CryptSetup` wipes removed | `src/connect.rs`, `src/actor/{mod,live}.rs`, `src/voice/{mod,task}.rs` | W1-1 | `refactor: rely on librumble's self-wiping credentials and key material` | yes | T9 |
| T11 | Verification §6.2 (reviewer's conformance; near scratch check) | `docs/WP-B06.md` | §6.2 | — | | T10 |
| T12 | After WP-L07 merges: pin `rev` to its merge commit (same tree) | `Cargo.toml`, `Cargo.lock` | gate | `build(deps): pin librumble to the WP-L07 merge` | | T11, WP-L07 merged |
| T13 | Work log `docs/WP-B06.md`, register rows, README and `src/lib.rs` docs (review B11 if still stale) | docs | — | `docs: record WP-B06` | | T12 |

T1-T4 and T7 touch disjoint files and could be split between two implementers; the plan recommends one (both compile
slots are shared with WP-L07). T8 is dropped if D-7 is (B).

**Commit types (LESSONS L5):** `feat!` where new public API comes with the break (T2, T3, T4, T5), `refactor!` where
only the shape changes (T1, T6), `build(deps)!` for T9 (it breaks the bot's API through `ConnectError::Io` and the
error mappings: the commit body lists the breaking items), `test` for T7, T8 second, `build(deps)` for T8 first.

---

## 8. Consumer impact and migration

### 8.1 Order

1. WP-L07 implemented; its head commit is on `claude/vibrant-planck-m2scxi-wp-l07`.
2. This WP: lane 1 any time; T9-T11 against WP-L07's head; the reviewer's conformance passes.
3. WP-L07 merges; T12 moves the `rev` to the merge commit (same tree; the gate reruns); this WP merges.
4. near (its coordinator) moves the bot pin to this WP's merge and migrates (§8.3), after WP-N31 if WP-N31 is still in
   flight (WP-N31 depends on WP-B05 only; this WP keeps WP-B05's trust API).
5. rumble (its coordinator) moves its librumble pin to WP-L07's merge (L07 §8.2). rumble does not depend on the bot.

### 8.2 rumble

None: rumble does not depend on librumble-bot.

### 8.3 near (`crates/near-mumble`, `crates/near-mps` tests)

| Change | Sites | Migration |
| --- | --- | --- |
| `ServerTextLimits` → `TextLimits` | `src/convert.rs:22, 147, 154-160` | rename the import and the parameter type; the method calls stay |
| `LimitExceeded` → `LimitRejection` | `src/convert.rs:306` (unchanged code: `limit.to_string()`), test `src/convert/tests.rs:13, 309` | rename; the `Display` text is the same (M4-2) |
| `DisconnectReason::Protocol` | `src/convert.rs:184`, test `src/convert/tests.rs:130` | `Protocol(error) => Reason::Protocol(error.to_string())`; the test builds `DisconnectReason::Protocol(ProtocolError::TooManyUsers { limit: 1 })` |
| `UserField::ALL` | test `src/convert/tests.rs:199` | pass `UserField::ALL.iter().copied()` (or adapt `session_changes_of`'s parameter) |
| `Denial` literal | test `src/convert/tests.rs:262-267` | `Denial::new(DenialKind::SuperUser, reason.map(str::to_owned))` |
| `create_channel(.., bool)` | `src/session.rs:243`, `tests/conformance.rs:530` | `if temporary { ChannelLifetime::Temporary } else { ChannelLifetime::Permanent }` (near's port keeps its `bool`) |
| `Transport` literal | tests `src/convert/tests.rs:401`, `src/pump/tests.rs:36`, `tests/stack.rs:77`, `tests/support/rig.rs:89` | `Transport::new(Box::new(stream))` (+ `with_udp_peer` where set) |
| Connect errors | none in `src/` | — |
| Behaviour | §4, last paragraph | the handshake caps come from `ResourceLimits` near already sets (or the defaults); plugin-facing texts are unaffected (denial texts are WP-B05's) |

WP-N31 adds code on WP-B05's API (`watch_certificate`, `ServerTrust`, `CertificateOutcome`); this WP does not change
those types, so WP-N31's code migrates only through the rows above.

---

## 9. Release and version

- This repository has no release tag either. The worktree is a shallow clone, so `next_version.py` refuses (it needs
  `git fetch --unshallow --tags`); T13 computes the version with full history. Without a tag the major does not move with
  this WP's `!` commits.
- Recommendation, like WP-L07 D-10: the owner tags wave 1 (the WP-B05 merge `9591402`) with the version computed there,
  then tags this WP's merge, which then computes to the next major. The workspace version stays `0.0.0` in
  `Cargo.toml` (this repository's rule).

---

## 10. Interactions

- **A1.** The bot's `state/apply.rs` is the bot's half of A1. This WP does not touch the reducer except the cap mapping;
  `TextLimits` and `LimitRejection` are bot types A1 would not change.
- **WP-L07.** Every librumble change the bot sees is in §3.7; WP-L07 §8.1 lists the same sites from the library side.
  A WP-L07 option the owner declines changes rows of §3.7 (for example D-8 of WP-L07: without `#[non_exhaustive]`
  `HandshakeOutcome`, the 9 test literals stay).
- **WP-N31 (near).** Independent of this WP's API; ordering in §8.1.
- **F-B05-3** (librumble verifier helpers) stays `upstream`: WP-L07 leaves it out (L07 §10.2).

---

## 11. Register rows (T13)

Closed: F-R1-M4, F-R1-B4, F-R1-B6, F-R1-B7, F-R1-B8, F-B05-5, F-B05-8 (if the five repetitions pass), F-R1-W1. New if
declined: D-7 (B) "the shutdown race has no test" as `accepted`; D-2 (B) "`FrameLimit` stays a re-export" as
`accepted`.

---

## 12. Decisions for the owner

### D-1 — One breaking release of the bot, scope as in §1
- (A) **Recommended:** everything in §1, with the pin move in the same release.
- (B) The bot-only items now (lane 1) as one release, the pin move as a second: near migrates twice.

### D-2 — `FrameLimit` in `ResourceLimits`
- (A) **Recommended:** a `u32` byte count validated by the bot, so no librumble type is left in the API.
- (B) Keep the librumble re-export, declared as intended API (near does not use it).

### D-3 — A librumble limit the bot does not know
- (A) **Recommended:** `LimitRejection::Unknown` carrying the library's text (unreachable at WP-L07; keeps the bot's
  enum independent).
- (B) Panic-free mapping to the closest variant (misreports).

### D-4 — Positional `bool` parameters (review B8)
- (A) **Recommended:** `ChannelLifetime` for `create_channel` only; the `set_*` setters keep `bool` (named by the method,
  std precedent).
- (B) Enums for every setter (`Mute::{On, Off}` …): more churn in near for little clarity.
- (C) Nothing; document the argument.

### D-5 — Bot defects in `DisconnectReason`
- (A) **Recommended:** `ProtocolError::TaskFailed` (one place for "the connection ended abnormally").
- (B) A separate `DisconnectReason::Internal` (clearer that the server is not at fault; one more variant near maps).

### D-6 — F-B05-8
- (A) **Recommended:** normalise the order in the transcript comparison.
- (B) Stop recording the scenario.

### D-7 — `tokio` `rt-multi-thread` as a dev-dependency feature (a dependency decision)
- (A) **Recommended:** enable it in `[dev-dependencies]` only, for the race test (no new package, MIT, musl
  unaffected; the library's normal build is unchanged under resolver 3); the test is kept only if it kills its mutant.
- (B) No: the race stays reviewed by reading (register row, `accepted`).

### D-8 — The byte bound of the handshake state
- (A) **Recommended:** `ResourceLimits::inbound_bytes` (default 16 MiB), the bound the bot already applies to queued
  messages.
- (B) librumble's default (32 MiB, WP-L07 D-4).
- (C) A new `ResourceLimits::handshake_bytes` field.

### D-9 — The credentials test after `CredentialsGuard` goes
- (A) **Recommended:** a `needs_drop` and redaction test on the attempt's credentials; the wiping itself is librumble's,
  tested there.
- (B) No test in the bot.

### D-10 — Version tag
- (A) **Recommended:** tag the WP-B05 merge, then this WP's merge (the next major), as WP-L07 D-10.
- (B) No tag.
