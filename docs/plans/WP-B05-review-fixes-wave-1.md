# WP-B05 — librumble-bot: review fixes, wave 1 (additive), server-certificate trust, librumble WP-L06 pin

**Status:** revision 3 (amendment of 2026-12-12: the four requests of near's WP-N31, tasks T16-T19), revision 2
**accepted by the owner on 2026-12-12**. The owner answered §10 on 2026-12-12 (recorded in
"Decisions" below and, by T0, in an amendment to ADR-0014). Revision 2 answers the adversarial review
(`docs/plans/WP-B05-review-fixes-wave-1.review.md`, `fa6163b`; §14) and asks the owner two small confirmations
(§10.2).
- Revision history:
  - revision 1 (`848eea5`, 2026-12-11): first plan;
  - revision 3 (2026-12-12, amendment): the owner widens the package with four requests of near's WP-N31 (plan rev. 2,
    commit `5752a299`, `docs/plans/WP-N31-certificate-acceptance.md` section 19): R1 a lossless certificate outcome
    (`Bot::watch_certificate`), R2 no pin in the generic failure record, R3 a pin remembered from a valid chain only
    classifies (`UntrustedReason::NoLongerValid`), R5 the conformance setup prints the server's pin. R4 is librumble
    documentation and belongs to a librumble package. New tasks T16-T19 (section "Amendment, revision 3" below);
  - revision 2 (2026-12-12): the owner's decisions; the review's findings X1-X16, all adopted; the certificate design
    gains the in-memory latch (X1, X2), the stop on a refused certificate (X3), a latest-value channel for the
    bandwidth (X5), a new arm order (X4), a sweep of unused server directories (X6), `ServerCertificate::new` (X7);
    a section "Package for near" (§6).

**Origin.** The Rust review of 2026-12-11 (`docs/reviews/2026-12-11-rust-review.md`) and its register rows
(`docs/FOLLOW-UPS.md`, rows F-R1-*). The owner split the fixes in two waves on 2026-12-11: wave 1 is additive where
possible, the breaking items (M4, B4, B6-B8) wait for wave 2, and A1 (the shared roster model) gets its own plan with an
ADR. This package is the bot's wave 1. Its librumble counterpart is WP-L06 (merged on librumble `main` at `27e057e`).

**Target repositories.**
- `librumble-bot`: a work branch from `main` `7dbde07` (the merge of #8; the code is that of `52a1616`, which the
  review read: `git diff --stat 52a1616 7dbde07 -- crates` is empty).
- librumble: not changed by this package. It consumes WP-L06 (`claude/vibrant-planck-m2scxi-wp-l06`, head `3030f9e`).
- near: not changed by this package; §6 lists what near's own package does after the bot's pull request is merged.
- rumble: out of scope. The owner wants the same certificate flow there; that is another session's package.

**Inputs.**
- This repository: `CLAUDE.md`; `docs/reviews/2026-12-11-rust-review.md` (M1-M6, B1-B12, A1-A5, W1-W5);
  `docs/FOLLOW-UPS.md`; `docs/decisions/ADR-0014-librumble-bot.md` and its amendments; `docs/plans/WP-B01-librumble-bot.md`
  (§3.6 for the blob store); `docs/plans/WP-B03-librumble-l03-alignment.md` (§3.4, §11 for F-B03-2); `docs/WP-B04.md`;
  the adversarial review of this plan (`fa6163b`).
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
| `X<n>` | finding `X<n>` of the adversarial review of this plan (`fa6163b`) |
| `mumble:` | `mumble-voip/mumble` `master`, read through the web on 2026-12-11, cited by function; and `mumble@ca092bfa` as cited by `L06:` §2.1 |
| `rustls:` | rustls 0.23.48 as locked (`~/.cargo/registry`) |

---

## Decisions

### The owner's decisions of 2026-12-11, respected here

| Topic | Owner's decision |
| --- | --- |
| Certificate trust | Like the official Mumble client: a valid PKIX chain is accepted, otherwise a pinned certificate. Bots have no interface, so they can accept certificates automatically: trust on first use (TOFU). Order: PKIX first, then TOFU. Pins are `sha256:<hex>` over the DER of the leaf certificate (ADR-0058 D-1 (d), D-2 (A), D-4 (A)) |
| Who stores pins | The bot stores nothing on disk. It receives pins from its configuration and reports the presented fingerprint, in the outcome of a connection and in the error of a refused one, so that near stores it per instance (near's database) |
| Waves | Wave 1 is additive where possible; M4, B4, B6-B8 are wave 2; A1 is a separate plan with an ADR |
| librumble policy | ADR-0058 D-14 (B): the library decides no policy; the bot and near decide it |

### The owner's decisions of 2026-12-12 (answers to §10 of revision 1 and to the review)

**Overall picture (owner).** near stores no server certificate today, and the Python Mello backend accepts any
certificate (owner's statement; `mello-backend` is not cloned on this machine, so it is not cited by line). The owner
wants the complete flow: a certificate without a valid chain is suspect (Murmur always generates a self-signed one when
none is configured), and a person must be able to accept it explicitly. The same holds for rumble, in another session.
Storage per instance, the Postgres schema change, the API and the frontend action are a near package (§6); the bot
provides the complete mechanism and stores nothing on disk.

| Id | Owner's decision (2026-12-12) | Where |
| --- | --- | --- |
| **B05-1** changed certificate (a pin is known, the chain is not valid, the fingerprint differs) | The bot refuses with `ConnectError::UntrustedCertificate`, which carries the presented fingerprint, and **does not retry**: it stops (X3), and does not restart by itself. A person accepts the new fingerprint in near, if they recognise it, and restarts the bot by hand (owner's decision: near does not restart it); the next start passes the new pin in the configuration | §3.3.4 |
| **B05-2** first use (no pin) | A per-instance policy in `BotConfig`, two values: `Accept` (accept, report the fingerprint, remember it in memory) and `Refuse` (refuse as in B05-1 and report the fingerprint, so a person accepts it in near before the password ever leaves). Without configuration the library behaves exactly as today (the change is additive); near will choose `Refuse` in its package | §3.3.1 |
| **X1** | The connector remembers in memory the pin it accepted and from then on uses the checked configuration. Documented: after a restart of near the protection rests only on the pins near passes | §3.3.2 |
| **X2** | A valid PKIX chain without pins is accepted, but the fingerprint is always reported, remembered in memory and flagged for near to store | §3.3.2, §6 |
| **B05-3** | PKIX roots come from near's configuration. No new dependency | §3.3.3 |
| **B05-4** | A field in `ConnectionInfo` and the constructor `ServerCertificate::new` (X7). Documented: a connector that wraps another must forward `connect_checked` | §3.3.3 |
| **B05-6 / X4** | `biased;` in the reviewer's order: the rare arms first (requests, tasks, keep-alive, timers), then inbound, voice and blob reads. F-B03-2 is fixed by draining inbound on `Tick::Dead`. A flood test is required | §3.8 |
| **B05-8 / X5** | A latest-value channel (`watch`) for the bandwidth | §3.7 |
| **B05-7 / X6** | A per-server cap plus a sweep, or a process-wide cap: the planner chooses and argues; X13's details fixed | §3.10 (chosen: per-server cap plus a sweep of unused server directories) |
| **B05-5, B05-9, B05-10** | As recommended; T10 with the full list of copies (X14) | §3.4, §3.6, §3.1 |
| **X8-X16** | All adopted | §14 |

### The remaining confirmations (§10.2), answered on 2026-12-12

| Id | Question | Owner's answer (2026-12-12, "as recommended") |
| --- | --- | --- |
| **B05-11** | "Without configuration, as today": the default `BotConfig::trust` is `None` (no check, no memory, no refusal; only the report). Does the in-memory latch of X1 apply only when a `ServerTrust` is set? | **Yes.** Without a trust configuration the bot accepts, reports the fingerprint as unverified and remembers nothing; it remembers the accepted pin in memory only when near passes a trust configuration. The owner's reason: there is no build or deploy until librumble, librumble-bot, near and rumble are all done, so the interim does not matter |
| **B05-12** | A later valid chain with a **different** pin replaces the remembered one (renewal, PKIX first)? | **Yes.** A PKIX-valid renewed certificate is accepted, and the remembered pin is replaced and reported, so that near stores it |

### Amendment, revision 3 (2026-12-12): the requests of near's WP-N31

The owner widened WP-B05 on 2026-12-12 with four requests of near's plan WP-N31 (rev. 2, section 19). They change
the certificate design of section 3.3 in the points below, and they are decided by the owner (R3 explicitly).

| Id | Owner's decision (2026-12-12) | Task |
| --- | --- | --- |
| **R1** | `Bot::watch_certificate(&self) -> tokio::sync::watch::Receiver<Option<CertificateOutcome>>` in `mumble_bot::trust`. `CertificateOutcome { attempt: u32, presented: CertificatePin, verdict: Verdict }` and `Verdict { Accepted(TrustBasis), Refused(UntrustedReason) }`, both `#[non_exhaustive]`. The actor writes with `send_replace` the outcome of every attempt in which it saw a certificate, **before** it broadcasts `Event::Connected` / `Event::ConnectFailed` and before the status becomes `Stopped`. A connector that reports no certificate writes nothing. A `watch` never lags and keeps its last value after the actor ends | T16 |
| **R1b** (near's review) | `CertificateOutcome` gains `seq: u64`, one more than the outcome it replaces and never reset: the deduplication key (`attempt` restarts from 1 after a stable connection, so a refusal after a reconnection can have the attempt of an earlier outcome). `Bot::watch_certificate()` returns a receiver on which `mark_changed()` was called when the current value is `Some`, so `changed()` fires for an outcome written before the caller subscribed; the signature of `spawn_with` does not change (it would break near) | T16 |
| **R2** | For `ConnectError::UntrustedCertificate` the generic `warn!` "connection attempt failed" does not print the error's text: it records `attempt` and `kind = "untrusted certificate"`. The details stay in the records of target `mumble_bot::trust` | T17 |
| **R3** | A pin remembered from a `Pkix` acceptance only **classifies**: it is not added to the pins of the checked configuration (librumble accepts a pinned leaf before PKIX, without validity, name or chain), so the next attempt needs a valid chain again. A refusal whose leaf equals that pin is `UntrustedReason::NoLongerValid`; another leaf stays `Changed`. The latch of a `FirstUse` acceptance is unchanged (an acceptance pin). B05-12 is unchanged. This replaces the second bullet of X2 ("a server that showed a valid chain once is held to its pin") | T18 |
| **R5** | `examples/conformance_setup.rs` prints `MUMBLE_BOT_MURMUR_PIN=sha256:<hex>`; the README exports it | T19 |
| R4 | Documentation of librumble (what a pin bypasses): not in this package, a librumble package | - |

Effects on section 3.3: in 3.3.1 the row "some | yes | yes | any" keeps its outcome, and a remembered `Pkix` pin is
not a "known pin" for the acceptance (it classifies); a refusal of the leaf of a remembered `Pkix` pin is `NoLongerValid`.
`UntrustedReason` gains `NoLongerValid` ("the certificate was valid before and its chain no longer validates"). The
latch holds `{ pin, kind: Classification | Acceptance, checked }`; a `Classification` latch builds its checked
configuration from the configured pins alone (roots kept), an `Acceptance` latch adds its pin as before.

Tests (new unless marked): T16 `a_refusal_after_a_stable_connection_has_a_greater_seq_with_the_same_attempt`, `an_outcome_written_before_the_receiver_was_taken_is_seen_by_changed`, `a_lagging_subscriber_still_reads_the_refusal` (the broadcast overflowed between refusal
and read), `the_outcome_is_readable_after_the_bot_stopped`, `the_outcome_precedes_connect_failed`,
`the_fake_writes_no_outcome`; T17 `a_refusal_is_logged_with_the_pin_only_under_the_trust_target` (a captured log of a
refused attempt); T18 `a_pkix_latched_leaf_whose_chain_stops_validating_is_refused_no_longer_valid`,
`a_pkix_latch_refuses_another_invalid_leaf_as_changed` (the X2 test, adjusted), `a_first_use_latch_still_accepts_its_leaf`;
T19 none (example; compiled by clippy).

## 1. Goal, scope and non-goals

### Goal

Fix the bot's wave-1 findings of the 2026-12-11 review without breaking `near-mumble`, verify the server certificate
with the tools of librumble L10, use librumble's address loop and budget hook (L9) instead of the bot's copy, and move
the librumble pin to the merge commit of WP-L06 (`27e057e`).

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
- **Storage of pins:** near's (its own package, §6). The bot has no file or database of certificates; it only remembers accepted pins in memory for the life of a connector (X1, §3.3.2).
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

- **WP-L06 is merged** on librumble `main` (Mello-Bot/librumble#11): merge commit
  **`27e057e010adca3a7d57b58dcf231ca53e066175`**. Between the reviewed head `3030f9e` and the merge there are three
  commits: `89d2202` `fix(tls): accept a colon in a pin only between bytes` (the parser of `CertificatePin`, which the
  bot's `FromStr` delegates to), `7aa6477` and `efcfdde` (documentation only). No signature this plan cites changed.
- **T9** moves the root `Cargo.toml` `rev` from `ac75709` to `27e057e` and runs `cargo update -p mumble-client`.
  Expected lockfile effect (ADR-0058 "Dependencies"): the three librumble git packages move; `mumble-client` gains an
  edge to `aws-lc-rs`, `mumble-proto` an edge to `zeroize`; no crates.io package is added. `cargo deny check` runs (if
  `cargo-deny` is not installed, the work log says so and the reviewer runs it).
- **Development needs no local `[patch]`**: the tasks that use WP-L06 (T10-T14) start after T9 on the real pin. A
  `[patch]` (uncommitted, `CLAUDE.md` "Co-developing with librumble") is only for intermediate checks against a librumble
  branch, if one is ever needed.
- **T10 (B05-10, X14)**: `publish_crypt` builds the counters with `PingStats::from(self.session.crypt_state())`
  (`bot:src/voice/task.rs:421-429`). The prost `CryptSetup` has `Zeroize` but no `Drop` (ADR-0058 D-9 (A)), so each copy
  the bot owns is wiped with an explicit `zeroize()` where it ends. The copies, found with `grep -n CryptSetup src/`:

  | Copy | Where it is created | Wiped |
  | --- | --- | --- |
  | `HandshakeOutcome::crypt_setup` | the handshake (`bot:src/connect.rs:429`) | by the actor after `Live::start` (`bot:src/actor/mod.rs:373`) |
  | `Message::CryptSetup` among the `early` messages | `bot:src/connect.rs:446-449` | by the actor after applying `early` (`bot:src/actor/mod.rs:335-351`) |
  | the inbound `Message::CryptSetup` of a live connection | the reader (`io/inbound.rs`) | by the actor after `forward_to_voice` and `state.apply` (`bot:src/actor/live.rs:374-395`, `:531-533`) |
  | the clone forwarded to the voice task, `VoiceCommand::CryptSetup(Box<_>)` | `bot:src/actor/live.rs:533` | by the voice task after `apply_crypt_setup_update` (`bot:src/voice/task.rs:357`, `:400-417`) |
  | the decrypt-IV reply and the resync request, `VoiceToActor::SendCryptSetup` → `WriterJob::CryptSetup` | `bot:src/voice/task.rs:405-408`, `:542` | by the writer after `send_raw` (`bot:src/io/writer.rs:133-134`); a job that the actor fails to queue (`bot:src/actor/live.rs:282-286`) is wiped there |

  A command dropped by a full channel (`try_send` error) is wiped through the error's `into_inner()` where the code
  already recovers it, otherwise it is freed unwiped: that residual is librumble's R-1 and F-R1-4b (read-path copies)
  and is named in the work log. Tests where a hook exists: the handshake outcome and the voice command (§5.2).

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
on first use, as SSH host keys (RFC 4251 §4.1: remember the first key, refuse a different one later); the official
client's combination, PKIX first (§2.3). librumble provides the parts (ADR-0058 D-1 (d)); the bot adds only the policy
an unattended client needs, which ADR-0058 D-14 (B) hands to it.

#### 3.3.1 The policy

`BotConfig::trust: Option<ServerTrust>`.

- **`None` (the default): exactly today's behaviour (B05-2, "additive").** The accept-any configuration
  (`mumble_client::tls::client_config()`, or the identity's), no refusal, no memory. The only addition is the report:
  `ConnectionInfo::server_certificate = Some(ServerCertificate { pin, trust: TrustBasis::NotChecked })`. B05-11 asks the
  owner to confirm that the latch is not part of the default.
- **`Some(trust)`: the owner's flow.** Acceptance is "valid PKIX chain **or** a known pin" (configured pins plus the
  pin the connector remembers, §3.3.2); otherwise `trust.first_use` decides when no pin is known, and a known pin that
  does not match means the certificate changed.

| Known pins (configured or remembered) | Roots | Chain valid for the host | Leaf matches a known pin | Outcome | Reported | Remembered |
| --- | --- | --- | --- | --- | --- | --- |
| none | none | — | — | `FirstUse::Accept`: accepted; `Refuse`: refused, bot stops | `FirstUse` / `UntrustedCertificate { reason: NotValid }` | the pin (if accepted) |
| none | yes | yes | — | accepted | `Pkix` | the pin (X2) |
| none | yes | no | — | `Accept`: accepted; `Refuse`: refused, bot stops | `FirstUse` / `UntrustedCertificate { reason: NotValid }` | the pin (if accepted) |
| some | yes | yes | any | accepted | `Pkix` (PKIX first, X8) | the pin, replacing a remembered one (B05-12) |
| some | none, or yes but invalid | no | yes | accepted | `Pinned` | unchanged |
| some | none, or yes but invalid | no | no | **refused, bot stops (B05-1)** | `UntrustedCertificate { reason: Changed }` | unchanged |

With `Some(trust)`, `FirstUse::Refuse`, no pins and no roots, every server is refused once with its fingerprint: that is
the intended "fetch the fingerprint, let a person accept it" flow, not a misconfiguration. Revision 1's
`TrustError::NothingTrusted` is therefore dropped.

**Residual of `FirstUse::Accept` (stated in the rustdoc, X2):** on the first connection of a connector (no pin known),
an attacker in the network path can present a self-signed certificate; it is accepted as `FirstUse` and the password
and tokens go to the attacker, even with roots configured (a public server is then "downgraded" to first use). This is
inherent to trust on first use; `FirstUse::Refuse`, which near will use, has no such window. near must also treat a
`FirstUse` report for an instance that already has a stored pin as an alarm, never as an update (§6).

#### 3.3.2 Where the check runs, and the in-memory latch (X1, X2)

Two kinds of TLS client configuration, built from the identity's configuration (or librumble's default) and shared by
the attempts through `Arc`:

- **checked**, used whenever the policy can refuse, that is whenever a pin is known or `FirstUse::Refuse` is set:
  - roots configured: `pin_or_pkix_server_certificate(config, known_pins, roots)` (pins may be empty, `lib:tls.rs:621`);
  - no roots, pins known: `pin_server_certificate(config, known_pins)`;
  - no roots, no pins, `Refuse`: `pin_server_certificate(config, vec![NO_MATCH])`, where `NO_MATCH` is the SHA-256 pin
    of 32 zero bytes. No certificate has that digest (finding one is a SHA-256 preimage), so the verifier refuses every
    certificate **inside the TLS handshake** and the refusal carries the presented pin. It exists because librumble's
    `pin_server_certificate` refuses an empty pin list (`NoPins`, fail-closed by design); a librumble helper "refuse
    every certificate and report it" is registered upstream (§12).
  A refusal happens inside the TLS handshake: nothing of the Mumble protocol is written, the password never leaves,
  and the client certificate is not sent (L06 §3.5; the review verified it in rustls, "Owner decisions: the adversary's
  position", "Refusal inside the handshake"). Session resumption cannot bypass it: rustls resumes only with the same
  verifier instance (`rustls:src/client/hs.rs:1136`, `:1182`), and each configuration has its own.
- **open**, used only when no pin is known and `FirstUse::Accept` is set: the base configuration (accept-any; the
  handshake signature is still verified).

**The latch.** `TcpTlsConnector` keeps, behind a `std::sync::Mutex` (never held across an `.await`), a map from the
server (`host` lower-cased, `port`) to `Latched { pin: CertificatePin, checked: Arc<rustls::ClientConfig> }`. After a
connection accepted as `FirstUse` or `Pkix` with a pin that is not configured, the connector builds the checked
configuration for configured pins plus that pin, and stores it. Every later attempt to that server uses it. So:

- a reconnect after a first use refuses a different, invalid certificate (`Changed`, the bot stops): X1;
- a server that showed a valid chain once is held to its pin too when a later chain is not valid: X2;
- a valid chain with a different pin is still accepted (PKIX first) and replaces the remembered pin (B05-12).

The latch is memory, not storage: it lives as long as the connector (near builds one per bot,
`near-mumble/src/lib.rs:52-54`) and is lost when near restarts or respawns the bot. **After a restart the protection
rests only on the pins near passes** (stated in the rustdoc of `ServerTrust` and in §6). The map is bounded by the
number of servers a connector is used for (one in near). Clones of a `TcpTlsConnector` share it (`Arc`).

**Classification** after a successful handshake (it never decides acceptance: on the checked path librumble's verifier
decided; on the open path the policy accepts by definition):
1. roots configured and `WebPkiServerVerifier::verify_server_cert` succeeds on the presented chain for the host (no
   OCSP, `UnixTime::now()`; `rustls:src/webpki/server_verifier.rs:232-239`) → `Pkix` (PKIX first, X8);
2. else the leaf matches a known pin (`CertificatePin::matches`) → `Pinned`;
3. else → `FirstUse` (reachable only on the open path).

A librumble helper reporting which path of `pin_or_pkix_server_certificate` accepted would remove the bot's second PKIX
run; registered upstream (§12).

#### 3.3.3 Public API (all additive)

New module `mumble_bot::trust` (`bot:src/trust.rs`):

```rust
/// The hash a [`CertificatePin`] is computed with. A closed set chosen by the configuration; the server has no say
/// in it (RFC 7696). Maps onto `mumble_client::tls::PinAlgorithm` in one private function.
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

/// What a bot does with a server for which it knows no pin and whose chain is not valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum FirstUse {
    /// Accept, report it as [`TrustBasis::FirstUse`] and remember the pin in memory (the default of
    /// `ServerTrust`). The password goes to a server that was not verified: see the type's documentation.
    #[default]
    Accept,
    /// Refuse it with [`UntrustedReason::NotValid`]; the presented pin is in the error and the bot stops.
    Refuse,
}

/// How a bot trusts the server certificate. Set in `BotConfig::trust`; `None` there means "no check" (today's
/// behaviour). The pins a connector accepts are remembered in memory for its lifetime only: after a restart the
/// protection rests on `pins` alone.
///
/// `Debug` prints the pins and the number of roots.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct ServerTrust {
    /// Pins of certificates accepted without a valid chain (several allow a planned change).
    pub pins: Vec<CertificatePin>,
    /// Trust anchors for PKIX validation; `None`: no PKIX path.
    pub roots: Option<Arc<rustls::RootCertStore>>,
    /// The rule for a server with no known pin and no valid chain.
    pub first_use: FirstUse,
    /// The algorithm of the presented pin the bot reports and remembers (default SHA-256).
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
    /// No `ServerTrust` is configured: every certificate is accepted, as without this module.
    NotChecked,
    /// The chain is valid for the host under the configured roots (reported first, even when a pin also matches).
    Pkix,
    /// The leaf matches a configured or remembered pin, and the chain is not valid (or no roots are configured).
    Pinned,
    /// No known pin, no valid chain: accepted by [`FirstUse::Accept`]. The consumer stores the pin.
    FirstUse,
}

/// The certificate a connected server presented.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerCertificate {
    /// The pin of the presented leaf, with [`ServerTrust::pin_algorithm`] (SHA-256 without a `ServerTrust`).
    pub pin: CertificatePin,
    /// Why it was accepted.
    pub trust: TrustBasis,
}
impl ServerCertificate {
    /// For connectors and tests outside this crate (X7).
    pub fn new(pin: CertificatePin, trust: TrustBasis) -> Self;
}

/// Why a server certificate was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UntrustedReason {
    /// A pin is known (configured or remembered), the leaf matches none, and the chain is not valid.
    Changed,
    /// No pin is known, the chain is not valid, and [`FirstUse::Refuse`] is set.
    NotValid,
}
impl fmt::Display for UntrustedReason {}

/// Why a [`ServerTrust`] cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum TrustError {
    /// `roots` holds no trust anchor (rustls's `VerifierBuilderError::NoRootAnchors`).
    EmptyRoots,
    /// rustls refused to build the PKIX verifier for another reason; its text. A string because
    /// `VerifierBuilderError` is neither `Clone` nor `PartialEq`, which `ConfigError` derives (`bot:src/config.rs:28`).
    Verifier(String),
}
```

**`PinAlgorithm` mapping (X9).** librumble's `PinAlgorithm` is `#[non_exhaustive]` (`lib:tls.rs:237-242`). The bot's
`FromStr` parses with librumble and then **refuses** a pin whose algorithm does not map to a bot variant
(`PinParseError::UnknownAlgorithm`), so every wrapped pin has a bot algorithm and the wildcard arm of the private map
from librumble to the bot is unreachable (a comment says why; no `unreachable!`, the arm returns the default and is
covered by a test that the parse refuses first).

Additions to existing types:

| Type | Addition | Why it is additive |
| --- | --- | --- |
| `config::BotConfig` | `pub trust: Option<ServerTrust>` (default `None`), `with_trust(self, ServerTrust)` | `#[non_exhaustive]` struct (`bot:src/config.rs:338-340`) |
| `config::ConfigError` | `Trust(TrustError)`; `validate` builds the checked configuration once on a throw-away base, so the error surfaces at `Bot::spawn` (X10) | `#[non_exhaustive]` enum (`:28-30`) |
| `connect::ConnectError` | `UntrustedCertificate { presented: CertificatePin, reason: UntrustedReason, #[source] source: Arc<io::Error> }`, text "the server certificate {presented} is not trusted: {reason}" | `#[non_exhaustive]` enum (`bot:src/connect.rs:127-129`); `Clone` kept (`Arc`) |
| `state::ConnectionInfo` | `pub server_certificate: Option<ServerCertificate>` (`None` for a connector that reports nothing, such as the fake) | `#[non_exhaustive]` struct (`bot:src/state/mod.rs:204-206`); its hand-written `Debug` gains the field |
| `connect::Connector` | provided method `connect_checked` (below) | a provided method; near's implementations keep compiling |
| `connect::CheckedTransport` | new struct, `#[non_exhaustive]`: `transport`, `certificate`; `CheckedTransport::new(transport)`, `with_certificate(self, ServerCertificate)` (X16: not `Connected`, which `Event` and `ConnectionStatus` use) | new type |
| `connect::TcpTlsConnector` | `with_trust(self, ServerTrust) -> Result<Self, ConfigError>`; `from_config` reads `config.trust` | new method; `from_config` keeps its signature |

```rust
/// A connected transport and what the connector learnt about the server's certificate.
#[derive(Debug)]
#[non_exhaustive]
pub struct CheckedTransport {
    pub transport: Transport,
    /// `None` when the connector reports nothing (an in-memory connector).
    pub certificate: Option<ServerCertificate>,
}

pub trait Connector: Send + Sync + 'static {
    fn connect<'a>(&'a self, server: &'a ServerAddress, budget: &'a ConnectionBudget)
        -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>>;

    /// Like [`Connector::connect`], with the certificate report. The bot calls this one. The default calls `connect`
    /// and reports no certificate; [`TcpTlsConnector`] implements it. **A connector that wraps another must forward
    /// this method** (not only `connect`), or the report, the refusal and the remembered pin of the inner connector are
    /// lost (X7).
    fn connect_checked<'a>(&'a self, server: &'a ServerAddress, budget: &'a ConnectionBudget)
        -> Pin<Box<dyn Future<Output = Result<CheckedTransport, ConnectError>> + Send + 'a>> {
        Box::pin(async move { self.connect(server, budget).await.map(CheckedTransport::new) })
    }
}
```

`TcpTlsConnector::connect` is `connect_checked` without the report, so both entry points run the same checks and the
same latch.

**Why a provided method instead of a `Transport` field:** `Transport` has public fields and no `#[non_exhaustive]`
(`bot:src/connect.rs:47-55`), and near builds it with struct literals in four test files (§2.4); a field is breaking.
The `AsyncStream` trait has a blanket impl (`:40-42`), so it cannot learn about TLS either. Wave 2 may fold
`CheckedTransport` into `Transport` (§12).

**Why the bot wraps `CertificatePin`:** the review's M4 asks for the bot's own types at the boundary; a re-export would
add one more `mumble-client` type to the bot's semver. `rustls::RootCertStore` is in the API like `rustls::ClientConfig`
already is (`Identity::tls_config`, `bot:src/identity.rs:88`).

#### 3.3.4 Errors, the stop, logs

- `from_link` maps `link::ConnectError::Tls(e)` whose `pin_mismatch()` is `Some(m)` to `UntrustedCertificate {
  presented: m.presented_pin(algorithm) (wrapped), reason, source: Arc::new(e) }`, `reason` = `Changed` when a pin was
  known for the attempt (configured or remembered), `NotValid` otherwise. The mismatch is read before `e` moves.
- **The bot stops (B05-1, X3).** `retry_delay` (`bot:src/actor/mod.rs:443-456`) returns `None` for
  `UntrustedCertificate`, whatever `ReconnectPolicy` says: the event is `ConnectFailed { retry_in: None, .. }`, the
  status becomes `Stopped`, and nothing more is attempted, so no budget slot and no Murmur-counted connection is spent
  on a server whose certificate a person must look at. With `Bot::connect` the first attempt's error goes to the caller
  as for any error (`:410-425`). The rustdoc of `ReconnectPolicy` says so. Restarting is near's (a person accepts the
  fingerprint in near and restarts the bot by hand; the next start carries the new pin).
- **Run-time configuration error (X10).** `validate` already built the checked configuration, so its failure at
  connect time is unreachable; the connector still keeps the error rather than falling back to the open configuration
  (fail closed), and `retry_delay` stops on `ConnectError::Config(ConfigError::Trust(_))` as well.
- **Logs:** `info!(pin = %pin, basis = ?basis, "server certificate accepted")` after the handshake; `warn!` with the
  presented pin and the reason on a refusal; `info!` when a pin is remembered. A pin is the hash of a public
  certificate, not a secret.

#### 3.3.5 The flow for near

near's side is §6. In short: near passes its stored pins (and, if it wants, roots) with `FirstUse::Refuse`; a refusal
with `NotValid` or `Changed` stops the bot and carries the fingerprint for a person to accept; on `Connected` near
stores the pin when the basis is `FirstUse` or `Pkix` (X2: mandatory, not optional), and raises an alarm on a
`FirstUse` for an instance that already has a pin (it must not happen; X1).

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
(`mumble:src/mumble/Messages.cpp`, `MainWindow::msgPermissionDenied` and `msgReject`) in the third person. **The bot adds no name of its own**: the channel or user name a `ChannelName`/`UserName` denial
carries is omitted (the crate's rule that user content is not logged; these texts end up in logs and in MPS statuses).
The server's `reason` is printed as the server sent it, as before; for `DenyType::Text` and for reasons written by
server scripts it may contain names (X11).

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
to the table's text. near announces it (§6). What the Python backend sent to plugins for a denial could not be checked here
(`mello-backend` is not cloned on this machine); WP-N31 compares (X11).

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

### 3.7 B1: `set_bandwidth` through a latest-value channel (T5, B05-8 owner: `watch`)

Revision 1 used the control reserve; the review showed that two bandwidth changes could take both reserved slots and
make a server `CryptSetup` be dropped (X5; the reserve is documented for `CryptSetup` and `Close` only,
`bot:src/voice/mod.rs:63-65`). The owner chose a latest-value channel:

- The actor owns a `tokio::sync::watch::Sender<u32>` for the bandwidth, created in `Actor::new` with
  `config.voice.bandwidth` and kept across connections (it replaces the plain field `bandwidth`,
  `bot:src/actor/mod.rs:139`). `SetBandwidth` calls `send_replace(bits_per_second)` and answers `Ok(())`
  (`bot:src/actor/live.rs:325-329` and the idle path `bot:src/actor/mod.rs:290-293`).
- Each voice task gets a `watch::Receiver<u32>` (`subscribe()`) in `ConnectionVoice`, reads the value when it starts
  (replacing `requested_bandwidth`), and has one more arm in its `biased` `select!` (`bot:src/voice/task.rs:309-330`),
  after the command arm: `changed()` → re-plan the bitrate as `VoiceCommand::Bandwidth` does today (`:353`).
- `VoiceCommand::Bandwidth` is removed (crate-private). The voice queue and its reserve then carry only what their
  documentation says.
- A watch never queues and never drops: repeated calls coalesce to the last value, and a voice task that is busy reads
  it on its next poll. The doc of `Bot::set_bandwidth` (`bot.rs:560-573`) stays true ("follows at once") and gains "a
  value set while a playback is being planned applies from the next frame".
- No new dependency (`tokio::sync` is already used).

### 3.8 B2: the actor's `select!` (T4, B05-6 owner: the reviewer's order)

`biased;` in the three `select!` of the actor. The rule (X4, the usual `biased` rule): **rarely-ready arms first,
high-volume arms last**, so that a stream of messages from the server can never starve the shutdown, the tasks or the
keep-alive.

| Loop | Order |
| --- | --- |
| `step_connected` (`bot:src/actor/live.rs:254-267`) | requests (shutdown), tasks, **keep-alive**, drain deadline, limiter, then **inbound**, voice, blob reads |
| `step_waiting` (`bot:src/actor/mod.rs:243`) | requests, then the retry timer |
| `step_connecting` (`bot:src/actor/mod.rs:257`) | requests, then the connect task |

- **Why the keep-alive before inbound (X4).** Murmur drops a client from which it received nothing for its timeout
  (30 s by default); the keep-alive ping is what the bot writes when it has no command. With inbound before the
  keep-alive, a long burst from a large server (inbound ready at every poll, up to `BATCH_LIMIT` = 64 messages per
  round, `bot:src/actor/live.rs:44`, refilled from `INBOUND_CAPACITY` = 256, `:32`) could keep the ping from being
  written until the server drops the bot.
- **F-B03-2 with this order.** The keep-alive arm now wins against a pong that is queued in the same poll, so the
  handler drains first: on `Tick::Dead`, the actor takes what `live.inbound` already holds with `try_recv`, at most
  `BATCH_LIMIT` items, through the normal `handle_inbound` path (which observes pongs into the `KeepAlive`), and tears
  the connection down only if `keepalive.in_flight()` (`lib:ping.rs:184`) is still at the limit. If a pong was among
  the drained items, the tick is treated as missed: no ping is sent for it, the next tick follows `ping_interval` later.
  The drain is bounded, never awaits, and touches only what is already queued.
- **Requests first.** They hold the shutdown (near's convention "biased, stop first") and come from the local process,
  through a bounded queue, at most `REQUEST_BATCH_LIMIT` (64) per round (`:41`, `:315-340`). An open-loop local producer
  can delay inbound processing, not the keep-alive; the rustdoc of `Bot` says that a caller that resends faster than
  answers arrive slows its own bot.
- The module doc of `actor::live` states the order and these reasons.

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
entry and lose the attempt; `date` tolerates a missing entry, `:182-193`, but the count would be wrong).

**Disk (T7, B05-7: the planner's choice, a per-server cap plus a sweep of unused server directories).**

Revision 1 claimed that a per-server cap "keeps the data directory bounded"; it does not (X6): 200 instances on 200
servers would hold 200 × the cap, and the directory of a server no bot uses any more is never touched again. Two ways
were open (owner, 2026-12-12):

- **(chosen) A cap per server directory and a sweep of server directories unused for 30 days.** Each store keeps
  owning exactly its server's directory, as today (`blob_store.rs:3-12`): no state shared between bots, no new task.
  The bound is honest and small in near's case: *(servers used by some bot in the last 30 days) × cap*. A server that
  is gone disappears after 30 days.
- (not chosen) **A process-wide cap across all server directories.** It bounds the total exactly, but eviction then
  needs one owner for the whole `blob_dir`: a process-global store task (like `ConnectionBudget::process_default`), shared
  by bots of different servers and fed by all of them, or a cross-bot lock. That changes the ownership model of the
  store (one task per bot, `actor/mod.rs:164-167`) for a bound near does not need: near's directory grows with the
  number of servers its administrators configure, which is small and visible.

Details (X13 included):

- `ResourceLimits::blob_disk_bytes: Option<u64>` (`#[non_exhaustive]` struct, `config.rs:284-311`), default
  `Some(256 MiB)`; `None` keeps the unbounded behaviour of WP-B01 (and no sweep). `validate` refuses `Some(0)`. Its
  rustdoc states the bound: per server directory, and server directories unused for 30 days are removed.
- **Size and eviction.** When the store task starts, it sums the sizes of the blob files of its server directory in the
  walk it already does for stale temporary files (`:146-174`). It adds each completed write and, when a write replaces
  an existing file of the same hash (written by another bot of the server, or after an unreadable file), subtracts the
  replaced file's size (one `metadata` before the `rename`). When the sum passes the cap, it removes blob files in
  order of oldest modification time until the sum is under **90 %** of the cap (the hysteresis is part of the
  contract: it keeps eviction from running at every write). Each eviction rescans the directory, so the stores of one
  server converge on the real size even though each sees only its own writes between scans.
- **Temporary files** (`*.tmp-*`) are neither counted nor evicted: they belong to a write in progress, possibly of
  another bot; the existing rule removes the ones older than one hour.
- **Read hits** set the file's modification time to now (`std::fs::File::set_modified` on a handle opened for the
  purpose, on the store task). A failure is ignored (debug log): the blob may then be evicted earlier, and is fetched
  again if needed.
- **The sweep.** Each server directory holds a marker file `.last-used`, excluded from size and eviction. The store
  touches it when it starts and then at most once an hour, on its next read or write. When it starts, the store lists
  the sibling server directories of `blob_dir` and removes those whose marker is older than 30 days, best effort, never its own. Only a directory with a marker
  **and** a name of the form of `server_dir_name` is removed (review 2026-12-12, A1): a directory's modification time
  changes only when entries are added or removed, not when its files are used, so it cannot say that nobody used the
  directory, and `blob_dir` may sit in a shared directory whose other subdirectories are not the bot's. A server
  directory made before the marker existed is kept. A bot that starts on a directory being removed loses at most a few
  blobs: writes recreate the directories (`blob_store.rs:230`) and a missing file is a miss, fetched again.
- A file removed while another bot reads it is a miss (the existing rule for unreadable files). Every file operation
  stays on the store task, never on the actor.
- The residual (the bound is per server, times the servers of the last 30 days) goes into the rustdoc and into
  `docs/FOLLOW-UPS.md` as *accepted*.

### 3.11 Concurrency, ownership, cancellation

- **New shared state:** the latch of `TcpTlsConnector` (§3.3.2): `Arc<std::sync::Mutex<HashMap<ServerKey, Latched>>>`,
  locked only to read or replace an entry (no `.await` under the lock; the checked configuration is built outside it
  and then inserted). The prepared TLS configurations and the PKIX verifier are immutable and shared through `Arc`.
- **New channel:** the bandwidth `watch` (§3.7): one sender in the actor, one receiver per voice task; it replaces a
  queued command, so the voice queue carries less.
- **No new task.** The certificate check runs in the connect task (spawned per attempt by the actor, under
  `AbortOnDrop`, §3.9). The blob sweep runs on the existing store task.
- **Cancellation:** dropping the connect future drops a pending reservation (cancel-safe, `budget.rs:113-117`), an unrun
  hook (the slot is dated) and the half-built TLS stream; no Mumble byte has been written before `establish` gets the
  stream. A latch is written only after a complete, accepted handshake, so a cancelled attempt remembers nothing.
- The fake gains one bounded channel, opt-in.

### 3.12 Public API diff

Only additions (§3.3.3) plus `Display` impls (§3.5) and `ResourceLimits::blob_disk_bytes` (§3.10). No signature
changes, no removed public item, no new required trait method. Behaviour changes are listed in §4. Every commit that
adds public API is `feat` (LESSONS L5); before T1, T7, T12 and T13 the implementer runs the whole `mumble-bot` suite once
(LESSONS L6; the API stays compatible, the run guards the doc tests of `README.md` and the integration tests that build
configurations).

## 4. Behaviour changes, one by one

| Change | Who sees it | Task |
| --- | --- | --- |
| A TLS error stops the address loop (one slot per attempt instead of one per address) | every bot on a dual-stack host with a TLS failure; near: fewer budget waits | T11 |
| A `UserState` to an unknown channel is ignored for a known user; unknown link ids are dropped | near: such a user stays in its channel instead of disappearing from `channels_info` | T2 |
| Denial, no-effect and reject texts are human text | near: the `PermissionDenied` text of MPS and of the platform | T1 |
| The bandwidth reaches the voice task through a `watch`, never dropped | nobody in near (it does not call `set_bandwidth`) | T5 |
| Arm order of the actor loop; a `Tick::Dead` first drains queued inbound | nobody, except that a queued pong is never lost to a fifth tick and a flood cannot delay the keep-alive | T4 |
| A panicking actor aborts its connect task | nobody in normal operation | T3 |
| Budget entries are pruned | nobody (memory only) | T6 |
| A server's blob directory is capped at 256 MiB by default; server directories unused for 30 days are removed | near: old blobs are fetched again after eviction | T7 |
| Every connection reports the server certificate's pin (`TrustBasis::NotChecked` without a `ServerTrust`) | near: a new field to read; nothing changes if it ignores it | T13 |
| With a `ServerTrust`: the certificate is checked, an accepted pin is remembered for the connector's life, a refused certificate stops the bot | near: only once its package sets `trust` (WP-N31) | T13 |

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
| T1 M3 | `denial_texts_are_human` (table over every `DenialKind`); `the_bot_adds_no_name_to_a_denial` (`ChannelName`/`UserName` with `name: Some("alice-secret")` and no reason); `permissions_display_names_the_bits` (single, several, unknown bit, empty); `reject_kind_texts`; `no_effect_texts`; `connect_error_rejected_text` | yes (the `Debug` text fails the table) | `Display` of `DenialKind` falls back to `{:?}`; the name printed; the subject dropped |
| T2 M1 | in `state/apply.rs`: `a_known_user_moved_to_an_unknown_channel_stays`, `a_new_user_in_an_unknown_channel_is_in_the_root`, `links_to_unknown_channels_are_dropped` (`links` and `links_add`), `a_link_to_a_known_channel_is_kept`; after every test, each user's channel resolves | yes | no filter on `links_add`; no filter on `links`; the root for a known user |
| T3 B3 | `a_panicking_actor_aborts_the_connect_task` (a `Connector` whose future never completes and sets a flag in a drop guard; `Request::Panic` while `Connecting`; the test **waits for the flag inside the runtime**, with a bounded paused-clock wait, before the test function returns, because dropping the runtime would drop the orphaned task and set the flag for the wrong reason, X15) | yes (the flag stays unset while the runtime lives) | `Drop` of `AbortOnDrop` does nothing |
| T4 B2 | `a_queued_pong_beats_a_simultaneous_fifth_tick` (paused clock: four keep-alive pings unanswered, the pong of the fourth queued in `inbound` when the fifth tick is due; 64 iterations, each stays connected); `a_flooding_server_does_not_stop_the_keep_alive` (paused clock; the inbound queue is kept full by the test for longer than three `ping_interval`s; a keep-alive ping is written at every interval, X4); `a_shutdown_beats_ready_inbound`; `a_dead_tick_without_a_queued_pong_still_tears_down` | the first fails with the unbiased `select!` (probability 1 − 2⁻⁶⁴); the flood test fails with inbound before the keep-alive | `biased;` removed; inbound before the keep-alive; no drain on `Tick::Dead`; drain that ignores `in_flight` |
| T5 B1 | `set_bandwidth_reaches_a_voice_task_whose_queue_is_full` (the queue filled down to the reserve, as in `a_full_command_channel_still_takes_a_crypt_setup_and_close`, `voice/task.rs:1213`); `two_bandwidth_changes_on_a_full_queue_do_not_take_the_crypt_setup_slot` (then a `CryptSetup` is still taken, X5); `bandwidth_changes_coalesce_to_the_last_value`; `a_bandwidth_set_while_disconnected_applies_on_connect` (existing behaviour kept) | the first fails (the command is dropped by `notify`) | the voice task ignores `changed()`; the start value read from the configuration instead of the watch |
| T6 B5 | `expired_keys_are_pruned` (test-only `key_count()`), `a_key_with_a_pending_slot_is_kept`, `pruning_keeps_the_count_of_other_keys` | yes (the count stays) | prune keys with pending slots; never prune |
| T7 B5 | `the_store_evicts_the_oldest_files_over_the_cap` (down to under 90 %); `a_read_hit_keeps_a_blob`; `the_cap_is_checked_at_start`; `temporary_files_are_neither_counted_nor_evicted`; `a_rewrite_of_the_same_hash_is_counted_once`; `only_a_marked_server_directory_unused_for_30_days_is_swept` (marker dated back with `set_modified`; an old directory with no marker, or with a foreign name, stays); `the_own_directory_is_never_swept`; `none_keeps_every_file_and_sweeps_nothing`; `validate` refuses `Some(0)` | `the_store_evicts...` fails (nothing evicted) | evict newest first; evict to just under the cap (hysteresis lost); no `set_modified` on hit; no start scan; `.tmp-` files evicted; replaced size not subtracted; sweep ignores the marker |
| T8 M6 | in the fake: `a_bounded_inbound_queue_stalls_the_client_while_a_script_sleeps`; in `mumble-bot` (new `tests/backpressure.rs`): `a_stalled_server_backs_up_the_writer_and_every_command_still_gets_an_outcome` (fake with `inbound_frames(1)` and a small `stream_capacity`, a script sleep; commands sent during the stall end with the outcomes the lane rules give, `actor/commands.rs:150-180`: queued or `QueueFull`, never silence; after the sleep, every queued command gets its outcome; `Bot::state()` answers during the stall) | n/a (new capability) | the bounded option ignored (unbounded used) |
| T9 pin | the whole `mumble-bot` and `mumble-bot-fake` suites, unchanged counts (627 and 186 at `52a1616`, review "Esiti") | — | — |
| T10 helpers | the existing ping-stats tests (`publish_crypt` equals the field-by-field values); `the_handshake_crypt_setup_is_wiped_after_the_voice_session_starts`; `a_forwarded_crypt_setup_is_wiped_after_it_is_applied` (voice-task test rig, `voice/task.rs:1213` pattern) | — | each wipe removed (one mutant per site that has a test) |
| T11 M2 | `tests/connect_loopback.rs`: the existing tests kept; `a_tls_failure_spends_one_slot` (a TLS listener whose handshake fails; exactly one dated attempt in the budget, dated at the TCP completion). The multi-address rule is librumble's and is tested there (`addresses_stop_after_a_tls_error`); revision 1's `localhost` test is dropped (X15) | covered by librumble's tests | hook not run (slot dated at drop instead of at TCP: `every_connection_reserves_an_attempt_in_the_budget` checks the date) |
| T12 types | `pin_text_round_trips`, `pin_parse_errors` (missing prefix, bare hex, unknown algorithm, wrong length, upper case and `:` between bytes accepted, a stray `:` refused as librumble `89d2202` does); `server_trust_debug_shows_no_root_content`; `validate_refuses_empty_roots`; `validate_accepts_refuse_without_pins_or_roots`; `a_pin_of_an_unmapped_algorithm_is_refused_by_from_str` (X9, through a test-only librumble value if one exists, otherwise by inspection: the wildcard arm is documented) | n/a | `FromStr` accepting a bare digest |
| T13 trust | `tests/server_trust.rs` (TLS loopback as in `connect_loopback.rs`): `without_trust_every_certificate_is_accepted_and_reported_not_checked`; `first_use_accept_reports_first_use_with_the_presented_pin`; **`a_reconnect_after_first_use_refuses_another_certificate`** (X1: the server swaps its certificate, the bot is disconnected, the reconnect is refused with `Changed` and the bot stops); `a_configured_pin_is_reported_pinned`; `a_wrong_pin_refuses_before_any_mumble_byte` (the server side reads no `Version` frame; the error's `presented` equals the pin of the server's leaf); `first_use_refuse_refuses_and_reports_without_pins_or_roots` (the `NO_MATCH` path); `a_valid_chain_is_pkix_without_pins`; `a_valid_chain_that_is_also_pinned_reports_pkix` (X8); `a_valid_chain_wins_over_a_wrong_pin`; **`a_pkix_server_that_presents_an_invalid_chain_after_a_latch_is_refused`** (X2); `a_renewed_valid_chain_replaces_the_remembered_pin` (B05-12); **`a_refused_certificate_makes_exactly_one_attempt`** (X3: paused clock, `ReconnectPolicy` default, no second `Connecting` event after an hour, status `Stopped`); `connection_info_carries_the_certificate` (via `Event::Connected`); **`a_custom_connector_reports_its_certificate`** (X7: a connector outside the crate overrides `connect_checked` with `ServerCertificate::new`; near's case); `the_fake_reports_no_certificate` (`None`) | n/a (new capability) | classification skipped (always `FirstUse`); PKIX checked after the pin (X8); refusal mapped to plain `Tls` (pin lost); open configuration used when a pin is known; latch not written; latch written on a refused attempt; retry after a refusal; fallback to open on a verifier build error |
| T14 conformance | `tests/conformance.rs`: `server_certificate_first_use_then_pinned_then_refused`, each step with `Bot::connect` (first attempt, never a retry, X15): no `ServerTrust` → `NotChecked` with pin P; `ServerTrust` with pins `[P]` → `Pinned`; pins `[sha256:00…00]` → `UntrustedCertificate { presented: P, reason: Changed }`. Three Murmur-counted connections, through the suite's budget, counted in the suite's ban budget | — | — |

**Fixtures (T13).** The PKIX tests need a leaf valid for `127.0.0.1` (the loopback tests connect to the IP literal,
`tests/connect_loopback.rs:81-85`): a test CA and a leaf with `subjectAltName = IP:127.0.0.1`, plus a second self-signed
leaf for the swap tests, made with the `openssl` command line (a tool, not a dependency) by the recipe of
`L06:WP-L06.md` "Test fixtures" with the SAN changed, valid for 100 years, committed as DER under
`crates/mumble-bot/tests/fixtures/` with the recipe in its `README.md`. Non-secret, throw-away.

### 5.3 Gates (every task)

`cargo fmt --check`; `CARGO_BUILD_JOBS=2 cargo clippy -p <crate> --all-targets -- -D warnings` for each crate touched;
`RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`; the tests of the task (`cargo test -p mumble-bot <filter>`); `cargo
deny check` on T9. Before opening the pull request: the whole `mumble-bot` suite and the whole `mumble-bot-fake` suite,
one after the other, with `CARGO_BUILD_JOBS=2`.

### 5.4 Murmur conformance (reviewer, once)

Required: M2 and the certificate check change the connection path (`CLAUDE.md`, "Commands": "only when a package
touches the connection, the keep-alive, voice or the connection budget"). The reviewer runs the whole conformance suite
against a disposable local Murmur container, with the new T14 test, following the command block of `CLAUDE.md`. Never
against a live server. T14 adds three connections; the reviewer checks that the suite stays inside Murmur's ban rule
(the budget of the suite, `--test-threads=1`).

---

## 6. Package for near (WP-N31, after this package's pull request is merged)

near keeps compiling and keeps its behaviour without any change: every addition is additive, `from_config` reads
`trust: None` by default, and the fake connectors keep `Connector::connect`. The owner registered near's package as
**WP-N31**. What it has to do (its own plan, decisions and ADRs; listed here so the owner sees the whole chain):

1. **Move the `mumble-bot` and `mumble-bot-fake` pin** to the merge of this package and run the `near-mumble` and
   `near-mps` tests (LESSONS L15).
2. **Schema: a pin per instance.** A column of the Mumble instance (or a small table keyed by instance, with the date
   and the basis of the last report) holding the accepted pin in text form (`sha256:<hex>`, validated with
   `CertificatePin::from_str`). A Postgres schema change: the owner approves it in WP-N31.
3. **First-use policy:** near passes `ServerTrust { pins: [stored pin], first_use: Refuse, .. }` for every instance
   (owner, 2026-12-12), and optionally roots (item 8). No password leaves for a server a person has not accepted.
4. **Status "certificate to accept" / "certificate changed".** On `Event::ConnectFailed` with
   `ConnectError::UntrustedCertificate { presented, reason }` the bot has stopped (§3.3.4). near shows the instance as
   "certificate to accept" (`NotValid`, no pin yet) or "certificate changed" (`Changed`), with the presented
   fingerprint, in the client API and the frontend.
5. **Acceptance API for the frontend.** An action "accept this certificate" that stores the presented pin for the
   instance (replacing the old one after a change); it does **not** restart the bot: the user restarts it by hand (owner's decision), and the next start passes the new pin. Only an authenticated administrator
   may call it; the request carries the pin the person saw, and near accepts it only if it equals the last presented
   pin it recorded (no blind acceptance).
6. **Store on success.** On `Event::Connected`, read `state.connection().server_certificate`: on `FirstUse` or `Pkix`
   store the pin (X2: mandatory, so that the next spawn is protected); on `Pinned` nothing; on `NotChecked` nothing
   (no `ServerTrust`).
7. **Alarm.** A `FirstUse` report for an instance that already has a stored pin cannot happen under this design (near
   passed the pin, so the bot would have refused): near logs an alarm and **never** overwrites the stored pin from it
   (X1).
8. **Optional PKIX roots** (`webpki-roots` or the system store): near's own dependency decision with an ADR (B05-3).
9. **The M3 text change.** The `PermissionDenied` text of MPS statuses and of the platform's `Denied` becomes human
   text; near announces it to plugin authors (changelog or ADR). What the Python backend sent for a denial was not
   checked here (no checkout); WP-N31 compares.
10. **Restart and memory.** The bot's in-memory latch is lost when near restarts or respawns a bot: from then on the
    protection rests only on the pins near stored (items 2, 6). near therefore stores before it relies on the latch.

librumble's register carries the near row F-R1-10e (`L06:WP-L06.md` "Open items"); the bot's register gets the matching
row (§12).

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
commit. **Parallel** marks tasks whose files are disjoint from the other tasks marked with the same letter; at most two
agents compile at a time (machine budget).

| Task | Commit | Files | Tests | Needs | Parallel |
| --- | --- | --- | --- | --- | --- |
| **T0** | `docs(decisions): record the WP-B05 decisions in ADR-0014` | `docs/decisions/ADR-0014-librumble-bot.md` (dated amendment "2026-12-12, WP-B05": the owner's decisions of 2026-12-11 and 2026-12-12 as in "Decisions", the answers to B05-11 and B05-12, the certificate policy of §3.3.1, the latch and its limit, the stop on a refused certificate, the arm order of §3.8, the bandwidth `watch`, the disk bound of §3.10); `docs/FOLLOW-UPS.md` (rows of §12) | none (docs) | owner's answers to §10.2 | — |
| **T1** M3 | `feat(command): describe denials, no-effect reasons and rejects in plain words` | `src/command.rs`, `src/ids.rs` (`Display for Permissions`), `src/connect.rs` (only the `Rejected` attribute and `Display for RejectKind`) | T1 row | T0 | a |
| **T2** M1 | `fix(state): ignore unknown channel ids in user states and links` | `src/state/apply.rs` | T2 row | T0 | a |
| **T3** B3 | `fix(actor): abort the connect task when the actor ends` | `src/task.rs` (new), `src/lib.rs` (`mod task`), `src/voice/source.rs`, `src/actor/mod.rs` | T3 row | T0 | b |
| **T4** B2 | `fix(actor): order the select arms, keep-alive before inbound, and drain inbound on a dead tick` | `src/actor/live.rs`, `src/actor/mod.rs` | T4 row | T3 | — |
| **T5** B1 | `fix(voice): deliver the bandwidth through a watch channel` | `src/actor/mod.rs`, `src/actor/live.rs`, `src/voice/mod.rs`, `src/voice/task.rs`, `src/bot.rs` (doc) | T5 row | T4 | — |
| **T6** B5 | `fix(budget): prune addresses with no attempt in the window` | `src/budget.rs` | T6 row | T0 | a |
| **T7** B5 | `feat(blob-store): cap each server's blob directory and sweep unused ones` | `src/blob_store.rs`, `src/config.rs` (`ResourceLimits::blob_disk_bytes`, `validate`), `src/actor/mod.rs` (the `BlobStore::spawn` call, `:164-167`, X12) | T7 row | T5 (shares `actor/mod.rs` with T3-T5) | with T1, T2, T6 only |
| **T8** M6 | `feat(fake): offer a bounded inbound queue` then `test(bot): show writer back-pressure against a stalled server` (two commits) | `crates/mumble-bot-fake/src/conn.rs`, `src/world.rs` (comments, builder option), its tests; `crates/mumble-bot/tests/backpressure.rs` | T8 row | T0; the bot test after T5 | c (the fake commit) |
| **T9** pin | `build(deps): move librumble to 27e057e (WP-L06)` | root `Cargo.toml`, `Cargo.lock` | whole suites, `cargo deny check` | T1-T8 merged into the branch | — |
| **T10** helpers | `refactor(voice): build the ping counters with PingStats::from and wipe CryptSetup copies` | `src/voice/task.rs`, `src/actor/mod.rs`, `src/actor/live.rs`, `src/io/writer.rs` | T10 row | T9 | — |
| **T11** M2 | `fix(connect): use librumble's address loop and budget hook` | `src/connect.rs`, `tests/connect_loopback.rs` | T11 row | T9 | d (with T12) |
| **T12** types | `feat(trust): add certificate pins and the server trust configuration` | `src/trust.rs` (new), `src/lib.rs`, `src/config.rs` (`trust`, `with_trust`, `ConfigError::Trust`, `validate`) | T12 row | T9 | d (with T11) |
| **T13** check | `feat(connect): verify, remember and report the server certificate` | `src/connect.rs` (`CheckedTransport`, `connect_checked`, `TcpTlsConnector`, latch), `src/actor/mod.rs` (`establish` via `connect_checked`, `retry_delay`), `src/state/mod.rs`, `src/state/apply.rs` (`from_handshake` takes the certificate), `src/config.rs` (`ReconnectPolicy` doc), `tests/server_trust.rs` (new), `tests/fixtures/` (CA, leaves, keys, `README.md`) | T13 row | T10, T11, T12 | — |
| **T16** R1 | `feat(trust): publish the outcome of each certificate check through a watch channel` | `src/trust.rs` (`CertificateOutcome`, `Verdict`), `src/bot.rs` (`watch_certificate`), `src/actor/mod.rs`, `src/connect.rs` (the refused attempt's certificate reaches the actor), `tests/server_trust.rs` | T16 tests | T13 | - |
| **T17** R2 | `fix(actor): keep the pin out of the generic connection failure record` | `src/actor/mod.rs`, a test with a log capture | T17 test | T13 | - |
| **T18** R3 | `feat(trust): let a pin remembered from a valid chain only classify` | `src/trust.rs`, `src/connect.rs`, `tests/server_trust.rs` | T18 tests | T13 | - |
| **T19** R5 | `feat(example): print the server pin in the conformance setup` | `crates/mumble-bot/examples/conformance_setup.rs`, `README.md` | compiles | T13 | - |
| **T14** conformance | `test(conformance): check the server certificate against Murmur` | `tests/conformance.rs` | compiles (`--no-run`); run by the reviewer | T13 | — |
| **T15** docs | `docs: record WP-B05` | `README.md` (trust section; snippets compile as doc tests), `src/lib.rs` doc where touched, `docs/WP-B05.md` (work log), `docs/FOLLOW-UPS.md` (close rows) | doc tests | T14 | — |

Order: T0; then T1, T2, T6 (group a) in parallel with T3 (b) and with the fake commit of T8 (c), two at a time; T4
after T3; T5 after T4; T7 after T5 (it may run in parallel with any of T1, T2, T6 still open); the bot test of T8 after
T5; T9 (WP-L06 is merged, so it can come as soon as T1-T8 are in); T10; T11 and T12 in parallel (d: disjoint files);
T13; T16, T17, T18, T19 (revision 3, in this order, all after T13); T14; T15.

---

## 9. Risks

| Risk | Mitigation |
| --- | --- |
| A refused certificate stops a bot until a person acts (B05-1) | Intended; the error carries the fingerprint; WP-N31 shows the status and offers the acceptance |
| `FirstUse::Accept` sends the password to an unverified server on the first connection of a connector | Stated in the rustdoc (§3.3.1); near uses `FirstUse::Refuse` (§6 item 3) |
| The latch is lost when near restarts | Stated (§3.3.2); near stores the pin on `FirstUse`/`Pkix` before relying on it (§6 items 6, 10) |
| A public certificate renews with a new key while near has no roots | Without roots a renewal is a change: refused. near supplies roots (§6 item 8) or pins both certificates during a planned change |
| Post-hoc PKIX classification differs from the in-handshake decision | It never decides acceptance (§3.3.2); a difference only mislabels the basis; tests `a_valid_chain_is_pkix_without_pins`, `a_valid_chain_that_is_also_pinned_reports_pkix` |
| The `NO_MATCH` pin | A SHA-256 preimage of 32 zero bytes is infeasible; the constant is named and documented; an upstream helper is registered (§12) |
| `biased;` starves an arm | Order of §3.8 (rare arms first); the flood test; `Tick::Dead` drains inbound |
| Disk sweep removes a directory a bot is starting on | Writes recreate directories; misses are fetched again; the marker is touched hourly by every running store |
| The M3 text change surprises MPS plugins | near announces it (§6 item 9) |
| Conformance needs Docker | Reviewer only, as for WP-B04 |

---

## 10. Decisions for the owner

### 10.1 Answered on 2026-12-12

The options of revision 1 and the owner's answers ("Decisions" at the top):

| Id | Options of revision 1 | Recommendation (rev. 1) | Owner's answer |
| --- | --- | --- | --- |
| B05-1 changed certificate | (A) refuse and report; (B) accept and report; (C) a per-bot switch | A with slow retry | **A, and the bot stops: no retry, no restart by itself** (X3) |
| B05-2 first use | (A) accept (TOFU); (B) refuse until a pin is entered; both via `FirstUse` | A | **Both values per instance; without configuration as today; near will choose `Refuse`**; with `Accept` the pin is remembered in memory (X1) |
| B05-3 roots | (A) from the configuration; (B) `webpki-roots`; (C) `rustls-native-certs` | A | **A** |
| B05-4 report | (A) `ConnectionInfo` field; (B) also an event | A | **A**, plus `ServerCertificate::new` and the forwarding rule for wrappers (X7) |
| B05-5 M1 | (A) the rule of channels; (B) always the root; (C) drop the user | A | **A** |
| B05-6 select order | (A) biased, requests first, keep-alive last; (B) drain on `Tick::Dead`; (C) document only | A | **biased in the reviewer's order, plus the drain of B** (X4) |
| B05-7 disk | (A) per-server cap; (B) age limit; (C) unbounded, accepted | A | **a per-server cap plus a sweep, or a process-wide cap: the planner chooses** → per-server cap plus a 30-day sweep of unused server directories (§3.10) |
| B05-8 bandwidth | (A) control reserve; (B) a new outcome | A | **a `watch` channel** (X5) |
| B05-9 fake | (A) comments, opt-in bounded queue, test; (B) comments only | A | **A** |
| B05-10 WP-L06 helpers | (A) adopt; (B) later | A | **A**, with the full list of copies (X14) |

### 10.2 Two confirmations, answered on 2026-12-12 ("as recommended", see "Decisions")

#### B05-11 — Is the in-memory latch part of "without configuration, as today"?

The owner asked for two things that meet at the default: "without configuration the library behaves exactly as today"
and "the connector remembers the accepted pin in memory" (X1). If the latch also applied without configuration, a bot
whose server regenerates its certificate while the bot runs would be refused on its next reconnect, which it is not
today.

- **(A) The latch applies only when a `ServerTrust` is set. Recommended.** Without configuration nothing is checked or
  remembered; the pin is only reported (`TrustBasis::NotChecked`). near sets a `ServerTrust` for every instance in
  WP-N31, so near gets the latch.
- (B) The latch applies always: safer for other users of the library, but a behaviour change of the default.

#### B05-12 — A valid chain with a different pin, after a pin was remembered

A server with a public certificate (valid chain) renews it; the new certificate has a different fingerprint.

- **(A) Accept it (the chain is valid, PKIX first) and remember the new pin in place of the old one; near stores it.
  Recommended.** This is the official client's rule: a valid chain is accepted silently.
- (B) Accept it but keep the old remembered pin. A later invalid chain with the new fingerprint would then be refused,
  although near already stores the new one.

### Dependencies

**None added.** `rustls` (`WebPkiServerVerifier`, `RootCertStore`) is already a direct dependency (root
`Cargo.toml:15`); `tokio::sync::watch` is in `tokio`'s `sync` feature, already enabled (`crates/mumble-bot/Cargo.toml:15`);
`aws-lc-rs` and `zeroize` arrive only as edges of librumble's crates (ADR-0058). The `openssl` command line is used once
to make test fixtures; it is not a build or test dependency.

---

## 11. Choices made without asking

- **The bot wraps `CertificatePin` and `PinParseError`** instead of re-exporting librumble's (review M4).
- **`CheckedTransport` and a provided `Connector::connect_checked`** instead of a field of `Transport` (breaking,
  §3.3.3); named `CheckedTransport`, not `Connected` (X16).
- **`NO_MATCH`**, a pin no certificate has, for `FirstUse::Refuse` without pins or roots (§3.3.2), until librumble
  offers a "refuse and report" verifier.
- **The latch is keyed by server** (`host`, `port`), so a connector shared by several bots of different servers stays
  correct.
- **B05-7:** per-server cap plus a 30-day sweep rather than a process-wide cap (§3.10).
- **A dead tick after a drained pong is a missed tick** (no ping for it), §3.8.
- **`beautiful-rust` versus this repository:** the skill's advice on `expect` with a reason does not apply (repository
  rule: no `expect` outside tests); its advice to keep third-party types out of public APIs is followed for the pin
  type, but `rustls::RootCertStore` stays in `ServerTrust` because rustls is already in the API.

---

## 12. Register rows (T0 opens, T15 closes)

- Close with this package: F-R1-M1 (T2), F-R1-M2 and F-R1-W2 (T11), F-R1-M3 (T1), F-R1-M6 (T8), F-R1-B1 (T5),
  F-R1-B3 (T3), F-R1-B5 (T6, T7), F-B03-2 (T4).
- New, *accepted*: the blob disk bound is per server directory, times the servers used in the last 30 days (§3.10).
- New, *accepted*: `FirstUse::Accept` trusts the first certificate a connector sees; the latch is memory only
  (§3.3.1, §3.3.2).
- New, *upstream* (librumble): a verifier helper that reports which path accepted (pin or PKIX), to remove the bot's
  post-hoc PKIX run; a "refuse every certificate and report it" verifier, to remove `NO_MATCH` (§3.3.2).
- New, *upstream* (near, WP-N31): the items of §6. Mirrors librumble's F-R1-10e.
- New, *open* (wave 2): fold `CheckedTransport` into `Transport` (`#[non_exhaustive]`) when wave 2 breaks the API.
- Unchanged: F-R1-M4, -M5, -B4, -B6, -B7, -B8, -B9, -CR2, -A1..A5, -W1, -W3..W5, F-B03-4, F-B03-7, F-B04-1, F-B04-2.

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
- WP-L06's merge `27e057e` was fetched on 2026-12-12: three commits after `3030f9e` (`89d2202` pin parser, two of
  documentation); no cited signature changed.
- The code sites of revision 2 (bandwidth field, `CryptSetup` copies, `select!` of the voice task, blob directory
  creation, batch limits) were re-read at `7dbde07`.
- Nothing was compiled: another agent was building, and the plan needs no experiment.

---

## 14. Response to the review (`fa6163b`)

Every finding is adopted; none is rebutted.

| Finding | Severity | Response | Where |
| --- | --- | --- | --- |
| X1 TOFU protects nothing across reconnects | blocker | **Adopted (owner).** The connector remembers the accepted pin in memory, keyed by server, and uses the checked configuration from then on; the limit after a restart is documented; near never overwrites a stored pin from a `FirstUse` and treats it as an alarm. Test `a_reconnect_after_first_use_refuses_another_certificate` | §3.3.1, §3.3.2, §6 items 7, 10 |
| X2 roots without pins only label | major | **Adopted (owner).** The pin is reported and remembered on `Pkix` too, and storing it is mandatory for near; the residual of `FirstUse::Accept` (downgrade on the first connection) is stated; near uses `Refuse`. Test `a_pkix_server_that_presents_an_invalid_chain_after_a_latch_is_refused` | §3.3.1, §3.3.2, §6 item 6 |
| X3 slow retry exhausts the budget | major | **Adopted (owner).** A refused certificate stops the bot, whatever the reconnect policy; "without spending the budget" removed. Test `a_refused_certificate_makes_exactly_one_attempt` | §3.3.4 |
| X4 keep-alive last risks the server's timeout | major | **Adopted (owner).** Rare arms first (requests, tasks, keep-alive, timers), then inbound, voice, blob reads; F-B03-2 by draining inbound on `Tick::Dead` and re-checking `in_flight`. Test `a_flooding_server_does_not_stop_the_keep_alive` | §3.8, §5.2 T4 |
| X5 bandwidth spends the control reserve | major | **Adopted (owner): `watch`.** `VoiceCommand::Bandwidth` removed; the reserve keeps its documented use. Test `two_bandwidth_changes_on_a_full_queue_do_not_take_the_crypt_setup_slot` | §3.7 |
| X6 per-server cap leaves the directory unbounded | major | **Adopted.** The bound is stated honestly; a 30-day sweep of unused server directories added; the process-wide cap considered and not chosen, with reasons; the residual registered | §3.10, §12 |
| X7 no public constructor for `ServerCertificate` | major | **Adopted (owner).** `ServerCertificate::new`; the forwarding rule on `Connector`; test `a_custom_connector_reports_its_certificate` | §3.3.3 |
| X8 report order vs "PKIX first" | minor | **Adopted.** PKIX first in the classification, the table and the docs; test `a_valid_chain_that_is_also_pinned_reports_pkix` | §3.3.1, §3.3.2 |
| X9 non-exhaustive librumble algorithm | minor | **Adopted.** `FromStr` refuses an algorithm that does not map; the wildcard arm is unreachable and commented | §3.3.3 |
| X10 `Verifier(String)` and retried config errors | minor | **Adopted.** `validate` builds the checked configuration so errors surface at `Bot::spawn`; the run-time path stays fail-closed and stops; the string is kept with its reason (`VerifierBuilderError` is neither `Clone` nor `PartialEq`); `EmptyRoots` is mapped from `NoRootAnchors` | §3.3.3, §3.3.4 |
| X11 "never prints user content" | minor | **Adopted.** Reworded: the bot adds no name; the server's reason is printed as sent. The Python claim is withdrawn: not checkable here, WP-N31 compares | §3.5, §6 item 9 |
| X12 T3 and T7 both touch `actor/mod.rs` | minor | **Adopted.** T7 lists the file and runs after T5 | §8 |
| X13 eviction details | minor | **Adopted.** `.tmp-` files neither counted nor evicted; replaced size subtracted; `set_modified` failure ignored; the 90 % hysteresis is contract, with its mutant | §3.10, §5.2 T7 |
| X14 every `CryptSetup` copy | minor | **Adopted.** The five sites are listed with where each is wiped; residual named | §3.1 |
| X15 tests | minor | **Adopted.** T3 waits for the flag inside the runtime; the `localhost` test is dropped; T14 uses `Bot::connect` and counts its connections; the four missing tests added | §5.2, §5.4 |
| X16 naming | minor | **Adopted.** `CheckedTransport` | §3.3.3 |

The adversary's positions on the decisions (review, "Owner decisions") are those the owner took on 2026-12-12, with one
choice left to the planner (B05-7, §3.10) and two confirmations asked (§10.2).
