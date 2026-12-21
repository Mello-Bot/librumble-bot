# Follow-ups

The register of librumble-bot's open items: decisions that wait for the owner, work that belongs to another repository,
and technical items nobody works on. The columns and the status legend are those of near's register
(`near/docs/FOLLOW-UPS.md`); an item that concerns near also has a row there, with the status *upstream*.

**Status legend.** *owner* (needs an owner decision, not yet asked), *open* (nobody works on it), *upstream* (another
repository does the work), *accepted* (a known limit kept on purpose), *watch* (no action until something changes).
A row that is closed moves to "Closed" at the end with what closed it.

## Open

| Id | Item | Source | Status |
| --- | --- | --- | --- |
| F-B03-4 | librumble work package for a configurable closed set of TLS key-exchange groups (and provider), with `default-features = false` on `rustls` and `tokio-rustls`; done by the rumble session with the owner's go; then the bot's additive API and near's configuration value | WP-B03 plan §7, B03-4 A | upstream |
| F-B03-7 | Residual R-3 of librumble WP-L04: the `Bytes` each delivered raw packet owns. Zero needs a public API change (a pooled buffer returned by the consumer, or a `recv_into`); carving packets out of a block keeps the API but trades memory retention. To be asked when a consumer of raw receive needs it; near has none | WP-B03 plan §3.10 | owner |
| F-B04-1 | The transport state (UDP, tunnel, remembered-broken) is internal: `BotStats` and `Event` do not expose it. An additive `BotStats` field or `Event` variant when a consumer needs it | WP-B04 plan §3.10, §11 | watch |
| F-B04-2 | A bot with `VoiceReceive::Raw` that never plays receives no raw packets during a fallback caused by one-way (server-to-client) UDP loss: the official client's limitation, kept because the bot sends no tunnelled ping (P-1, ADR-0052 D-10 as amended). The remedy exists in librumble (`PingPlan::tunnel`); reopen only if a consumer needs listen-only reception on such networks. near is not affected | WP-B04 plan §3.6, §11 | watch |
| F-R1-M5 | Every event batch clones the whole user and channel maps (O(n), defaults up to 65 536 each) | docs/reviews/2026-12-11-rust-review.md M5 | owner (not in either wave) |
| F-R1-B9 | Avoidable copies of textures and texts; B10 outcome statistics counted in the handle; B11 stale docs on where the plan and ADR live; B12 timeless comments | docs/reviews/2026-12-11-rust-review.md B9-B12 | open |
| F-R1-CR2 | Murmur facts not verified in CR2: the HTML filter, remembered channels, whisper and shout, the race of the first raw packet | docs/reviews/2026-12-11-rust-review.md "Incrocio"; WP-B01 CR2 | watch |
| F-R1-A1 | Shared server-state model (roster reducer) in librumble: rumble and the bot each have one, with different `ChannelRemove` semantics. Against PORTING §10, so a separate plan and ADR after both waves (owner, 2026-12-11) | docs/reviews/2026-12-11-rust-review.md A1 | upstream (librumble, separate plan) |
| F-R1-A3 | Adaptive frame limit after `ServerConfig` inside librumble's reader | docs/reviews/2026-12-11-rust-review.md A3 | upstream (librumble) |
| F-R1-A4 | Typed `Reject` and `PermissionDenied` kinds in `mumble-client` | docs/reviews/2026-12-11-rust-review.md A4 | upstream (librumble) |
| F-R1-A5 | Voice glue around `TransportPolicy`/`ResyncRule` (decrypt-IV answer, resync request, UDP ping numbering and RTT) as a small driver in librumble | docs/reviews/2026-12-11-rust-review.md A5 | upstream (librumble) |
| F-R1-W3 | `peek_sender_session`: hand-written protobuf varint parser to read the sender without decoding | docs/reviews/2026-12-11-rust-review.md W3 | upstream (librumble) |
| F-R1-W4 | `weight()` recomputes each decoded message's length; the reader knows the frame length but does not return it | docs/reviews/2026-12-11-rust-review.md W4 | upstream (librumble) |
| F-R1-W5 | Messages collected until the first `ServerConfig` after `ServerSync`; an `establish` option could wait for it | docs/reviews/2026-12-11-rust-review.md W5 | upstream (librumble) |
| F-B05-1 | The blob disk bound is per server directory, so the total is the cap times the servers used in the last 30 days | WP-B05 plan §3.10, X6 | accepted |
| F-B05-2 | `FirstUse::Accept` trusts the first certificate a connector sees, and the in-memory pin is lost when the process restarts; after a restart the protection rests on the pins near passes. `FirstUse::Refuse` has no such window | WP-B05 plan §3.3.1, §3.3.2 | accepted |
| F-B05-3 | librumble verifier helpers: one that reports which path accepted (pin or PKIX), to remove the bot's post-hoc PKIX run, and one that refuses every certificate and reports it, to remove the `NO_MATCH` pin | WP-B05 plan §3.3.2, §12 | upstream (librumble) |
| F-B05-4 | near stores a pin per instance, shows "certificate to accept" and "certificate changed", offers the acceptance, stores the pin on `FirstUse` and `Pkix`, announces the M3 text change (WP-N31). Mirrors librumble's F-R1-10e | WP-B05 plan §6 | upstream (near, WP-N31) |
| F-B05-6 | Say in librumble's rustdoc what a pin bypasses (a matching pin is accepted before and without PKIX: no validity period, no name check, no chain) (request R4 of near's WP-N31) | WP-B05 plan rev. 3 | upstream (librumble) |
| F-B05-7 | WP-N31: store a pin only after `Connected`, not on `Accepted` in `watch_certificate`: a server accepted at TLS can still reject the login (`Accepted` describes the certificate), and with `FirstUse::Accept` that would store the pin of a server that never completed a login | WP-B05 review 2026-12-12, B2 | upstream (near) |
| F-B06-3 | `reconnect_storm_respects_attempt_budget` failed once in the full conformance suite (19 connections, threshold `> 20`): the default attempt budget is per process (8 attempts per 130 s), so the attempts of the tests before it in the same window reduce what the storm can make; alone on a fresh container it passed 2 of 2 (390 s each). Not caused by WP-B06; observed in its review. Fix: give the test its own budget, lower the threshold, or run it alone (README) | docs/reviews/2026-12-12-WP-B06-review.md M1 | open |
| F-B06-2 | `CLAUDE.md` of this repository lists the work logs `WP-B01` to `WP-B04` only | `docs/WP-B06.md` | open |

## Closed

| Id | Item | Source | Status |
| --- | --- | --- | --- |
| F-B06-1 | The handshake caps were not checked against Murmur with linked channels: the link can be created in the container, but not in the shared fixture (it breaks `handshake_burst`) | WP-B06 plan 6.2, MN-14 | closed: `handshake_caps_accept_linked_channels_at_the_exact_count` creates and removes its own linked pair |
| F-B03-2 | The actor's `select!` is unbiased, so a pong and the fifth keep-alive tick ready in the same poll can be handled in either order. The window is one poll at the 25th second of silence; a look at the arm order of the actor loop is its own package | `docs/plans/WP-B03-librumble-l03-alignment.md` §3.4, §11; review 2026-12-11 B2 | closed by WP-B05 T4 (`447b4de`) |
| F-R1-M1 | A `UserState` or a `links_add` can name a channel that does not exist: a dangling id (WP-B01 final review m-5, deferred and never registered). near drops such a user from `channels_info`. Only the bot's fix is in wave 1; the shared model is A1 | docs/reviews/2026-12-11-rust-review.md M1; WP-B01 m-5 | closed by WP-B05 T2 (`1dccbc4`) |
| F-R1-M2 | `try_addresses` copies librumble's address loop but moves to the next address after a TLS error, so a dual-stack host spends twice the anti-ban budget | docs/reviews/2026-12-11-rust-review.md M2 | closed by WP-B05 T11 (`6c93162`) |
| F-R1-M3 | `Display` of `Denial`, `NotApplied` and `ConnectError::Rejected` is built on `Debug`; the text reaches the MPS plugins through near, so the change is announced by near | docs/reviews/2026-12-11-rust-review.md M3 | closed by WP-B05 T1 (`5ed65d4`) |
| F-R1-M6 | The fake server reads through unbounded channels (WP-B01 final review m-9, never registered), so no test can check write back-pressure | docs/reviews/2026-12-11-rust-review.md M6; WP-B01 m-9 | closed by WP-B05 T8 (`49b3543`, `d655c88`) |
| F-R1-B1 | `set_bandwidth` answers `Ok(())` when the voice task does not receive the command | docs/reviews/2026-12-11-rust-review.md B1 | closed by WP-B05 T5 (`b81d161`) |
| F-R1-B3 | The connect task is orphaned if the actor panics | docs/reviews/2026-12-11-rust-review.md B3 | closed by WP-B05 T3 (`cb2fb4f`) |
| F-R1-B5 | The on-disk blob cache has no size limit (WP-B01 plan §901) and the budget map is never pruned | docs/reviews/2026-12-11-rust-review.md B5 | closed by WP-B05 T6 (`da6daf9`, `fafda97`) and T7 (`e450423`) |
| F-R1-W2 | `try_addresses` and DNS copied to reserve the budget per address (librumble finding 9, wave 1) | docs/reviews/2026-12-11-rust-review.md W2 | closed by WP-B05 T11 (`6c93162`) |
| F-R1-M4 | The public API exposes `mumble-client` types (`LimitExceeded`, `ServerTextLimits`, `FrameLimit`) | docs/reviews/2026-12-11-rust-review.md M4 | closed by WP-B06 M4 `372bd2a` |
| F-R1-B4 | String errors that lose their cause (`DisconnectReason::Protocol(String)` and others) | docs/reviews/2026-12-11-rust-review.md B4 | closed by WP-B06 B4 `df0c69b`, `e31a70f` |
| F-R1-B6 | `UserField::ALL`/`ChannelField::ALL` are fixed-length arrays over `#[non_exhaustive]` enums | docs/reviews/2026-12-11-rust-review.md B6 | closed by WP-B06 B6 `77312c0` |
| F-R1-B7 | `Outcome`, `TextOutcome` and `Denial` are not `#[non_exhaustive]` | docs/reviews/2026-12-11-rust-review.md B7 | closed by WP-B06 B7 `3ae416f` |
| F-R1-B8 | Positional `bool` and `Option<String>` parameters in the public API | docs/reviews/2026-12-11-rust-review.md B8 | closed by WP-B06 B8 `7f51fe8` |
| F-R1-W1 | `CredentialsGuard` works around `handshake::Credentials` holding plain `String`s (librumble finding 3, wave 2) | docs/reviews/2026-12-11-rust-review.md W1 | closed by WP-B06 T9 `2302e05` (librumble's `Credentials` wipes itself) |
| F-B05-5 | Fold `CheckedTransport` into `Transport` (`#[non_exhaustive]`) when wave 2 breaks the API | WP-B05 plan §3.3.3, §12 | closed by WP-B06 T6 `5f638ad` |
| F-B05-8 | The conformance scenario `temporary_channel_create_moves_the_creator_in` is unstable against Murmur: the `ChannelRemove` of the temporary channel sometimes arrives before the barrier pong (3/5 green on `main` `7dbde07`, 2/3 and 4/5 on WP-B05). Accept the remove on either side of the barrier, or `settle` before it. Present before WP-B05 | WP-B05 review 2026-12-12, B5 | closed by WP-B06 T7 `0dbea9a` (the five repetitions against Murmur are the reviewer's) |
| F-R1-A2 | Blob model (empty, inline or hash field; Murmur's 128 UTF-16 rule; `RequestBlob` answer recognition) in librumble | docs/reviews/2026-12-11-rust-review.md A2 | closed by WP-B08 (librumble WP-L09, `mumble_client::blob`); the storage stays here |
