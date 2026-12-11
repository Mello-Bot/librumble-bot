# WP-B05 — librumble-bot: review fixes, wave 1 (additive), server-certificate trust, librumble WP-L06 pin

**Status:** draft, revision 1, 2026-12-11. Waiting for the adversarial review and for the owner's answers to §10.

**Origin.** The Rust review of 2026-12-11 (`docs/reviews/2026-12-11-rust-review.md`) and its register rows
(`docs/FOLLOW-UPS.md`, rows F-R1-*). The owner split the fixes in two waves on 2026-12-11: wave 1 is additive where
possible, the breaking items (M4, B4, B6-B8) wait for wave 2, and A1 (the shared roster model) gets its own plan with an
ADR. This package is the bot's wave 1. Its librumble counterpart is WP-L06 (implemented, under review, not merged).

**Target repositories.**
- `librumble-bot`: a work branch from `main` `7dbde07` (the merge of #8; the code is that of `52a1616`, which the
  review read: `git diff --stat 52a1616 7dbde07 -- crates` is empty).
- librumble: not changed by this package. It consumes WP-L06 (`claude/vibrant-planck-m2scxi-wp-l06`, head `3030f9e`).
- near: not changed by this package; §6 lists what near's own package does after the bot's pull request is merged.

**Inputs.**
- This repository: `CLAUDE.md`; `docs/reviews/2026-12-11-rust-review.md` (M1-M6, B1-B12, A1-A5, W1-W5);
  `docs/FOLLOW-UPS.md`; `docs/decisions/ADR-0014-librumble-bot.md` and its amendments; `docs/plans/WP-B01-librumble-bot.md`
  (§3.6 for the blob store); `docs/plans/WP-B03-librumble-l03-alignment.md` (§3.4, §11 for F-B03-2); `docs/WP-B04.md`.
- librumble WP-L06: `porting/plans/WP-L06-review-fixes-wave-1.md` (rev. 3, in particular §3.4, §3.5, §8.2, D-14 and
  §13), `porting/decisions/ADR-0058-review-fixes-wave-1.md`, `porting/WP-L06.md`, and the sources of `connect`,
  `connect/dial.rs`, `tls.rs` and `ping.rs` at `3030f9e`.
- near: `CLAUDE.md`, `docs/process/LESSONS.md` (L5: new public API is `feat`; L6: the whole `mumble-bot` suite before a
  public signature changes; L15: move a pin with the consumer's tests), `crates/near-mumble` at `fac0b0c`.
- Skills: `beautiful-rust:rust-best-practices` (repository rules win where they differ, see §11).

**Citation conventions.**

| Prefix | Means |
| --- | --- |
| `bot:` | `crates/mumble-bot/` at `7dbde07` |
| `fake:` | `crates/mumble-bot-fake/` at `7dbde07` |
| `lib:` | librumble `crates/mumble-client/src/` at WP-L06 head `3030f9e` |
| `L06:` | librumble `porting/` at `3030f9e` |
| `near:` | near `main` `fac0b0c`; `near-mumble/` = `crates/near-mumble/` |
| `review` | `docs/reviews/2026-12-11-rust-review.md` |
| `mumble:` | `mumble-voip/mumble` `master`, read through the web on 2026-12-11, cited by function; and `mumble@ca092bfa` as cited by `L06:` §2.1 |
| `rustls:` | rustls 0.23.48 as locked (`~/.cargo/registry`) |

---

## Decisions

### Already taken by the owner (2026-12-11), respected here

| Topic | Owner's decision |
| --- | --- |
| Certificate trust | Like the official Mumble client: a valid PKIX chain is accepted, otherwise a pinned certificate. Bots have no interface, so they accept certificates automatically: trust on first use (TOFU). Order: PKIX first, then TOFU. Pins are `sha256:<hex>` over the DER of the leaf certificate (ADR-0058 D-1 (d), D-2 (A), D-4 (A)) |
| Who stores pins | The bot stores nothing. It receives pins from its configuration and reports the presented fingerprint, in the outcome of a connection and in the error of a refused one, so that near stores it per instance (near's database) |
| Waves | Wave 1 is additive where possible; M4, B4, B6-B8 are wave 2; A1 is a separate plan with an ADR |
| librumble policy | ADR-0058 D-14 (B): the library decides no policy; the bot and near decide it |

### Open, for the owner (§10)

| Id | Question | Recommendation |
| --- | --- | --- |
| **B05-1** | A server presents a certificate with neither a valid PKIX chain nor a configured pin (it changed): refuse and report, or accept and report? | **A**: refuse, report the presented pin; a human accepts it in near |
| **B05-2** | First connection, no pin, invalid chain | **A**: accept (TOFU), report it as first use; a stricter per-instance setting exists but is off |
| **B05-3** | Where PKIX trust anchors come from | **A**: from the configuration (near supplies them); the bot adds no dependency |
| **B05-4** | How a successful connection reports the certificate | **A**: a field of `ConnectionInfo`, read at `Event::Connected`; no new event |
| **B05-5** | M1: a `UserState` names an unknown channel | **A**: the same rule as channels: a known user keeps its channel, a new user goes to the root; unknown link ids are dropped |
| **B05-6** | B2: the actor's `select!` | **A**: `biased;`, requests first, keep-alive last |
| **B05-7** | B5: the on-disk blob cache | **A**: a size cap (default 256 MiB), oldest files removed first |
| **B05-8** | B1: `set_bandwidth` when the voice task cannot take the command | **A**: send it on the control reserve; correct the doc |
| **B05-9** | M6: the fake's unbounded channels | **A**: justify them in place, plus an opt-in bounded inbound queue and one back-pressure test |
| **B05-10** | Adopt the small WP-L06 helpers in the pin-move task (`PingStats::from`, wiping `CryptSetup` copies) | **A**: yes |

---

## 1. Goal, scope and non-goals

### Goal

Fix the bot's wave-1 findings of the 2026-12-11 review without breaking `near-mumble`, verify the server certificate
with the tools of librumble L10, use librumble's address loop and budget hook (L9) instead of the bot's copy, and move
the librumble pin to the merge commit of WP-L06.

### In scope

| Item | Register row | Section |
| --- | --- | --- |
| M1 dangling channel id on `UserState` and on `links_add` | F-R1-M1 | §3.4 |
| M2 the bot's address loop moves on after a TLS error; replaced by `connect_host_with` | F-R1-M2, F-R1-W2 | §3.2 |
| M3 human `Display` for `DenialKind`, `NoEffectReason`, `RejectKind` (and `Permissions`) | F-R1-M3 | §3.5 |
| M6 the fake's unbounded channels | F-R1-M6 | §3.6 |
| B1 `set_bandwidth` answers `Ok(())` when the voice task did not take the command | F-R1-B1 | §3.7 |
| B2 the actor's `select!` is unbiased (F-B03-2) | F-B03-2 | §3.8 |
| B3 the connect task is orphaned if the actor panics | F-R1-B3 | §3.9 |
| B5 the budget map is never pruned; the on-disk blob cache has no bound | F-R1-B5 | §3.10 |
| Server-certificate verification over librumble L10 | librumble F-R1-10d (bot part) | §3.3 |
| The librumble pin moves to the WP-L06 merge commit, with the small WP-L06 helpers (B05-10) | — | §3.1 |

### Non-goals

- **Wave 2 (breaking):** M4 (`mumble-client` types in the API), B4 (string errors), B6 (`ALL` arrays), B7
  (`#[non_exhaustive]` on `Outcome`, `TextOutcome`, `Denial`), B8 (positional `bool` parameters). Adding a field to
  `Transport` (a public struct without `#[non_exhaustive]`, built with struct literals by near's tests) is also a
  wave-2 change; §3.3 avoids it.
- **A1-A5, W1, W3-W5:** upstream rows, unchanged. W2 closes with M2.
- **M5** (a snapshot per batch): `owner`, in neither wave.
- **B9-B12:** not in wave 1 (F-R1-B9 stays open).
- **Storage of pins:** near's (its own package, §6). The bot has no file, database or cache of certificates.
- **Decoded voice:** the bot only receives raw Opus (`bot:src/config.rs:131-146`, `VoiceReceive::{Off, Raw}`), so
  the decoder cap of L5 (`VoiceSession::set_max_decoders`) has no decoder to cap: the bot calls only
  `decode_packet_raw_ref`/`decode_tunnel_packet_raw_ref` (`bot:src/voice/task.rs:529, 568`). Nothing to do; stated
  so that the reviewer does not look for it.
- **Credentials:** `CredentialsGuard` (`bot:src/connect.rs:334-377`) stays until librumble's wave 2 (W1).

---

## 2. Evidence

### 2.1 The findings, at `7dbde07`

| Item | Where | What the code does |
| --- | --- | --- |
| M1 | `bot:src/state/apply.rs:595-597` | `merge_user` copies `channel_id` into `User::channel` without checking that the channel exists |
| M1 | `bot:src/state/apply.rs:684-693` | `merge_channel` takes `links` and `links_add` ids without checking them |
| M1, rule for channels | `bot:src/state/apply.rs:369`, `:378-388`, `:524-537` | A new channel under an unknown parent goes to the root (`parent_of_new_channel`); a parent change of a known channel to an unknown parent is rejected and logged (`check_parent`, `ParentRejected::Missing`) |
| M2 | `bot:src/connect.rs:207-221`, `:300-332` | The connector resolves the host itself and loops over the addresses; after **any** error it moves on (`:321-324`) |
| M2, library | `lib:connect/dial.rs:55-62`, `:79-86`, `:132-176` | `connect_host` stops after a TLS error; `connect_host_with(host, port, config, timeouts, acquire)` awaits `acquire(address)` before each address and runs the hook it yields when TCP completes |
| M3 | `bot:src/command.rs:203-211` | `Display for Denial` writes `{:?}` of `DenialKind` |
| M3 | `bot:src/command.rs:57-61`, `bot:src/connect.rs:146` | `NotApplied::NoEffect` uses `{0:?}`, `ConnectError::Rejected` uses `{kind:?}` |
| M6 | `fake:src/conn.rs:103`, `fake:src/world.rs:744` | `mpsc::unbounded_channel()` for the frames read from the bot and for the controls to a connection, without a comment |
| B1 | `bot:src/actor/live.rs:325-329`, `bot:src/voice/mod.rs:336-346` | `SetBandwidth` goes through `VoiceLink::notify`, which drops the command when the queue is full down to the reserve (`CONTROL_RESERVE = 2`, `voice/mod.rs:65`); the actor answers `Ok(())` |
| B1, doc | `bot:src/bot.rs:560-573` | "The Opus bitrate follows at once" |
| B2 | `bot:src/actor/live.rs:254-267`, `bot:src/actor/mod.rs:243`, `:257` | Three `tokio::select!` without `biased;` |
| B3 | `bot:src/actor/mod.rs:58-64`, `:319` | `Phase::Connecting` holds a bare `JoinHandle`; dropping it does not stop the task |
| B3, existing helper | `bot:src/voice/source.rs:46-52` | `AbortOnDrop(JoinHandle<()>)`, private to the voice source |
| B5, budget | `bot:src/budget.rs:160-178`, `:181-193` | `try_reserve` creates an entry per key (`entry(key.clone()).or_default()`, `:163`); `date` and the expiry never remove one |
| B5, disk | `bot:src/blob_store.rs:1-16`; WP-B01 plan §3.6 ("The directory is not size-bounded (like Python's SQLite file)") | The per-server directory grows with every distinct blob |

### 2.2 What WP-L06 brings (at `3030f9e`)

| API | Where | Used for |
| --- | --- | --- |
| `connect::connect_host_with(.., acquire)`, `ConnectStage::Budget` | `lib:connect/dial.rs:132-176`, `lib:connect.rs:163-177` | M2 (§3.2) |
| `connect::ConnectError::pin_mismatch()` | `lib:connect.rs:235-241` | §3.3, refusals |
| `tls::{PinAlgorithm, CertificatePin, PinParseError}` | `lib:tls.rs:239-410` | §3.3, the bot's own pin type wraps them |
| `tls::peer_pin(&stream, algorithm)`, `tls::peer_certificates` | `lib:tls.rs:421`, `:225` | §3.3, the presented pin after the handshake |
| `tls::{pin_server_certificate, pin_or_pkix_server_certificate, CertificatePinMismatch, NoPins}` | `lib:tls.rs:432-640` | §3.3, refusal inside the TLS handshake |
| `From<&VoiceCryptState> for PingStats` | `L06:plans/WP-L06-review-fixes-wave-1.md` §3.7 | §3.1, replaces `bot:src/voice/task.rs:421-429` |
| `Zeroize` for the prost `CryptSetup`; `CryptSetupUpdate` zeroizes on drop | ADR-0058 D-9 (A) | §3.1, the copies the bot owns |
| Decoder cap (`DEFAULT_MAX_DECODERS` = 256) | ADR-0058 D-6 | nothing (raw receive only, §1) |

The WP-L06 log reports a consumer check against this repository at `271e712` (same code): the whole `mumble-bot` and
`mumble-bot-fake` suites pass unchanged with a `[patch]` to the WP-L06 head, and a prototype of `TcpTlsConnector` over
`connect_host_with` with a hook owning the bot's `Slot` compiles, is `Send`, and passes the five tests of
`tests/connect_loopback.rs` (`L06:WP-L06.md`, "Consumer checks (T11)"). The pin move is therefore expected to need no
code change of its own.

### 2.3 The official client's certificate rule

From `L06:` §2.1 (`mumble@ca092bfa`): a certificate that Qt's validation accepts is used silently; only when
validation reports errors is the digest of the whole leaf compared with the one stored for `host:port`; a match
proceeds, otherwise the **user is asked**, and an accepted certificate's digest is stored
(`src/mumble/ServerHandler.cpp:560-607`, `src/mumble/MainWindow.cpp:3713-3755`, `src/mumble/Database.cpp:742-760`).
The client never accepts a changed, invalid certificate without a person: the bot's question B05-1 is what to do where
the client asks.

### 2.4 near at `fac0b0c`

| Use | Where | Consequence |
| --- | --- | --- |
| `TcpTlsConnector::from_config(config)` through a `ConnectorFactory` | `near-mumble/src/lib.rs:52-54` | A trust setting in `BotConfig` reaches near's production connector without a near code change |
| `impl Connector` with `Transport { stream, udp_peer }` literals | `near-mumble/src/pump/tests.rs:28-36`, `convert/tests.rs:390-401`, `tests/stack.rs:69-77`, `tests/support/rig.rs:78-89` | `Transport` must not gain a field and `Connector` must not gain a required method |
| `Outcome::Denied(denial)` → `denial.to_string()` | `near-mumble/src/convert.rs:275` | The text changes with M3; it reaches MPS plugins through `near-mps/src/server/lookup.rs:131`, `:174` |
| `Event::Connected { .. }` handled | `near-mumble/src/pump.rs:212-217` | Where near will read the certificate (B05-4) |
| `Event::ConnectFailed` | not handled by near | near's package adds it to record a refused certificate (§6) |

---

## 3. Design

### 3.1 The pin move and the small WP-L06 helpers (T9, T10)

- **Before WP-L06 merges**, the implementer develops the tasks that need it (T10-T14) with an **uncommitted**
  `.cargo/config.toml` (listed in `.gitignore`, `CLAUDE.md`, "Co-developing with librumble"):

  ```toml
  [patch."https://github.com/Mello-Bot/librumble"]
  mumble-client = { path = "/path/to/librumble-wp-l06/crates/mumble-client" }
  ```

  No commit of those tasks is pushed before T9 is committed: a commit that only compiles with a local patch would break
  `main`'s history for anyone bisecting. The tasks that do not need WP-L06 (T1-T8) are committed and pushed at the
  current pin `ac75709`.
- **T9** moves the root `Cargo.toml` `rev` from `ac75709` to **the merge commit of WP-L06 on librumble `main`**
  (Mello-Bot/librumble, the pull request of `claude/vibrant-planck-m2scxi-wp-l06`), recorded with its full hash in the
  commit message and in the work log, and runs `cargo update -p mumble-client`. Expected lockfile effect (from
  ADR-0058 "Dependencies"): the three librumble git packages move; `mumble-client` gains an edge to `aws-lc-rs`,
  `mumble-proto` an edge to `zeroize`; no crates.io package is added. `cargo deny check` runs (if `cargo-deny` is not
  installed, the work log says so and the reviewer runs it). If the merge commit differs from `3030f9e` by more than a
  merge (a rebase, review fixes), T9 lists the commits between them.
- **T10 (B05-10)**: `publish_crypt` builds the counters with `PingStats::from(self.session.crypt_state())`
  (`bot:src/voice/task.rs:421-429`); the actor wipes the `CryptSetup` of the handshake outcome once the voice session
  is built (`outcome.crypt_setup`, used at `bot:src/actor/mod.rs:373`, wiped right after `Live::start`), and the voice
  task wipes each forwarded `CryptSetup` after `apply_crypt_setup_update` (`bot:src/voice/task.rs:400-417`) and each
  decrypt-IV reply after the writer has sent it (`WriterJob::CryptSetup`, `bot:src/io/writer.rs:23-24`). The prost type
  has `Zeroize` but no `Drop` (ADR-0058 D-9 (A)), so the wipe is an explicit `zeroize()` call at those sites.

### 3.2 M2: the address loop and the budget through `connect_host_with` (T11)

The bot's own resolution and loop (`connect_host`, `dial`, `try_addresses`, `bot:src/connect.rs:207-263`,
`:300-332`) are replaced by one call:

```rust
// bot:src/connect.rs, inside TcpTlsConnector (sketch)
let timeouts = link::Timeouts::default().with_connect(self.timeout);
let (stream, address) = link::connect_host_with(&server.host, server.port, tls, &timeouts, |address| {
    // Called synchronously by the library (an FnMut cannot return a future borrowing itself, L06 §3.4).
    let reserved = budget.reserve_address(address);
    async move {
        let slot = reserved.await;
        // Runs once when the TCP connect completes: dates the slot then. Dropped unrun (timeout,
        // cancellation): the slot's own `Drop` dates it at that moment, the bot's documented rule
        // (bot:src/budget.rs:215-222).
        move || {
            slot.mark().connected();
            drop(slot);
        }
    }
})
.await
.map_err(ConnectError::from_link)?;
```

- **Behaviour change (wanted, the finding):** after a TLS error, no further address is tried, so a dual-stack host
  with a refused certificate or TLS configuration costs one budget slot and one Murmur-counted connection per attempt
  instead of two. A pin refusal (§3.3) is a TLS error and stops the loop too.
- **Kept:** one window of `timeout` for TCP plus TLS per address (`with_connect`), the same bound on resolution
  (`lib:connect.rs:65-67`), the next address after a TCP error or a stage timeout, the slot dated at the TCP completion.
  The bot sets no overall deadline (WP-B03 B03-2 A), so `ConnectStage::Budget` cannot occur; it is mapped anyway.
- **Error mapping** (`ConnectError::from_link`, `bot:src/connect.rs:283-297`), extended for the stages the bot did
  itself before: `Resolve(e)` → `Resolve(Arc::new(e))`; `NoAddress` → `NoAddress`; `InvalidServerName` → `Tls` with
  `InvalidInput`, as the bot's own check does today (`:208-209`); `TimedOut { .. }` of any stage → `Timeout`; `Tcp`,
  `Tls` as before, except a TLS error carrying a pin mismatch (§3.3). `Handshake` cannot come from this call; the
  catch-all arm keeps the library's text.
- **Removed:** `try_addresses`, `dial` and their unit tests (`bot:src/connect.rs:545-…`, the address-list group);
  librumble tests the same rules (`L06:WP-L06.md`, mutants of T5: `addresses_stop_after_a_tls_error`,
  `a_tls_error_stops_before_the_next_acquire`, `the_hook_runs_at_tcp_completion`, `the_hook_is_dropped_unrun_on_a_tcp_timeout`).
  The bot keeps its tests of the wiring: the loopback tests of `tests/connect_loopback.rs` (identity presented, refused
  connection is `Tcp`, a silent TLS peer times out, every connection reserves an attempt) plus the ones §5 adds.
- **Borrowing:** the hook borrows the budget (`Slot<'a>`); `connect_address` requires `Hook: FnOnce() + Send` and no
  `'static` (`lib:connect/dial.rs:39`), and the returned future is `Send` because `acquire` and its future are (the
  WP-L06 prototype compiled under `Connector::connect`'s `Send` bound).

### 3.3 Server-certificate trust (T12, T13, T14)

**Standards followed.** Nothing here is a mechanism of the bot's own: PKIX path validation (RFC 5280) with the server
name checked (RFC 6125), done by rustls's `WebPkiServerVerifier`; certificate pinning (OWASP Pinning Cheat Sheet;
RFC 7469 §2.4 for a pin as a named hash; RFC 6698 DANE-EE "3 0 1", SHA-256 of the full end-entity certificate); trust
on first use, as SSH host keys (RFC 4251 §4.1); the official client's combination, PKIX first (§2.3). librumble provides
the parts (ADR-0058 D-1 (d)); the bot adds only the policy an unattended client needs, which ADR-0058 D-14 (B) hands to
it.

#### 3.3.1 The policy

Acceptance is the union "valid PKIX chain **or** a configured pin", whatever the order; the order "PKIX first" decides
only what the bot reports when both hold (see `TrustBasis`). With B05-1 A and B05-2 A recommended:

| Pins configured | Roots configured | Chain valid for the host | Leaf matches a pin | Outcome | Reported |
| --- | --- | --- | --- | --- | --- |
| none | none | — | — | accepted | `TrustBasis::FirstUse` |
| none | yes | yes | — | accepted | `TrustBasis::Pkix` |
| none | yes | no | — | accepted with `FirstUse::Accept` (default); refused with `FirstUse::Refuse` | `FirstUse` / `UntrustedReason::NotValid` |
| some | any | any | yes | accepted | `TrustBasis::Pinned` |
| some | yes | yes | no | accepted | `TrustBasis::Pkix` (a renewed public certificate; near may update its pin) |
| some | none or yes | no | no | **refused (B05-1 A)** | `ConnectError::UntrustedCertificate { reason: Changed, presented, .. }` |

"No pins, no roots, `FirstUse::Refuse`" trusts nothing: `BotConfig::validate` refuses it (`TrustError::NothingTrusted`),
so a bot cannot be configured to fail every connection silently.

The default `ServerTrust` (no pins, no roots, `FirstUse::Accept`) accepts every certificate, which is today's behaviour
(`mumble_client::tls::client_config()`, librumble's accept-any verifier): a consumer that sets nothing sees no
behaviour change, only the new report.

#### 3.3.2 Where the check runs

Two TLS client configurations, built once per connector from the identity's configuration (or librumble's default)
and shared by every attempt through `Arc`:

- **checked** (when the policy can refuse: pins configured, or `FirstUse::Refuse`): a clone of the base configuration
  with `pin_or_pkix_server_certificate(config, pins, roots)` when roots are configured, else
  `pin_server_certificate(config, pins)`. A refusal happens **inside the TLS handshake**: nothing of the Mumble protocol
  is written, the password never leaves, and the client certificate is not sent (L06 §3.5, "Verifiers"). The
  presented pin comes from `ConnectError::pin_mismatch()` → `CertificatePinMismatch::presented_pin(algorithm)`.
- **open** (no pins and `FirstUse::Accept`): the base configuration as today (accept-any, the handshake signature is
  still verified).

After a successful handshake the connector reads the leaf with `tls::peer_certificates`, computes the presented pin
with the configured algorithm, and classifies:
- a leaf that matches a configured pin is `Pinned` (`CertificatePin::matches`);
- otherwise, when roots are configured, the chain is checked with rustls's `WebPkiServerVerifier::verify_server_cert`
  (end entity, intermediates, `ServerName` of the host, no OCSP, `UnixTime::now()`; `rustls:src/webpki/server_verifier.rs:232-239`):
  valid is `Pkix`;
- otherwise `FirstUse` (open configuration only; with the checked configuration the handshake would have failed).

**The classification never decides acceptance.** On the checked path librumble's verifier has decided; on the open path
the policy accepts every certificate by definition and the classification only labels it. This keeps the bot's code
out of the security decision. A small librumble helper that reports which path accepted (pin or PKIX) would remove the
bot's second PKIX run; it is registered upstream (§12), not needed for wave 1.

#### 3.3.3 Public API (all additive)

New module `mumble_bot::trust` (`bot:src/trust.rs`):

```rust
/// The hash a [`CertificatePin`] is computed with. A closed set chosen by the configuration; the server has no say
/// in it (RFC 7696). Maps one-to-one onto `mumble_client::tls::PinAlgorithm` in one private function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum PinAlgorithm {
    /// SHA-256 (FIPS 180-4); text prefix `sha256`.
    #[default]
    Sha256,
}

/// A pin of a server certificate: the digest of the DER of the leaf certificate, with its algorithm.
/// Text form (`Display`, `FromStr`): `sha256:` and the lower-case hex digest; parsing also accepts upper case and
/// `:`-separated bytes after the prefix, as librumble does. Not secret: `Debug` prints the text form.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct CertificatePin(mumble_client::tls::CertificatePin); // private field
impl CertificatePin {
    pub fn algorithm(&self) -> PinAlgorithm;
    pub fn digest(&self) -> &[u8];
}
impl fmt::Display for CertificatePin {}
impl fmt::Debug for CertificatePin {}
impl FromStr for CertificatePin { type Err = PinParseError; }

/// Why a pin could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PinParseError {
    MissingAlgorithm,
    UnknownAlgorithm(String),
    InvalidHex,
    WrongLength { algorithm: PinAlgorithm, expected: usize, found: usize },
}

/// What a bot does with a server it has no pin for and whose chain is not valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum FirstUse {
    /// Accept and report it as [`TrustBasis::FirstUse`] (trust on first use; the default).
    #[default]
    Accept,
    /// Refuse it with [`UntrustedReason::NotValid`]; the presented pin is in the error.
    Refuse,
}

/// How a bot trusts the server certificate.
///
/// `Debug` prints the pins and the number of roots.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct ServerTrust {
    /// Pins of certificates accepted without a valid chain (several allow a planned change).
    pub pins: Vec<CertificatePin>,
    /// Trust anchors for PKIX validation; `None`: no PKIX path.
    pub roots: Option<Arc<rustls::RootCertStore>>,
    /// The rule for a server with no pin and no valid chain.
    pub first_use: FirstUse,
    /// The algorithm of the presented pin the bot reports (default SHA-256).
    pub pin_algorithm: PinAlgorithm,
}
impl ServerTrust {
    pub fn new() -> Self;
    #[must_use] pub fn with_pins(self, pins: Vec<CertificatePin>) -> Self;
    #[must_use] pub fn with_roots(self, roots: Arc<rustls::RootCertStore>) -> Self;
    #[must_use] pub fn with_first_use(self, first_use: FirstUse) -> Self;
    #[must_use] pub fn with_pin_algorithm(self, algorithm: PinAlgorithm) -> Self;
}

/// Why the certificate of a connected server was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TrustBasis {
    /// The chain is valid for the host under the configured roots and matched no pin.
    Pkix,
    /// The leaf matches a configured pin.
    Pinned,
    /// No pin, no valid chain: accepted by [`FirstUse::Accept`]. The consumer records the pin.
    FirstUse,
}

/// The certificate a connected server presented.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerCertificate {
    /// The pin of the presented leaf, with [`ServerTrust::pin_algorithm`].
    pub pin: CertificatePin,
    /// Why it was accepted.
    pub trust: TrustBasis,
}

/// Why a server certificate was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UntrustedReason {
    /// Pins are configured, the leaf matches none, and the chain is not valid: the certificate changed.
    Changed,
    /// No pin is configured, the chain is not valid, and [`FirstUse::Refuse`] is set.
    NotValid,
}
impl fmt::Display for UntrustedReason {}

/// Why a [`ServerTrust`] cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum TrustError {
    /// `roots` holds no trust anchor.
    EmptyRoots,
    /// No pin, no roots and `FirstUse::Refuse`: no certificate could ever be accepted.
    NothingTrusted,
    /// rustls refused to build the PKIX verifier; its text.
    Verifier(String),
}
```

Additions to existing types:

| Type | Addition | Why it is additive |
| --- | --- | --- |
| `config::BotConfig` | `pub trust: ServerTrust` (default `ServerTrust::default()`), `with_trust(self, ServerTrust)` | `#[non_exhaustive]` struct (`bot:src/config.rs:338-340`) |
| `config::ConfigError` | `Trust(TrustError)`, from `validate` | `#[non_exhaustive]` enum (`:28-30`) |
| `connect::ConnectError` | `UntrustedCertificate { presented: CertificatePin, reason: UntrustedReason, #[source] source: Arc<io::Error> }`, text "the server certificate {presented} is not trusted: {reason}" | `#[non_exhaustive]` enum (`bot:src/connect.rs:127-129`); `Clone` kept (`Arc`) |
| `state::ConnectionInfo` | `pub server_certificate: Option<ServerCertificate>` (`None` for a transport without TLS, such as the fake) | `#[non_exhaustive]` struct (`bot:src/state/mod.rs:204-206`); its hand-written `Debug` gains the field |
| `connect::Connector` | provided method `connect_checked` (below) | a provided method; near's implementations keep compiling |
| `connect::Connected` | new struct, `#[non_exhaustive]`, `transport` and `certificate` fields, `Connected::new(transport)`, `with_certificate` | new type |
| `connect::TcpTlsConnector` | `with_trust(self, &ServerTrust) -> Result<Self, ConfigError>`; `from_config` reads `config.trust` | new method; `from_config` keeps its signature |

```rust
/// A connected transport and what the connector learnt about the server's certificate.
#[derive(Debug)]
#[non_exhaustive]
pub struct Connected {
    pub transport: Transport,
    /// `None` when the transport has no TLS (an in-memory connector).
    pub certificate: Option<ServerCertificate>,
}

pub trait Connector: Send + Sync + 'static {
    fn connect<'a>(&'a self, server: &'a ServerAddress, budget: &'a ConnectionBudget)
        -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>>;

    /// Like [`Connector::connect`], with the certificate report. The bot calls this one. The default calls
    /// `connect` and reports no certificate; [`TcpTlsConnector`] implements it.
    fn connect_checked<'a>(&'a self, server: &'a ServerAddress, budget: &'a ConnectionBudget)
        -> Pin<Box<dyn Future<Output = Result<Connected, ConnectError>> + Send + 'a>> {
        Box::pin(async move { self.connect(server, budget).await.map(Connected::new) })
    }
}
```

`TcpTlsConnector::connect` becomes `connect_checked` without the report, so both entry points run the same checks.

**Why a provided method instead of a `Transport` field (B05-4 context):** `Transport` has public fields and no
`#[non_exhaustive]` (`bot:src/connect.rs:47-55`), and near builds it with struct literals in four test files (§2.4); a
field is breaking. The `AsyncStream` trait has a blanket impl (`:40-42`), so it cannot learn about TLS either. Wave 2
may fold `Connected` into `Transport`.

**Why the bot wraps `CertificatePin`:** the review's M4 asks for the bot's own types at the boundary; a re-export of
`mumble_client::tls::CertificatePin` would add one more `mumble-client` type to the bot's semver, which wave 2 removes
for the others (§11). `rustls::RootCertStore` is in the API like `rustls::ClientConfig` already is
(`Identity::tls_config`, `bot:src/identity.rs:88`); rustls is a direct dependency, and its semver already reaches near.

#### 3.3.4 Errors, retries, logs

- `from_link` maps `link::ConnectError::Tls(e)` whose `pin_mismatch()` is `Some(m)` to `UntrustedCertificate {
  presented: m.presented_pin(algorithm) (wrapped), reason, source: Arc::new(e) }`, `reason` = `Changed` when pins are
  configured, `NotValid` otherwise. The pin mismatch is read before `e` moves.
- **Retries:** a refused certificate cannot be cured by retrying before the configuration changes, so
  `retry_delay` (`bot:src/actor/mod.rs:443-456`) treats it like a configuration reject and follows
  `ReconnectPolicy::on_reject` (`RejectPolicy::SlowRetry` by default: the next attempt after `max_delay`, 60 s). With
  `Bot::connect`, the first attempt's error goes to the caller as for any error (`:410-425`). The certificate may
  change back (a load balancer with two certificates); the slow retry notices that without spending the budget.
- The rustdoc of `RejectPolicy` gains the sentence; its variants do not change.
- **Logs:** `info!(pin = %pin, basis = ?basis, "server certificate accepted")` after the handshake; `warn!` with the
  presented pin on a refusal. A pin is the hash of a public certificate, not a secret.
- **Validation:** `BotConfig::validate` builds nothing it does not need, but checks `TrustError::EmptyRoots`
  (`RootCertStore::is_empty`) and `NothingTrusted`. `TcpTlsConnector::from_config` stays infallible: if building the
  checked configuration fails anyway (`VerifierBuilderError`), the connector keeps the error and every attempt fails
  with `ConnectError::Config(ConfigError::Trust(..))`; it **never** falls back to the open configuration (fail closed).

#### 3.3.5 The flow for near (TOFU in near's database)

1. near spawns the bot with the pins it stored for the instance (none the first time) and, if B05-3 A, its roots.
2. Connected: near reads `state.connection().server_certificate` from `Event::Connected`
   (`near-mumble/src/pump.rs:212`); `TrustBasis::FirstUse` → store `pin.to_string()` for the instance; `Pkix` → store
   or update it (near's choice; harmless, PKIX comes first); `Pinned` → nothing.
3. Refused: `Event::ConnectFailed { error }` with `UntrustedCertificate { presented, reason: Changed, .. }` → near
   shows the instance as "certificate changed" with `presented`; an administrator who accepts it makes near store the
   new pin and restart the bot with it (the pins are part of the immutable `BotConfig`).

### 3.4 M1: no dangling channel id from `UserState` and links (T2)

The rule of channels applied to users and links (B05-5 A):

- `merge_user` takes the set of known channels (`&BTreeMap<ChannelId, Arc<Channel>>` or a `impl Fn(ChannelId) -> bool`;
  the implementer picks, `apply_user_state` owns `self.channels`). For a **known user**, a `channel_id` that names an
  unknown channel is ignored and logged (`warn!(session, channel, "user moved to an unknown channel; ignored")`), as a
  parent change to an unknown parent is (`check_parent`, `ParentRejected::Missing`). For a **new user** it is the root,
  as `User::new` already places a user without `channel_id` (`apply.rs:814`, test `missing_channel_id_places_a_new_user_in_the_root`)
  and as `parent_of_new_channel` places a channel.
- `merge_channel` keeps only ids of known channels from `links` and `links_add` (unknown ones logged at `debug!`, a
  link is cosmetic). Murmur sends every channel (breadth-first from the root) before any link, and the links in a second
  pass, then the users (`mumble:src/murmur/Messages.cpp`, `Server::msgAuthenticate`, "Transmit channel tree",
  "Transmit links", "Transmit user profile"; read 2026-12-11), so a conformant server loses nothing.
- The module doc promise (`apply.rs:4-6`) becomes true for every id the state holds.
- Residual, stated in the doc: a user who arrives before the root channel exists still points at the root id; Murmur
  sends the root first (same source), and `ServerState` lookups are `get`, not indexing.

### 3.5 M3: human `Display` texts (T1)

`Display` is implemented for `DenialKind`, `NoEffectReason`, `RejectKind` and `Permissions`; `Denial`,
`NotApplied::NoEffect` and `ConnectError::Rejected` use them. The wording follows the official client's messages
(`mumble:src/mumble/Messages.cpp`, `MainWindow::msgPermissionDenied` and `msgReject`) in the third person, and **never
prints user content**: the channel or user name a `ChannelName`/`UserName` denial carries is omitted (the crate's rule
that user content is not logged; these texts end up in logs and in MPS statuses).

| Value | Text |
| --- | --- |
| `Permission { permission, channel, subject }` | `permission denied: {permission} in channel {channel}`, plus ` for session {s}` when `subject` is set |
| `SuperUser` | `cannot modify the super user` |
| `ChannelName { .. }` | `invalid channel name` |
| `TextTooLong` | `text message too long` |
| `H9K` | `denied (H9K)` |
| `TemporaryChannel` | `operation not permitted in a temporary channel` |
| `MissingCertificate { session }` | `a certificate is required`, plus ` (session {s})` |
| `UserName { .. }` | `invalid user name` |
| `ChannelFull` | `channel is full` |
| `NestingLimit` | `channel nesting limit reached` |
| `ChannelCountLimit` | `channel count limit reached` |
| `ChannelListenerLimit` | `no more listeners allowed in this channel` |
| `UserListenerLimit` | `listener limit of the user reached` |
| `Text` | `denied` |
| `Unknown(raw)` | `denied for an unknown reason (type {raw})` |
| `Permissions` | the names of upstream's `ChanACL::permName` (for example `Enter`, `Make channel`), joined with `, `; unknown bits as `0x{bits:x}`; empty set `none` |
| `NoEffectReason` | `the target is gone`, `the target was already in the requested state`, `the blob has no content`, `the server ignored the command without a reason` |
| `RejectKind` | `no reason given`, `incompatible client version`, `invalid user name`, `wrong certificate or password`, `wrong server password`, `user name in use`, `server full`, `a certificate is required`, `the authenticator refused the user`, `the server accepts no new connections`, `unknown reject type {raw}` |
| `Denial` | `{kind}` and ` ({reason})` when the server gave a reason (the reason was already printed before) |

The rustdoc says the texts are for people and may change; callers that need the kind match on it. The implementer
takes the permission names from `ChanACL::permName` in `mumble:src/ChanACL.cpp` and cites the lines.

**Behaviour change for near:** the denial text in `PlatformOutcome::Denied` and in the MPS `PermissionDenied` status
changes from Rust `Debug` (for example `Permission { permission: Permissions(4), channel: ChannelId(3), subject: None }`)
to the table's text. near announces it (§6); the Python backend never produced the `Debug` form, so no compatibility is
lost.

### 3.6 M6: the fake's channels (T8, B05-9 A)

- **Justify in place.** `fake:src/world.rs:744` (controls to a connection): the world is mutated under a synchronous
  lock and must never wait for a connection, and a bounded `try_send` would silently drop a message the model owes the
  client (Murmur queues its writes to a client without a bound of its own, in the socket buffer); the volume is bounded
  by the test. `fake:src/conn.rs:103` (frames read from the bot): unbounded by default so the fake never pushes back
  unless a test asks.
- **Opt-in bounded inbound queue:** a builder option `inbound_frames(capacity)` (name to match the fake's builder
  style next to `stream_capacity`, `fake:src/world.rs:563`) makes the frames channel bounded; the read loop then waits
  for room (`send().await`), so while a script sleeps (`Step::Sleep`, frames are not drained then:
  `fake:src/conn.rs:135-148`, `wake.is_some()`), the duplex pipe fills and the bot's writer blocks, as on a real socket.
- **One back-pressure test** in `mumble-bot` (below, §5) uses it.
- `docs/FOLLOW-UPS.md`: F-R1-M6 closed by this task (justified and testable), not *accepted*.

### 3.7 B1: `set_bandwidth` (T5, B05-8 A)

- `SetBandwidth` goes through `VoiceLink::notify_control` (`bot:src/voice/mod.rs:348-356`), which may use the two
  reserved slots. A command it cannot queue means the channel is completely full or closed: the voice task is stuck or
  gone and the connection is ending (the reasoning of `play`, `:322-324`).
- `notify_control` returns whether the command was queued (`#[must_use] -> bool`, crate-private); the existing callers
  keep ignoring it with a comment.
- The answer stays `Ok(())`: the value is stored and applies to the next connection in any case (`self.bandwidth`,
  `actor/live.rs:326`). The rustdoc of `Bot::set_bandwidth` (`bot.rs:560-573`) gains: "on a connection whose voice task
  cannot take the command (it is stuck and the connection is ending), the value applies from the next connection".
  The command keeps its definite outcome ("stored"); what is "at once" is now true whenever the voice task runs.

### 3.8 B2: the actor's `select!` (T4, B05-6 A)

`biased;` in the three `select!` of the actor, in this order:

| Loop | Order |
| --- | --- |
| `step_connected` (`actor/live.rs:254-267`) | requests (shutdown first; the local, trusted side), tasks, **inbound**, voice, blob reads, drain deadline, limiter, **keep-alive last** |
| `step_waiting` (`actor/mod.rs:243`) | requests, then the retry timer |
| `step_connecting` (`actor/mod.rs:257`) | requests, then the connect task |

- **F-B03-2 fixed:** a pong already queued is handled before a keep-alive tick ready in the same poll, as librumble's
  example orders `next_event` before `tick` (`lib:ping.rs:17-31`).
- **Fairness.** `biased` lets an always-ready earlier arm starve later ones. Requests come first because they hold the
  shutdown (near's convention "biased, stop first") and come from the local process, which a bounded request queue
  throttles; one round reads at most `REQUEST_BATCH_LIMIT` (64) of them (`actor/live.rs:41`, `:315-340`). The
  untrusted server reaches the actor through the inbound arm, which comes after requests, so a flooding server cannot
  delay a shutdown. Inbound comes before the keep-alive, so a busy server cannot make a pong lose against a tick.
  The keep-alive arm last cannot be starved for long: its absence of service only delays a ping by the time the earlier
  arms are continuously ready, during which the connection is visibly alive.
- The module doc of `actor::live` gains a paragraph with this order and its reasons.

### 3.9 B3: no orphaned connect task (T3)

- `AbortOnDrop` moves from `voice/source.rs:46-52` to a crate-private module `bot:src/task.rs`, made generic,
  `pub(crate) struct AbortOnDrop<T>(JoinHandle<T>)`, with `Drop` (abort) and `Future` (`Output = Result<T, JoinError>`,
  polling the inner `JoinHandle`, which is `Unpin`) and an `abort(&self)` method.
- `Phase::Connecting { task: AbortOnDrop<Result<Established, ConnectError>> }`; `begin_connect` wraps the spawned
  handle (`actor/mod.rs:319`); `step_connecting` awaits `&mut task` unchanged; `idle_request` calls `task.abort()` as
  before (`:297`). The voice source uses `AbortOnDrop<()>`.
- If the actor panics while connecting, unwinding drops `Phase`, the guard aborts the task, `CredentialsGuard` wipes
  the credentials (it already does on abort, `connect.rs:334-336`), and a pending budget slot is dated at its drop.

### 3.10 B5: the budget map and the blob directory (T6, T7)

**Budget (T6).** In `try_reserve` (`budget.rs:160-178`), after taking or refusing the slot of its own key, the critical
section removes the entries of other keys whose dates have all left the window and that have no pending slot
(`keys.retain(..)` with the same expiry rule as for the own key). The map then holds only keys with an attempt in the
last window or a pending one; the scan is O(keys) under a lock already taken per attempt, and the number of keys is the
number of server addresses seen in one window. An entry with a pending slot is never removed (its `date` would find no
entry and lose the attempt; `date` already tolerates a missing entry, `:182-193`, but the count would be wrong).

**Disk (T7, B05-7 A).** A size cap per server directory:
- `ResourceLimits::blob_disk_bytes: Option<u64>` (`#[non_exhaustive]` struct, `config.rs:284-311`), default
  `Some(256 MiB)`; `None` keeps the unbounded behaviour of WP-B01. `validate` refuses `Some(0)`.
- The store task (the only owner of file operations, `blob_store.rs:3-6`) sums the sizes of its server directory when
  it starts (the walk it already does for stale temporary files, `:146-174`), adds each write it completes, and when
  the sum passes the cap it removes the files with the oldest modification time until the sum is under 90 % of the cap.
  A read hit sets the file's modification time to now (`File::set_modified`, std), so a blob in use stays.
- Bots of one server share the directory (`blob_store.rs:10-12`): each store sees only its own writes between scans, so
  the directory can exceed the cap by what the other bots of the server wrote since their last scan; each eviction
  rescans, which brings every store back to the real size. A file removed while another bot reads it is a miss and is
  fetched again (the existing rule for unreadable files).
- The sweep runs on the store task, never on the actor.

### 3.11 Concurrency, ownership, cancellation

- No new task and no new channel in `mumble-bot`. The certificate check runs in the connect task (spawned per
  attempt by the actor, now under `AbortOnDrop`); the prepared TLS configurations and the PKIX verifier are immutable,
  built once per connector and shared through `Arc`; the budget keeps its `std::sync::Mutex` (no lock across an
  `.await`; the hook takes the lock only in the slot's `Drop`).
- Cancellation: dropping the connect future drops a pending reservation (cancel-safe, `budget.rs:113-117`), an unrun
  hook (the slot is dated) and the half-built TLS stream; no Mumble byte has been written before `establish` gets the
  stream.
- The fake gains one bounded channel, opt-in.

### 3.12 Public API diff

Only additions (§3.3.3) plus `Display` impls (§3.5) and `ResourceLimits::blob_disk_bytes` (§3.10). No signature
changes, no removed item, no new required trait method. Behaviour changes are listed in §4. Every commit that adds
public API is `feat` (LESSONS L5); before T1, T7, T12 and T13 the implementer runs the whole `mumble-bot` suite once
(LESSONS L6; the API stays compatible, the run guards the doc tests of `README.md` and the integration tests that build
configurations).

---

## 4. Behaviour changes, one by one

| Change | Who sees it | Task |
| --- | --- | --- |
| A TLS error stops the address loop (one slot per attempt instead of one per address) | every bot on a dual-stack host with a TLS failure; near: fewer budget waits | T11 |
| A `UserState` to an unknown channel is ignored for a known user; unknown link ids are dropped | near: such a user stays in its channel instead of disappearing from `channels_info` | T2 |
| Denial, no-effect and reject texts are human text | near: the `PermissionDenied` text of MPS and of the platform | T1 |
| `set_bandwidth` reaches the voice task through the reserve | nobody in near (it does not call it) | T5 |
| Arm order of the actor loop | nobody, except that a pong now always beats a simultaneous fifth tick | T4 |
| A panicking actor aborts its connect task | nobody in normal operation | T3 |
| Budget entries are pruned | nobody (memory only) | T6 |
| The blob directory of a server is capped at 256 MiB by default | near: old blobs are fetched again after eviction | T7 |
| The server certificate is checked when pins or roots are configured, and reported always | near: nothing until it passes pins (default trust = today's behaviour) | T13 |

---

## 5. Tests

### 5.1 Rules

- **Fail-before** where the task fixes a defect: the new test is first run against the unfixed code on a scratch copy
  with its own `CARGO_TARGET_DIR` (LESSONS L9, L10, L18), and the work log records the failure.
- **Mutants:** each listed mutant is applied on the scratch copy and must be killed by the named test; survivors are
  reported, not hidden.
- Time-dependent tests run with `start_paused = true`.

### 5.2 Per task

| Task | Tests (new unless marked) | Fail-before | Mutants that must die |
| --- | --- | --- | --- |
| T1 M3 | `denial_texts_are_human` (table over every `DenialKind`); `denial_text_never_contains_a_name` (`ChannelName`/`UserName` with `name: Some("alice-secret")`); `permissions_display_names_the_bits` (single, several, unknown bit, empty); `reject_kind_texts`; `no_effect_texts`; `connect_error_rejected_text` | yes (the `Debug` text fails the table) | `Display` of `DenialKind` falls back to `{:?}`; the name printed; the subject dropped |
| T2 M1 | in `state/apply.rs`: `a_known_user_moved_to_an_unknown_channel_stays`, `a_new_user_in_an_unknown_channel_is_in_the_root`, `links_to_unknown_channels_are_dropped` (`links` and `links_add`), `a_link_to_a_known_channel_is_kept`; `channels_info`-shaped assertion: every user's channel resolves after any sequence of the test | yes | no filter on `links_add`; no filter on `links`; the root for a known user (if B05-5 A) |
| T3 B3 | `a_panicking_actor_aborts_the_connect_task` (a `Connector` whose future never completes and sets a flag in a drop guard; `Request::Panic` while `Connecting`; the flag is set) | yes (the flag stays unset with a bare `JoinHandle`) | `Drop` of `AbortOnDrop` does nothing |
| T4 B2 | `a_queued_pong_beats_a_simultaneous_fifth_tick` (paused clock: four keep-alive pings unanswered, the pong of the fourth queued in `inbound` exactly when the fifth tick is due; 64 iterations, each must stay connected); `a_shutdown_beats_ready_inbound` | yes: with the unbiased `select!` the first test fails with probability 1 − 2⁻⁶⁴ | `biased;` removed; keep-alive before inbound |
| T5 B1 | `set_bandwidth_reaches_a_voice_task_whose_queue_is_full_to_the_reserve` (the pattern of `a_full_command_channel_still_takes_a_crypt_setup_and_close`, `voice/task.rs:1213`) | yes | `notify` instead of `notify_control` |
| T6 B5 | `expired_keys_are_pruned` (test-only `key_count()`), `a_key_with_a_pending_slot_is_kept`, `pruning_keeps_the_count_of_other_keys` | yes (the count stays) | prune keys with pending slots; never prune |
| T7 B5 | `the_store_evicts_the_oldest_files_over_the_cap`, `a_read_hit_keeps_a_blob`, `the_cap_is_checked_at_start`, `none_keeps_every_file`; `validate` refuses `Some(0)` | `the_store_evicts...` fails (nothing evicted) | evict newest first; no `set_modified` on hit; no start scan |
| T8 M6 | in the fake: `a_bounded_inbound_queue_stalls_the_client_while_a_script_sleeps`; in `mumble-bot` (new `tests/backpressure.rs`): `a_stalled_server_backs_up_the_writer_and_every_command_still_gets_an_outcome` (fake with `inbound_frames(1)` and a small `stream_capacity`, a script sleep; commands sent during the stall end with the outcomes the lane rules give, `actor/commands.rs:150-180`: queued or `QueueFull`, never silence; after the sleep, every queued command gets its outcome; `Bot::state()` answers during the stall) | n/a (new capability) | the bounded option ignored (unbounded used) |
| T9 pin | the whole `mumble-bot` and `mumble-bot-fake` suites, unchanged counts (627 and 186 at `52a1616`, review "Esiti") | — | — |
| T10 helpers | `publish_crypt` equals the old field-by-field values (existing tests of ping stats); `the_handshake_crypt_setup_is_wiped_after_the_voice_session_starts` (test hook reading the outcome after `connected`) | — | wipe removed (test of the outcome) |
| T11 M2 | `tests/connect_loopback.rs`: existing tests kept; `a_tls_failure_spends_one_slot` (a TLS listener that presents a certificate the configured pin refuses; exactly one dated attempt in the budget); `a_tls_failure_is_not_retried_on_the_next_address` uses `localhost` only if it resolves to two addresses on the machine, otherwise it is skipped with a message (librumble tests the rule with fakes) | the first fails before T13 only in the pin sense; as a regression of M2 it is covered by librumble's tests | hook not run (slot dated at drop instead of at TCP: `every_connection_reserves_an_attempt_in_the_budget` checks the date) |
| T12 types | `pin_text_round_trips`, `pin_parse_errors` (missing prefix, bare hex, unknown algorithm, wrong length, upper case and `:` accepted), `server_trust_debug_shows_no_root_content`, `validate_refuses_empty_roots_and_nothing_trusted` | n/a | `FromStr` accepting a bare digest |
| T13 trust | `tests/server_trust.rs` (TLS loopback as in `connect_loopback.rs`): `no_pins_reports_first_use_with_the_presented_pin`; `a_configured_pin_is_reported_pinned`; `a_wrong_pin_refuses_before_any_mumble_byte` (the server side sees no `Version` frame; the error carries the presented pin equal to `CertificatePin` of the server's leaf); `a_valid_chain_is_pkix_without_pins` and `a_valid_chain_wins_over_a_wrong_pin` (fixtures below); `first_use_refuse_refuses_an_invalid_chain`; `a_refused_certificate_slow_retries` (paused clock, `RejectPolicy::SlowRetry` gives `max_delay`); `connection_info_carries_the_certificate` (via `Event::Connected`); `the_fake_reports_no_certificate` (`None`) | n/a (new capability) | classification skipped (always `FirstUse`); refusal mapped to plain `Tls` (pin lost); open configuration used when pins are set; fallback to open on a verifier build error |
| T14 conformance | `tests/conformance.rs`: `server_certificate_first_use_then_pinned_then_refused` (three connections: none → `FirstUse` with pin P; pins `[P]` → `Pinned`; pins `[sha256:00…00]` → `UntrustedCertificate { presented: P }`), budgeted like the others | — | — |

**Fixtures (T13).** The PKIX tests need a leaf valid for `127.0.0.1` (the loopback tests connect to the IP literal,
`tests/connect_loopback.rs:81-85`): a test CA and a leaf with `subjectAltName = IP:127.0.0.1`, made with the `openssl`
command line (a tool, not a dependency) by the recipe of `L06:WP-L06.md` "Test fixtures" with the SAN changed, valid for
100 years, committed as DER under `crates/mumble-bot/tests/fixtures/` with the recipe in its `README.md`. Non-secret,
throw-away.

### 5.3 Gates (every task)

`cargo fmt --check`; `CARGO_BUILD_JOBS=2 cargo clippy -p <crate> --all-targets -- -D warnings` for each crate touched;
`RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`; the tests of the task (`cargo test -p mumble-bot <filter>`); `cargo
deny check` on T9. Before opening the pull request: the whole `mumble-bot` suite and the whole `mumble-bot-fake` suite,
one after the other, with `CARGO_BUILD_JOBS=2`.

### 5.4 Murmur conformance (reviewer, once)

Required: M2 and the certificate check change the connection path (`CLAUDE.md`, "Commands": "only when a package
touches the connection, the keep-alive, voice or the connection budget"). The reviewer runs the whole conformance suite
against a disposable local Murmur container, with the new T14 test, following the command block of `CLAUDE.md`. Never
against a live server.

---

## 6. near (its own package, after this package's pull request is merged)

near changes nothing to keep compiling or to keep its behaviour: every addition is additive, `from_config` reads the
default trust, and the fake connectors keep `Connector::connect`. near's package then:

1. moves its `mumble-bot` and `mumble-bot-fake` pin and runs `near-mumble` and `near-mps` tests (LESSONS L15);
2. **announces the text change of M3** (the `PermissionDenied` text of MPS statuses and of the platform's `Denied`) in
   its changelog or ADR, as a change of protocol content towards the plugins;
3. **stores a pin per Mumble instance** (TOFU in its database): a column, read into `ServerTrust::pins` when the bot is
   spawned; written from `ConnectionInfo::server_certificate` when `trust` is `FirstUse` (and optionally `Pkix`);
4. handles `Event::ConnectFailed` with `ConnectError::UntrustedCertificate`: an instance status "certificate changed"
   carrying the presented pin, and an API (and frontend) action "accept this certificate" that stores it and restarts
   the client. That is a change of near's API and its own owner decision;
5. optionally supplies PKIX roots (B05-3 A): its own dependency decision (`webpki-roots` or the system store), with an
   ADR in near.

librumble's register already carries the near row (F-R1-10e, `L06:WP-L06.md` "Open items"); this package adds the
matching row in the bot's register (§12).

---

## 7. Cryptographic primitives (RFC 7696, near `WORKFLOW.md` "Crypto-agility")

| Primitive | Where chosen | Carried by the data | Replaced by |
| --- | --- | --- | --- |
| SHA-256 for certificate pins | `trust::PinAlgorithm` (one private `match` onto `mumble_client::tls::PinAlgorithm`, which names the implementation once, `aws-lc-rs`) | the `sha256:` prefix of every pin text; `CertificatePin::algorithm` | a new `PinAlgorithm` variant in librumble and in the bot; `ServerTrust::pin_algorithm` selects the reported one by configuration; stored pins keep their own prefix, so old and new coexist |
| PKIX signature algorithms | rustls's provider (`aws-lc-rs`), `WebPkiServerVerifier` built with `config.crypto_provider()` | the certificates | the provider's closed set, unchanged by this package |
| TLS key exchange and suites | unchanged: rustls `aws_lc_rs` + `prefer-post-quantum` (root `Cargo.toml:15`) | the handshake | F-B03-4 (upstream) |
| OCB2-AES128 voice keys (`CryptSetup`) | unchanged; this package only wipes copies (T10) | — | — |

The server chooses none of these: the pin algorithm and the roots come from the bot's configuration, a closed set.
SHA-1 is deliberately absent (ADR-0058).

---

## 8. Tasks

One implementer session each; `feat` for new public API (LESSONS L5); explicit `git add <path>`; push after every
commit. T0 waits for the owner's answers. **Parallel** marks tasks whose files are disjoint from the tasks marked with
the same letter; at most two agents compile at a time (machine budget).

| Task | Commit | Files | Tests | Needs | Parallel |
| --- | --- | --- | --- | --- | --- |
| **T0** | `docs(decisions): record the WP-B05 decisions in ADR-0014` | `docs/decisions/ADR-0014-librumble-bot.md` (dated amendment "2026-12-xx, WP-B05": the owner's answers to §10, the certificate policy, the select order); `docs/FOLLOW-UPS.md` (rows of §12, status *open, WP-B05*) | none (docs) | owner | — |
| **T1** M3 | `feat(command): describe denials, no-effect reasons and rejects in plain words` | `src/command.rs`, `src/ids.rs` (`Display for Permissions`), `src/connect.rs` (only the `Rejected` attribute and `Display for RejectKind`) | T1 row | T0 | a |
| **T2** M1 | `fix(state): ignore unknown channel ids in user states and links` | `src/state/apply.rs` | T2 row | T0 | a |
| **T3** B3 | `fix(actor): abort the connect task when the actor ends` | `src/task.rs` (new), `src/lib.rs` (`mod task`), `src/voice/source.rs`, `src/actor/mod.rs` | T3 row | T0 | b |
| **T4** B2 | `fix(actor): order the actor's select arms, inbound before the keep-alive` | `src/actor/live.rs`, `src/actor/mod.rs` | T4 row | T3 | — |
| **T5** B1 | `fix(voice): send the bandwidth on the control reserve` | `src/voice/mod.rs`, `src/actor/live.rs` (one line), `src/bot.rs` (doc) | T5 row | T4 | — |
| **T6** B5 | `fix(budget): prune addresses with no attempt in the window` | `src/budget.rs` | T6 row | T0 | a |
| **T7** B5 | `feat(blob-store): cap the on-disk blob cache per server` | `src/blob_store.rs`, `src/config.rs` (`ResourceLimits::blob_disk_bytes`, `validate`) | T7 row | T0 | b |
| **T8** M6 | `feat(fake): offer a bounded inbound queue` then `test(bot): show writer back-pressure against a stalled server` (two commits) | `crates/mumble-bot-fake/src/conn.rs`, `src/world.rs` (comments, builder option), its tests; `crates/mumble-bot/tests/backpressure.rs` | T8 row | T0 | c (only the fake commit; the bot test after T5) |
| **T9** pin | `build(deps): move librumble to <merge> (WP-L06)` | root `Cargo.toml`, `Cargo.lock` | whole suites, `cargo deny check` | WP-L06 merged; T1-T8 pushed | — |
| **T10** helpers | `refactor(voice): build the ping counters with PingStats::from and wipe CryptSetup copies` | `src/voice/task.rs`, `src/actor/mod.rs`, `src/io/writer.rs` | T10 row | T9 | — |
| **T11** M2 | `fix(connect): use librumble's address loop and budget hook` | `src/connect.rs`, `tests/connect_loopback.rs` | T11 row | T9 | — |
| **T12** types | `feat(trust): add certificate pins and the server trust configuration` | `src/trust.rs` (new), `src/lib.rs`, `src/config.rs` (`trust`, `with_trust`, `ConfigError::Trust`, `validate`) | T12 row | T9 | d |
| **T13** check | `feat(connect): verify and report the server certificate` | `src/connect.rs` (`Connected`, `connect_checked`, `TcpTlsConnector`), `src/actor/mod.rs` (`establish` via `connect_checked`, `retry_delay`), `src/state/mod.rs`, `src/state/apply.rs` (`from_handshake` takes the certificate), `src/config.rs` (`RejectPolicy` doc), `tests/server_trust.rs` (new), `tests/fixtures/` (CA, leaf, key, `README.md`) | T13 row | T11, T12 | — |
| **T14** conformance | `test(conformance): check the server certificate against Murmur` | `tests/conformance.rs` | compiles (`--no-run`); run by the reviewer | T13 | — |
| **T15** docs | `docs: record WP-B05` | `README.md` (trust section; snippets compile as doc tests), `src/lib.rs` doc (B11 is wave 1 only where this section is touched), `docs/WP-B05.md` (work log), `docs/FOLLOW-UPS.md` (close rows) | doc tests | T14 | — |

Order: T0; then T1, T2, T6 (group a) and T3, T7 (group b) and the fake commit of T8 (c) may run in parallel two at a
time; T4 after T3; T5 after T4; the bot test of T8 after T5; T9 when WP-L06 is merged; T10-T15 in order. T12 may be
prepared under the local `[patch]` in parallel with T10/T11 (d) but is committed after T9.

---

## 9. Risks

| Risk | Mitigation |
| --- | --- |
| WP-L06 changes in review (a renamed function, a moved error) | T10-T14 are developed against the patch and adjusted at T9; the plan cites the API as of `3030f9e`; the work log records any difference |
| WP-L06 merges late | T1-T8 do not depend on it and can be merged as a first pull request if the owner wants (a split, §10 does not ask: the default is one pull request) |
| `biased;` starves an arm | Order argued in §3.8; the two T4 tests; the reviewer looks at the order |
| A bot refuses a server whose certificate changed and stops talking until a human acts (B05-1 A) | That is the intended outcome; the error carries the presented pin; slow retry keeps checking; near's package shows the status |
| A public certificate expires or renews with a new key while near has no roots | Without roots there is no PKIX path, so a renewal is a change: refused under B05-1 A. near supplies roots (B05-3) or pins both certificates during a planned change |
| Post-hoc PKIX classification differs from the in-handshake decision | It never decides acceptance (§3.3.2); a difference only mislabels `Pkix` vs `FirstUse` on the open path; test `a_valid_chain_is_pkix_without_pins` |
| Disk cap evicts blobs other bots read | A miss is fetched again (existing rule); the cap is a configuration value |
| The M3 text change surprises MPS plugins | near announces it (§6); the Debug form was never a contract |
| Conformance needs Docker | Reviewer only, as for WP-B04 |

---

## 10. Decisions for the owner

### B05-1 — A changed certificate: neither a valid chain nor a configured pin (the owner's open question)

The server presented a certificate that the configured roots do not validate and that matches none of the pins near
gave the bot (it changed since near recorded it).

- **(A) Refuse and report. Recommended.** The TLS handshake is aborted before any Mumble byte: no password leaves. The
  error `ConnectError::UntrustedCertificate { presented, reason: Changed }` reaches near in `Event::ConnectFailed`;
  near shows "certificate changed" with the new fingerprint, and an administrator accepts it (near stores it and
  restarts the bot). The bot retries slowly (every `max_delay`, 60 s) in case the old certificate comes back. This is
  what the official client does: it never accepts a changed, invalid certificate without asking the person (§2.3); in
  near the administrator is that person.
  - Cost: a server that regenerates its self-signed certificate (a reinstall) stops the bot until someone clicks.
- **(B) Accept and report.** The bot connects anyway, reports `TrustBasis::Changed` (a fourth value) and near updates
  the pin or warns. Every connection is then exposed to an attacker in the network path who presents any certificate:
  the bot would send its password and access tokens to them. Pinning would only detect, never prevent.
- **(C) Configurable per bot, default A.** A `ServerTrust::on_change` switch. Not recommended: the switch can only
  weaken the check, and near's administrator already decides per instance by accepting the new pin.

### B05-2 — First connection: no pin and no valid chain

- **(A) Accept (TOFU) and report it as first use. Recommended**, as the owner indicated. The first connection has
  nothing to compare with; near records the fingerprint and from then on the bot is protected. The weakness is the
  first connection only (the SSH model).
- **(B) Refuse until an administrator enters a pin.** Safer for the first connection, but every self-signed server
  needs a manual step before the bot can connect.
- The bot offers both: `FirstUse::Accept` by default, `FirstUse::Refuse` for an instance near marks as strict. Unlike
  B05-1 (C), this switch only makes the check stronger, so it costs nothing in safety; near may never expose it.

### B05-3 — Where the PKIX trust anchors come from

PKIX needs a list of trusted certificate authorities.

- **(A) From the configuration (`ServerTrust::roots`), supplied by near. Recommended.** The bot adds no dependency;
  near chooses its root source with its own ADR. Without roots, everything goes through pins and TOFU, which suits
  self-signed Murmur servers (most of them).
- **(B) The bot depends on `webpki-roots`** (Mozilla's list compiled in; licence CDLA-Permissive-2.0; pure Rust data,
  musl-safe; maintained by the rustls team, a release follows Mozilla's list). Simple, but roots update only when the
  bot is rebuilt, and a new licence enters the tree.
- **(C) The bot depends on `rustls-native-certs`** (reads the system store; Apache-2.0 OR ISC OR MIT; musl-safe). The
  Alpine image then needs the `ca-certificates` package, and the result depends on the machine.
- Either B or C is a new dependency and needs an ADR; A defers the choice to near, where the image is built.

### B05-4 — How a successful connection reports the certificate

- **(A) A field `ConnectionInfo::server_certificate`, read from the state of `Event::Connected`. Recommended.** near
  already handles `Connected`; the value is also readable later through `Bot::state()`. Additive.
- **(B) Also a new event `Event::ServerCertificate { certificate }` before `Connected`**, or only on first use. One more
  event to handle; the information is the same.

### B05-5 — M1: a user state that names an unknown channel

- **(A) The rule of channels. Recommended.** A known user keeps its channel (the change is ignored and logged, as a
  channel's change to an unknown parent is); a new user goes to the root (as a new channel under an unknown parent
  does). Unknown link ids are dropped.
- **(B) Always the root**, as the review sketched: a known user jumps to the root, which near shows as a move nobody
  made.
- **(C) Drop the user.** The user disappears from the state although the server says it is connected.

### B05-6 — B2: the order of the actor's `select!`

- **(A) `biased;`, requests first, keep-alive last. Recommended.** Fixes F-B03-2 by construction, follows near's
  convention, and the untrusted server cannot delay a shutdown (§3.8).
- **(B) Stay unbiased; on `Tick::Dead`, first drain the inbound queue and re-check** (`KeepAlive::in_flight`,
  `lib:ping.rs:184`). Narrow fix, keeps random fairness, but adds a special path and leaves the convention unmet.
- **(C) Document the deviation only.** The window is one poll at the 25th second of silence.

### B05-7 — B5: the on-disk blob cache

- **(A) A size cap per server directory, default 256 MiB, oldest files removed first; `None` restores no limit.
  Recommended.** A near instance runs for months; the cap keeps the data directory bounded.
- **(B) An age limit** (remove files unused for N days at start). Bounded only in time, not in size.
- **(C) Keep it unbounded and register it as accepted** (as Python's SQLite file). No work; disk grows with every
  avatar ever seen.

### B05-8 — B1: `set_bandwidth`

- **(A) Send it on the control reserve and correct the doc. Recommended.** The command reaches a live voice task in
  every case except a stuck one, where the connection is ending anyway; the value is stored for the next connection.
- **(B) A new error or outcome "stored, not applied".** More precise, but a variant only reachable when the voice task
  is already broken, for a method near does not call.

### B05-9 — M6: the fake's unbounded channels

- **(A) A justification comment at both sites, an opt-in bounded inbound queue, and one back-pressure test.
  Recommended.** Closes the gap the review names (no test can show write back-pressure) at a small cost.
- **(B) Comments and the register only (`accepted`).**

### B05-10 — The small WP-L06 helpers

- **(A) Adopt them in T10. Recommended:** `PingStats::from` replaces a hand-built copy; wiping the `CryptSetup` copies
  the bot owns is what ADR-0058 D-9 asks of consumers.
- **(B) Leave them for a later package.**

### Dependencies

**None added.** `rustls` (`WebPkiServerVerifier`, `RootCertStore`) is already a direct dependency (root
`Cargo.toml:15`); `aws-lc-rs` and `zeroize` arrive only as edges of librumble's crates (ADR-0058). The `openssl` command
line is used once to make test fixtures, as librumble did; it is not a build or test dependency. B05-3 (B) or (C)
would add one, with an ADR.

---

## 11. Choices made without asking

- **The bot wraps `CertificatePin` and `PinParseError`** instead of re-exporting librumble's: one more conversion, but
  no new `mumble-client` type in the API (review M4). Alternative: re-export (cheaper now, one more item for wave 2).
- **`Connected` and a provided `Connector::connect_checked`** instead of a field of `Transport` (breaking, §3.3.3).
- **A refused certificate follows `on_reject`** like a configuration reject, rather than a new policy field.
- **No new task or channel** in the bot for the trust check (§3.11).
- **The arm order of B05-6 (A)** as argued; the adversary may propose another order.
- **`beautiful-rust` versus this repository:** the skill's advice on `expect` with a reason does not apply (repository
  rule: no `expect` outside tests); its advice to keep third-party types out of public APIs is followed for the pin
  type, but `rustls::RootCertStore` stays in `ServerTrust` because rustls is already in the API and a wrapper of a root
  store would copy rustls's API.

---

## 12. Register rows (T0 opens, T15 closes)

- Close with this package: F-R1-M1 (T2), F-R1-M2 and F-R1-W2 (T11), F-R1-M3 (T1), F-R1-M6 (T8), F-R1-B1 (T5),
  F-R1-B3 (T3), F-R1-B5 (T6, T7), F-B03-2 (T4).
- New, *upstream* (librumble): a helper that reports which path of `pin_or_pkix_server_certificate` accepted (pin or
  PKIX), to remove the bot's post-hoc PKIX run (§3.3.2).
- New, *upstream* (near): store a pin per instance, handle `UntrustedCertificate`, announce the M3 text change, choose
  PKIX roots (§6). Mirrors librumble's F-R1-10e.
- New, *open* (wave 2): fold `Connected` into `Transport` (`#[non_exhaustive]`) when wave 2 breaks the API anyway.
- Unchanged: F-R1-M4, -M5, -B4, -B6, -B7, -B8, -B9, -CR2, -A1..A5, -W1, -W3..W5, F-B03-4, F-B03-7, F-B04-1, F-B04-2.

---

## 13. Verification done while planning

- `git diff --stat 52a1616 7dbde07 -- crates` is empty: the review's line numbers hold at the base.
- The WP-L06 API was read at `3030f9e` (`connect.rs`, `connect/dial.rs`, `tls.rs`, `ping.rs`); signatures in §2.2 and
  §3.2 are copied from it.
- `rustls 0.23.48` exports `WebPkiServerVerifier` unconditionally (`webpki` is a non-optional dependency;
  `rustls:src/lib.rs:614`), so the post-hoc check needs no feature change.
- near's uses of the bot (`Transport` literals, `from_config`, `Denied` text, `Connected`) were read at `fac0b0c`.
- Murmur's synchronisation order (channels, links, users) was read from `Server::msgAuthenticate` on 2026-12-11.
- The official client's denial and reject texts were read from `mumble:src/mumble/Messages.cpp` (`msgPermissionDenied`,
  `msgReject`) on 2026-12-11.
- Nothing was compiled: another agent was building, and the plan needs no experiment.
