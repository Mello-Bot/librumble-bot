# WP-B09 work log

Alignment to librumble WP-L10, on the owner's rule of 2026-12-21 that librumble and librumble-bot stay aligned. The public
API and the behaviour do not change.

## What changed

- **librumble pin** `5e2f5f9` (WP-L09) to `0bd45db` (WP-L10), which is additive.
- **The reconnect delays** come from `mumble_client::backoff`, which took them from here with their tests. `backoff.rs` is gone;
  `ReconnectPolicy` stays the bot's public type, with the same defaults.
- **Which refusals waiting cannot change**: `RejectKind` stays the bot's own type (ADR-0014). A test compares its
  `is_configuration` with the library's for every kind, so that the two cannot drift apart.

Not used here: the library's `server_ping`, and `send_access_tokens`, since a bot's tokens are part of its configuration.

## For near

Move the bot's `rev` when it suits near; no code change is expected.

## Checks

- `cargo test --workspace`, `clippy --workspace --all-targets -D warnings`, `fmt --check`, `cargo doc` without warnings.
- Not run: the conformance tests against Murmur (they need Docker).
