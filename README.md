# librumble-bot

The bot layer above [librumble](https://github.com/Mello-Bot/librumble): a Mumble bot whose commands return definite,
typed outcomes, built for running many bots inside one tokio runtime.

| Crate | Purpose |
| --- | --- |
| `mumble-bot` | the library |
| `mumble-bot-fake` | in-process fake Mumble server for tests (test-only, not published) |

Servers supported are those librumble supports (upstream Murmur 1.5 and later). The design is recorded in
`docs/plans/WP-B01-librumble-bot.md` and `docs/decisions/ADR-0014-librumble-bot.md`; the work logs are
`docs/WP-B01.md` to `docs/WP-B06.md`, and the open items are in `docs/FOLLOW-UPS.md`.

## Why a separate library

librumble is the protocol layer, and deliberately stays close to libmumble's design: it frames, encrypts and
decodes, and leaves every policy to its user. Sending a command is fire-and-forget, and whether the server
applied it is for the caller to work out. That suits a desktop client, where a person watches the result
(rumble builds on librumble directly).

A bot has no person watching, so this layer adds what an unattended client needs:

- commands with a definite answer: each one is followed by a `Ping` barrier, and what the server sent before
  the pong becomes `Applied`, `Denied` or `NoEffect`, never a guess;
- a state cache with snapshots and an ordered event stream;
- a client-side copy of Murmur's rate limiter, so texts are delayed and not dropped;
- a connection budget, so reconnecting bots never trigger Murmur's autoban;
- reconnection with backoff, keep-alive, the official client's UDP and TCP-tunnel fallback, server
  certificate trust, playback and a blob cache;
- many bots in one tokio runtime, one actor each.

None of this belongs in a protocol library that a GUI client embeds, so it lives here, on top of librumble,
which this crate depends on by git.

> [!WARNING]
> **AI-written code.** This library is "vibe-coded": its code, tests and documentation were written almost
> entirely by AI coding agents (Claude Code). A human maintainer set the goals, took the design decisions and
> approved every merge, and the work followed a written process (plans, adversarial reviews, tests,
> conformance runs against a real Murmur), recorded in `docs/`. No independent human expert has audited the
> code.
>
> Use it at your own risk: it is provided "as is", without warranty of any kind (see the licences). Review it
> yourself before relying on it where a defect or a security flaw could cause harm.

## Status

Early-stage: the API may still change between releases. The crates are not published on crates.io; depend on
`mumble-bot` through git, pinned to a tag or a commit:

```toml
mumble-bot = { git = "https://github.com/Mello-Bot/librumble-bot", tag = "v1.1.18" }
```

## Security

Without `BotConfig::with_trust` a bot accepts every server certificate and sends its password to whoever
answers, a man in the middle included: configure a `ServerTrust` (see "Trusting the server certificate").
The open items, security ones included, are listed in `docs/FOLLOW-UPS.md`. Please report vulnerabilities
privately, through the repository's "Security" tab, rather than in a public issue.

## `mumble-bot`

### The `Bot` handle

A `Bot` is a cheap, cloneable handle to the actor task of one bot. The actor lives across reconnects; dropping the last
handle shuts it down like `Bot::shutdown`. Start one with

- `Bot::connect(config)`: waits for the first connection, which must succeed (the first failure is returned and
  nothing is left running);
- `Bot::spawn(config)`: returns at once and retries from the first attempt on; follow it with `Bot::status`,
  `Bot::wait_connected` or the events.

`Bot::connect_with` and `Bot::spawn_with` take a `Connector`, the transport seam (`TcpTlsConnector` is the production
one, the tests plug in the fake server). Commands fail fast with `CommandError::NotConnected` while the bot is not
connected; `wait_connected` waits. After a reconnect no state is re-applied: the bot does not rejoin a channel or
restore a mute, the caller decides.

```rust,no_run
use mumble_bot::bot::Bot;
use mumble_bot::command::{ChannelLifetime, Outcome, TextOutcome, TextTarget};
use mumble_bot::config::BotConfig;
use mumble_bot::ids::ChannelId;

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = BotConfig::new("mumble.example.org", 64738, "alice").with_password("a-password");
    let (bot, _events) = Bot::connect(config).await?;

    // Every command is `Result<Outcome<T>, CommandError>`: `Ok` is the server's definite answer.
    match bot.join_channel(ChannelId(1)).await? {
        Outcome::Applied(user) => println!("{} is in channel {}", user.name, user.channel.0),
        Outcome::Denied(denial) => println!("the server refused: {denial}"),
        Outcome::NoEffect(reason) => println!("nothing happened: {reason:?}"),
    }

    // Callers that only accept success can turn the other two outcomes into an error.
    let channel = bot.create_channel(ChannelId(0), "Music".to_owned(), ChannelLifetime::Permanent).await?.applied()?;
    println!("created channel {}", channel.id.0);

    // Delivery of a text is not observable, so the outcome never claims it.
    let text = bot.send_text(TextTarget::Channel(channel.id), "<b>hello</b>".to_owned()).await?;
    assert!(matches!(text, TextOutcome::NotRefused | TextOutcome::Denied(_) | TextOutcome::TargetGone));

    bot.shutdown().await;
    Ok(())
}
```

### Configuration

`BotConfig::new(host, port, username)` has a default for every other setting; the `with_*` methods set the password,
access tokens, TLS `Identity`, release string, label, `VoiceConfig`, `ReconnectPolicy`, `RateLimitConfig`, `Timeouts`,
`ResourceLimits`, `ConnectionBudget` and the blob directory. `BotConfig::validate` (run by `connect` and `spawn`)
reports the first problem as a `ConfigError`; the user name `SuperUser` is refused, because Murmur neither relays nor
loops back the voice of that account. Passwords and tokens are `Secret` values: zeroed on drop, `Debug` prints
`<redacted>`, and there is no `Display`. `BotConfig`'s own `Debug` never prints a password, a token or the identity.

Defaults follow the official client where it has a setting: keep-alive ping every 5 s, the connection ends when 4 pings
stay unanswered, 30 s for TCP and TLS per address, reconnect backoff from 1 s to 60 s with jitter (reset after 60 s of
stable connection). A rejected login (wrong password, invalid name, missing certificate) is retried at the maximum delay
(`RejectPolicy::SlowRetry`), or ends the bot with `RejectPolicy::Stop`.

The caps of `ResourceLimits` also apply during the handshake, before the server's `ServerSync`: a server that announces
more distinct users or channels than `max_users` or `max_channels`, or more state than `inbound_bytes` (an estimate of
its decoded size), is refused with `ConnectError::Handshake(ProtocolError::TooManyUsers | TooManyChannels |
TooMuchState)`. That refusal is deterministic, so it is retried like a rejected login (`ReconnectPolicy::on_reject`),
not with the normal backoff. A `ServerSync` that names no session is refused as well (`ProtocolError::MissingSession`).

### Errors

`ProtocolError` says why the server's traffic was not accepted (a frame over the limit, a message that does not decode,
a state over a cap, a connection closed before the configuration); `DisconnectReason::Protocol` and
`ConnectError::Handshake` carry it, and its `Display` keeps the library's text. A transport failure during the handshake
is `ConnectError::Io`, and a failure inside the bot (a panicked or lost task) is `DisconnectReason::Internal` or
`ConnectError::Internal`, never a protocol error: the server is not blamed for a defect of the bot. The enums are
`#[non_exhaustive]`; match them with a wildcard arm. No type of librumble appears in the public API.

### Commands and their outcomes

| Group | Methods |
| --- | --- |
| Users | `move_user`, `join_channel`, `set_mute`, `set_deaf`, `set_self_mute`, `set_self_deaf`, `set_own_comment`, `kick`, `ban` |
| Channels | `create_channel`, `rename_channel`, `set_channel_description`, `move_channel`, `set_channel_max_users`, `remove_channel` |
| Text and blobs | `send_text`, `user_comment`, `user_texture`, `channel_description` |
| Voice | `play`, `set_bandwidth`, `voice_packets` |

Each command is followed by a `Ping` barrier, and what the server sent between the command and the pong is attributed to
it. Up to 32 commands are in flight at once, and there are no per-command timeouts. The answer is one of

- `Outcome::Applied(T)`: the server applied it; `T` is read from the state after the barrier (the `Arc<User>`, the
  `Arc<Channel>`, the comment, ...);
- `Outcome::Denied(Denial)`: the server sent a `PermissionDenied`; `Denial::kind` is a `DenialKind` (a missing
  permission with its channel, `ChannelName`, `TextTooLong`, ...);
- `Outcome::NoEffect(NoEffectReason)`: no attributable effect, diagnosed from the state: `TargetGone`,
  `AlreadyInState`, `Empty` (a blob request found no content) or `Unexplained` (rate limit, read-only database,
  text filter).

A text returns `TextOutcome::{NotRefused, Denied, TargetGone}` instead, because the server does not echo a text to its
sender.

`Err(CommandError)` means there was no answer: `NotConnected`, `UserNotPresent` and `ChannelNotPresent` (refused
before anything is sent), `InvalidArgument`, `Rejected` (a text above a limit the server announced), `QueueFull`,
`ConnectionLost { written }` (`written: false` means the command was not sent and is safe to retry),
`CorrelationLost` (the replies could not be matched; the connection is dropped and re-established, never a wrong
outcome) and `Terminated`.

Commands the server rate-limits (texts, moving the bot itself) go through a client-side limiter that mirrors Murmur's
leaky bucket (1 per second, burst 5 by default), so a burst is delayed, not dropped. The other commands use a second lane
and are not delayed by it. The limited lane is written first, and while it holds commands the other lane leaves free as
many of the 32 slots as the limited lane can use at once (its commands, at most the burst), so a lane of blob requests
cannot hold texts back for longer than the answers of one window, whatever its backlog. The `error` module re-exports every error enum of the crate.

### State snapshots and the event stream

`Bot::state` returns an immutable `Arc<ServerState>`: users and channels are shared `Arc` entries, so a copy is cheap.
It is empty while the bot is not connected. `ServerState` has `own_user`, `user`, `users`, `users_in`, `channel`,
`channels`, `children`, `connection` and `seq`. `Bot::watch_state` gives a `watch::Receiver` for consumers that want to
be woken by changes.

`Bot::subscribe` returns `Events`, a `tokio::sync::broadcast` subscription of `EventEnvelope { seq, connection, event }`.
The bot never waits for a subscriber: a slow one gets `EventsError::Lagged(n)` and resynchronises from `Bot::state`;
`EventsError::Closed` ends the stream when the bot has stopped. A batch's snapshot is published before its events, so
every id in an event resolves in `Bot::state`. To combine both without a gap, subscribe first, read the snapshot, and
skip events whose `seq` is not above `ServerState::seq`. The events are `Connecting`, `ConnectFailed`, `Connected`
(emitted when the state is complete), `Disconnected` (with a `DisconnectReason`), `UserJoined`, `UserUpdated` (with the
previous value and the changed fields), `UserLeft`, `ChannelCreated`, `ChannelUpdated`, `ChannelRemoved`,
`TextMessage`, `ServerInfoChanged` and `UnattributedDenial`.

```rust,no_run
use mumble_bot::bot::Bot;
use mumble_bot::config::BotConfig;
use mumble_bot::event::{Event, EventsError};

async fn follow() -> Result<(), Box<dyn std::error::Error>> {
    let (bot, mut events) = Bot::spawn(BotConfig::new("mumble.example.org", 64738, "alice"))?;
    let snapshot = bot.state();
    let seen = snapshot.seq();
    loop {
        match events.recv().await {
            Ok(envelope) if envelope.seq <= seen => {}
            Ok(envelope) => match &envelope.event {
                Event::UserJoined { user } => println!("{} joined", user.name),
                Event::TextMessage(text) => println!("a text of {} bytes", text.html.len()),
                _ => {}
            },
            Err(EventsError::Lagged(missed)) => println!("missed {missed} events, reading the snapshot again"),
            // `EventsError::Closed`: the bot has stopped (the enum is non-exhaustive).
            Err(_) => break,
        }
    }
    Ok(())
}
```

### Playback and raw receive

`Bot::play(pcm, gain)` plays an `AsyncRead` of signed 16-bit little-endian samples at 48 kHz, interleaved as many
channels as `VoiceConfig::channels` says (stereo by default), into the channel the bot is in. The source is read one
frame of 20 ms at a time as frames are due, so a slow source delays the audio instead of filling memory and a pipe plays
as it arrives. It returns a `Playback` that can `stop`, `set_gain`, report `frames_sent` and `position`, and resolves
`finished` with a `PlaybackEnd` (`SourceEnded`, `Stopped`, `Replaced` by a later `play`, `Disconnected`, `Shutdown`,
`BandwidthTooLow`, `SourceError`). One playback runs at a time. `PlayError` says why it could not start (not connected,
`VoiceUnavailable`, terminated). The server drops the audio of a muted or suppressed user silently, and the bot does not
check.

```rust,no_run
use std::io::Cursor;

use mumble_bot::bot::Bot;
use mumble_bot::config::BotConfig;
use mumble_bot::voice::{Gain, PlaybackEnd};

async fn beep() -> Result<(), Box<dyn std::error::Error>> {
    let (bot, _events) = Bot::connect(BotConfig::new("mumble.example.org", 64738, "alice")).await?;
    // One second of silence: 48 000 frames of two 16-bit samples.
    let pcm = vec![0u8; 48_000 * 2 * 2];
    let mut playback = bot.play(Cursor::new(pcm), Gain::UNITY).await?;
    assert!(matches!(playback.finished().await, PlaybackEnd::SourceEnded));
    bot.shutdown().await;
    Ok(())
}
```

With `VoiceConfig::receive` set to `VoiceReceive::Raw`, the Opus packets other users send arrive undecoded as
`VoicePacket { sender, frame_number, opus, is_terminator, context }` on the `VoicePackets` queue that
`Bot::voice_packets` hands out once (afterwards, and with receive off, it returns `None`). Only audio of sessions in the
state cache is delivered; the queue is bounded (`ResourceLimits::voice_packet_queue`), packets that find it full are
dropped and counted in `BotStats::voice_packets_dropped`, and the queue lasts across reconnects.

`Bot::set_bandwidth` changes the bandwidth voice asks for (default 72 000 b/s, capped by the server's maximum); the Opus
bitrate follows at once.

### UDP and the TCP tunnel

`UdpMode::Auto` (the default) starts a connection on UDP, as the official client does, and falls back to the TCP tunnel
when UDP fails, by the official client's rule as librumble implements it (`TransportPolicy`). The bot pings over UDP
with every keep-alive, also while on the tunnel, and reads the counters of the keep-alive pongs: how many of its
datagrams the server decrypted, and how many of the server's it decrypted itself. Voice falls back to the tunnel when a
direction has not counted for more than 20 s: about 20 s into a path that is broken from the start, and 15 to 30 s after
a path breaks mid-connection (with the default 5 s keep-alive; the thresholds do not scale with it). It returns to UDP
once four datagrams got through each way, 15 to 25 s after the server decrypts the bot's datagrams again; a server may
take longer to resume after a break (Murmur 1.5.939 answered no UDP ping for about 20 s after the heal in two runs, so
there the return came about 30 s after the heal). A path whose round trip is longer than the ping interval returns
too. A server is remembered as having no UDP, in memory only, when a direction never worked in a connection.

The bot sends no ping through the tunnel, as the official client does not. When UDP fails only from the server to the
bot, Murmur keeps sending voice to the dead path until the bot sends something through the tunnel: a bot that plays does
so with its first frame, while a bot that only listens (`VoiceReceive::Raw`, no playback) receives nothing meanwhile. A
crypt-nonce resync after a longer outage is answered automatically. `UdpMode::TunnelOnly` never opens a UDP socket. A
transport without a server address (an in-memory connector) has no UDP path.

### The connection budget

Murmur bans an address that opens more than 10 TCP connections within 120 s, successful ones included, and the ban lasts
minutes. Every bot therefore reserves an attempt in a `ConnectionBudget` before each TCP connection and waits for a slot
instead of connecting. The default budget (`ConnectionBudget::process_default`) is shared by the whole process: 8
attempts per 130 s and server IP address, so a reconnect storm of many bots or a misconfigured bot cannot trigger the
ban, and restoring N bots takes up to `ceil(N / 8)` windows. A slot is dated when the TCP connect completes, because
Murmur counts a connection as soon as it accepts it, before TLS; its count follows that moment closely, and the
window's 10 s margin covers the difference. `BotConfig::with_connection_budget` shares a custom budget
(`ConnectionBudget::new`) or disables the limit for a server with autoban off (`ConnectionBudget::unlimited`). The
budget lives inside one process while Murmur counts per source address: two processes against one server, or a
process restarted within the window, can exceed 10 together.

### Trusting the server certificate

Murmur creates a self-signed certificate when none is configured, so a chain alone cannot decide. Without
`BotConfig::with_trust` a bot accepts every certificate and reports its pin in `ConnectionInfo::server_certificate` as
`TrustBasis::NotChecked`. With a `ServerTrust` the bot follows the official client's order: a chain that is valid for
the host under the configured roots (`TrustBasis::Pkix`), else a known pin (`Pinned`), else the rule `FirstUse`: `Accept`
(accept, report `TrustBasis::FirstUse`, remember the pin in memory) or `Refuse`. A pin is `sha256:` and the hex digest of
the leaf certificate; it parses from the text a certificate viewer shows.

A refusal ends the TLS handshake before any Mumble byte is written, so the password and the client certificate never
leave. It is `ConnectError::UntrustedCertificate { presented, reason, .. }` (`Changed`: a pin was known and the chain is
not valid; `NotValid`: no pin and `FirstUse::Refuse`; `NoLongerValid`: the leaf accepted by chain earlier no longer
validates) and the bot **stops**, whatever `ReconnectPolicy` says: a person looks at the fingerprint, accepts it in
the consumer and starts the bot again with the pin in `ServerTrust::pins`. The consumer stores every pin reported as
`FirstUse` or `Pkix`: the bot remembers pins in memory only, and with `FirstUse::Accept` the first connection of a
connector goes to an unverified server (`FirstUse::Refuse` has no such window).

```rust,no_run
use mumble_bot::bot::Bot;
use mumble_bot::config::BotConfig;
use mumble_bot::trust::{CertificatePin, FirstUse, ServerTrust, Verdict};

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let stored: CertificatePin = "sha256:00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff".parse()?;
    let trust = ServerTrust::new().with_pins(vec![stored]).with_first_use(FirstUse::Refuse);
    let config = BotConfig::new("mumble.example.org", 64738, "alice").with_trust(trust);
    let (bot, _events) = Bot::spawn(config)?;
    // The outcome of every certificate check, never lost to a lagging event stream, with a `seq` to deduplicate by.
    let mut outcomes = bot.watch_certificate();
    while outcomes.changed().await.is_ok() {
        let outcome = outcomes.borrow_and_update().clone();
        if let Some(outcome) = outcome {
            match outcome.verdict {
                Verdict::Accepted(basis) => println!("{} accepted ({basis:?})", outcome.presented),
                Verdict::Refused(reason) => println!("{} refused: {reason}", outcome.presented),
                _ => {}
            }
        }
    }
    Ok(())
}
```

Log records that contain a fingerprint or a refusal use the target `mumble_bot::trust`, so a consumer can filter them as
a group; the generic failure record names only the kind.

### The blob cache

Comments, textures and channel descriptions longer than the server sends inline arrive as hashes and are fetched only
on request (`user_comment`, `user_texture`, `channel_description`). Content is cached in memory (least recently used,
`ResourceLimits::blob_cache_bytes`, 8 MiB by default) and, with `BotConfig::with_blob_dir`, on disk under
`<dir>/<server>/<hh>/<hash-hex>`, keyed by the hash the server announced, written atomically. A known blob is not
requested again after a restart. Hashes are not verified against the content; the per-server directory keeps one server
from poisoning another's entries.

### Statistics

`Bot::stats` returns a `BotStats` copy of the counters: reconnects, command outcomes, limiter waits, TCP and UDP round
trips, voice frames sent, dropped and underrun, raw packets received and dropped, lagged events, dropped blob writes and
repaired decodes (a received message with invalid UTF-8 is repaired and the connection kept).

## `mumble-bot-fake`

An in-process fake Mumble server for the tests of `mumble-bot` and of crates built on it. It does not depend on
`mumble-bot`. `FakeServer` is a world that accepts several connections sharing one state (users, channels, a permission
oracle), so a test connects a privileged bot, an unprivileged one and a target exactly as it would against Murmur. It
models in-order processing, echoes, denials, the message rate limiter, the permission model (`PermissionPolicy`,
`perm`), user, channel, text and blob messages, tunnelled voice, autoban and rejects. `FakeServer::builder` configures
channels, users, registrations (`Registration`), limits and server settings; `connect` accepts a connection and returns
its `ConnId` and an in-memory stream. Controls inspect and steer a connection: `received`, `transcript`, `push`,
`script` (`Script`, `Out`), `drop_connection`, `reject_next`, `hang_next`, `stall_pings`, `act_as`.

The fake is a `Connector` away from a `Bot`:

```rust
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use mumble_bot::bot::Bot;
use mumble_bot::budget::ConnectionBudget;
use mumble_bot::command::Outcome;
use mumble_bot::config::{BotConfig, ServerAddress};
use mumble_bot::connect::{ConnectError, Connector, Transport};
use mumble_bot::ids::ChannelId;
use mumble_bot_fake::FakeServer;

struct Fake(FakeServer);

impl Connector for Fake {
    fn connect<'a>(
        &'a self,
        _server: &'a ServerAddress,
        _budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
        Box::pin(async move {
            let (_conn, stream) = self.0.connect();
            Ok(Transport::new(Box::new(stream)))
        })
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = FakeServer::builder().channel(1, 0, "Lobby").build();
    let config = BotConfig::new("mumble.example.org", 64738, "alice")
        .with_connection_budget(ConnectionBudget::unlimited());
    let (bot, _events) = Bot::connect_with(config, Arc::new(Fake(server.clone()))).await?;

    let outcome = bot.join_channel(ChannelId(1)).await?;
    assert!(matches!(outcome, Outcome::Applied(_)));
    assert!(server.users().iter().any(|user| user.name == "alice" && user.channel_id == 1));

    bot.shutdown().await;
    Ok(())
}
```

The fake's fidelity is enforced by transcripts recorded from a real Murmur: the fake run of every recorded conformance
scenario compares the frames it exchanged with the committed transcript in `crates/mumble-bot/tests/transcripts/`, so a
divergence in those scenarios fails a test that runs on every build. The voice, UDP and raw-receive scenarios are not
recorded (the fake has no UDP path), so the fake's voice relay is pinned only by the fake's own tests.

## Developing

See `CLAUDE.md` (the instructions the AI agents follow) for the commands and the co-development scheme with librumble.

```bash
CARGO_BUILD_JOBS=2 cargo test -p mumble-bot <filter>            # iteration
CARGO_BUILD_JOBS=2 cargo test -p mumble-bot                     # the crate's suite, which includes the doc tests of this README
CARGO_BUILD_JOBS=2 cargo test -p mumble-bot-fake
CARGO_BUILD_JOBS=2 cargo clippy -p mumble-bot --all-targets -- -D warnings
```

The code snippets of this file are compiled as doc tests of `mumble-bot` (the one with the fake server also runs).

### Conformance tests against Murmur

`crates/mumble-bot/tests/conformance.rs` runs the scenarios of the fake against a real Murmur and records or checks the
transcripts. Every test is `#[ignore]`d and needs Docker. The pinned image is the `v1.5.939-0` tag of
`docker.io/mumblevoip/mumble-server`; use a throw-away password and publish the ports on `127.0.0.1` only.

```bash
PW="$(head -c 18 /dev/urandom | base64)"
docker run -d --rm --name mumble-bot-conformance -p 127.0.0.1:64738:64738/tcp -p 127.0.0.1:64738:64738/udp \
    -e MUMBLE_SUPERUSER_PASSWORD="$PW" -e MUMBLE_CONFIG_REMEMBERCHANNEL=false \
    docker.io/mumblevoip/mumble-server@sha256:2373aaf071dfcea95b0d45bc2ddf6c10318674a313a7e4816e826e9ba4bca942
export MUMBLE_BOT_MURMUR_ADDR=127.0.0.1:64738 MUMBLE_BOT_SUPERUSER_PASSWORD="$PW" MUMBLE_BOT_ADMIN_USER=conf-admin
cargo run -p mumble-bot --example conformance_setup        # channels, the admin account; once per fresh server;
                                                           # it prints MUMBLE_BOT_MURMUR_PIN=sha256:<hex>, the server's pin
export MUMBLE_BOT_MURMUR_PIN=sha256:...                    # that value, for the suites that compare certificates
CARGO_BUILD_JOBS=2 cargo test -p mumble-bot --test conformance -- --ignored --test-threads=1 \
    --skip reconnect_storm_without_a_budget_is_banned       # compare with the committed transcripts
MUMBLE_BOT_RECORD=1 CARGO_BUILD_JOBS=2 cargo test -p mumble-bot --test conformance -- --ignored --test-threads=1 \
    --skip reconnect_storm_without_a_budget_is_banned       # re-record them
docker stop mumble-bot-conformance
```

Murmur's autoban counts connections per source address and the connection budget is per process, so:

- restart the container (and run `conformance_setup` again) between test processes;
- run `reconnect_storm_without_a_budget_is_banned`, the control of the storm test, last and alone on a fresh
  container: it bans the host, and the ban outlasts the test;
- run `reconnect_storm_respects_attempt_budget` alone on a fresh container when it fails in a full run: the attempt
  budget is per process and the earlier tests of the run spend part of it (follow-up F-B06-3);
- a full run takes about 25 minutes, most of it waiting for the budget, the storm and the UDP outage tests.

### Live check

`crates/mumble-bot/examples/live_check.rs` is a manual, read-only check against a live server: it connects, reads its
snapshot, sends a text to its own session, reads its own comment, plays one second of generated tone and shuts down.
Running it is the owner's call; it is not part of any test suite and never connects as `SuperUser`.

```bash
MUMBLE_TEST_HOST=mumble.example.org MUMBLE_TEST_PASSWORD=... cargo run -p mumble-bot --example live_check
```

`MUMBLE_TEST_PORT` (default 64738) and `MUMBLE_TEST_USERNAME` (default `mumble-bot-check`) are optional. The password is
never printed, and a failed step ends the process with status 1 and a message.

## Sources

- [librumble](https://github.com/Mello-Bot/librumble), the protocol library this layer builds on.
- [Mumble](https://github.com/mumble-voip/mumble), the official client and server: defaults, keep-alive,
  transport fallback, certificate trust and Murmur's rate limiter and autoban are modelled on them.
- [libmumble](https://github.com/mumble-voip/libmumble), through librumble.
- [pymumble-typed](https://github.com/Mello-Bot/pymumble-typed), the reference for the awaitable-command
  design in the early phases.

## Licence

Licensed under either of the [MIT licence](LICENSE-MIT) or the [Apache licence, version 2.0](LICENSE-APACHE), at your
option.
