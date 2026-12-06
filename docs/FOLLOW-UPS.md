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
| F-B04-1 | The transport state (UDP, tunnel, remembered-broken) is internal: `BotStats` and `Event` do not expose it. An additive `BotStats` field or `Event` variant when a consumer needs it | WP-B04 plan §3.10, §11 | watch |
| F-B04-2 | A bot with `VoiceReceive::Raw` that never plays receives no raw packets during a fallback caused by one-way (server-to-client) UDP loss: the official client's limitation, kept because the bot sends no tunnelled ping (P-1, ADR-0052 D-10 as amended). The remedy exists in librumble (`PingPlan::tunnel`); reopen only if a consumer needs listen-only reception on such networks. near is not affected | WP-B04 plan §3.6, §11 | watch |

## Closed

None.
