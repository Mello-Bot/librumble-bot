# WP-B11 work log

Links between channels have two ends, as fixed in `rumble` (STEP 9.24) on 2026-12-22.

## What changed

- **Both channels of a link** now have it in `Channel::links`. Murmur announces a new link, or the end of one, on one of the two
  channels only, so the other one kept its old links until the next connection.
- **One message, more changes**: a `ChannelState` that changes links also gives a `ChannelUpdated` with `ChannelField::Links` for
  the other end of each link, after the change of the channel itself.

librumble does not change: it hands over the messages, and the state is the bot's.

## For near

Move the bot's `rev` when it suits near. The API is the same; whoever stores the links of a channel gets the missing updates.

## Checks

- `cargo test --workspace`, `clippy --workspace --all-targets -D warnings`, `fmt --check`.
- Not run: the conformance tests against Murmur (they need Docker).
