//! Voice sending: playback, pacing, bitrate and transports.
//!
//! One voice task per connection owns the `VoiceSession` (crypto, Opus encoder), paces the frames of the playback
//! in progress and sends them. A source task per playback reads the caller's PCM. The actor talks to the voice task
//! through `VoiceLink`: it forwards play requests and `CryptSetup` messages, the bandwidth the bot asks for reaches
//! the task through a `watch` channel (the latest value, never queued), and the voice task
//! asks the actor, through `VoiceToActor`, to send a `CryptSetup` on the control lane (the actor is the lane's only
//! producer).
//!
//! Voice goes over UDP, encrypted, while UDP works, and through the plaintext TCP tunnel otherwise; librumble encodes
//! a tunnel packet without encryption because TCP is already inside TLS. librumble's `TransportPolicy` chooses the
//! transport from the counters of the server's keep-alive pongs (see `task`), `udp::PingClock` numbers the UDP pings
//! and `datagram::DatagramPath` is the socket behind them.
//!
//! With raw receive on, the audio of other users, from UDP datagrams (decrypted) and from the tunnel (plaintext),
//! goes to the consumer as [`VoicePacket`]s; see `receive`.

mod bitrate;
mod datagram;
mod gain;
mod pacer;
mod playback;
mod receive;
#[cfg(test)]
mod receive_tests;
mod source;
mod task;
mod udp;
#[cfg(test)]
mod udp_tests;

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use bytes::Bytes;
use mumble_client::codec::{Channels, Encoder, Preset, SAMPLE_RATE, Vbr};
use mumble_client::message::SecretCryptSetup;
use mumble_client::mumble_proto::tcp::{CryptSetup, Version};
use mumble_client::voice::{VoiceSession, WireFormat};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, timeout_at};
use tracing::{debug, warn};

pub use gain::Gain;
pub use playback::{Playback, PlaybackEnd};
pub use receive::{VoicePacket, VoicePackets};

pub(crate) use receive::{RawSink, channel as packet_channel};
pub(crate) use source::PcmSource;
pub(crate) use task::VoiceTask;

use crate::config::{AudioChannels, UdpMode};
use crate::io::VoiceJob;
use crate::stats::{CryptCounters, StatsAtomics};

use datagram::DatagramPath;
use task::{RawParts, UdpParts};

/// Capacity of the actor's command channel to the voice task, and of the channel back.
const CHANNEL_CAPACITY: usize = 16;

/// Slots of the command channel that only [`VoiceCommand::CryptSetup`] and [`VoiceCommand::Close`] may take, so that
/// a channel filled by the hot-path commands (play requests, ping ticks) cannot lose them.
const CONTROL_RESERVE: usize = 2;

/// Why the bot cannot play audio on a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum VoiceUnavailable {
    /// The server sent no usable `CryptSetup`, which the voice session is built from.
    #[error("the server sent no usable CryptSetup")]
    NoCryptSetup,
    /// The server is older than Mumble 1.5, whose voice packets the bot does not send.
    #[error("the server speaks the legacy voice format, which the bot does not send")]
    LegacyServer,
    /// The Opus encoder could not be created or configured.
    #[error("the Opus encoder could not be set up")]
    EncoderFailed,
    /// The bandwidth in force cannot carry the lowest Opus bitrate plus the per-packet overhead (22.8 kb/s over UDP,
    /// 27.6 kb/s through the tunnel). The server would drop every packet, so none is sent.
    #[error("the bandwidth of {available} b/s is below the {needed} b/s that voice needs")]
    BandwidthTooLow {
        /// The lower of the configured and the server's bandwidth, in bits per second.
        available: u32,
        /// The bandwidth needed, in bits per second.
        needed: u32,
    },
}

/// Why [`Bot::play`](crate::bot::Bot::play) refused to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PlayError {
    /// The bot is not connected, or the connection ended before the playback started.
    #[error("the bot is not connected")]
    NotConnected,
    /// Voice cannot be sent on this connection.
    #[error("voice is unavailable: {0}")]
    VoiceUnavailable(#[from] VoiceUnavailable),
    /// The bot has stopped.
    #[error("the bot has stopped")]
    Terminated,
}

/// A request to start a playback, answered by the voice task.
pub(crate) struct PlayRequest {
    pub(crate) source: PcmSource,
    pub(crate) gain: Gain,
    pub(crate) reply: oneshot::Sender<Result<Playback, PlayError>>,
}

impl fmt::Debug for PlayRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlayRequest")
            .field("gain", &self.gain)
            .finish_non_exhaustive()
    }
}

/// What the actor asks of the voice task.
#[derive(Debug)]
pub(crate) enum VoiceCommand {
    /// Start a playback, ending the one in progress with [`PlaybackEnd::Replaced`].
    Play(Box<PlayRequest>),
    /// The bandwidth the server allows changed (`None`: unknown).
    ServerBandwidth(Option<u32>),
    /// A `CryptSetup` the server sent after the handshake.
    CryptSetup(Box<SecretCryptSetup>),
    /// The keep-alive clock of the actor ticked: the voice task sends a UDP ping.
    PingTick,
    /// The pong of a keep-alive ping arrived with the server's count of the bot's datagrams that decrypted (absent:
    /// 0): the voice task applies the transport rule.
    TcpPong { remote_good: u32 },
    /// End the playback with [`PlaybackEnd::Shutdown`] (after a terminator), acknowledge, and stop.
    Close { done: oneshot::Sender<()> },
}

/// What the voice task asks of the actor.
#[derive(Debug)]
pub(crate) enum VoiceToActor {
    /// Send this `CryptSetup` to the server on the control lane.
    SendCryptSetup(Box<CryptSetup>),
}

/// The actor's end of a connection's voice.
#[derive(Debug)]
pub(crate) enum VoiceLink {
    /// No voice on this connection.
    Unavailable(VoiceUnavailable),
    /// A voice task runs.
    Running {
        commands: mpsc::Sender<VoiceCommand>,
        from_task: mpsc::Receiver<VoiceToActor>,
        /// Carries the packets the server sent through the TCP tunnel; `None` without raw receive.
        tunnel: Option<mpsc::Sender<Bytes>>,
        /// The sink of raw receive, to tell which dropped tunnel packets would have counted.
        sink: Option<RawSink>,
    },
}

/// What the voice of a connection is built from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConnectionVoice<'a> {
    /// Whether the bot uses UDP at all.
    pub(crate) udp_mode: UdpMode,
    /// The address UDP voice goes to; `None` for a transport without one, which has no UDP path.
    pub(crate) udp_peer: Option<SocketAddr>,
    /// Whether UDP was found broken on an earlier connection of the bot (kept in memory only, never persisted); the
    /// voice task keeps it up to date.
    pub(crate) known_broken: &'a Arc<AtomicBool>,
    /// Where received audio goes; `None` unless the bot receives raw voice.
    pub(crate) raw: Option<&'a RawSink>,
    /// The bandwidth the bot asks for, in bits per second. The voice task subscribes to it: a change reaches it as the
    /// latest value, never queued behind other commands and never dropped.
    pub(crate) bandwidth: &'a watch::Sender<u32>,
    /// The bandwidth the server allows.
    pub(crate) server_bandwidth: Option<u32>,
    pub(crate) crypt_setup: Option<&'a SecretCryptSetup>,
    pub(crate) server_version: Option<&'a Version>,
}

/// Builds the voice of a connection: the link for the actor and, when voice is possible, the task to spawn.
///
/// `lane` is the writer's voice lane; `crypt` receives the crypt counters of the session. Binds the UDP socket (inside
/// the runtime) unless the connection has no UDP path; a socket that cannot be bound leaves the connection on the
/// tunnel.
pub(crate) fn start(
    channels: AudioChannels,
    connection: ConnectionVoice<'_>,
    lane: mpsc::Sender<VoiceJob>,
    stats: Arc<StatsAtomics>,
    crypt: Arc<CryptCounters>,
) -> (VoiceLink, Option<VoiceTask>) {
    let path = match (connection.udp_mode, connection.udp_peer) {
        (UdpMode::Auto, Some(peer)) => match DatagramPath::bind(peer) {
            Ok(path) => Some(path),
            Err(error) => {
                warn!(%error, "no UDP socket: voice uses the TCP tunnel on this connection");
                None
            }
        },
        _ => None,
    };
    start_with_path(channels, connection, path, lane, stats, crypt)
}

/// [`start`] over an already built datagram path (`None`: no UDP).
fn start_with_path(
    channels: AudioChannels,
    connection: ConnectionVoice<'_>,
    path: Option<DatagramPath>,
    lane: mpsc::Sender<VoiceJob>,
    stats: Arc<StatsAtomics>,
    crypt: Arc<CryptCounters>,
) -> (VoiceLink, Option<VoiceTask>) {
    let ConnectionVoice {
        bandwidth,
        server_bandwidth,
        crypt_setup,
        server_version,
        known_broken,
        raw,
        udp_mode: _,
        udp_peer: _,
    } = connection;
    match build_session(channels, crypt_setup, server_version) {
        Err(reason) => {
            debug!(%reason, "voice is unavailable on this connection");
            (VoiceLink::Unavailable(reason), None)
        }
        Ok(session) => {
            let (commands, command_rx) = mpsc::channel(CHANNEL_CAPACITY);
            let (to_actor, from_task) = mpsc::channel(CHANNEL_CAPACITY);
            let sink = raw.cloned();
            let (tunnel, raw) = match raw {
                Some(sink) => {
                    let (tunnel, packets) = mpsc::channel(sink.capacity());
                    (
                        Some(tunnel),
                        Some(RawParts {
                            sink: sink.clone(),
                            tunnel: packets,
                        }),
                    )
                }
                None => (None, None),
            };
            let task = VoiceTask::new(task::TaskParts {
                session,
                commands: command_rx,
                to_actor,
                lane,
                stats,
                crypt,
                udp: path.map(|path| UdpParts {
                    path,
                    known_broken: Arc::clone(known_broken),
                }),
                raw,
                channels: channel_count(channels),
                bandwidth: bandwidth.subscribe(),
                server_bandwidth,
            });
            (
                VoiceLink::Running {
                    commands,
                    from_task,
                    tunnel,
                    sink,
                },
                Some(task),
            )
        }
    }
}

fn channel_count(channels: AudioChannels) -> usize {
    match channels {
        AudioChannels::Mono => 1,
        AudioChannels::Stereo => 2,
    }
}

/// The codec's channel layout for the configured one.
fn codec_channels(channels: AudioChannels) -> Channels {
    match channels {
        AudioChannels::Mono => Channels::Mono,
        AudioChannels::Stereo => Channels::Stereo,
    }
}

/// The share of packets, in percent, that the encoder expects to get lost.
///
/// Opus then relies less on earlier packets, so that a lost one harms the next ones less. For music at the bot's bitrates
/// it costs almost nothing when no packet is lost (librumble, `porting/WP-L14.md`). In-band copies stay off
/// (`InbandFec::Off`, the default): for them libopus leaves its music mode, which sounds worse.
const EXPECTED_PACKET_LOSS_PERCENT: u8 = 5;

/// The Opus encoder of a connection: made for music, with constant bitrate, so that no peak crosses the server's
/// bandwidth check, and with [`EXPECTED_PACKET_LOSS_PERCENT`].
fn build_encoder(channels: AudioChannels) -> Result<Encoder, VoiceUnavailable> {
    let mut encoder = Encoder::new(codec_channels(channels), SAMPLE_RATE, Preset::Audio).map_err(|error| {
        warn!(?error, "the Opus encoder could not be created");
        VoiceUnavailable::EncoderFailed
    })?;
    encoder.set_vbr(Vbr::Off).map_err(|error| {
        warn!(?error, "the Opus encoder refused constant bitrate");
        VoiceUnavailable::EncoderFailed
    })?;
    encoder
        .set_expected_packet_loss(EXPECTED_PACKET_LOSS_PERCENT)
        .map_err(|error| {
            warn!(?error, "the Opus encoder refused the expected packet loss");
            VoiceUnavailable::EncoderFailed
        })?;
    Ok(encoder)
}

/// The voice session of a connection: the encoder of [`build_encoder`] over the crypto state from `CryptSetup`.
fn build_session(
    channels: AudioChannels,
    crypt_setup: Option<&SecretCryptSetup>,
    server_version: Option<&Version>,
) -> Result<VoiceSession, VoiceUnavailable> {
    let crypt_setup = crypt_setup.ok_or(VoiceUnavailable::NoCryptSetup)?;
    let encoder = build_encoder(channels)?;
    let session = VoiceSession::new(crypt_setup, server_version, encoder).map_err(|error| {
        // The error never carries key material.
        debug!(?error, "no voice session from the CryptSetup");
        VoiceUnavailable::NoCryptSetup
    })?;
    if session.format() != WireFormat::Protobuf {
        return Err(VoiceUnavailable::LegacyServer);
    }
    Ok(session)
}

impl VoiceLink {
    /// Hands a play request to the voice task, or answers it when voice cannot start it.
    pub(crate) fn play(&self, request: PlayRequest) {
        match self {
            Self::Unavailable(reason) => {
                // The caller may have stopped waiting.
                let _ = request.reply.send(Err(PlayError::VoiceUnavailable(*reason)));
            }
            Self::Running { commands, .. } => {
                // A channel full up to the reserve, or closed, means the voice task is gone or stuck: the
                // connection is ending.
                if commands.capacity() <= CONTROL_RESERVE {
                    let _ = request.reply.send(Err(PlayError::NotConnected));
                } else if let Err(error) = commands.try_send(VoiceCommand::Play(Box::new(request)))
                    && let VoiceCommand::Play(request) = error.into_inner()
                {
                    let _ = request.reply.send(Err(PlayError::NotConnected));
                }
            }
        }
    }

    /// Tells the voice task about a change; nothing happens when there is no voice task. Never waits: a channel full
    /// up to the reserve for [`VoiceLink::notify_control`] drops the command.
    pub(crate) fn notify(&self, command: VoiceCommand) {
        if let Self::Running { commands, .. } = self {
            if commands.capacity() <= CONTROL_RESERVE {
                warn!("the voice task did not take a command: its queue is full");
            } else if let Err(error) = commands.try_send(command) {
                warn!(%error, "the voice task did not take a command");
            }
        }
    }

    /// Like [`VoiceLink::notify`] for a command that must not be lost (`CryptSetup`): it may use the slots the
    /// other commands leave free. Never waits.
    pub(crate) fn notify_control(&self, command: VoiceCommand) {
        if let Self::Running { commands, .. } = self
            && let Err(error) = commands.try_send(command)
        {
            // A `CryptSetup` in the error carries key material and wipes itself when the error is dropped.
            warn!(%error, "the voice task did not take a control command");
        }
    }

    /// Hands a packet the server sent through the TCP tunnel to the voice task, which forwards it when it is audio
    /// of a known session. A full queue drops the packet and counts it when it is audio of a known sender; without raw
    /// receive nothing is queued.
    pub(crate) fn tunnel_packet(&self, packet: Bytes, stats: &StatsAtomics) {
        if let Self::Running {
            tunnel: Some(tunnel),
            sink,
            ..
        } = self
            && let Err(mpsc::error::TrySendError::Full(packet)) = tunnel.try_send(packet)
            && sink.as_ref().is_some_and(|sink| sink.would_count(&packet))
        {
            stats.add_voice_packet_dropped();
        }
    }

    /// Ends the playback in progress with [`PlaybackEnd::Shutdown`] and waits, until `deadline` at the latest, for the
    /// voice task to have queued its terminator and stopped. The request waits for a free slot of the command
    /// channel (within the same deadline), so a full channel does not lose it.
    pub(crate) async fn close(&self, deadline: Instant) {
        let Self::Running { commands, .. } = self else {
            return;
        };
        let (done, acknowledged) = oneshot::channel();
        if let Ok(Ok(())) = timeout_at(deadline, commands.send(VoiceCommand::Close { done })).await {
            // An error is the voice task ending without an answer, which is as good.
            let _ = timeout_at(deadline, acknowledged).await;
        }
    }

    /// The next request of the voice task; never resolves when there is no voice task, or when it has ended (the
    /// actor learns of that from the connection's task set).
    pub(crate) async fn recv(&mut self) -> VoiceToActor {
        if let Self::Running { from_task, .. } = self
            && let Some(request) = from_task.recv().await
        {
            return request;
        }
        std::future::pending().await
    }
}

#[cfg(test)]
mod tests {
    use mumble_client::codec::InbandFec;

    use super::*;

    #[test]
    fn the_encoder_is_set_up_for_music_over_a_lossy_network() {
        for (channels, expected) in [
            (AudioChannels::Mono, Channels::Mono),
            (AudioChannels::Stereo, Channels::Stereo),
        ] {
            let encoder = build_encoder(channels).unwrap();
            assert_eq!(encoder.channels(), expected);
            assert_eq!(encoder.preset(), Preset::Audio);
            assert_eq!(encoder.vbr(), Vbr::Off);
            assert_eq!(encoder.expected_packet_loss(), 5);
            assert_eq!(encoder.inband_fec(), InbandFec::Off);
        }
    }
}
