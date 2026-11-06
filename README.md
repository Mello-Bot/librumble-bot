# librumble-bot

The bot layer above [librumble](https://github.com/Mello-Bot/librumble): a Mumble bot whose commands return definite,
typed outcomes, built for running many bots inside one tokio runtime.

This repository is a work in progress; the design is recorded in the plan `WP-B01-librumble-bot.md` of the `near`
repository. The API overview, supported servers and usage examples are added with the implementation.

| Crate | Purpose |
| --- | --- |
| `mumble-bot` | the library |
| `mumble-bot-fake` | in-process fake Mumble server for tests (not published) |

Servers supported are those librumble supports (upstream Murmur 1.5 and later).

## Developing

See `CLAUDE.md` for the commands and the co-development scheme with librumble.

## Licence

Licensed under either of the [MIT licence](LICENSE-MIT) or the [Apache licence, version 2.0](LICENSE-APACHE), at your
option.
