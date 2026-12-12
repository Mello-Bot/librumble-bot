# WP-B06 work log

Plan: `docs/plans/WP-B06-review-fixes-wave-2.md` (revision 2, accepted by the owner on 2026-12-12) and the ADR-0014
amendment of the same day. Branch `claude/vibrant-planck-m2scxi-wp-b06`, from `main` `9591402`. Task ids are the plan's.
The release is one breaking release of the bot, with the move to librumble WP-L07 (branch
`claude/vibrant-planck-m2scxi-wp-l07`, head `7533404`). Every mutant ran on a scratch copy of the tree with its own
`CARGO_TARGET_DIR` (LESSONS L9, L10, L18), deleted afterwards. Conformance against Murmur was not run (reviewer).

## Commits

| Task | Commit | Header |
| --- | --- | --- |
| T0 | `dfab62b` | `docs(decisions): record the WP-B06 decisions in ADR-0014` |
| T1 (B6) | `77312c0` | `refactor(event)!: expose the field lists as slices` |
| T2 (B7) | `3ae416f` | `feat(command)!: make Denial non-exhaustive with a constructor` |
| T3 (B8) | `7f51fe8` | `feat(bot)!: name the lifetime of a created channel` |
| T4 (M4) | `372bd2a` | `feat!: keep librumble's limit types out of the public API` |
| T5 (B4) | `df0c69b`, `e31a70f` | `feat!: type the protocol failures and tell bot defects apart`, `feat(actor): retry a limit refusal by the reject policy` |
| T6 (F5) | `5f638ad` | `feat(connect)!: carry the certificate report in Transport` |
| T7 (F8) | `0dbea9a` | `test(conformance): accept either order of a temporary channel's removal and the barrier` |
| T8 (R1) | `dc26308`, `a91c40d` | `build(deps): enable tokio's multi-thread runtime for tests`, `test(actor): no certificate outcome after Stopped` |
| T9 (P) | `2302e05` | `build(deps)!: move librumble to WP-L07 and adapt to it` |
| T10 | `da66328` | `refactor: rely on librumble's self-wiping key material` |
| T11 | `08091c2` | `test(conformance): check the handshake caps with linked channels` |
| T12 | not done | `build(deps): pin librumble to the WP-L07 merge`: waits for the merge of WP-L07; the pin is `7533404`, a commit that exists only on a branch, so this package does not merge before T12 (plan 8.1) |
| T13 | this commit | `docs: record WP-B06` |

Fail-before evidence and the mutants of T1 to T8 are in the bodies of their commits.

## T9: the pin move

- The pin and the adaptation are one commit, a deliberate deviation from `CLAUDE.md` ("move the `rev` in a dedicated
  commit"): a breaking library release leaves no intermediate state that compiles. The commit body says so and lists the
  breaking behaviour it adds.
- `CredentialsGuard` and its four tests are gone. `establish_with` builds librumble's `Credentials` per attempt and
  drops it right after `Connection::establish`, so the secrets do not live through the wait for the `ServerConfig`
  (the plan's D-9 (B): no replacement test in the bot; the wiping is librumble's).
- `HandshakeLimits` come from `ResourceLimits` unchanged: `max_users`, `max_channels`, and `inbound_bytes` as the
  state-bytes bound (D-8 (A), 16 MiB by default).
- Mapping of the new library variants: `LimitExceeded(Users | Channels | StateBytes)` to
  `TooManyUsers | TooManyChannels | TooMuchState`, `MissingSession` to `MissingSession`, a `#[non_exhaustive]` bound the
  bot does not know to `Decode` with the library's text; `Rejected(reject)` through `From<RejectKind>` (the bot keeps its
  own `RejectKind`, a kind the bot does not know is `Unknown(-1)`).
- Voice: `ResyncRule::observe_datagram` replaces the match on the decrypt result, so `Decrypt(TooLong)` counts as neither
  good nor failed; `Channels`, `Vbr::Off` for the encoder; `SecretCryptSetup` for every received `CryptSetup`.
- The fake: `Message::CryptSetup(SecretCryptSetup)` (encoded through `as_proto`), a wildcard arm on `FramingError` in the
  reader, the typed `Reject` and the `Credentials` builder in its self tests.
- Sites missing from the plan's table, found by the compiler: `mumble-bot-fake/src/conn.rs` (a wildcard on
  `FramingError`), `src/io/inbound.rs` (`weight` of a `CryptSetup` reads `as_proto()`), `src/io/mod.rs`, the
  `Credentials` literals of `tests/scenarios/mod.rs`, `tests/conformance.rs` and `examples/conformance_setup.rs`.

Tests: P-1 `oversize_datagrams_are_dropped_without_counting`, P-2
`the_handshake_refuses_more_users_than_the_cap_before_the_sync` (the scripted server never sends `ServerSync`; the attempt
ends at once with `TooManyUsers`, on a paused clock), P-3 `the_handshake_refuses_more_state_bytes_than_inbound_bytes`,
P-4 `linked_channels_at_the_exact_cap_connect` (three distinct channels, four messages, a second `ChannelState` for a
linked one; the cap of two refuses), P-5 the reject mapping over the library's `Reject`, P-6
`closing_before_the_server_config_is_a_handshake_error` with a session, and `a_sync_without_a_session_is_refused`.

## Mutants of T9

All killed (scratch copy, own target directory):

- the old wildcard for `Decrypt(TooLong)` (counts as decrypted): P-1;
- no `with_handshake_limits`: P-2, P-3 and P-4 (without limits the attempt would wait for the `ServerSync`, which the
  test never sends, and the cap tests see no refusal);
- no `with_max_state_bytes`: P-3;
- `max_channels - 1`: P-4; `max_users + 1`: P-2;
- a sessionless `ServerSync` in P-6: it fails on `MissingSession`, so the precise assertion pins the reason;
- `LimitExceeded(Users)` mapped to another variant: the mapping test.

## T10

The wipes of received `CryptSetup` copies are removed (voice task, recovered command, the actor's forwarded message,
`wipe_handshake_secrets`); the handshake's copies are dropped explicitly once the voice session is built, so the key
does not live as long as the actor. The wipes of the outgoing prost `CryptSetup` values (decrypt-IV reply, resync
request) stay: they are not `SecretCryptSetup`. The test that asserted the wiping became
`a_forwarded_crypt_setup_is_applied`; the other wipe tests could not observe a hook and are gone with their code.

## T11

The ignored test `handshake_caps_accept_linked_channels_at_the_exact_count` links two channels of its own, reads the
channel count of a probe connection, connects with `max_channels` equal to it (expects `Connected`), with one below it
(expects `Handshake(TooManyChannels)`), and through `Bot::spawn` checks that the retry waits as the reject policy says
(`SlowRetry`, the longest delay with jitter), not the normal backoff.

The fixture is not changed: linking `Lobby` and `Music` in `conformance_setup` made Murmur send two more `ChannelState`
messages in every handshake, which broke the recorded `handshake_burst` transcript (the fake's world has no linked
channels, so re-recording was not an option). The test creates its own pair of linked channels through a raw `SuperUser`
connection, counts the channels of a probe connection (the new ones included), connects at the exact count and one below,
checks that the retry delay of the refusal is in `[max_delay / 2, max_delay]` (the jitter of `Backoff::max_delay`) and
greater than `initial_delay`, and removes the pair at the end.

## Near consumer check (LESSONS L15)

Scratch copies of near `origin/main` (`f92d1d9`) and of the head of WP-N31's branch (`4c8207b`), each with an uncommitted
`[patch."https://github.com/Mello-Bot/librumble-bot"]` for `mumble-bot` and `mumble-bot-fake` pointing here, then
`cargo check -p near-mumble --all-targets`. near does not compile without its migration (plan 8.3), as expected. Every
error matches a row of 8.3 (the library target stops at the first three, the test target adds six; the integration
tests are reached only after those are fixed):

| Error | Site (near `main` and N31 head) | Row of 8.3 |
| --- | --- | --- |
| `ServerTextLimits` is private | `src/convert.rs:22` | `ServerTextLimits` to `TextLimits` |
| unresolved import `LimitExceeded` | `src/convert/tests.rs:13` | `LimitExceeded` to `LimitRejection` |
| `create_channel` takes a `ChannelLifetime` | `src/session.rs:243` | `create_channel(.., bool)` |
| `Protocol(String)` | `src/convert.rs:184`, `src/convert/tests.rs:130` | `DisconnectReason::Protocol` |
| `UserField::ALL` is a slice | `src/convert/tests.rs:199` | `UserField::ALL` |
| non-exhaustive `Denial` literal | `src/convert/tests.rs:263` | `Denial` literal |
| non-exhaustive `Transport` literal | `src/convert/tests.rs:401`, `src/pump/tests.rs:36` (and, by grep, `tests/stack.rs:77`, `tests/support/rig.rs:89`) | `Transport` literal |

WP-N31's head has no `connect_checked` code yet (its `near-mumble` work is not written), so the WP-N31 rows of 8.3 have
nothing to compile against; the two branches give the same errors. The work's own check did not apply the migration.
The independent review (2026-12-12, `docs/reviews/2026-12-12-WP-B06-review.md`) applied the migration of the plan (8.3, now
complete: the `TextLimits as BotTextLimits` alias and the full error count were added) to a copy of near `origin/main`
(`f92d1d9`): `cargo check -p near-mumble --all-targets` is clean (lib, tests and integration tests, 0 warnings). Nothing was
changed in near itself. The scratch copies and targets are deleted.

## Deviations from the plan

- T12 is not done (it waits for the merge of WP-L07).
- `RejectKind::from_raw` is gone (its tests moved to the `From` conversion of the library's kind).
- The resync match of the voice task reads the result first and sends the resync request after the event is handled,
  because the event borrows the session; the order of the counters is as before.
- A reader error of the fake is any error (`FramingError` is `#[non_exhaustive]`); clippy asked for `if let`.
- The doc of `ResourceLimits::{max_users, max_channels, inbound_bytes}` says that the caps act during the handshake.
- `2302e05` (`build(deps)!`) has the `!` but no `BREAKING CHANGE:` footer (the breaking list is in its body). The history is
  not rewritten; the `!` makes the version computation correct.
- The test of the shutdown race (`tests/shutdown_race.rs`) fails without the fix and passes with it: the review measured 5
  of 5 failing without the fix and 3 of 3 passing with it.

## Open items

- T12, the pin to the merge commit of WP-L07; the column-C checks again if its tree differs from `7533404`'s.
- The conformance run (including the new test, `temporary_channel_create_moves_the_creator_in` five times) is the
  reviewer's.
- The CLAUDE.md of this repository lists the work logs up to `WP-B04`; it is not in the task's file list.
