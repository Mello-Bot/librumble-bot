# WP-B07 work log

Alignment to librumble WP-L08, on the owner's go of 2026-12-21. No plan of its own: the public API does not change.

## What changed

- **librumble pin** `2f2587a` (WP-L07) to `015d069` (WP-L08). The library code between them only adds: the `permissions`
  module and a TLS configuration that refuses every certificate, which the bot does not use.
- **`ids::Permissions` takes its bits from `mumble_client::permissions`**, so the list exists once for the bot and rumble.

## Why the type stays the bot's own

librumble's `porting/WP-L08.md` proposed a re-export. ADR-0014 (amendment for WP-B06, M4) keeps librumble types out of the
public API, and `Display`, which the bot needs in the text of `Denial`, exists only here. Only the values are shared, as for
the bounds of `ResourceLimits::frame_limit_bytes`. The test `permission_bits_match_upstream_values` still pins every value.

## Checks

- `cargo test -p mumble-bot` (761 passed) and `-p mumble-bot-fake` (188 passed), `clippy --all-targets -D warnings`,
  `fmt --check`, `cargo doc` without warnings, `cargo deny check`.
- Not run: the conformance tests against Murmur (they need Docker).

## For near

Move the bot's `rev` when it suits near; no code change is expected.
