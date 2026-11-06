# WP-B01 work log

Plan: `docs/plans/WP-B01-librumble-bot.md` in the `near` repository (revision 5, ADR-0014). Task ids are the plan's.

## B1: workspace scaffold

- Workspace with crates `mumble-bot` and `mumble-bot-fake`, edition 2024, `rust-version` 1.97, resolver 3, versions
  `0.0.0`, licence `MIT OR Apache-2.0`.
- `mumble-client` is pinned to librumble `d0e8e59` (WP-L02 merged), `default-features = false`, feature `rustls`.
- Lints are near's set plus `missing_docs`; `clippy.toml`, `rustfmt.toml` and `deny.toml` follow near's.
- Every module file of the plan exists with a `//!` header; `ids.rs` is implemented in full.
- `error.rs` starts as a header only: each task that adds an error enum adds its re-export there.

## B2: secret, identity, configuration

- `secret.rs`: `Secret` over `Zeroizing<String>`, redacted `Debug`, no `Display`.
- `identity.rs`: `Identity::from_pem` (PKCS#1, PKCS#8 or SEC1 key and certificates in either order) and `from_der`,
  `IdentityError`; messages never quote the input, and the inner PEM error is kept for `Debug` only.
- `config.rs`: `BotConfig` and its sub-configurations with the defaults of the plan, `BotConfig::validate`,
  `ConfigError`. Validation refuses the user name `SuperUser` (any case, trimmed): Murmur does not relay its voice
  (WP-L02 real-Murmur check). `ConfigError` also has `InvalidPort`, `EmptyUsername` and `SuperUserUsername`.
- `BotConfig` has no `connection_budget` field yet: `ConnectionBudget` (`budget.rs`) belongs to B4.
- Fixtures: `crates/mumble-bot/tests/fixtures/identity_pkcs1.pem` (see `tests/fixtures/README.md`).
- `tests/identity_tls.rs`: a rustls server that requires a client certificate sees the identity's certificate.

## B3: state model and apply rules

- `state/mod.rs`: `ServerState` (snapshot: `seq`, `connection`, `own_user`, `user`, `users`, `channel`, `channels`,
  `users_in`, `children`), `User`, `Channel`, `BlobField` (with `as_str`/`as_bytes`/`hash`), `ConnectionInfo`,
  `ServerVersion` (read from the server's `Version` message; the plan names the type without defining it).
  Maps are keyed by `SessionId` / `ChannelId`. `ServerTextLimits` and `LimitExceeded` are re-exported from librumble.
- `state/apply.rs` (crate-private, re-exported inside `state`): `StateMut` with `apply`, `from_handshake` (channels,
  then users, no changes reported), `snapshot(seq)`, `clear`, `take_kicked`; `Change` (the crate-private change list),
  `StateError` (`TooManyUsers`, `TooManyChannels`; crate-private, so it has no re-export in `error.rs`; the actor maps
  it to `DisconnectReason::Protocol`), `Kicked`, `StateLimits`.
- `event.rs`: `UserField`, `UserChanges`, `ChannelField`, `ChannelChanges` (bit sets with `contains`, `is_empty`,
  `iter`), `IncomingText`. The `Event` enum is B8's.
- Choices where the plan was silent:
  - a blob reply is reported as `Change::BlobReply { hash, content }` (no event) because the `BlobCache` is B12's; the
    actor stores it;
  - blob content length is counted in UTF-16 units for comments and descriptions and in bytes for textures, as Murmur
    decides inline versus hash;
  - a channel created under an unknown (or its own) parent is attached to the root when the root is known, so that no
    created channel points at nothing; a parent change to an unknown channel, below the channel itself or its
    descendants, or of the root, is refused with a warning while the other fields are still merged; walks stop after
    1024 steps and refuse;
  - `ChannelRemove` of channel 0 is ignored; otherwise orphans are reparented, users moved and links to the removed id
    dropped, each as a `ChannelUpdated`/`UserUpdated` before the `ChannelRemoved`, so that events match the snapshot;
  - an empty `links` list on a `ChannelState` means "not sent" (the protocol cannot tell the two apart).
- The module carries `#![allow(dead_code, unused_imports, reason = ...)]` until the actor (B8) uses it; remove it then.
- Tests: 36 in `state::apply::tests` (the plan's State list plus attribution, caps at the limit, link deltas,
  ordering of removal changes, snapshot sharing). `cargo test -p mumble-bot`: whole crate green.
