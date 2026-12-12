//! Transcripts of what the bots of a scenario read from the server, and their comparison with the committed text.
//!
//! Every backend connects its bots through a [`Tapped`] connector that keeps the bytes each bot reads and writes.
//! After a scenario, [`Participants::render`] turns them into text: one section per bot, one line per message (type
//! and the fields the matchers read, see `mumble_bot_fake::render_message`), with ids and run-specific names
//! replaced by scenario-local ones. A line `-- barrier` stands at the pong of each barrier ping, that is, of each
//! `Ping` the bot wrote right after a command, so the text shows which messages fall inside a command's window and
//! which after it; keepalive pings are left out because their number follows the clock. A run against Murmur writes
//! the text to `tests/transcripts/<scenario>.txt` (`MUMBLE_BOT_RECORD=1`); every run against the fake compares its
//! text with that file, so a divergence of the fake from Murmur fails a test that runs on every build.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code")]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use mumble_bot::bot::Bot;
use mumble_bot::budget::ConnectionBudget;
use mumble_bot::config::ServerAddress;
use mumble_bot::connect::{ConnectError, Connector, Transport};
use mumble_bot_fake::{Names, render_message};
use mumble_client::message::{self, Message};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::Role;
use crate::support::settle;

/// The bytes of one connection, by direction.
#[derive(Default)]
pub(crate) struct TapData {
    /// What the bot read from the server.
    pub(crate) read: Vec<u8>,
    /// What the bot wrote to the server.
    pub(crate) written: Vec<u8>,
}

/// The shared record of one connection.
pub(crate) type Tap = Arc<Mutex<TapData>>;

/// An async stream that keeps a copy of everything read from it and written to it.
struct TeeStream {
    inner: mumble_bot::connect::BoxStream,
    tap: Tap,
}

impl AsyncRead for TeeStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(result, Poll::Ready(Ok(()))) {
            let mut tap = self.tap.lock().unwrap_or_else(PoisonError::into_inner);
            tap.read.extend_from_slice(&buf.filled()[before..]);
        }
        result
    }
}

impl AsyncWrite for TeeStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(written)) = &result {
            let mut tap = self.tap.lock().unwrap_or_else(PoisonError::into_inner);
            tap.written.extend_from_slice(&buf[..*written]);
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// A connector that records what its connections carry in both directions.
pub(crate) struct Tapped<C> {
    inner: Arc<C>,
    taps: Mutex<Vec<Tap>>,
}

impl<C> Tapped<C> {
    pub(crate) fn new(inner: Arc<C>) -> Self {
        Self {
            inner,
            taps: Mutex::new(Vec::new()),
        }
    }

    /// The tap of the connection made last.
    pub(crate) fn last_tap(&self) -> Tap {
        let taps = self.taps.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(taps.last().expect("a connection was made"))
    }
}

impl<C: Connector> Tapped<C> {
    /// Puts a tap on the stream of `transport`.
    fn tap(&self, transport: &mut Transport) {
        let tap = Tap::default();
        self.taps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::clone(&tap));
        let stream = std::mem::replace(&mut transport.stream, Box::new(tokio::io::empty()));
        transport.stream = Box::new(TeeStream { inner: stream, tap });
    }
}

impl<C: Connector> Connector for Tapped<C> {
    fn connect<'a>(
        &'a self,
        server: &'a ServerAddress,
        budget: &'a ConnectionBudget,
    ) -> Pin<Box<dyn Future<Output = Result<Transport, ConnectError>> + Send + 'a>> {
        Box::pin(async move {
            let mut transport = self.inner.connect(server, budget).await?;
            self.tap(&mut transport);
            Ok(transport)
        })
    }
}

/// One bot of a scenario as the transcript sees it.
struct Participant {
    label: String,
    name: String,
    tap: Tap,
    /// A handle that keeps the bot connected, and reading, until the transcript is taken.
    bot: Option<Bot>,
}

/// The bots a backend connected for the current scenario, in connection order.
#[derive(Default)]
pub(crate) struct Participants {
    list: Mutex<Vec<(Role, Participant)>>,
}

impl Participants {
    /// Registers a bot and returns its scenario-local label (`admin1`, `guest1`, `target1`, `target2`, ...).
    ///
    /// The bot handle stays here until [`Participants::render`], so that what the server still has in flight when
    /// the scenario ends is read before the text is taken.
    pub(crate) fn add(&self, role: Role, name: &str, tap: Tap, bot: Bot) -> String {
        let mut list = self.list.lock().unwrap_or_else(PoisonError::into_inner);
        let prefix = match role {
            Role::Privileged => "admin",
            Role::Unprivileged => "guest",
            Role::Target => "target",
        };
        let number = list.iter().filter(|(other, _)| *other == role).count() + 1;
        let label = format!("{prefix}{number}");
        list.push((
            role,
            Participant {
                label: label.clone(),
                name: name.to_owned(),
                tap,
                bot: Some(bot),
            },
        ));
        label
    }

    /// The transcript text of every registered bot.
    ///
    /// `lobby` and `music` name those two channels; sessions are named by label (session ids are read from each
    /// bot's own `ServerSync`). The handshake burst is left out unless `full`: its order of users is the server's
    /// own, and a scenario of its own checks it. `Ping` lines are left out because their number follows the clock.
    /// The bots are shut down afterwards.
    pub(crate) async fn render(&self, lobby: u32, music: u32, full: bool) -> String {
        settle().await;
        // Copy what is needed out of the lock before anything is awaited.
        let (snapshot, bots) = {
            let mut list = self.list.lock().unwrap_or_else(PoisonError::into_inner);
            let snapshot: Vec<(String, String, Vec<u8>, Vec<u8>)> = list
                .iter()
                .map(|(_, participant)| {
                    let tap = participant.tap.lock().unwrap_or_else(PoisonError::into_inner);
                    (
                        participant.label.clone(),
                        participant.name.clone(),
                        tap.read.clone(),
                        tap.written.clone(),
                    )
                })
                .collect();
            let bots: Vec<Bot> = list
                .iter_mut()
                .filter_map(|(_, participant)| participant.bot.take())
                .collect();
            (snapshot, bots)
        };
        let mut decoded = Vec::new();
        let mut barriers = Vec::new();
        for (_, _, read, written) in &snapshot {
            decoded.push(decode_all(read).await);
            barriers.push(barrier_ids(&decode_all(written).await));
        }
        let names = scope_names(&snapshot, &decoded, lobby, music);
        let mut out = String::new();
        for (((label, ..), items), barriers) in snapshot.iter().zip(&decoded).zip(&barriers) {
            let _ = writeln!(out, "## {label}");
            let mut in_burst = !full;
            let mut lines: Vec<String> = Vec::new();
            for item in items {
                match item {
                    Decoded::Message(message) if matches!(**message, Message::Ping(_)) => {
                        let Message::Ping(pong) = &**message else { continue };
                        if !in_burst && pong.timestamp.is_some_and(|id| barriers.contains(&id)) {
                            lines.push(BARRIER.to_owned());
                        }
                    }
                    Decoded::Message(message) => {
                        if in_burst {
                            in_burst = !matches!(**message, Message::ServerConfig(_));
                        } else {
                            lines.push(render_message(message, &names));
                        }
                    }
                    Decoded::Undecodable { type_id, len } => {
                        if !in_burst {
                            lines.push(format!("undecodable type={type_id} len={len}"));
                        }
                    }
                }
            }
            if full {
                sort_burst_users(&mut lines);
            }
            for line in lines {
                let _ = writeln!(out, "{line}");
            }
        }
        for bot in bots {
            bot.shutdown().await;
        }
        let real: Vec<(String, String)> = snapshot.into_iter().map(|(label, name, ..)| (name, label)).collect();
        scrub(&out, &real)
    }
}

/// Puts the `UserState` lines of the handshake burst, the users already on the server and the new bot itself, in text
/// order. Murmur sends them in the iteration order of a hash table, which differs between runs; the lines after
/// `ServerSync` keep their order.
fn sort_burst_users(lines: &mut [String]) {
    let end = lines
        .iter()
        .position(|line| line.starts_with("ServerSync"))
        .unwrap_or(lines.len());
    let start = lines[..end].iter().position(|line| line.starts_with("UserState"));
    if let Some(start) = start {
        lines[start..end].sort();
    }
}

/// The scenario-local names of the sessions (the bots' labels) and channels (`root`, `Lobby`, `Music`, and the
/// channels a scenario created, named by what is left of their name once the run marker is stripped).
fn scope_names(
    snapshot: &[(String, String, Vec<u8>, Vec<u8>)],
    decoded: &[Vec<Decoded>],
    lobby: u32,
    music: u32,
) -> Names {
    let mut channels: BTreeMap<u32, String> = BTreeMap::new();
    channels.insert(0, "root".to_owned());
    channels.insert(lobby, "Lobby".to_owned());
    channels.insert(music, "Music".to_owned());
    let mut sessions: BTreeMap<u32, String> = BTreeMap::new();
    for ((label, ..), items) in snapshot.iter().zip(decoded) {
        for item in items {
            if let Decoded::Message(message) = item
                && let Message::ServerSync(sync) = &**message
                && let Some(session) = sync.session
            {
                sessions.insert(session, label.clone());
            }
        }
    }
    for item in decoded.iter().flatten() {
        if let Decoded::Message(message) = item
            && let Message::ChannelState(state) = &**message
            && let (Some(id), Some(name)) = (state.channel_id, &state.name)
            && !channels.contains_key(&id)
        {
            let base = strip_run_marker(name);
            let mut alias = base.clone();
            let mut count = 1;
            while channels.values().any(|taken| *taken == alias) {
                count += 1;
                alias = format!("{base}#{count}");
            }
            channels.insert(id, alias);
        }
    }
    let mut names = Names::new();
    for (id, name) in channels {
        names = names.channel(id, name);
    }
    for (id, name) in sessions {
        names = names.session(id, name);
    }
    names
}

/// The line at the pong of a barrier ping.
pub(crate) const BARRIER: &str = "-- barrier";

/// The timestamps of the barrier pings in what a bot wrote: a `Ping` that directly follows a command message.
/// Keepalive pings follow another ping or nothing, and their timestamps share the counter, so they never collide.
fn barrier_ids(written: &[Decoded]) -> BTreeSet<u64> {
    let mut ids = BTreeSet::new();
    let mut after_command = false;
    for item in written {
        let Decoded::Message(message) = item else {
            after_command = false;
            continue;
        };
        match &**message {
            Message::Ping(ping) => {
                if after_command && let Some(id) = ping.timestamp {
                    ids.insert(id);
                }
                after_command = false;
            }
            Message::UserState(_)
            | Message::UserRemove(_)
            | Message::ChannelState(_)
            | Message::ChannelRemove(_)
            | Message::TextMessage(_)
            | Message::RequestBlob(_) => after_command = true,
            _ => after_command = false,
        }
    }
    ids
}

enum Decoded {
    Message(Box<Message>),
    Undecodable { type_id: u16, len: usize },
}

/// Splits the bytes a bot read into frames and decodes each.
async fn decode_all(bytes: &[u8]) -> Vec<Decoded> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while rest.len() >= 6 {
        let type_id = u16::from_be_bytes([rest[0], rest[1]]);
        let len = u32::from_be_bytes([rest[2], rest[3], rest[4], rest[5]]) as usize;
        let Some(whole) = rest.get(..6 + len) else {
            break;
        };
        let mut slice = whole;
        match message::read_message(&mut slice).await {
            Ok(message) => out.push(Decoded::Message(Box::new(message))),
            Err(_) => out.push(Decoded::Undecodable { type_id, len }),
        }
        rest = &rest[6 + len..];
    }
    out
}

/// `made-4242-3` becomes `made`: names the scenarios generate carry the process id and a counter.
fn strip_run_marker(name: &str) -> String {
    let pid = format!("-{}-", std::process::id());
    match name.find(&pid) {
        Some(at) => {
            let digits = name[at + pid.len()..].chars().take_while(char::is_ascii_digit).count();
            let mut out = name[..at].to_owned();
            out.push_str(&name[at + pid.len() + digits..]);
            out
        }
        None => name.to_owned(),
    }
}

/// Replaces the bots' real names by their labels, drops run markers and the registered ids.
fn scrub(text: &str, names: &[(String, String)]) -> String {
    // Two passes through placeholders: a label may equal another bot's real name.
    let mut out = text.to_owned();
    for (index, (name, _)) in names.iter().enumerate() {
        out = out.replace(&format!("{name:?}"), &format!("\"\u{1}{index}\u{1}\""));
    }
    for (index, (_, label)) in names.iter().enumerate() {
        out = out.replace(&format!("\u{1}{index}\u{1}"), label);
    }
    while out.contains(&format!("-{}-", std::process::id())) {
        out = strip_run_marker(&out);
    }
    let mut result = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(at) = rest.find("user_id=") {
        result.push_str(&rest[..at + "user_id=".len()]);
        rest = &rest[at + "user_id=".len()..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        result.push_str("<registered>");
        rest = &rest[digits..];
    }
    result.push_str(rest);
    result
}

/// Where the transcript of `scenario` is committed.
pub(crate) fn path(scenario: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("transcripts")
        .join(format!("{scenario}.txt"))
}

/// The lines whose position next to the last barrier of a section the server does not fix, by scenario.
///
/// Murmur removes the emptied temporary channel while it handles the move that empties it, and sends the removal
/// either just before or just after the answer to the barrier ping that closes the move. Both are correct; the
/// comparison treats them alike.
const FLOATING_AFTER_LAST_BARRIER: &[(&str, &str)] = &[(
    "temporary_channel_create_moves_the_creator_in",
    "ChannelRemove channel=temp",
)];

/// Moves `line`, when a section of `text` has it just before its last barrier, to just after that barrier. Every other
/// line, and a `line` anywhere else, stays where it is.
pub(crate) fn line_after_last_barrier(text: &str, line: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    let mut start = 0;
    while start < lines.len() {
        let end = lines[start + 1..]
            .iter()
            .position(|candidate| candidate.starts_with("## "))
            .map_or(lines.len(), |offset| start + 1 + offset);
        let last_barrier = lines[start..end].iter().rposition(|candidate| *candidate == BARRIER);
        if let Some(barrier) = last_barrier.map(|offset| start + offset)
            && barrier > start
            && lines[barrier - 1] == line
        {
            lines.swap(barrier - 1, barrier);
        }
        start = end;
    }
    let mut out = lines.join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// `text` with the order of the lines the server does not fix, for `scenario`, made canonical.
fn canonical(scenario: &str, text: &str) -> String {
    FLOATING_AFTER_LAST_BARRIER
        .iter()
        .filter(|(name, _)| *name == scenario)
        .fold(text.to_owned(), |text, (_, line)| line_after_last_barrier(&text, line))
}

/// Writes the transcript when `MUMBLE_BOT_RECORD` is set, otherwise compares `text` with the committed one.
///
/// The comparison accepts either order of the lines in [`FLOATING_AFTER_LAST_BARRIER`]; the recorded file keeps the
/// text as it was run.
pub(crate) fn check(scenario: &str, text: &str) {
    let file = path(scenario);
    if std::env::var("MUMBLE_BOT_RECORD").is_ok_and(|value| value == "1") {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&file)
        .unwrap_or_else(|error| panic!("no committed transcript {}: {error}", file.display()));
    assert!(
        canonical(scenario, text) == canonical(scenario, &committed),
        "the transcript of {scenario} differs from the one recorded from Murmur ({})\n--- recorded from Murmur\n{committed}--- this run\n{text}",
        file.display()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const REMOVE: &str = "ChannelRemove channel=temp";

    #[test]
    fn the_normaliser_accepts_both_orders_and_moves_nothing_else() {
        let after = "## admin1\nUserState a\n-- barrier\nUserState b\n-- barrier\nChannelRemove channel=temp\n";
        let before = "## admin1\nUserState a\n-- barrier\nUserState b\nChannelRemove channel=temp\n-- barrier\n";
        assert_eq!(line_after_last_barrier(before, REMOVE), after);
        assert_eq!(line_after_last_barrier(after, REMOVE), after);

        // A removal before an earlier barrier, or another line before the last one, is not touched.
        let early = "## admin1\nChannelRemove channel=temp\n-- barrier\nUserState b\n-- barrier\n";
        assert_eq!(line_after_last_barrier(early, REMOVE), early);
        let other = "## admin1\nUserState b\nChannelRemove channel=other\n-- barrier\n";
        assert_eq!(line_after_last_barrier(other, REMOVE), other);
        // Without a barrier, and for an empty text, nothing happens.
        assert_eq!(
            line_after_last_barrier("## admin1\nChannelRemove channel=temp\n", REMOVE),
            "## admin1\nChannelRemove channel=temp\n"
        );
        assert_eq!(line_after_last_barrier("", REMOVE), "");
    }

    #[test]
    fn every_section_is_normalised_on_its_own() {
        let text = "## admin1\nChannelRemove channel=temp\n-- barrier\n## guest1\nUserState x\nChannelRemove channel=temp\n-- barrier\n";
        let expected = "## admin1\n-- barrier\nChannelRemove channel=temp\n## guest1\nUserState x\n-- barrier\nChannelRemove channel=temp\n";
        assert_eq!(line_after_last_barrier(text, REMOVE), expected);
    }

    #[test]
    fn only_the_listed_scenario_is_normalised() {
        let before = "## admin1\nChannelRemove channel=temp\n-- barrier\n";
        assert_ne!(
            canonical("temporary_channel_create_moves_the_creator_in", before),
            before
        );
        assert_eq!(canonical("another_scenario", before), before);
    }
}
