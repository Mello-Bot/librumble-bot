//! The datagram path of voice: a connected UDP socket, or an in-memory pair in tests.
//!
//! The policy tests of the voice task run on the in-memory pair under paused time. With a real socket the clock
//! would auto-advance while the task waits for I/O, and the 20 s rules could not be driven deterministically.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use tokio::net::UdpSocket;
#[cfg(test)]
use tokio::sync::mpsc;

/// Where encrypted voice datagrams go to and come from.
#[derive(Debug)]
pub(super) enum DatagramPath {
    /// A UDP socket connected to the server, so only the server's datagrams are received.
    ///
    /// Sending goes through a duplicate of the descriptor used as a plain non-blocking socket: tokio's `try_send`
    /// answers `WouldBlock` until its driver has reported the socket writable, which a fresh socket does not yet
    /// have when the first datagram is due.
    Udp {
        receive: UdpSocket,
        send: std::net::UdpSocket,
    },
    /// One end of an in-memory pair, see [`memory_pair`].
    #[cfg(test)]
    Memory(memory::MemoryEnd),
}

impl DatagramPath {
    /// Binds an unspecified local address of the family of `peer` and connects the socket to `peer`.
    ///
    /// Must run inside a tokio runtime. An IPv4-mapped IPv6 `peer` is treated as the IPv4 address it stands for.
    pub(super) fn bind(peer: SocketAddr) -> io::Result<Self> {
        let peer = canonical(peer);
        let local = match peer {
            SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
            SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
        };
        let socket = std::net::UdpSocket::bind(local)?;
        socket.connect(peer)?;
        socket.set_nonblocking(true)?;
        let send = socket.try_clone()?;
        Ok(Self::Udp {
            receive: UdpSocket::from_std(socket)?,
            send,
        })
    }

    /// Sends one datagram without waiting. A full send buffer is [`io::ErrorKind::WouldBlock`]: the caller drops
    /// the datagram, as a lossy network would.
    pub(super) fn try_send(&self, datagram: &[u8]) -> io::Result<()> {
        match self {
            Self::Udp { send, .. } => send.send(datagram).map(drop),
            #[cfg(test)]
            Self::Memory(end) => end.try_send(datagram),
        }
    }

    /// Waits for the next datagram and copies it to the start of `buffer`; a datagram longer than `buffer` is cut.
    /// Cancel-safe.
    pub(super) async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Udp { receive, .. } => receive.recv(buffer).await,
            #[cfg(test)]
            Self::Memory(end) => end.recv(buffer).await,
        }
    }

    /// The local address of the socket.
    #[cfg(test)]
    pub(super) fn local_addr(&self) -> Option<SocketAddr> {
        match self {
            Self::Udp { receive, .. } => receive.local_addr().ok(),
            Self::Memory(_) => None,
        }
    }
}

/// An IPv4-mapped IPv6 address as the IPv4 address it stands for; any other address unchanged, so that an IPv6
/// scope id and flow info survive (a link-local server cannot be reached without its scope id).
fn canonical(peer: SocketAddr) -> SocketAddr {
    match peer {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(v4.into(), v6.port()),
            None => peer,
        },
        SocketAddr::V4(_) => peer,
    }
}

/// An in-memory datagram pair: the path of the voice task and the peer that plays the server.
#[cfg(test)]
pub(super) fn memory_pair() -> (DatagramPath, memory::MemoryPeer) {
    memory::pair()
}

#[cfg(test)]
pub(super) mod memory {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use super::{io, mpsc};

    /// Datagrams one direction holds before a send is refused.
    const CAPACITY: usize = 1024;

    /// A switch that makes the pair drop every datagram, as a path that broke.
    #[derive(Debug, Clone, Default)]
    pub(in crate::voice) struct Link {
        cut: Arc<AtomicBool>,
        recv_errors: Arc<AtomicU32>,
        send_errors: Arc<AtomicU32>,
    }

    impl Link {
        /// Drops every datagram sent from now on, in both directions.
        pub(in crate::voice) fn cut(&self) {
            self.cut.store(true, Ordering::Relaxed);
        }

        /// Makes the next receive on the task's end fail once with a host-unreachable error, as the kernel reports
        /// an ICMP error on a connected socket. The datagram that wakes the receive is lost with it.
        pub(in crate::voice) fn fail_next_recv(&self) {
            self.fail_recvs(1);
        }

        /// Makes the next `count` receives on the task's end fail, each losing the datagram that woke it.
        pub(in crate::voice) fn fail_recvs(&self, count: u32) {
            self.recv_errors.store(count, Ordering::Relaxed);
        }

        /// Makes the next `count` sends from the task's end fail with an error, as a socket does when its route
        /// vanished (`u32::MAX` for as long as a test lasts). The datagram is not delivered.
        pub(in crate::voice) fn fail_sends(&self, count: u32) {
            self.send_errors.store(count, Ordering::Relaxed);
        }

        /// The failures of [`Self::fail_recvs`] that have not happened yet.
        pub(in crate::voice) fn pending_recv_failures(&self) -> u32 {
            self.recv_errors.load(Ordering::Relaxed)
        }

        /// Delivers datagrams again.
        pub(in crate::voice) fn heal(&self) {
            self.cut.store(false, Ordering::Relaxed);
        }

        fn is_cut(&self) -> bool {
            self.cut.load(Ordering::Relaxed)
        }

        fn take_recv_error(&self) -> bool {
            self.recv_errors
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(1))
                .is_ok()
        }

        fn take_send_error(&self) -> bool {
            self.send_errors
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(1))
                .is_ok()
        }
    }

    /// The voice task's end.
    #[derive(Debug)]
    pub(in crate::voice) struct MemoryEnd {
        tx: mpsc::Sender<Vec<u8>>,
        rx: mpsc::Receiver<Vec<u8>>,
        link: Link,
    }

    impl MemoryEnd {
        pub(super) fn try_send(&self, datagram: &[u8]) -> io::Result<()> {
            if self.link.take_send_error() {
                return Err(io::Error::from(io::ErrorKind::NetworkUnreachable));
            }
            send(&self.tx, &self.link, datagram)
        }

        pub(super) async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let datagram = self
                .rx
                .recv()
                .await
                .ok_or_else(|| io::Error::from(io::ErrorKind::ConnectionReset))?;
            if self.link.take_recv_error() {
                return Err(io::Error::from(io::ErrorKind::HostUnreachable));
            }
            let len = datagram.len().min(buffer.len());
            buffer[..len].copy_from_slice(&datagram[..len]);
            Ok(len)
        }
    }

    /// The end that plays the server.
    #[derive(Debug)]
    pub(in crate::voice) struct MemoryPeer {
        tx: mpsc::Sender<Vec<u8>>,
        rx: mpsc::Receiver<Vec<u8>>,
        pub(in crate::voice) link: Link,
    }

    impl MemoryPeer {
        /// Sends a datagram to the voice task; dropped while the link is cut.
        pub(in crate::voice) fn send(&self, datagram: &[u8]) {
            // A full queue drops the datagram, which is what the network would do.
            let _ = send(&self.tx, &self.link, datagram);
        }

        /// The next datagram the voice task sent, if one is waiting.
        pub(in crate::voice) fn try_recv(&mut self) -> Option<Vec<u8>> {
            self.rx.try_recv().ok()
        }
    }

    fn send(tx: &mpsc::Sender<Vec<u8>>, link: &Link, datagram: &[u8]) -> io::Result<()> {
        if link.is_cut() {
            return Ok(());
        }
        tx.try_send(datagram.to_vec()).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => io::Error::from(io::ErrorKind::WouldBlock),
            mpsc::error::TrySendError::Closed(_) => io::Error::from(io::ErrorKind::ConnectionReset),
        })
    }

    pub(super) fn pair() -> (super::DatagramPath, MemoryPeer) {
        let (to_peer, peer_rx) = mpsc::channel(CAPACITY);
        let (to_task, task_rx) = mpsc::channel(CAPACITY);
        let link = Link::default();
        let end = MemoryEnd {
            tx: to_peer,
            rx: task_rx,
            link: link.clone(),
        };
        let peer = MemoryPeer {
            tx: to_task,
            rx: peer_rx,
            link,
        };
        (super::DatagramPath::Memory(end), peer)
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddrV6;
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn udp_loopback_round_trip() {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(LIMIT)).unwrap();
        let mut path = DatagramPath::bind(server.local_addr().unwrap()).unwrap();
        path.try_send(b"ping").unwrap();
        let mut buffer = [0_u8; 64];
        let (len, client) = server.recv_from(&mut buffer).unwrap();
        assert_eq!(&buffer[..len], b"ping");
        server.send_to(b"pong", client).unwrap();
        let received = timeout(LIMIT, path.recv(&mut buffer)).await.unwrap().unwrap();
        assert_eq!(&buffer[..received], b"pong");
    }

    #[tokio::test]
    async fn only_the_server_is_heard() {
        // The socket is connected: a datagram from another address never reaches the voice task.
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(LIMIT)).unwrap();
        let mut path = DatagramPath::bind(server.local_addr().unwrap()).unwrap();
        path.try_send(b"hello").unwrap();
        let mut buffer = [0_u8; 64];
        let (_, client) = server.recv_from(&mut buffer).unwrap();
        let stranger = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        stranger.send_to(b"spoof", client).unwrap();
        server.send_to(b"real", client).unwrap();
        let received = timeout(LIMIT, path.recv(&mut buffer)).await.unwrap().unwrap();
        assert_eq!(&buffer[..received], b"real");
    }

    #[tokio::test]
    async fn udp_bind_matches_peer_family() {
        let v4 = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let path = DatagramPath::bind(v4.local_addr().unwrap()).unwrap();
        assert!(path.local_addr().unwrap().is_ipv4());
        // An IPv4-mapped peer is the IPv4 address it stands for.
        let mapped = SocketAddr::new(
            v4.local_addr().unwrap().ip().to_canonical(),
            v4.local_addr().unwrap().port(),
        );
        let mapped = SocketAddr::new(
            match mapped.ip() {
                std::net::IpAddr::V4(ip) => std::net::IpAddr::V6(ip.to_ipv6_mapped()),
                other @ std::net::IpAddr::V6(_) => other,
            },
            mapped.port(),
        );
        let path = DatagramPath::bind(mapped).unwrap();
        assert!(path.local_addr().unwrap().is_ipv4());
        // IPv6 is only tested where the host has an IPv6 loopback.
        if let Ok(v6) = std::net::UdpSocket::bind("[::1]:0") {
            let path = DatagramPath::bind(v6.local_addr().unwrap()).unwrap();
            assert!(path.local_addr().unwrap().is_ipv6());
        }
    }

    #[test]
    fn canonical_keeps_the_scope_id_and_unmaps_ipv4() {
        let scoped = SocketAddrV6::new("fe80::1".parse().unwrap(), 64738, 7, 3);
        assert_eq!(
            canonical(SocketAddr::V6(scoped)),
            SocketAddr::V6(scoped),
            "scope id and flow info kept"
        );
        let mapped = SocketAddr::new("::ffff:192.0.2.1".parse().unwrap(), 64738);
        assert_eq!(canonical(mapped), "192.0.2.1:64738".parse().unwrap());
        let plain: SocketAddr = "[2001:db8::1]:64738".parse().unwrap();
        assert_eq!(canonical(plain), plain);
        let v4: SocketAddr = "192.0.2.1:64738".parse().unwrap();
        assert_eq!(canonical(v4), v4);
    }

    #[tokio::test]
    async fn an_oversized_datagram_is_cut_to_the_buffer() {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(LIMIT)).unwrap();
        let mut path = DatagramPath::bind(server.local_addr().unwrap()).unwrap();
        path.try_send(b"x").unwrap();
        let mut buffer = [0_u8; 16];
        let (_, client) = server.recv_from(&mut buffer).unwrap();
        server.send_to(&[7; 40], client).unwrap();
        let received = timeout(LIMIT, path.recv(&mut buffer)).await.unwrap().unwrap();
        assert_eq!(received, 16);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cut_memory_link_drops_both_directions_and_a_healed_one_delivers() {
        let (mut path, mut peer) = memory_pair();
        peer.link.cut();
        path.try_send(b"lost").unwrap();
        peer.send(b"lost");
        assert!(peer.try_recv().is_none());
        let mut buffer = [0_u8; 8];
        assert!(timeout(Duration::from_secs(1), path.recv(&mut buffer)).await.is_err());
        peer.link.heal();
        path.try_send(b"ok").unwrap();
        assert_eq!(peer.try_recv().as_deref(), Some(&b"ok"[..]));
        peer.send(b"back");
        let received = path.recv(&mut buffer).await.unwrap();
        assert_eq!(&buffer[..received], b"back");
    }
}
