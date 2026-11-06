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
