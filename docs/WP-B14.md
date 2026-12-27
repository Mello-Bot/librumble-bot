# WP-B14 work log

Moves librumble to its WP-L14 (2026-12-27) and takes from it the one setting that helps a bot that plays music.

- The Opus encoder expects 5 % of the packets to get lost (`EXPECTED_PACKET_LOSS_PERCENT` in `voice/mod.rs`), so a lost
  packet harms the next ones less. librumble measured it on music at constant 57 and 81 kb/s: almost no cost when nothing
  is lost, a small gain when packets are.
- In-band copies stay off: for them libopus leaves its music mode, which sounds worse.
- The rest of WP-L13 and WP-L14 concerns clients that decode voice, which the bot does not do.

No change in the bot's API.

## For near

Move the bot's `rev`. No change in near's code.

## Checks

- `cargo test --workspace`, `clippy --workspace --all-targets -D warnings`, `fmt --check`, `cargo doc`, `cargo deny check`.
- The conformance suite against disposable Murmur 1.5.939 containers: the 41 tests pass, the two reconnect storms each alone on
  a fresh container.
