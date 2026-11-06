# WP-B01 work log

Plan: `docs/plans/WP-B01-librumble-bot.md` in the `near` repository (revision 5, ADR-0014). Task ids are the plan's.

## B1: workspace scaffold

- Workspace with crates `mumble-bot` and `mumble-bot-fake`, edition 2024, `rust-version` 1.97, resolver 3, versions
  `0.0.0`, licence `MIT OR Apache-2.0`.
- `mumble-client` is pinned to librumble `d0e8e59` (WP-L02 merged), `default-features = false`, feature `rustls`.
- Lints are near's set plus `missing_docs`; `clippy.toml`, `rustfmt.toml` and `deny.toml` follow near's.
- Every module file of the plan exists with a `//!` header; `ids.rs` is implemented in full.
- `error.rs` starts as a header only: each task that adds an error enum adds its re-export there.
