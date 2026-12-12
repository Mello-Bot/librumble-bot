//! Raw receive on the voice task, under paused time: which packets reach the consumer from the TCP tunnel and from
//! UDP datagrams, and what each path does to the crypt state. The sink's own rules (known sessions, full queue) are
//! tested in `receive`; here the task feeds it.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use bytes::Bytes;
use mumble_client::message::Message;
use mumble_client::mumble_proto::tcp::UserState;
use mumble_client::mumble_proto::udp::{Audio, Ping, audio::Header};
use mumble_client::udp::{self, UdpMessage};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use super::datagram::memory_pair;
use super::udp_tests::{Server, crypt_setup};
use super::{
    ConnectionVoice, RawSink, VoiceCommand, VoiceLink, VoicePacket, VoicePackets, VoiceToActor, packet_channel,
    start_with_path,
};
use crate::config::{AudioChannels, UdpMode};
use crate::io::VoiceJob;
use crate::state::{ServerState, StateLimits, StateMut};
use crate::stats::{CryptCounters, StatsAtomics};

/// A speaker the state cache knows.
pub(super) const KNOWN: u32 = 5;

/// A session the state cache has never heard of.
pub(super) const STRANGER: u32 = 99;

/// A state that holds the given sessions.
pub(super) fn state_with(sessions: &[u32]) -> Arc<ServerState> {
    let mut state = StateMut::disconnected(StateLimits {
        max_users: 100,
        max_channels: 100,
    });
    for &session in sessions {
        let message = Message::UserState(UserState {
            session: Some(session),
            name: Some(format!("user{session}")),
            channel_id: Some(0),
            ..UserState::default()
        });
        state.apply(&message).unwrap();
    }
    Arc::new(state.snapshot(1))
}

/// The packet a server relays to a client: the `Audio` message with the sender filled in.
pub(super) fn relayed(sender: u32, frame_number: u64, opus: &[u8]) -> Audio {
    Audio {
        header: Some(Header::Context(0)),
        sender_session: sender,
        frame_number,
        opus_data: opus.to_vec(),
        is_terminator: false,
        ..Audio::default()
    }
}

struct Rig {
    commands: mpsc::Sender<VoiceCommand>,
    from_task: mpsc::Receiver<VoiceToActor>,
    /// `None` without raw receive.
    tunnel: Option<mpsc::Sender<Bytes>>,
    packets: VoicePackets,
    server: Server,
    stats: Arc<StatsAtomics>,
    crypt: Arc<CryptCounters>,
    _state: watch::Sender<Arc<ServerState>>,
    _lane: mpsc::Receiver<VoiceJob>,
    task: JoinHandle<()>,
}

/// A voice task with a UDP path and raw receive, whose cache knows [`KNOWN`]; `queue` is the capacity of the queues.
fn rig(queue: usize) -> Rig {
    let stats = Arc::new(StatsAtomics::default());
    let crypt = Arc::new(CryptCounters::default());
    // Nothing reads the lane in these tests; its end stays alive so that the task never sees a gone writer.
    let (lane, lane_rx) = mpsc::channel(64);
    let (path, peer) = memory_pair();
    let (sender, packets) = packet_channel(queue);
    let (state_tx, state_rx) = watch::channel(state_with(&[KNOWN]));
    let sink = RawSink::new(sender, state_rx, Arc::clone(&stats));
    let setup = crypt_setup();
    let (link, task) = start_with_path(
        AudioChannels::Mono,
        ConnectionVoice {
            bandwidth: &watch::channel(72_000).0,
            server_bandwidth: None,
            crypt_setup: Some(&setup),
            server_version: None,
            udp_mode: UdpMode::Auto,
            udp_peer: None,
            known_broken: &Arc::new(AtomicBool::new(false)),
            raw: Some(&sink),
        },
        Some(path),
        lane,
        Arc::clone(&stats),
        Arc::clone(&crypt),
    );
    let VoiceLink::Running {
        commands,
        from_task,
        tunnel,
        ..
    } = link
    else {
        panic!("voice is unavailable");
    };
    Rig {
        commands,
        from_task,
        tunnel,
        packets,
        server: Server::new(peer),
        stats,
        crypt,
        _state: state_tx,
        _lane: lane_rx,
        task: tokio::spawn(task.expect("a voice task").run()),
    }
}

impl Rig {
    async fn settle(&self) {
        sleep(Duration::from_millis(10)).await;
    }

    /// Puts a plaintext packet on the tunnel queue, as the actor does for a `UDPTunnel` message.
    async fn tunnel(&self, audio: &Audio) {
        let packet = udp::encode(&UdpMessage::Audio(audio.clone()));
        self.tunnel
            .as_ref()
            .expect("raw receive is on")
            .send(packet)
            .await
            .unwrap();
        self.settle().await;
    }

    /// Everything the consumer has been handed.
    fn received(&mut self) -> Vec<VoicePacket> {
        std::iter::from_fn(|| self.packets.try_recv()).collect()
    }

    async fn shutdown(self) {
        drop(self.commands);
        timeout(Duration::from_secs(5), self.task).await.unwrap().unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn tunnel_packets_from_others_are_not_decrypted() {
    let mut rig = rig(16);
    rig.settle().await;
    // The tunnel carries the plain packet: it is parsed as it is, without a key.
    rig.tunnel(&relayed(KNOWN, 4, &[1, 2, 3])).await;
    let got = rig.received();
    assert_eq!(got.len(), 1, "the plaintext tunnel packet reaches the consumer");
    assert_eq!((got[0].sender.0, got[0].frame_number), (KNOWN, 4));
    assert_eq!(&got[0].opus[..], &[1, 2, 3]);
    let counters = rig.crypt.load();
    assert_eq!(
        (counters.good, counters.late, counters.lost, counters.resync),
        (0, 0, 0, 0),
        "a tunnelled packet leaves the crypt state alone"
    );
    assert!(rig.from_task.try_recv().is_err(), "and asks for no resynchronisation");

    // A UDP datagram is encrypted: it is decrypted, which the crypt counters show.
    rig.server.send(&UdpMessage::Audio(relayed(KNOWN, 6, &[4, 5])));
    rig.settle().await;
    let got = rig.received();
    assert_eq!(got.len(), 1, "the encrypted datagram reaches the consumer");
    assert_eq!((got[0].sender.0, got[0].frame_number), (KNOWN, 6));
    assert_eq!(rig.crypt.load().good, 1);

    // The plain packet sent as a datagram is not a valid ciphertext: it is not delivered, and the stream of valid
    // datagrams is not disturbed.
    let plain = udp::encode(&UdpMessage::Audio(relayed(KNOWN, 8, &[6])));
    rig.server.peer.send(&plain);
    rig.settle().await;
    assert!(rig.received().is_empty(), "a plaintext datagram does not decrypt");
    rig.server.send(&UdpMessage::Audio(relayed(KNOWN, 10, &[7])));
    rig.settle().await;
    assert_eq!(rig.received().len(), 1);
    assert_eq!(rig.crypt.load().good, 2);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn raw_receive_only_for_known_sessions_on_both_paths() {
    let mut rig = rig(16);
    rig.settle().await;
    rig.tunnel(&relayed(STRANGER, 0, &[1])).await;
    rig.server.send(&UdpMessage::Audio(relayed(STRANGER, 2, &[2])));
    rig.settle().await;
    assert!(
        rig.received().is_empty(),
        "neither path forwards a session the cache lacks"
    );
    // The datagram decrypted all the same: dropping happens after the crypt state moved on.
    assert_eq!(rig.crypt.load().good, 1);
    rig.tunnel(&relayed(KNOWN, 4, &[3])).await;
    rig.server.send(&UdpMessage::Audio(relayed(KNOWN, 6, &[4])));
    rig.settle().await;
    let senders: Vec<u32> = rig.received().iter().map(|p| p.sender.0).collect();
    assert_eq!(senders, [KNOWN, KNOWN]);
    assert_eq!(rig.stats.snapshot().voice_packets_received, 2);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn unusable_tunnel_packets_are_ignored() {
    let mut rig = rig(16);
    rig.settle().await;
    let tunnel = rig.tunnel.clone().unwrap();
    for junk in [&[][..], &[0x20][..], &[0x20, 0xff, 0xff, 0xff][..], &[0xde; 64][..]] {
        tunnel.send(Bytes::copy_from_slice(junk)).await.unwrap();
    }
    // Audio without Opus data is refused as well.
    rig.tunnel(&relayed(KNOWN, 0, &[])).await;
    assert!(rig.received().is_empty());
    rig.tunnel(&relayed(KNOWN, 2, &[9])).await;
    assert_eq!(rig.received().len(), 1, "the task carries on after junk");
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_tunnelled_ping_is_not_a_udp_pong() {
    let mut rig = rig(16);
    rig.settle().await;
    // The task sent its first UDP ping at start; a pong for it through the tunnel must not count as a UDP round trip.
    let stamps: Vec<u64> = rig
        .server
        .collect()
        .into_iter()
        .filter_map(|message| match message {
            UdpMessage::Ping(ping) => Some(ping.timestamp),
            UdpMessage::Audio(_) => None,
        })
        .collect();
    assert_eq!(stamps.len(), 1);
    let pong = udp::encode(&UdpMessage::Ping(Ping {
        timestamp: stamps[0],
        ..Ping::default()
    }));
    rig.tunnel.as_ref().unwrap().send(pong).await.unwrap();
    rig.settle().await;
    assert_eq!(rig.stats.snapshot().udp_rtt.samples, 0);
    assert!(rig.received().is_empty());
    // Through UDP the same pong counts.
    rig.server.pong(stamps[0]);
    rig.settle().await;
    assert_eq!(rig.stats.snapshot().udp_rtt.samples, 1);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_consumer_that_does_not_read_gets_drops_and_the_task_keeps_going() {
    let mut rig = rig(2);
    rig.settle().await;
    for n in 0..5 {
        rig.tunnel(&relayed(KNOWN, n * 2, &[1])).await;
    }
    let counters = rig.stats.snapshot();
    assert_eq!(
        (counters.voice_packets_received, counters.voice_packets_dropped),
        (2, 3)
    );
    let numbers: Vec<u64> = rig.received().iter().map(|p| p.frame_number).collect();
    assert_eq!(numbers, [0, 2], "the packets that fit are kept in order");
    // The UDP path still works: a pong is answered with a round trip.
    let stamp = rig
        .server
        .collect()
        .into_iter()
        .find_map(|message| match message {
            UdpMessage::Ping(ping) => Some(ping.timestamp),
            UdpMessage::Audio(_) => None,
        })
        .unwrap();
    rig.server.pong(stamp);
    rig.settle().await;
    assert_eq!(rig.stats.snapshot().udp_rtt.samples, 1);
    rig.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn the_task_ends_when_the_actor_drops_the_tunnel() {
    let rig = rig(4);
    let Rig {
        commands, tunnel, task, ..
    } = rig;
    // Keep the command channel open: the end of the tunnel alone ends the task.
    drop(tunnel);
    timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
    drop(commands);
}

#[tokio::test(start_paused = true)]
async fn a_full_tunnel_queue_drops_and_counts() {
    // The task is not spawned, so nothing drains the tunnel queue.
    let stats = Arc::new(StatsAtomics::default());
    let (sender, _packets) = packet_channel(2);
    let (_state_tx, state_rx) = watch::channel(state_with(&[KNOWN]));
    let sink = RawSink::new(sender, state_rx, Arc::clone(&stats));
    let setup = crypt_setup();
    let (lane, _lane_rx) = mpsc::channel(4);
    let (link, _task) = start_with_path(
        AudioChannels::Mono,
        ConnectionVoice {
            bandwidth: &watch::channel(72_000).0,
            server_bandwidth: None,
            crypt_setup: Some(&setup),
            server_version: None,
            udp_mode: UdpMode::TunnelOnly,
            udp_peer: None,
            known_broken: &Arc::default(),
            raw: Some(&sink),
        },
        None,
        lane,
        Arc::clone(&stats),
        Arc::default(),
    );
    let audio = |sender, frame| udp::encode(&UdpMessage::Audio(relayed(sender, frame, &[1, 2, 3])));
    for frame in 0..5 {
        link.tunnel_packet(audio(KNOWN, frame), &stats);
    }
    assert_eq!(stats.snapshot().voice_packets_dropped, 3, "two fit, three do not");
    // What the sink would not deliver is not counted when the queue is full: audio of an unknown session, a ping,
    // a packet that does not parse.
    link.tunnel_packet(audio(STRANGER, 9), &stats);
    link.tunnel_packet(udp::encode(&UdpMessage::Ping(Ping::default())), &stats);
    link.tunnel_packet(Bytes::from_static(&[0, 0xff, 0xff]), &stats);
    link.tunnel_packet(Bytes::new(), &stats);
    assert_eq!(
        stats.snapshot().voice_packets_dropped,
        3,
        "only packets of known senders count"
    );
}

#[tokio::test(start_paused = true)]
async fn without_raw_receive_the_tunnel_is_not_read() {
    let stats = Arc::new(StatsAtomics::default());
    let setup = crypt_setup();
    let (lane, _lane_rx) = mpsc::channel(4);
    let (link, _task) = start_with_path(
        AudioChannels::Mono,
        ConnectionVoice {
            bandwidth: &watch::channel(72_000).0,
            server_bandwidth: None,
            crypt_setup: Some(&setup),
            server_version: None,
            udp_mode: UdpMode::TunnelOnly,
            udp_peer: None,
            known_broken: &Arc::default(),
            raw: None,
        },
        None,
        lane,
        Arc::clone(&stats),
        Arc::default(),
    );
    assert!(matches!(&link, VoiceLink::Running { tunnel: None, .. }));
    for _ in 0..5 {
        link.tunnel_packet(Bytes::from_static(&[1, 2, 3]), &stats);
    }
    assert_eq!(
        stats.snapshot().voice_packets_dropped,
        0,
        "nothing is queued, so nothing is dropped"
    );
}
