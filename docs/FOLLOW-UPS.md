# Follow-ups

The register of librumble-bot's open items: decisions that wait for the owner, work that belongs to another repository,
and technical items nobody works on. The columns and the status legend are those of near's register
(`near/docs/FOLLOW-UPS.md`); an item that concerns near also has a row there, with the status *upstream*.

**Status legend.** *owner* (needs an owner decision, not yet asked), *open* (nobody works on it), *upstream* (another
repository does the work), *accepted* (a known limit kept on purpose), *watch* (no action until something changes).
A row that is closed moves to "Closed" at the end with what closed it.

## Open

| Id | Item | Source | Status |
| --- | --- | --- | --- |
| F-B03-2 | The actor's `select!` is unbiased, so a pong and the fifth keep-alive tick ready in the same poll can be handled in either order. The window is one poll at the 25th second of silence; a look at the arm order of the actor loop is its own package | `docs/plans/WP-B03-librumble-l03-alignment.md` §3.4, §11 | open |
| F-B03-4 | librumble work package for a configurable closed set of TLS key-exchange groups (and provider), with `default-features = false` on `rustls` and `tokio-rustls`; done by the rumble session with the owner's go; then the bot's additive API and near's configuration value | WP-B03 plan §7, B03-4 A | upstream |
| F-B03-7 | Residual R-3 of librumble WP-L04: the `Bytes` each delivered raw packet owns. Zero needs a public API change (a pooled buffer returned by the consumer, or a `recv_into`); carving packets out of a block keeps the API but trades memory retention. To be asked when a consumer of raw receive needs it; near has none | WP-B03 plan §3.10 | owner |

## Closed

None.
