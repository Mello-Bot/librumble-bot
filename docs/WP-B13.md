# WP-B13 work log

Moves librumble to its WP-L12 (2026-12-22): the debug text of an `ACL` message no longer shows access tokens, which include the
passwords of channels. No change in the bot's code or API.

## For near

Move the bot's `rev` when it suits near.

## Checks

- `cargo test --workspace`, `clippy --workspace --all-targets -D warnings`, `fmt --check`.
- Not run: the conformance tests against Murmur (they need Docker).
