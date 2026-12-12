# WP-B05 — adversarial review of the plan (revision 1)

**Plan:** `docs/plans/WP-B05-review-fixes-wave-1.md` at `848eea5`, read in full.
**Reviewer role:** adversary. The plan was not edited.
**Date:** 2026-12-12.

**Sources checked:** `crates/mumble-bot` and `crates/mumble-bot-fake` at `848eea5` (the code equals `7dbde07`);
librumble WP-L06 head `3030f9e` (`crates/mumble-client/src/connect/dial.rs`, `connect.rs`, `tls.rs`, `ping.rs`);
near `fac0b0c` (`crates/near-mumble`, `crates/near-mps/src/server/lookup.rs`); rustls 0.23.48 from the local registry
(`src/client/hs.rs`, `src/client/client_conn.rs`); the review `docs/reviews/2026-12-11-rust-review.md`;
`docs/FOLLOW-UPS.md`; ADR-0014; this repository's `CLAUDE.md`; near `CLAUDE.md` and `LESSONS.md` (L5, L6, L15).
Nothing was compiled. `mello-backend` is not cloned on this machine, so the plan's claim about the Python text of
permission denials (§3.5) could not be checked.

Severities: **blocker** (the plan must change before the owner approves it), **major** (it must change before
implementation, or the owner must accept the risk explicitly), **minor** (fix during implementation).

---

## Findings

### Blocker

#### X1. TOFU protects nothing during the bot's lifetime: every reconnect is a new "first use"

- **Claim (plan):** B05-2 A, §10: "near records the fingerprint and from then on the bot is protected"; §3.3.5 step 2:
  on `FirstUse` near stores the pin; step 3 says pins are part of the immutable `BotConfig`.
- **Evidence:** `BotConfig` is an immutable `Arc` in the actor (`bot:src/actor/mod.rs:73`, `:115`); the connector is
  built once per bot from it (`near-mumble/src/lib.rs:52-54`, `TcpTlsConnector::from_config`); the actor reconnects with
  the same connector and config (`actor/mod.rs:308-321`). The plan gives near no way to hand the stored pin to a
  running bot and does not require near to respawn it after storing a pin.
- **Failure scenario:** near starts the bot for a new instance (no pin). First connection: `FirstUse`, near stores
  pin P. Hours later the network drops; the bot reconnects with the same config (no pins, `FirstUse::Accept`, open
  TLS configuration). An attacker in the path presents any certificate: it is accepted as `FirstUse` again and the bot
  sends its password and access tokens (`CredentialsGuard`, `connect.rs:344-358`). near then sees `FirstUse` with a
  different pin and, per §3.3.5 step 2, **overwrites** P with the attacker's pin. The protection only exists after the
  next process or instance restart, which can be weeks away. The same happens to a bot whose instance was created
  before near's package: it never gets a pin until a restart.
- **Resolution (one of):**
  1. *(preferred, additive, no storage)* The connector latches the pin it accepted on first use **in memory** for the
     life of the connector (one per bot in near) and builds the checked configuration from then on; the latch is not
     persistent storage, so the owner's "the bot stores nothing" holds. Test: `a_reconnect_after_first_use_refuses_another_certificate`.
  2. near respawns the bot right after storing a first-use pin (costs one more Murmur-counted connection and a visible
     reconnect), and the plan says so in §3.3.5 and §6.
  3. A command `Bot::trust_pins(..)` that replaces the pins for later attempts.
  In every case near must never overwrite a stored pin from a `FirstUse` report: a `FirstUse` for an instance that has
  a pin is impossible under the fixed design and must be treated as an alarm. §3.3.5 must state it.

### Major

#### X2. With roots and no pins, PKIX is only a label: a MITM downgrades a public server to "first use"

- **Claim (plan):** §3.3.1, row "none | yes | no | — | accepted with `FirstUse::Accept`"; §3.3.5 step 2: on `Pkix`
  near "store or update it (near's choice; harmless)".
- **Evidence:** §3.3.2 uses the checked configuration only "when pins are configured, or `FirstUse::Refuse`"; with
  roots, no pins and `Accept` the open (accept-any) configuration is used and the post-hoc PKIX run only classifies.
- **Failure scenario:** near supplies roots (B05-3 A) and chooses not to store pins for `Pkix` servers. Every
  connection to a server with a public certificate runs the accept-any verifier. An attacker presents a self-signed
  certificate: the post-hoc check fails, the result is `FirstUse`, the password leaves, near stores the attacker's pin.
  The official client in the same situation asks the person (plan §2.3); the bot silently downgrades.
- **Resolution:** make storing the pin **mandatory** on `Pkix` (not "near's choice") in §3.3.5 and §6, so the next
  spawn has pins + roots and uses `pin_or_pkix_server_certificate`; and cover the lifetime gap with X1's latch (latch
  the pin on `Pkix` too). Add a row to §3.3.1 making the downgrade visible, and a test
  `a_pkix_server_that_presents_an_invalid_chain_after_a_latch_is_refused`.

#### X3. The slow retry of refused certificates can exhaust the shared connection budget of a server

- **Claim (plan):** §3.3.4: a refused certificate follows `RejectPolicy::SlowRetry` (one attempt per `max_delay`,
  60 s), "without spending the budget".
- **Evidence:** every retry is a TCP connection that Murmur counts and that takes a budget slot
  (`budget.rs:3-5`, `DEFAULT_MAX_ATTEMPTS = 8`, `DEFAULT_WINDOW = 130 s`); the budget is keyed per server IP and shared
  by all bots of the process (`ConnectionBudget::process_default`, `budget.rs:96-99`); waiters are not served in
  order (`budget.rs:116`). A certificate change hits **every** bot of that server at once.
- **Failure scenario:** five near instances use the same Murmur server; its certificate is regenerated. All five are
  refused and slow-retry: about 5 × 130/60 ≈ 11 attempts per window against a budget of 8. The administrator accepts
  the new pin for one instance; near restarts that bot, which now competes with the refused ones for a permanently
  full budget and may wait minutes. Each refused attempt also appears in Murmur's log as a connection with a TLS
  alert. The plan's "without spending the budget" is wrong.
- **Resolution:** do not retry a refused certificate by default. Since near must restart the bot to change its pins
  (§3.3.5 step 3), the retry only helps the "certificate comes back" case. Either `ConnectError::UntrustedCertificate`
  maps to `RejectPolicy::Stop` unless the policy is `Retry`, or a dedicated `on_untrusted` policy with default `Stop`
  (additive: `ReconnectPolicy` is `#[non_exhaustive]`, `config.rs:191-193`). Add a test with a paused clock that a refused bot makes
  exactly one attempt.

#### X4. `biased;` with the keep-alive arm last can get the bot dropped by the server

- **Claim (plan):** §3.8: "The keep-alive arm last cannot be starved for long ... during which the connection is
  visibly alive."
- **Evidence:** `actor/live.rs:254-267`; the inbound arm handles up to `BATCH_LIMIT` (64) messages per event and the
  reader refills `INBOUND_CAPACITY` (256) as fast as the network delivers. Liveness of the bot is judged **by the
  server**: Murmur drops a client from which it received nothing for its timeout (30 s by default). The keep-alive
  ping is what the bot sends when it has no command to send.
- **Failure scenario:** a large server sends a long burst of `UserState`/`ChannelState` (mass join, reconnect of a
  bridge), and the actor is slower than the network (M5: one full snapshot per batch, `apply.rs:276-279`; many bots on
  one runtime). `inbound` stays ready on every poll, the biased `select!` never reaches the keep-alive arm, the bot
  writes nothing for 30 s, and Murmur disconnects it. The plan's argument looks only at the bot's own dead-peer rule.
  The same holds, in a lesser way, for the request arm first: an open-loop producer (callers that time out and resend)
  keeps `requests` ready and delays `inbound`, so pongs and command outcomes wait.
- **Resolution:** put rarely-ready arms before high-volume ones, the usual `biased` rule: requests (shutdown), tasks,
  **keep-alive**, drain/limiter timers, then inbound, voice, blob reads. Fix F-B03-2 inside the keep-alive handler:
  on `Tick::Dead`, first drain `live.inbound` with `try_recv` (bounded by `BATCH_LIMIT`, through the normal
  `handle_inbound`) and re-check `KeepAlive::in_flight` before tearing down (the plan's B05-6 B, combined with A). Add
  a test `a_flooding_server_does_not_stop_the_keep_alive` (paused clock, inbound kept full, a ping is written every
  interval). Keep `a_queued_pong_beats_a_simultaneous_fifth_tick`. If the owner keeps the plan's order, §3.8 must
  state the server-side timeout risk and the bound on batch time that makes it safe.

#### X5. B1 spends the control reserve on bandwidth, breaking the reserve's invariant

- **Claim (plan):** §3.7, B05-8 A: `SetBandwidth` through `VoiceLink::notify_control`.
- **Evidence:** `voice/mod.rs:63-65`: the reserve is for "only `VoiceCommand::CryptSetup` and `VoiceCommand::Close`, so
  that a channel filled by the hot-path commands (play requests, ping ticks, bandwidth changes) cannot lose them".
  `notify_control` (`:348-356`) has no limit of its own.
- **Failure scenario:** the voice task is briefly behind (a burst of play requests fills the queue to the reserve,
  which is not the same as "stuck"). Two `set_bandwidth` calls take both reserved slots. The server then sends a
  `CryptSetup` (resync): it is dropped (`warn!` only), voice decryption fails until the next resync. The plan's premise
  "full to the reserve means stuck" is the existing rule for `play`, where a refusal is harmless; here the cost is a
  lost control command.
- **Resolution:** bandwidth is a latest-value setting; deliver it as one: a `tokio::sync::watch::Sender<u32>` (or an
  `AtomicU32` plus a notify) that the voice task reads at each frame or on change. It never queues, never drops,
  coalesces repeated calls, and leaves the reserve as documented. No new dependency. Otherwise B05-8 B. Update the test
  of T5 accordingly (`two_bandwidth_changes_on_a_full_queue_do_not_take_the_crypt_setup_slot`).

#### X6. The disk cap is per server, so the data directory is still unbounded

- **Claim (plan):** B05-7 A: "A near instance runs for months; the cap keeps the data directory bounded."
- **Evidence:** §3.10: the cap applies to `<dir>/<server>/` (`blob_store.rs:8-12`); near runs one bot per instance and
  instances may target any number of servers.
- **Failure scenario:** 200 instances on 200 servers: the bound is 200 × 256 MiB = 50 GiB, with the default. Servers
  that are gone keep their directory forever (no store ever starts for them again).
- **Resolution:** state the bound honestly (per server) and add one of: a per-directory sweep of server directories
  not used for N days, or a process-wide cap across server directories (one owner for eviction, e.g. the first store
  of the process). At least register the residual in `FOLLOW-UPS.md` and in the rustdoc of `blob_disk_bytes`.

#### X7. near cannot test its side: `ServerCertificate` has no public constructor

- **Claim (plan):** §3.3.3: `ServerCertificate` is `#[non_exhaustive]` with public fields; `Connected::new`,
  `with_certificate` are offered.
- **Evidence:** a `#[non_exhaustive]` struct cannot be built outside the crate with a literal, and the plan lists no
  `ServerCertificate::new`. near's tests run over their own fake connectors (`near-mumble/src/pump/tests.rs:28-36`,
  `convert/tests.rs:390-401`, `tests/stack.rs:69-77`, `tests/support/rig.rs:78-89`), and `mumble-bot-fake` has no TLS.
- **Failure scenario:** near's package (§6 items 3, 4) has to test "store the pin on `FirstUse`" and "alarm on a
  `FirstUse` for an instance with a pin" through `Event::Connected`. It cannot produce a `ServerCertificate` from a
  fake connector, so those paths ship untested, or near needs a real TLS listener for every test.
- **Resolution:** add `ServerCertificate::new(pin, trust)` (additive), and a test in this repository that a custom
  connector overriding `connect_checked` reports its certificate in `ConnectionInfo`. Document on `Connector` that a
  wrapper delegating to another connector must forward `connect_checked`, or the report is silently lost.

### Minor

#### X8. Report order contradicts "PKIX first"

§3.3.1 says the PKIX-first order decides the report when both hold, but the table row "some | any | any | yes →
`Pinned`" and the classification order of §3.3.2 (pin first) report `Pinned`; `TrustBasis::Pkix`'s doc says "matched no
pin". Pick one and align the text, table and test `a_valid_chain_wins_over_a_wrong_pin` (that test name covers a
different case; add `a_valid_chain_that_is_also_pinned_reports_<basis>`).

#### X9. The bot's `PinAlgorithm` mapping cannot be total

librumble's `PinAlgorithm` is `#[non_exhaustive]` (`lib:tls.rs:237-242`), so the map librumble → bot behind
`CertificatePin::algorithm()` needs a wildcard arm with no valid value. If the bot's `FromStr` delegates to librumble's
and librumble later adds an algorithm, the bot wraps a pin it cannot describe. Resolution: the bot's `FromStr` refuses
an algorithm that does not map (`UnknownAlgorithm`), so the wildcard arm is provably unreachable (comment why).

#### X10. `TrustError::Verifier(String)` and a run-time configuration error that is retried forever

A stringly error is what wave 2 (B4) removes elsewhere. Worse, §3.3.4 makes a verifier build failure appear only at
connect time as `ConnectError::Config(..)`, which `retry_delay` (`actor/mod.rs:443-456`) retries with the normal
back-off forever. Resolution: `BotConfig::validate` builds the verifier once (cheap) so the error surfaces at
`Bot::spawn`; then the run-time path is unreachable and can stay fail-closed. If the text is kept, say why
(`VerifierBuilderError` is not `PartialEq`, which `ConfigError` derives at `config.rs:28`).

#### X11. M3: "never prints user content" is not what the table does

`Denial` keeps printing the server's `reason` (§3.5 last row). For `DenyType::Text`, and for reasons written by server
scripts, that text can contain names. The plan keeps the existing behaviour, which is defensible, but must not claim
the opposite: say "the bot adds no name; the server's reason is printed as the server sent it". Also, the claim that
the Python backend never produced the `Debug` form could not be verified here (no `mello-backend` checkout); cite it.

#### X12. T3 and T7 are both in group b but both touch `actor/mod.rs`

`BlobStore::spawn` is called in `actor/mod.rs:167`; passing `blob_disk_bytes` changes that line, and T3 edits
`actor/mod.rs` too. Move T7 to another group or list the file.

#### X13. Blob eviction details

- Exclude `*.tmp-*` files from eviction (another bot's write in progress would lose its file and log a warning) and
  from the size sum, or count them but never delete young ones.
- A write of a hash that already exists (after an empty/unreadable file, or written by two bots) is counted twice;
  subtract the replaced file's size (one `metadata` before `rename`).
- `File::set_modified` on a read hit needs an extra open on the store task; state that failure is ignored.
- Mutant list: add "evict to under the cap instead of 90 %" only if the hysteresis is part of the contract.

#### X14. T10: list every `CryptSetup` copy

Besides `outcome.crypt_setup` and the forwarded updates, `early` messages (`actor/mod.rs:335-351`) may hold a
`Message::CryptSetup`, and `VoiceToActor::SendCryptSetup` (`live.rs:282-286`) moves one into the writer job. The task
must enumerate the sites (grep `CryptSetup` in `src/`) and test the wipe where a test hook exists.

#### X15. Tests

- T3 `a_panicking_actor_aborts_the_connect_task`: assert the flag **before** the test runtime shuts down (runtime
  drop also drops the orphan and would set the flag, making the fail-before pass for the wrong reason).
- T11 `a_tls_failure_is_not_retried_on_the_next_address` "skipped with a message" when `localhost` has one address is a
  test that silently passes on most CI machines; drop it (librumble owns the rule) or mark it `#[ignore]` with the
  reason.
- T14: run the refused case with `Bot::connect` (first attempt, no retry) so the conformance container does not see
  slow retries after the test; and count its connections in the ban budget of the suite.
- Missing: X1's reconnect test, X3's one-attempt test, X4's flood test, X7's custom-connector report test.

#### X16. Naming

`connect::Connected` next to `Event::Connected` and `ConnectionStatus::Connected` invites confusion in near's code;
consider `ConnectedTransport` or `Dialed` (`Connection` is taken by librumble).

---

## Owner decisions: the adversary's position

| Id | Position |
| --- | --- |
| **B05-1** | **Agree with A** (refuse, report the presented pin; a person accepts it in near), with two changes: no slow retry by default (X3), and near must treat a `FirstUse` for an instance that has a pin as an alarm, never as a pin update (X1). Option B (accept and report) would make pinning detection-only and send the credentials to any attacker; C only weakens. |
| **B05-2** | **Agree with A only together with X1** (in-memory latch, or a respawn by near). Without it TOFU is not TOFU. Note for the owner: on first use the password and tokens go to an unverified server; for instances with a password near may want to offer `FirstUse::Refuse` with a "fetch the fingerprint" action, which the bot already supports by design. |
| **B05-3** | **Agree with A** (roots from the configuration, no dependency in the bot), **provided X2 is fixed**: roots alone give no protection on the open path; near must store the pin on `Pkix` too. |
| **Refusal inside the handshake** | **Verified.** `PinnedServerCert::verify_server_cert` returns `InvalidCertificate` (`lib:tls.rs:532-559`), rustls aborts with an alert before any application data, so no `Version`/`Authenticate` and no password; the client certificate is sent only after the server's certificate has been verified (TLS 1.3 client `Certificate` follows the server `Finished`; TLS 1.2 after `ServerHelloDone`). Session resumption cannot bypass it: rustls resumes only with the same verifier (`Arc::ptr_eq`, `rustls:src/client/hs.rs:1136`, `:1182`), so the open and the checked configurations never share a ticket. |
| **B05-4** | **Agree with A**, plus `ServerCertificate::new` (X7). |
| **B05-5** | **Agree with A** (consistent with `check_parent` and `parent_of_new_channel`). |
| **B05-6** | **Agree with `biased;`, disagree with the order** (X4): keep-alive before inbound, F-B03-2 handled by draining inbound on `Tick::Dead`. |
| **B05-7** | **Agree with a size cap, but the plan's claim is wrong** (X6): it bounds one server, not the directory; add an unused-server sweep or a process-wide cap, and fix the details of X13. |
| **B05-8** | **Disagree with A** (X5): use a latest-value channel (`watch`) for the bandwidth; otherwise B. |
| **B05-9** | **Agree with A.** |
| **B05-10** | **Agree with A**, with the full list of copies (X14). |

---

## Checked and found sound

- **near keeps compiling.** near implements `Connector` only through `connect` in four test files and builds
  `Transport` with literals there (`pump/tests.rs:28-36`, `convert/tests.rs:390-401`, `tests/stack.rs:69-77`,
  `tests/support/rig.rs:78-89`); a provided `connect_checked` and an unchanged `Transport` keep them compiling.
  Production uses `TcpTlsConnector::from_config` (`near-mumble/src/lib.rs:52-54`), whose signature is kept. No near
  code wraps `TcpTlsConnector` in its own connector (so X7's delegation trap does not bite today). `BotConfig`,
  `ResourceLimits`, `ConnectionInfo`, `ConnectError`, `ConfigError` are `#[non_exhaustive]`; near builds none of them
  with literals. near's denial tests compare against `denial.to_string()` (`convert/tests.rs:283`, `:303`), so the M3
  text change does not break them; the text reaches MPS at `near-mps/src/server/lookup.rs:131`, `:174` as the plan says.
  `ConfigError` derives `PartialEq, Eq` (`config.rs:28`), compatible with the plan's `TrustError` derives.
- **M2 over `connect_host_with`.** Signature and bounds as the plan cites (`lib:connect/dial.rs:132-143`); the hook
  needs `FnOnce() + Send` and no `'static`; `Slot<'a>` holds `&ConnectionBudget` (a `Mutex` and a `Notify`, `Sync`), so
  the hook is `Send`. The loop stops after a TLS error (`tries_next_address`, `:232-238`), so a pin refusal costs one
  slot. The hook runs at TCP completion on success **and** on a TCP error, and is dropped unrun on a timeout
  (`dial_with`, `:203-214`): the slot is dated exactly as the bot's code dates it today (`connect.rs:252`, `:315-318`).
  Resolution is bounded by the connect window as before (`resolve_with`, `:218-229`). With no deadline,
  `ConnectStage::Budget` is unreachable, as stated. Against Murmur's ban (>10 in 120 s), the change only lowers the
  number of connections.
- **B3.** `AbortOnDrop` in `Phase::Connecting` covers both the field and the local held during `step_connecting`
  (`actor/mod.rs:254-276`), since both are dropped on unwind; `CredentialsGuard` wipes on abort; the slot is dated on
  drop. No `panic = "abort"` profile in the workspace (`Cargo.toml:48-49`), so unwinding happens.
- **B5 budget pruning.** Removing other keys only when `pending == 0` and every date has left the window keeps
  `date` correct (`budget.rs:182-193` ignores a missing key, which then cannot happen for a pending slot). O(keys)
  under the lock already taken per reservation; no `.await` under the lock.
- **M1.** Rule consistent with `check_parent`/`parent_of_new_channel`; Murmur's initial order (channels, links,
  users) makes the filter lossless for a conformant server.
- **M6.** Opt-in bounded inbound queue plus one back-pressure test answers the review's point; the unbounded control
  channel's justification (world mutated under a synchronous lock) is sound.
- **Crypto-agility (§7).** The pin carries its algorithm (`sha256:` prefix); the reported algorithm is chosen by
  configuration from a closed set; SHA-1 is absent; the digest implementation is named once in librumble
  (`lib:tls.rs:264-269`); stored pins stay valid when an algorithm is added. No primitive is hard-wired in the bot.
- **Standards.** PKIX via rustls `WebPkiServerVerifier`, pins as named hashes, TOFU as SSH; no mechanism invented.
  Security does not rely on the client's cooperation beyond the bot itself.
- **Dependencies.** None added; `rustls` is already direct; `aws-lc-rs`/`zeroize` arrive as librumble edges
  (ADR-0058). The `openssl` CLI for fixtures is a tool, not a dependency. Nothing touches musl linking beyond what
  librumble already pulls.
- **Process.** `feat` for public API (L5), whole-suite runs before public changes (L6), pin moved in its own commit
  with `cargo deny` (T9), uncommitted `[patch]` never pushed before T9, near's pin move with its tests (L15) left to
  near's package. Murmur conformance run by the reviewer as `CLAUDE.md` requires for connection and budget changes.
