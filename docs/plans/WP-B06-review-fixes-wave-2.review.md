# WP-B06 — adversarial review of the plan (rev. 1, commit `851bfc7`)

**Reviewer:** adversary (independent of the planner). **Date:** 2026-12-12.
**Plan:** `docs/plans/WP-B06-review-fixes-wave-2.md` rev. 1. **Upstream plan read:** librumble
`porting/plans/WP-L07-review-fixes-wave-2.md` (`af4d23d`, reviewed in parallel by another adversary; findings that
belong there are marked "cross-plan").
**Sources checked:** librumble-bot `9591402` (this worktree), librumble WP-L07 worktree (`crates/mumble-client/src`
at the WP-L06 pin), near `origin/main` `1e50bf7` and near `origin/claude/tender-turing-yan0p4` (WP-N31, head
`07da59b`, which pins the bot at `9591402`), Murmur `src/murmur/Messages.cpp` (`master`, `msgAuthenticate`, read with
WebFetch on 2026-12-12), tokio 1.54.1's `Cargo.toml` in the local registry. Nothing compiled.

**Verdict:** sound overall: the scope matches review M4, B4, B6, B7, B8 and the wave-2 rows. Four **major** findings
must be fixed before the owner decides: the WP-N31 migration is missing, the handshake channel cap is wrong against
Murmur, and two of the fail-before tests cannot fail. There are no blockers.

---

## Findings

### MJ-1 (major): the near migration leaves out WP-N31, which is built on `connect_checked` and `CheckedTransport`

**Claim (plan §8.3, last paragraph; §10 "WP-N31"):** "this WP does not change those types, so WP-N31's code migrates
only through the rows above"; "Independent of this WP's API".

**Evidence:** WP-N31's plan (`near` branch `claude/tender-turing-yan0p4`, `docs/plans/WP-N31-certificate-acceptance.md`)
builds on exactly what F5 removes:
- `:147-149`: `Connector::connect_checked`, `CheckedTransport::new(..).with_certificate(..)`, and the rule "a connector
  that wraps another must forward this method";
- `:763-770`: the rustdoc of `ConnectorFactory` states the forwarding rule; near's test connectors that report
  implement `connect_checked` and return `CheckedTransport::new(transport).with_certificate(ServerCertificate::new(pin,
  basis))`; `tests/tls_trust.rs` has a test where "a wrapper that drops `connect_checked`" fails;
- `:1333, :1344`: `tests/stack.rs` connectors that implement `connect_checked`;
- `:1434`: N31-7 *open (bot wave 2)* already expects that "if `CheckedTransport` is folded into `Transport` (F-B05-5),
  near's test connectors follow".
WP-N31 has written no code yet: its branch carries only the plan and the pin move (`2752576`). The §6.2 near check
runs on `main`, "or at WP-N31's merge if it has landed".

**Failure scenario:** WP-N31 lands while WP-B06 is in flight. near's coordinator moves the pin and gets compile errors
in `tests/stack.rs`, `tests/tls_trust.rs` and the `ConnectorFactory` code and rustdoc that §8.3 does not list. The
`tls_trust.rs` mutant "a wrapper that drops `connect_checked`" can no longer be expressed, so a test written in good
faith silently becomes pointless. The L15 consumer check runs on `main` and never compiles WP-N31's code against
this API.

**Resolution:** add rows to §8.3 for the `connect_checked` implementations becoming `connect` returning
`Transport::new(..).with_certificate(..)`, for the `ConnectorFactory` rustdoc losing the forwarding rule, and for the
`tls_trust.rs` wrapper mutant being dropped or replaced: the F5-1 test of this WP becomes its counterpart. Correct
§8.3's last paragraph and §10. In §6.2, if WP-N31 has not merged when T11 runs, also run the scratch check on
WP-N31's branch head, with its connectors migrated. Tell near's coordinator now that N31-7 becomes real, so WP-N31
can write its connectors against `connect` from the start if the owner accepts D-1 (A).

### MJ-2 (major, cross-plan): Murmur sends a second `ChannelState` per linked channel, so `max_channel_states = max_channels` refuses servers the bot's own cap accepts

**Claim (plan §1 HL, §3.7 row `HandshakeLimits`, §4):** the bot passes
`with_max_channel_states(limits.max_channels)` "so its user and channel caps apply during the handshake". WP-L07 §3.4
justifies counting messages with: "Murmur sends one per entity (§2.2), so the count equals the entity count".

**Evidence:**
- Murmur `msgAuthenticate` walks the tree with one `ChannelState` per channel, then loops over the channels again
  and, for each channel with links, sends a second `ChannelState` (`mpcs.Clear()`, `channel_id`, `add_links`).
- This repository's own fake models it: `crates/mumble-bot-fake/src/handshake.rs:462-470` ("The links follow the
  whole tree").
- The bot's cache counts **distinct** ids and ignores updates: `src/state/apply.rs:371-373` (`self.channels.get(&id)`
  is consulted before the `>= max_channels` check); users likewise at `:315-316`, and a `UserState` without a session
  is ignored (`:311`). WP-L07 counts **messages**, a sessionless `UserState` included.

**Failure scenario:** with `max_channels = 100` and a Murmur server of 90 channels, 15 of them linked, the bot
receives 105 `ChannelState`s before `ServerSync`. librumble returns `LimitExceeded(ChannelStates { limit: 100 })`,
which becomes `ConnectError::Handshake(TooManyChannels { limit: 100 })`, retried with backoff forever (`retry_delay`,
`src/actor/mod.rs:479-490`, `_ => next_delay()`). The same configuration connects at `9591402`. The error text
("more than 100 channels") is false. near cannot tell this apart from a real overflow.

**Resolution:**
- In the bot, either pass `max_channels.saturating_mul(2)` (a channel's links take at most one extra message), with a
  comment that cites Murmur and the fake, and leave the exact distinct cap to `StateError` after the handshake; or
  ask WP-L07 to count distinct ids, or not to count link-only `ChannelState`s.
- Do the same analysis for users. Murmur sends one message per user, but WP-L07 counts sessionless `UserState`s that
  the bot ignores.
- Add a test: the fake with exactly `max_channels` channels, some of them linked, connects. Correct WP-L07 §3.4 and
  §2.2 (cross-plan; report it to the WP-L07 adversary and planner).

### MJ-3 (major): P-2 cannot fail before the change it claims to prove

**Claim (§6, P-2):** `the_handshake_refuses_more_users_than_the_cap` expects `ConnectError::Handshake(TooManyUsers)`;
"fail-before: on the old pin the outcome is accepted and the cap fires after".

**Evidence:** T5 runs before T9 and maps `StateError::TooManyUsers` to `ProtocolError::TooManyUsers` (§3.2 bullet 2).
On the old pin the cap already fires after the handshake through `handshake_state_error`
(`src/actor/mod.rs:548-550`), and after T5 that path yields the same `ConnectError::Handshake(TooManyUsers)`. The
assertion passes before and after HL.

**Failure scenario:** a T9 where `with_handshake_limits` is forgotten (or passes `HandshakeLimits::default()`)
keeps P-2 green. The point of HL, refusing *before* the whole outcome is in memory, is untested.

**Resolution:** make the test observe *when* the refusal happens. Two ways: the fake sends `max_users + 1`
`UserState`s and then **never** sends `ServerSync`, so the old pin ends in `ConnectError::Timeout` at the handshake
bound and the new one ends at once in `Handshake(TooManyUsers)` (paused clock); or count the messages the fake
wrote before the client closed. Also add a test for the byte bound (D-8): a few oversized `UserState`s with a
small `inbound_bytes` give `TooMuchState`.

### MJ-4 (major): the R1 race test is probabilistic and will most likely not kill its mutant, so D-7 buys nothing

**Claim (§3.6, R1-1):** a test connector "parks inside `connect` until released"; 200 iterations; the test is kept
only if the mutant (no await on shutdown) fails at least once.

**Evidence:** the outcome is written synchronously after the connector's future returns
(`src/connect.rs:597-608`, `publish_outcome` is `send_modify` in the same poll). The window in which the mutant
misbehaves is the part of one poll between `connect` returning `Ready` and `send_modify`, a few hundred
nanoseconds, overlapping with the actor's `abort()` and `phase = Stopped` on another worker. If the release and the
shutdown are only roughly simultaneous, 200 iterations will very likely miss it. The plan then drops the test, and
the owner will have decided a dependency feature for nothing.

**Failure scenario:** the test passes 200/200 against the mutant, gets dropped, and the race stays "reviewed by
reading", the D-7 (B) outcome reached at the cost of D-7 (A).

**Resolution:** make it deterministic. The test connector's future, once polled after the release, **blocks its
worker thread synchronously** inside `poll` (a `std::sync::mpsc` receive or a `std::sync::Barrier`; this is test
code) after signalling "inside poll". The test, which runs in `block_on`, not on a worker, then:
1. starts `shutdown` as its own task;
2. waits up to, say, 200 ms for `status() == Stopped`;
3. unblocks the poll;
4. checks the outcome's `seq`.

With the mutant, `Stopped` is observed while the poll is blocked, and the outcome follows, so the test fails on
every run. With the fix, `Stopped` cannot come before the poll ends. Use `worker_threads >= 3` so that the blocked
worker never holds the actor in its non-stealable LIFO slot. One iteration is enough. Write the design into §3.6
and the R1-1 row.

### MN-1 (minor): `LimitRejection` is sketched `Copy`, but D-3 (A) adds a variant that carries a `String`

§3.1 derives `Debug, Clone, Copy, PartialEq, Eq, Error`, while D-3 (A) adds `Unknown` "carrying the library's
`Display` text". A `String` is not `Copy`. Shipping `Copy` and dropping it later is a breaking change, and this WP
is the breaking window. **Resolution:** decide now. Either no `Copy` and `Unknown(String)`, or keep `Copy` and use
`Unknown` without a payload (log the library text at `debug!` where the conversion happens). The second is
preferable: the text is a log concern, and `CommandError::Rejected` stays cheap.

### MN-2 (minor): `TaskFailed` sits inside `ConnectError::Handshake`, documented as "failed on the server's traffic"

`src/actor/mod.rs:278-284` turns a panicked or cancelled connect task into a handshake error. Under §3.2 that becomes
`ConnectError::Handshake(ProtocolError::TaskFailed)`, whose doc reads "The Mumble handshake failed on the server's
traffic", and `DisconnectReason::Protocol(TaskFailed)`, which near shows as `Reason::Protocol`
(`near/src/convert.rs:184`): the server is blamed for a bot defect. **Resolution:** see D-5 below. Add
`DisconnectReason::Internal` and `ConnectError::Internal`. Both enums are `#[non_exhaustive]`, and near's
`disconnect_reason` already has `other => Reason::Other(..)` (`near/src/convert.rs:188`), so near needs no code
change to compile.

### MN-3 (minor): `FrameTooLarge` says "the server sent", but writer-side errors are mapped through the same enum

`WriterEnd::from(MessageError)` (`src/io/writer.rs:48-55`) maps everything except `Io` to `Protocol`. A
`PayloadTooLarge` there is an *outgoing* payload above the protocol maximum
(`librumble tcp.rs:185-187`). §3.2's rule `PayloadTooLarge(n) → FrameTooLarge` would print "the server sent a frame
of n bytes". **Resolution:** map writer-side errors explicitly: `TaskFailed`/`Internal`, or a dedicated variant;
the bot's `LimitRejection::FrameTooLarge` should make the case unreachable, so say so in a comment.

### MN-4 (minor): the B4 mapping table forgets two sites

`ConnectError::from_link`'s `link::ConnectError::Handshake(error) => Self::Handshake(error.to_string())`
(`src/connect.rs:474`, commented "does not run in this call") and the early-loop
`Ok(Err(error)) => Handshake(error.to_string())` (`src/connect.rs:646`) need explicit rows. The second can be `Io`
or `Decode`, and the `Io` case changes what a server closing before `ServerConfig` produces. List both in §3.2 and
cover the second in B4-1 or a sibling test.

### MN-5 (minor): `Decode`'s `Display` drops the detail near logs

At `9591402` near's `Reason::Protocol(text)` carries librumble's text, for example the prost decode error. After
B4 `to_string()` gives "a message of the server could not be decoded", and the detail is only in `source()`, which
near does not walk (`near/src/convert.rs:184`). **Resolution:** in §8.3, tell near to render the source chain, or
include the source in the `Display` of `Decode`; the WP-B05 M3 "plain sentence" rule still holds with
`"...: {source}"`.

### MN-6 (minor): T9 cannot keep `CredentialsGuard` until T10

`CredentialsGuard` builds librumble's `Credentials` with a struct literal and wipes its fields on drop
(`src/connect.rs:481-521`). WP-L07 makes those fields private (L07 §3.2), so T9 does not compile without rewriting or
removing the guard, yet the plan places W1 in T10. **Resolution:** move the `CredentialsGuard` removal into T9, which
is forced anyway, and leave T10 with only the manual `CryptSetup` wipes, which still compile because
`SecretCryptSetup: Zeroize` (L07 §3.3). Keep an explicit `drop(credentials)` right after `Connection::establish`, as
`drop(guard)` does at `src/connect.rs:628`, so the credentials do not live through the early-message loop.

### MN-7 (minor): W1-1 (D-9 (A)) cannot fail

`needs_drop::<Credentials>()` is true for any type holding a `String`, wiping or not, and the redacted `Debug` is
librumble's and tested there (L07 L3-1). The row already lists no mutant. **Resolution:** D-9 (B), or a test that
can fail: a compile-time helper `fn assert_zeroize_on_drop<T: ZeroizeOnDrop>()` applied to what the bot actually
holds, if librumble exposes `ZeroizeOnDrop` on `Credentials`.

### MN-8 (minor): "T1-T4 and T7 touch disjoint files" is false

T2 (`src/command.rs`), T3 (`src/bot.rs`, `src/command.rs`) and T4 (`src/command.rs`, …) share `src/command.rs`.
T8's connector uses the certificate API that T6 changes, so T8 "depends T0" only if it comes after T6. Otherwise it
is written twice. **Resolution:** fix the sentence and set T8 to depend on T6.

### MN-9 (minor): commit types against L5

T6 adds public API (`Transport::new`, `with_udp_peer`, `with_certificate`), so under L5 it is
`feat(connect)!`, not `refactor(connect)!`. T9's body names `ConnectError::Io` as its break, but `Io` is introduced
in T5. **Resolution:** retype T6 and correct T9's stated breaking items (the API-visible behaviour change of HL and
the error mappings it adds).

### MN-10 (minor): the single pin-and-adaptation commit deviates from `CLAUDE.md` without saying so

`CLAUDE.md`, "Co-developing with librumble": "move the `rev` in a dedicated commit". WP-B03, B04 and B05 did that
(`5cde38e`, `a558c3d`, `580f75c`). The deviation is justified (nothing compiles in between) but must be named as a
deviation in §3.7 or §7, with that reason.

### MN-11 (minor): T9 runs against a WP-L07 head that can still change; T12's "same tree" has no fallback

WP-L07 is under adversarial review in parallel and will have a code review. A correction after T9 changes the tree
the reviewer's Murmur conformance ran against. **Resolution:** start T9 only once WP-L07's code review is closed,
or require that if the tree at T12 differs from the one T9 and T11 used, T9's gate and the conformance subset
marked C run again. State that the bot must not merge while its pin points to a branch-only commit.

### MN-12 (minor): near sites in §2.2 and §8.3

- `tests/conformance.rs:530` (and `tests/fake.rs:780, 906`) call near's **port** `create_channel(server, NewChannel)`,
  not the bot. Only `src/session.rs:243` changes.
- Missing: `src/convert/tests.rs:619` `ServerTextLimits::CLIENT_DEFAULT`, which becomes `TextLimits::CLIENT_DEFAULT`.

### MN-13 (minor): restate the frame bounds by deriving them, not copying them

D-2 (A) "consts `FRAME_LIMIT_MIN`, `FRAME_LIMIT_MAX` re-stated in the bot". Literal copies drift when librumble
changes its range, and then `FrameLimit::new` fails after `validate` passed. **Resolution:**
`pub const FRAME_LIMIT_MIN: u32 = FrameLimit::MIN.max_payload_len();` (a `const fn`, `librumble tcp.rs:94`), and the
same for the maximum. The conversion after `validate` then has a documented infallible path, as at
`src/config.rs:335`.

### MN-14 (minor): Murmur conformance does not exercise HL

§6.2 runs the suite, but no scenario connects with caps near the size of the Murmur fixture. **Resolution:** one
conformance step that connects with `max_channels` equal to the fixture's channel count, with at least one link
created by `conformance_setup` (it creates none today). It would have caught MJ-2 against the real server. If adding
links is undesirable, record why in the plan.

### MN-15 (minor): a deterministic limit refusal is retried forever

`TooManyUsers`, `TooManyChannels` and `TooMuchState` all fall into `_ => Some(next_delay())`
(`src/actor/mod.rs:490`). This is unchanged behaviour, but HL makes it more likely (MJ-2, D-8's coupling to
`inbound_bytes`). Each retry costs a slot of the connection budget against a server that will refuse again.
**Resolution:** at least a register row; better, treat the limit errors like `RejectPolicy::SlowRetry`.

---

## Checked and found sound

- **Scope vs the review and the register.** M4, B4, B6, B7, B8 match the review's fixes (review lines 143-251); every
  wave-2 row (F-R1-M4/B4/B6/B7/B8, F-B05-5, F-B05-8, F-R1-W1) is covered, and the out-of-scope rows are those the
  register keeps upstream.
- **§2.1 facts.** Spot-checked: re-exports (`src/state/mod.rs:9`, `src/config.rs:15`), `ConnectError::Handshake(String)`
  and its sources (`src/connect.rs:188-190, 419-430, 642-646`; `src/actor/mod.rs:283, 548-550`),
  `ReaderEnd`/`WriterEnd` (`src/io/reader.rs:18-37`, `src/io/writer.rs:38-57`), the live teardown strings
  (`src/actor/live.rs:290-296, 446, 658-675`), `CheckedTransport`/`connect_checked` (`src/connect.rs:200-256`), the
  shutdown fix with await (`src/actor/mod.rs:286-294`), tokio features (`crates/mumble-bot/Cargo.toml:15, 21`).
- **near `origin/main` grep.** `ServerTextLimits` (`convert.rs:22, 154`), `LimitExceeded` (tests `:13, 309`),
  `DisconnectReason::Protocol` (`convert.rs:184`, test `:130`), `UserField::ALL` (test `:199`;
  `session_changes_of(impl IntoIterator<Item = UserField>)` at `convert.rs:217`, so `.iter().copied()` is right),
  `Denial` literal (test `:262-267`), the four `Transport` literals, `TextOutcome` exhaustive match
  (`convert.rs:291-296`), no use of `FrameLimit`, `CheckedTransport`, `connect_checked`, `CredentialsGuard`,
  `ProtocolError`, `RejectKind`, `HandshakeOutcome` or `mumble_client` on `main`; `ConnectError` only as a type.
  `mumble_bot_fake` is used only through `FakeServer`, `PermissionPolicy` and `perm`, so WP-L07 does not reach near
  through the fake.
- **`ProtocolError` with an opaque `Arc<dyn Error + Send + Sync>` source.** Keeps librumble out of the API (M4)
  while `source()` reaches it; `Arc<T: Error + ?Sized>: Error` holds, so `#[source]` works; `Clone` holds. Variants are
  constructible from near's tests (no `#[non_exhaustive]` on the variants). `DisconnectReason`'s hand-written `Debug`
  can print it: it carries no user text.
- **B6, B7, B8.** Slices for `ALL`, `Denial::new` with `#[non_exhaustive]`, `Outcome`/`TextOutcome` closed on
  purpose (near matches them exhaustively), `ChannelLifetime` for `create_channel` only. All proportionate.
- **F5.** Folding the report into `Transport` removes the "forward `connect_checked`" trap by construction. That is
  the right fix: a wrapper that forwards `connect` cannot lose the report. F5-1 is a real fail-before.
- **F8 (D-6).** The order is really not fixed. Murmur removes an emptied temporary channel through an event posted
  from `userEnterChannel` and handled after the current message, so the client's barrier `Ping` can be handled before
  or after it. The scenario's semantic assertion (`channel(id).is_none()` after settling,
  `tests/scenarios/channel.rs:130-132`) is kept. The normaliser moves only `ChannelRemove channel=temp` and only when
  it stands immediately before the last barrier, so it does not hide a bot defect: the move's own `UserState` still
  has to sit inside the window. The fake is deterministic, and both orders are legitimate Murmur behaviour.
- **D-7 facts.** `rt-multi-thread = ["rt"]` in tokio 1.54.1 (registry `Cargo.toml:120`): no new package, so the
  lockfile does not change (features are not recorded in `Cargo.lock`), and `cargo deny` sees no difference.
  Resolver 3 (`Cargo.toml:3`) keeps dev-dependency features out of the library's normal build. musl is unaffected
  (pure Rust). `#[tokio::test]` keeps its current-thread default for every other test. near already runs the
  multi-thread runtime, which is exactly where the B1 race exists (on a current-thread runtime the mutant is
  harmless), so the test targets the right configuration.
- **Lane 1 needs only the current pin.** T4's conversion from `LimitExceeded` is unaffected by WP-L07 (L07 leaves
  `limits.rs` alone; `LimitExceeded` is already `#[non_exhaustive]`). T5 can map today's `HandshakeError` variants and
  extend in T9. T6 and T7 do not touch librumble types that change.
- **§3.7 adaptation rows** match WP-L07 §4 and §8.1 (`Credentials` builder, typed `HandshakeError`, `SecretCryptSetup`
  with `Zeroize`, `DecryptError::TooLong` handled with `ResyncRule::observe` in the same commit, so `TooLong` is never
  counted as good, `on_udp_ping_sent()`, `HandshakeOutcome` literals).
- **Crypto-agility (§5).** No primitive is added or changed. The key container moves to librumble's self-wiping type,
  and the trust configuration of ADR-0014 (WP-B05 amendments) is untouched.
- **Ownership and concurrency (§3.8).** No new task, channel or lock. The credentials are dropped with the connect
  future on abort (the task is `AbortOnDrop`, `src/actor/mod.rs:344`).
- **Gate (§6.1)** joins every command with `&&` (L12), runs the whole `mumble-bot` suite (L6) and the doc tests;
  `cargo deny` applies only where the lockfile changes.

---

## Positions on the owner decisions

| Decision | Position |
| --- | --- |
| D-1 one breaking release | **(A)**. near migrates once, and WP-N31 should be told now to write against the folded `Transport` (MJ-1). |
| D-2 `FrameLimit` | **(A)**, with the bounds derived from librumble's consts, not copied (MN-13). |
| D-3 unknown librumble limit | **(A)**, but `Unknown` without a payload so that `LimitRejection` stays `Copy` (MN-1). |
| D-4 positional `bool` | **(A)**. The setter names say what the `bool` means. |
| D-5 bot defects | **(B)**: `DisconnectReason::Internal` and `ConnectError::Internal`. Only a server defect should read as "protocol" in near's UI, and near's wildcard arm absorbs the new variant (MN-2). (A) is acceptable only if `ConnectError::Handshake`'s doc stops saying "on the server's traffic". |
| D-6 F-B05-8 | **(A)**. The order really varies on Murmur; the normaliser is narrow and tested. |
| D-7 `rt-multi-thread` (dev only) | **(A)**, on condition that the test is made deterministic (MJ-4). With the 200-iteration design it will probably be dropped, and the decision gains nothing. |
| D-8 handshake byte bound | **(A)**, with the `inbound_bytes` rustdoc saying it also bounds the state before `ServerSync`, and the channel count fixed (MJ-2). (C) only if near wants to tune the two separately; nothing says it does. |
| D-9 credentials test | **(B)**, or a compile-time `ZeroizeOnDrop` assertion. The `needs_drop` test cannot fail (MN-7). |
| D-10 version tag | **(A)**. The owner tags `9591402` and then this WP's merge, after the near consumer check. Tags are never pushed by an agent. |
