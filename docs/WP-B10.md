# WP-B10 work log

Alignment to librumble WP-L11, on the owner's rule of 2026-12-21 that librumble and librumble-bot stay aligned.

## What changed

- **librumble pin** `0bd45db` (WP-L10) to `ca290f8` (WP-L11), which changes the audio events of the library.
- **`VoicePacket::volume_adjustment`**: how loud the server asks to play a packet, 1.0 for unchanged. Other values come from
  the volume set for a channel the bot listens to. The bot does not apply it: it forwards Opus.
- **`VoicePacket` is no longer `Eq`**, because of the `f32`; it stays `PartialEq`.

## For near

Move the bot's `rev` when it suits near. `VoicePacket` is `#[non_exhaustive]`, so only code that needs its `Eq` has to change.

## Checks

- `cargo test --workspace`, `clippy --workspace --all-targets -D warnings`, `fmt --check`.
- Not run: the conformance tests against Murmur (they need Docker).
