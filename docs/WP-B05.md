# WP-B05 work log

Plan: `docs/plans/WP-B05-review-fixes-wave-1.md` (revision 3: accepted by the owner on 2026-12-12, widened the same day
with the four requests of near's WP-N31) and the ADR-0014 amendments of 2026-12-12. Branch
`claude/vibrant-planck-m2scxi-wp-b05`, from `main` `7dbde07`. Task ids are the plan's. Every mutant below ran on a scratch
copy of the tree with its own `CARGO_TARGET_DIR` (LESSONS L9, L10, L18) and was deleted afterwards; "killed" names the
tests that failed. Conformance against Murmur was not run (reviewer).

## Commits

| Task | Commit | Header |
| --- | --- | --- |
| T0 | `2f1f986` | `docs(decisions): record the WP-B05 decisions in ADR-0014` |
| T9 | `580f75c` | `build(deps): move librumble to 27e057e (WP-L06)` (done early; `cargo deny` not installed here, the reviewer runs it) |
| T1 | `5ed65d4` | `feat(command): describe denials, no-effect reasons and rejects in plain words` |
| T2 | `1dccbc4` | `fix(state): ignore unknown channel ids in user states and links` |
| T6 | `da6daf9`, `fafda97` | `fix(budget): prune addresses with no attempt in the window`, then `test(budget): avoid an unchecked Duration subtraction in a test` |
| T3 | `cb2fb4f` | `fix(actor): abort the connect task when the actor ends` |
| T4 | `447b4de` | `fix(actor): order the select arms, keep-alive before inbound, and drain inbound on a dead tick` |
| T5 | `b81d161` | `fix(voice): deliver the bandwidth through a watch channel` |
| T7 | `e450423` | `feat(blob-store): cap each server's blob directory and sweep unused ones` |
| T8 | `49b3543`, `d655c88` | `feat(fake): offer a bounded inbound queue`, `test(bot): show writer back-pressure against a stalled server` |
| T10 | `d6f33c0` | `refactor(voice): build the ping counters with PingStats::from and wipe CryptSetup copies` |
| T11 | `6c93162` | `fix(connect): use librumble's address loop and budget hook` |
| T12 | `ef539b6` | `feat(trust): add certificate pins and the server trust configuration` |
| T13 | `2d87784` | `feat(connect): verify, remember and report the server certificate` |
| rev. 3 | `bbbabfd` | `docs(plans): amend WP-B05 with the four requests of near's WP-N31` |
| T16 (R1) | `3baeb3f` | `feat(trust): publish the outcome of each certificate check through a watch channel` |
| T17 (R2) | `186f5b9` | `fix(actor): keep the pin out of the generic connection failure record` |
| T18 (R3) | `2587319` | `feat(trust): let a pin remembered from a valid chain only classify` |
| T19 (R5) | `00ea28b` | `feat(example): print the server pin in the conformance setup` |
| T14 | `44268dc` | `test(conformance): check the server certificate against Murmur` |
| T15 | this commit | `docs: record WP-B05` |

## A slip to report

`da6daf9` (T6) was committed and pushed with a clippy failure in a test (an unchecked `Duration` subtraction): the gate
had been piped through `tail`, which hides the exit status (LESSONS L12). `fafda97` repairs it; the gate afterwards is a
script with `set -euo pipefail`. No other commit fails the gate.

## Mutants

- T1: `Display` of `Denial` back to `Debug`; the name printed; the subject dropped; permission names as hex: killed.
- T2: no user filter; no filter on `links` or `links_add`; the root for a known user: killed.
- T3: `Drop` of `AbortOnDrop` a no-op: killed.
- T4: unbiased `select!`; inbound before the keep-alive; no drain on `Tick::Dead`; a drain that ignores `in_flight`: killed.
- T5: `changed()` ignored; the value not read; the start value from the configuration; a change through the reserved
  slot: killed.
- T6: never prune; prune keys with pending slots; wrong window: killed.
- T7: never evict; newest first; no hysteresis; no touch on a read hit; no start scan; temporary files counted; a sweep
  that ignores the marker: killed. **Survivors, equivalent in observable behaviour:** "a replaced file's size not
  subtracted" (only causes an extra rescan) and "the own directory not excluded from the sweep" (its marker is touched
  before the sweep).
- T8: the bounded option ignored: killed by the fake's selftest and by `tests/backpressure.rs`.
- T10: the wipes in the voice task, the outcome and the early messages: killed. The wipes in the writer, in the inbound
  path and of recovered failed sends have no observable hook (R-1 and F-R1-4b of librumble's residuals stay).
- T11: "TLS error mapped to a TCP error": killed. **Survivor, equivalent:** "hook not run": the slot is moved into the
  hook and dropped when it runs, so dating at the drop is the same instant.
- T12: validation skipping the roots; empty roots as a generic verifier error: killed.
- T13: classification always `FirstUse`; the pin checked before PKIX; a refusal as a plain TLS error; the open
  configuration when a pin is known; the latch not written; the latch pin not replaced; retry after a refusal; fallback
  to the open configuration on a verifier error; the host case in the latch key: killed. **Survivor, equivalent:**
  "remember a `Pinned` acceptance" (the pin is already known then).
- T16: `seq` constant; refusal not written; acceptance not written: killed. **Survivor:** "no `mark_changed`": the stored
  receiver never marks a version as seen, so its clones see earlier writes anyway; the call keeps the documented
  contract independent of that.
- T17: the generic record printing the error: killed.
- T18: the `Pkix` latch as an acceptance pin; `NoLongerValid` never chosen; the classification configuration not
  forced; the classified pin not offered to the error mapping: killed.

## Deviations from the plan

- T9 came before T1-T8, on the orchestrator's instruction.
- The drain on `Tick::Dead` (T4) is bounded by `BATCH_LIMIT` batches of up to 64 items, not by `BATCH_LIMIT` items.
- `a_bandwidth_set_while_disconnected_applies_on_connect` is `a_bandwidth_set_while_disconnected_is_kept_for_the_next_connection`
  plus the existing integration test.
- The permission name of `MakeTempChannel` is the upstream "Make temporary" (`src/ACL.cpp`).
- `StateMut::from_handshake` kept its signature; the actor sets the certificate afterwards with `set_server_certificate`
  (many tests call it).
- T16: the outcome is written by the connection task, not by the actor, right after the connector answers; the order
  before the matching event follows from the task finishing before the actor reads its result. An attempt that is
  accepted at TLS and then fails the Mumble handshake still has its (accepted) outcome.
- T17 added a test whose capture needs its own test binary (`tests/trust_logs.rs`): the interest in a log callsite is
  cached process-wide. It first landed in `tests/server_trust.rs` and was flaky; T18's commit moved it.
- Fixtures: besides the plan's CA, leaf and self-signed leaf, a renewed leaf, an intermediate CA and a leaf signed by it
  (to show a valid chain turning invalid with the same pin). Valid from 2025-01-01 to 2125-01-01 so that a clock
  behind the machine's does not fail them.

## Log target of certificates

Every record that contains a presented fingerprint or a certificate refusal has the target `mumble_bot::trust`
(connector: "server certificate accepted", "pin remembered", "refused"; actor: "connection attempt refused"). The
generic record "connection attempt failed" of a refusal carries `attempt`, `retry_in` and `kind = "untrusted
certificate"` and no error text. near can exclude the target from Sentry (its proposal N31-9).

## Open items and residuals

- `cargo deny check` was not run (not installed on this machine): the reviewer runs it for T9's lockfile change.
- `FirstUse::Accept`, the in-memory latch and the `NO_MATCH` pin: `docs/FOLLOW-UPS.md` F-B05-2, F-B05-3.
- An accepted-then-failed attempt (Mumble reject) has an accepted outcome in `watch_certificate`; a consumer that wants
  to store a pin waits for `Connected`.
- R4 (document in librumble what a pin bypasses) is a librumble package, not done here.
- Residuals of librumble's `CryptSetup` wipes (R-1, F-R1-4b): the sites without an observable hook are not tested.

## Independent review (2026-12-12) and its corrections

Report: `docs/reviews/2026-12-12-WP-B05-review.md` (commit `5d4171b`): approved with corrections; gate, `cargo deny`,
the near consumer check and the Murmur conformance (T14 included) were green; the one failing conformance scenario is
unstable on `main` too (B5).

| Finding | Correction |
| --- | --- |
| A1 (high) the start-up sweep removed any old sibling directory | `cd1b9bb`: only a directory with a `.last-used` marker and a name of the form of `server_dir_name` is removed; the fallback on the directory's mtime is gone (plan 3.10 says why: a directory's mtime changes only when entries are added or removed); `BotConfig::blob_dir` says the directory belongs to the bot. Test `only_a_marked_server_directory_unused_for_30_days_is_swept` (old unmarked, unmarked server-shaped, foreign-named and marked-foreign directories stay); fail-before on a scratch copy with the previous sweep: "backups is not a marked server directory" |
| B1 an outcome could be written after `Stopped` on a shutdown during an attempt | The shutdown path of `step_connecting` aborts the task and awaits it before `Stopped`. **No test:** the race needs a poll running on another worker thread while the actor handles the shutdown, and the tests of this crate run on a current-thread runtime (`tokio`'s `rt-multi-thread` feature is not enabled and enabling it is a dependency decision); on one thread an abort and a poll cannot overlap |
| B2 `Accepted` followed by a Mumble reject | Register row F-B05-7 (near stores a pin only after `Connected`) |
| B3 `BotConfig::trust` ignored by other connectors | Rustdoc of the field (in `cd1b9bb`) |
| B4 T14 partial | A fourth step with `FirstUse::Refuse` and no pin: `NotValid`, `retry_in: None`, the pin in `watch_certificate`; a warning when `MUMBLE_BOT_MURMUR_PIN` is not set. One more connection (four, plus the suite's probe); compiled with `--no-run`, not run |
| B5 unstable conformance scenario | Register row F-B05-8 (fix outside WP-B05) |
| N1 the checked configuration built under the latch mutex | Built outside the lock, then inserted (the plan's 3.11 holds) |
