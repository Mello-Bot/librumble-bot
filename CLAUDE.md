# CLAUDE.md

Guidance for Claude Code (and every sub-agent) working in this repository. The rules of the `near` repository
(`near/CLAUDE.md`, `near/docs/process/LESSONS.md`, the `near-rust-conventions` skill) apply here too, adapted to a
library.

## What this is

`librumble-bot` is the bot layer above [librumble](https://github.com/Mello-Bot/librumble), the Rust Mumble protocol
library. It is a workspace of two crates:

- `mumble-bot`: the library. A cloneable `Bot` handle over an actor per bot; every command returns a definite, typed
  outcome (no fire-and-forget, no per-command timeout); a state cache with snapshots and an event stream; a client-side
  rate limiter; playback over UDP with a TCP-tunnel fallback. Many bots share one tokio runtime.
- `mumble-bot-fake`: an in-process fake Mumble server for tests (`publish = false`), reusable by `near`'s tests. It does
  not depend on `mumble-bot`.

Licence: `MIT OR Apache-2.0`. Versions stay `0.0.0` in every `Cargo.toml`; the real version is computed from commits
and tags.

Design and task list: `docs/plans/WP-B01-librumble-bot.md` (with its reviews) and `docs/decisions/ADR-0014-librumble-bot.md`,
moved here from the `near` repository on 2026-12-05. Plans and decisions about this library live in this repository;
`near` may ask for library work, but the library's decisions are recorded here. WP-B02 was planned in section 9 of
`near/docs/plans/WP-N11-mumble.md` before that rule. The work logs are `docs/WP-B01.md`, `docs/WP-B02.md`,
`docs/WP-B03.md` and `docs/WP-B04.md`; the register of open items is `docs/FOLLOW-UPS.md`.

## Commands

```bash
CARGO_BUILD_JOBS=2 cargo test -p mumble-bot <filter>         # iteration: only the tests you touch
CARGO_BUILD_JOBS=2 cargo test -p mumble-bot                  # whole crate: before changing a public signature (LESSONS L6)
CARGO_BUILD_JOBS=2 cargo clippy -p <crate> --all-targets -- -D warnings
cargo fmt --check
cargo deny check                                              # whenever Cargo.lock changes
RUSTDOCFLAGS='-D warnings' cargo doc --no-deps                # rustdoc without warnings

# Manual, owner only: never from an implementer or a test run.
MUMBLE_TEST_HOST=... MUMBLE_TEST_PASSWORD=... cargo run -p mumble-bot --example live_check   # read-only live check
# Murmur conformance (needs docker and a disposable local container, see README.md "Conformance tests against Murmur").
# Run by the reviewer, not for every change (owner, 2026-12-06): only when a package touches the connection, the
# keep-alive, voice or the connection budget, or before a release. Never against a live server.
cargo run -p mumble-bot --example conformance_setup           # once per fresh container
CARGO_BUILD_JOBS=2 cargo test -p mumble-bot --test conformance -- --ignored --test-threads=1 --skip reconnect_storm_without_a_budget_is_banned
# The ban control test runs last and alone; restart the container between test processes.
```

The code snippets of `README.md` are compiled as doc tests of `mumble-bot`; keep them compiling when the API changes.

Never run tests of the whole workspace from an implementer, and never change the toolchain (`rustup`) on the shared
machine.

## Co-developing with librumble

The `mumble-client` dependency is a git dependency pinned to an exact `rev` in the root `Cargo.toml`. To change
librumble and this repository side by side, clone both next to each other and create an **uncommitted**
`.cargo/config.toml` here:

```toml
[patch."https://github.com/Mello-Bot/librumble"]
mumble-client = { path = "../librumble/crates/mumble-client" }
```

The file is listed in `.gitignore` and must never be committed. After a librumble change is pushed, move the `rev` in
a dedicated commit and refresh `Cargo.lock`.

## Rules

- **The owner decides dependencies.** Only crates listed in an accepted ADR; anything else is proposed first.
- **Conventional Commits**, one logical change per commit; new public API is `feat`, not `test` (LESSONS L5). Stage
  files by explicit path, never `git add -A`. Push after every commit.
- **Lints**: workspace lints as in `near` plus `missing_docs`; no `unwrap`/`expect`/`panic` outside tests;
  every `#[allow]`/`#[expect]` carries a `reason`; `unsafe_code` is denied.
- **Timeless comments**: no "now", "currently", "today", "new", "old".
- **Privacy**: no personal data in code, tests or docs; use `example.org`, `alice`, `/path/to/...`.
- **Secrets** (passwords, tokens, private keys) live in zeroizing types with a redacted `Debug` and no `Display`;
  error messages never contain them.
- **Reuse of rumble code** is permitted by the owner under this repository's `MIT OR Apache-2.0` licence (ADR-0014,
  D21); mark it with a comment naming the rumble source file. The exception is rumble's TCP-tunnel voice code, which
  encrypts the tunnel (D16).
- **Code-style lessons from rumble**: redact secrets in `Debug`; use `zeroize` for secret buffers; cap the depth of
  walks over trees whose shape comes from the server; never leave dangling ids after removing an entity from a map;
  reuse scratch buffers in hot paths; convert external types to this crate's own types at the module boundary.

## Live-server constraints

Tests against a real server follow `librumble/porting/COMPAT_TESTING.md`: read-only actions only (connect, snapshot,
send a text to the bot's own session, read its own comment, play a second of generated tone, shut down). Never
connect as `SuperUser` for voice: Murmur neither relays nor loops back its audio, so configuration validation refuses
that username. Murmur bans an address after more than 10 connections within 120 s, so every connection attempt goes
through the connection budget.

## General Rust skills (BeautifulRust)

The `beautiful-rust` plugin ([BeautifulRust](https://github.com/morganlinton/BeautifulRust), MIT) adds general Rust
guidance, the same as in `near` (`near/CLAUDE.md`, "General Rust skills"):

| Skill | When | Use |
| --- | --- | --- |
| `beautiful-rust:rust-best-practices` | planning or writing Rust | Idiomatic types, APIs, errors, ownership, async and tests. |
| `beautiful-rust:rust-review` | reviewing Rust | A prioritized review where every finding cites its rule and gives a fix. |
| `beautiful-rust:rust-port` | carrying behaviour over from another implementation | Behaviour-preserving checks of a port; the plans and work logs of this repository replace the `PORTING.md` the skill writes. |

**Precedence.** This repository's rules win over the plugin's: this file, its plans and decisions (ADRs) and the rules
it adopts from other files, in that order. Where the plugin advises otherwise (for example `expect` with a reason, a
lint level, a new crate), follow this repository and name the conflict in the plan or the review. The plugin's clippy
configuration (`lints/` in its repository) is not part of the gate, and a crate it suggests is a dependency like any
other: the owner decides it.

**Installation.** `.claude/settings.json` declares the plugin's marketplace, pinned to one commit of its repository,
and enables the plugin. Claude Code applies it once the folder is trusted; install the plugin once per clone:

```bash
claude plugin install beautiful-rust@beautiful-rust --scope project
```

Cloud sessions on claude.ai take their plugins from the account, not from this file. Moving the pin is a reviewed
change: read the plugin's diff between the two commits before committing the new `sha`.
