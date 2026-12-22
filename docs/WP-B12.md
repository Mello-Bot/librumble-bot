# WP-B12 work log

The end of a registration, as fixed in `rumble` (STEP 9.25) on 2026-12-22.

## What changed

When an administrator removes the registration of a connected user, Murmur sends their `UserState` with `user_id` -1, which
arrives as 4294967295. The state kept that number in `User::registered_id`, so the user still looked registered. It is now `None`,
and the `UserUpdated` with `UserField::RegisteredId` comes as before.

librumble does not change: it hands over the messages, and the state is the bot's.

## For near

Move the bot's `rev` when it suits near. The API is the same. Whoever stored `registered_id` may have 4294967295 for such a user:
that number is nobody's.

## Checks

- `cargo test --workspace`, `clippy --workspace --all-targets -D warnings`, `fmt --check`.
- Not run: the conformance tests against Murmur (they need Docker).
- Seen on the official server 1.5: the number in the message, with a test client.
