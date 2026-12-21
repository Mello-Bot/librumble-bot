# WP-B08 work log

Alignment to librumble WP-L09, on the owner's rule of 2026-12-21 that librumble and librumble-bot stay aligned. The public
API and the blob cache do not change.

## What changed

- **librumble pin** `015d069` (WP-L08) to `5e2f5f9` (WP-L09), which only adds `mumble_client::blob`.
- **`state/apply.rs` reads comments, textures and descriptions through `BlobUpdate`**: Murmur's 128 rule and the
  recognition of an answer to a `RequestBlob` now exist once, in librumble. Closes F-R1-A2.
- One corner differs: a message that carries both a hash and content, which Murmur never sends, now counts as an
  announcement only. Before, the content was also stored under the previous hash.

`BlobField` and `BlobHash` stay the bot's own types (ADR-0014). The memory cache and the disk store
(`with_blob_dir`, used by near) are untouched: same directory layout, same keys, so existing files stay valid.

## For near

Move the bot's `rev` when it suits near; no code change is expected.

## Checks

- `cargo test --workspace` (no failures), `clippy --workspace --all-targets -D warnings`, `fmt --check`, `cargo doc` without
  warnings.
- Not run: the conformance tests against Murmur (they need Docker).
