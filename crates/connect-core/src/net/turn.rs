//! TURN relay for the session (plan decision 3, spec 8 "TURN in the core"): one allocation per
//! server in the join answer's `ice` (`turn:host:3478?transport=udp`, `turn:host:3478?transport=tcp`,
//! `turns:host:5349?transport=tcp`, and `turns:host:443?transport=tcp` last for a node whose 443
//! front carries TURN, as `services/connect/src/turn.ts` mints them), each relaying UDP to the
//! node's mixer. All are tried at once; a `turns:` URL takes any port.
//!
//! [`TurnAlloc`] is sans-IO, over `turn-client-proto` (pinned `=0.8.0`): it was checked against
//! decision 3's three requirements: RFC 8656 long-term credentials (`TurnCredentials`, SHA-1 and
//! SHA-256 message integrity), ChannelBind (`bind_channel`, ChannelData with 4-byte padding on
//! streams, its own stream framing), and TLS with the caller's rustls config: the crate is
//! transport-agnostic, so TLS is the core's own `rustls::ClientConnection` (built from the
//! session's platform-verifier config) around the TCP client's bytes. No in-house client was
//! needed.
//!
//! `cc-net` owns every allocation: it feeds [`TurnAlloc::unwrap`] the bytes from the server (UDP
//! datagrams off the media socket; raw TCP/TLS bytes from a blocking reader thread per stream),
//! wraps str0m's transmits from a relayed candidate with [`TurnAlloc::wrap`], and sends
//! [`TurnAlloc::poll_out`]. Refresh at lifetime - 60 s, CreatePermission every 240 s and
//! ChannelBind every 540 s are the crate's schedule (expiry minus its 60 s buffer), driven by
//! [`TurnAlloc::poll_timeout`] / [`TurnAlloc::handle_timeout`].
//!
//! Credentials never leave this module in any printable form: no `Debug` here shows them, and
//! nothing logs. The crate's own `tracing` events are silent unless the app installs a
//! subscriber; an app that does must filter `turn_client_proto=warn` and `stun_proto=warn` (their
//! TRACE level prints STUN messages, the USERNAME attribute included).

use std::collections::{HashSet, VecDeque};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::ClientConnection;
use rustls::pki_types::ServerName;
use turn_client_proto::api::{
    DelayedMessageOrChannelSend, Transmit, TurnClientApi, TurnConfig, TurnEvent, TurnPollRet,
    TurnRecvRet,
};
use turn_client_proto::client::TurnClient;
use turn_client_proto::prelude::DelayedTransmitBuild;
use turn_client_proto::tcp::TurnClientTcp;
use turn_client_proto::types::{TransportType, TurnCredentials};
use turn_client_proto::udp::TurnClientUdp;

type SansInstant = turn_client_proto::types::Instant;

/// How a TURN server is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TurnTransport {
    Udp,
    Tcp,
    Tls,
}

/// One TURN server URL from `IceServer::urls`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TurnUrl {
    pub host: String,
    pub port: u16,
    pub transport: TurnTransport,
}

impl TurnUrl {
    /// `turn:host[:port][?transport=udp|tcp]` (default 3478, UDP) or
    /// `turns:host[:port][?transport=tcp]` (default 5349, TLS). IPv6 hosts in brackets. Anything
    /// else (STUN URLs, DTLS, unknown parameters) is None.
    pub fn parse(s: &str) -> Option<TurnUrl> {
        let (tls, rest) = match s.strip_prefix("turns:") {
            Some(r) => (true, r),
            None => (false, s.strip_prefix("turn:")?),
        };
        let (hostport, query) = match rest.split_once('?') {
            Some((h, q)) => (h, Some(q)),
            None => (rest, None),
        };
        let transport = match (tls, query) {
            (false, None) | (false, Some("transport=udp")) => TurnTransport::Udp,
            (false, Some("transport=tcp")) => TurnTransport::Tcp,
            (true, None) | (true, Some("transport=tcp")) => TurnTransport::Tls,
            _ => return None,
        };
        let default_port = if tls { 5349 } else { 3478 };
        let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
            let (h, after) = v6.split_once(']')?;
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse().ok()?,
                None if after.is_empty() => default_port,
                None => return None,
            };
            (h.to_string(), port)
        } else {
            match hostport.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), p.parse().ok()?),
                None => (hostport.to_string(), default_port),
            }
        };
        if host.is_empty() || host.contains(['/', '@', ' ']) {
            return None;
        }
        Some(TurnUrl {
            host,
            port,
            transport,
        })
    }
}

/// One TURN allocation (sans-IO).
pub struct TurnAlloc {
    client: TurnClient,
    tls: Option<ClientConnection>,
    transport: TurnTransport,
    local: SocketAddr,
    server: SocketAddr,
    relayed: Option<SocketAddr>,
    failed: bool,
    /// Wire bytes for the server, in order (TLS records already sealed).
    out: VecDeque<Vec<u8>>,
    /// Peers a permission and channel were asked for.
    peers: HashSet<SocketAddr>,
    /// The sans-IO clock's zero.
    base: Instant,
}

/// Credentials stay out of any output.
impl std::fmt::Debug for TurnAlloc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnAlloc")
            .field("transport", &self.transport)
            .field("server", &self.server)
            .field("relayed", &self.relayed)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

impl TurnAlloc {
    /// Starts an allocation on `server` (resolved to `server_addr`) from `local` (the media
    /// socket for UDP, the stream's local address for TCP and TLS). `tls` is the rustls config
    /// for a TLS server (required for it, ignored otherwise).
    pub fn start(
        server: &TurnUrl,
        server_addr: SocketAddr,
        local: SocketAddr,
        user: &str,
        pass: &str,
        tls: Option<Arc<rustls::ClientConfig>>,
        now: Instant,
    ) -> Result<TurnAlloc, String> {
        let config = TurnConfig::new(TurnCredentials::new(user, pass));
        let client = match server.transport {
            TurnTransport::Udp => {
                TurnClient::Udp(TurnClientUdp::allocate(local, server_addr, config))
            }
            TurnTransport::Tcp | TurnTransport::Tls => {
                TurnClient::Tcp(TurnClientTcp::allocate(local, server_addr, config))
            }
        };
        let tls = match server.transport {
            TurnTransport::Tls => {
                let config = tls.ok_or("TURN over TLS needs a TLS config")?;
                let name = ServerName::try_from(server.host.clone())
                    .map_err(|_| "TURN server name is not a valid TLS name".to_string())?;
                Some(ClientConnection::new(config, name).map_err(|e| format!("TURN TLS: {e}"))?)
            }
            _ => None,
        };
        let mut a = TurnAlloc {
            client,
            tls,
            transport: server.transport,
            local,
            server: server_addr,
            relayed: None,
            failed: false,
            out: VecDeque::new(),
            peers: HashSet::new(),
            base: now,
        };
        a.drain(now);
        Ok(a)
    }

    fn sans(&self, t: Instant) -> SansInstant {
        SansInstant::from_nanos(t.saturating_duration_since(self.base).as_nanos() as i64)
    }

    fn std(&self, t: SansInstant) -> Instant {
        self.base + t.saturating_duration_since(SansInstant::from_nanos(0))
    }

    fn wire_transport(&self) -> TransportType {
        match self.transport {
            TurnTransport::Udp => TransportType::Udp,
            TurnTransport::Tcp | TurnTransport::Tls => TransportType::Tcp,
        }
    }

    pub fn transport(&self) -> TurnTransport {
        self.transport
    }

    /// The server this allocation talks to.
    pub fn server(&self) -> SocketAddr {
        self.server
    }

    /// The relayed address, once the allocation exists.
    pub fn relayed(&self) -> Option<SocketAddr> {
        self.relayed
    }

    /// The allocation failed or closed; it relays nothing more.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// Sends `data` to peer `to` through the relay. The first send to a peer asks for a
    /// permission and a channel and is dropped (ICE retransmits its checks).
    pub fn wrap(&mut self, to: SocketAddr, data: &[u8], now: Instant) {
        if self.failed || self.relayed.is_none() {
            return;
        }
        let t = self.sans(now);
        if !self.client.have_permission(TransportType::Udp, to.ip()) {
            if self.peers.insert(to) {
                let _ = self
                    .client
                    .create_permission(TransportType::Udp, to.ip(), t);
                let _ = self.client.bind_channel(TransportType::Udp, to, t);
            }
            self.drain(now);
            return;
        }
        if self.peers.insert(to) {
            let _ = self.client.bind_channel(TransportType::Udp, to, t);
        }
        if let Ok(Some(tx)) = self.client.send_to(TransportType::Udp, to, data, t) {
            let bytes = match tx.data {
                DelayedMessageOrChannelSend::Channel(c) => c.build(),
                DelayedMessageOrChannelSend::Message(m) => m.build(),
                // Spelled out: with `bindgen` on, a dependency adds another `AsRef` impl.
                DelayedMessageOrChannelSend::Data(d) => AsRef::<[u8]>::as_ref(&d).to_vec(),
                _ => Vec::new(),
            };
            if !bytes.is_empty() {
                self.push_wire(bytes);
            }
        }
        self.drain(now);
    }

    /// Bytes from the server (a UDP datagram, or any piece of the TCP/TLS stream). Returns the
    /// peer datagrams they carried, in order.
    pub fn unwrap(&mut self, bytes: &[u8], now: Instant) -> Vec<(SocketAddr, Vec<u8>)> {
        let mut peer = Vec::new();
        if self.failed {
            return peer;
        }
        if let Some(conn) = &mut self.tls {
            let mut plain = Vec::new();
            let mut rd: &[u8] = bytes;
            while !rd.is_empty() {
                if conn.read_tls(&mut rd).is_err() {
                    self.failed = true;
                    return peer;
                }
                if conn.process_new_packets().is_err() {
                    self.failed = true;
                    return peer;
                }
            }
            let mut buf = [0u8; 4096];
            loop {
                match conn.reader().read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => plain.extend_from_slice(&buf[..n]),
                    Err(_) => break,
                }
            }
            // The handshake may want to answer.
            self.flush_tls();
            if !plain.is_empty() {
                self.feed(&plain, now, &mut peer);
            }
        } else {
            self.feed(bytes, now, &mut peer);
        }
        self.drain(now);
        peer
    }

    fn feed(&mut self, bytes: &[u8], now: Instant, peer: &mut Vec<(SocketAddr, Vec<u8>)>) {
        let t = self.sans(now);
        let transmit = Transmit::new(bytes, self.wire_transport(), self.server, self.local);
        match self.client.recv(transmit, t) {
            TurnRecvRet::PeerData(d) => peer.push((d.peer, d.data().to_vec())),
            TurnRecvRet::Handled | TurnRecvRet::Ignored(_) | TurnRecvRet::PeerIcmp { .. } => {}
        }
        while let Some(d) = self.client.poll_recv(t) {
            peer.push((d.peer, d.data().to_vec()));
        }
    }

    /// The next wire bytes for the server.
    pub fn poll_out(&mut self) -> Option<Vec<u8>> {
        self.out.pop_front()
    }

    /// When [`TurnAlloc::handle_timeout`] wants calling next.
    pub fn poll_timeout(&mut self, now: Instant) -> Instant {
        if self.failed {
            return now + Duration::from_secs(3600);
        }
        match self.client.poll(self.sans(now)) {
            TurnPollRet::WaitUntil(t) => self.std(t).max(now),
            TurnPollRet::Closed => {
                self.failed = true;
                now + Duration::from_secs(3600)
            }
            _ => now,
        }
    }

    /// Runs the timers (retransmits, refreshes).
    pub fn handle_timeout(&mut self, now: Instant) {
        if self.failed {
            return;
        }
        if let TurnPollRet::Closed = self.client.poll(self.sans(now)) {
            self.failed = true;
        }
        self.drain(now);
    }

    /// The stream to the server closed.
    pub fn stream_closed(&mut self) {
        self.failed = true;
    }

    fn push_wire(&mut self, bytes: Vec<u8>) {
        if let Some(conn) = &mut self.tls {
            if conn.writer().write_all(&bytes).is_err() {
                self.failed = true;
                return;
            }
            self.flush_tls();
        } else {
            self.out.push_back(bytes);
        }
    }

    fn flush_tls(&mut self) {
        let Some(conn) = &mut self.tls else { return };
        while conn.wants_write() {
            let mut v = Vec::new();
            if conn.write_tls(&mut v).is_err() {
                self.failed = true;
                return;
            }
            if v.is_empty() {
                break;
            }
            self.out.push_back(v);
        }
    }

    /// Moves everything the client wants sent onto the wire and takes its events.
    fn drain(&mut self, now: Instant) {
        let t = self.sans(now);
        // poll() turns a received answer into the next request (a 401's nonce into the
        // authenticated Allocate, a success into the relayed address).
        if let TurnPollRet::Closed = self.client.poll(t) {
            self.failed = true;
        }
        while let Some(tx) = self.client.poll_transmit(t) {
            let bytes = tx.data.as_ref().to_vec();
            self.push_wire(bytes);
        }
        while let Some(e) = self.client.poll_event() {
            match e {
                TurnEvent::AllocationCreated(_, addr) => self.relayed = Some(addr),
                TurnEvent::AllocationCreateFailed(_) => self.failed = true,
                _ => {}
            }
        }
        self.flush_tls();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use turn_server_proto::api::{TurnServerApi, TurnServerPollRet};
    use turn_server_proto::server::TurnServer;

    #[test]
    fn parses_the_worker_ice_urls() {
        let h = "n-abcdefghijklmnop.nodes.corevideo.io";
        let urls = [
            format!("turn:{h}:3478?transport=udp"),
            format!("turn:{h}:3478?transport=tcp"),
            format!("turns:{h}:5349?transport=tcp"),
            format!("turns:{h}:443?transport=tcp"),
        ];
        let got: Vec<TurnUrl> = urls.iter().map(|u| TurnUrl::parse(u).unwrap()).collect();
        let want = [
            (3478, TurnTransport::Udp),
            (3478, TurnTransport::Tcp),
            (5349, TurnTransport::Tls),
            (443, TurnTransport::Tls),
        ];
        assert_eq!(got.len(), want.len());
        for (g, (port, t)) in got.iter().zip(want) {
            assert_eq!((g.host.as_str(), g.port, g.transport), (h, port, t));
        }
        assert_eq!(
            TurnUrl::parse("turn:[::1]?transport=udp"),
            Some(TurnUrl {
                host: "::1".into(),
                port: 3478,
                transport: TurnTransport::Udp
            })
        );
        assert_eq!(TurnUrl::parse("turns:example.com").unwrap().port, 5349);
        for bad in [
            "stun:example.com:3478",
            "turn:example.com:3478?transport=sctp",
            "turns:example.com:5349?transport=udp",
            "turn::3478",
            "turn:example.com:port",
            "https://example.com",
        ] {
            assert_eq!(TurnUrl::parse(bad), None, "{bad}");
        }
    }

    /// An in-memory TURN server (same project as the client) and its relayed sockets.
    struct Fake {
        server: TurnServer,
        relay_base: u16,
    }

    const SERVER: &str = "10.0.0.1:3478";
    const CLIENT: &str = "192.168.0.2:50000";
    const PEER: &str = "203.0.113.7:40000";

    impl Fake {
        fn new(t: TransportType) -> Self {
            let mut server = TurnServer::new(t, SERVER.parse().unwrap(), "realm".into());
            server.add_user("1767225600:mb_x".into(), "secret-pass".into());
            Fake {
                server,
                relay_base: 49152,
            }
        }

        /// Hands the client's wire bytes to the server; returns the server's answers' wire bytes.
        fn exchange(&mut self, a: &mut TurnAlloc, now: Instant) -> Vec<Vec<u8>> {
            let mut answers = Vec::new();
            let t = a.sans(now);
            while let Some(bytes) = a.poll_out() {
                let tx = Transmit::new(bytes.as_slice(), a.wire_transport(), a.local, a.server);
                if let Some(r) = self.server.recv(tx, t) {
                    answers.push(r.build().data);
                }
            }
            while let TurnServerPollRet::AllocateSocket {
                transport,
                listen_addr,
                client_addr,
                allocation_transport,
                family,
            } = self.server.poll(t)
            {
                let relayed: SocketAddr = format!("10.0.0.1:{}", self.relay_base).parse().unwrap();
                self.relay_base += 1;
                self.server.allocated_socket(
                    transport,
                    listen_addr,
                    client_addr,
                    allocation_transport,
                    family,
                    Ok(relayed),
                    t,
                );
            }
            while let Some(tx) = self.server.poll_transmit(t) {
                answers.push(tx.data);
            }
            answers
        }

        /// Runs the exchange, 60 ms of client time per round (the client paces its requests 50 ms
        /// apart), until both are quiet; returns the time reached.
        fn settle(&mut self, a: &mut TurnAlloc, mut now: Instant) -> Instant {
            for _ in 0..40 {
                let answers = self.exchange(a, now);
                let quiet = answers.is_empty();
                for b in answers {
                    assert!(a.unwrap(&b, now).is_empty());
                }
                now += Duration::from_millis(60);
                a.handle_timeout(now);
                if quiet && a.out.is_empty() {
                    break;
                }
            }
            now
        }
    }

    fn alloc(t: TurnTransport, now: Instant) -> TurnAlloc {
        let url = TurnUrl {
            host: "10.0.0.1".into(),
            port: 3478,
            transport: t,
        };
        TurnAlloc::start(
            &url,
            SERVER.parse().unwrap(),
            CLIENT.parse().unwrap(),
            "1767225600:mb_x",
            "secret-pass",
            None,
            now,
        )
        .unwrap()
    }

    #[test]
    fn channeldata_round_trip_with_padding_on_streams() {
        let t0 = Instant::now();
        let mut fake = Fake::new(TransportType::Tcp);
        let mut a = alloc(TurnTransport::Tcp, t0);
        let now = fake.settle(&mut a, t0);
        let relayed = a.relayed().expect("allocated over TCP");
        let peer: SocketAddr = PEER.parse().unwrap();

        // The first send asks for the permission and the channel.
        a.wrap(peer, b"first", now);
        let now = fake.settle(&mut a, now);
        assert!(a.client.have_permission(TransportType::Udp, peer.ip()));

        // Client to peer: an odd-length payload goes out as ChannelData (padded on a stream) and
        // the server relays exactly the payload.
        let payload: Vec<u8> = (0..37u8).collect();
        a.wrap(peer, &payload, now);
        let mut wire = Vec::new();
        while let Some(b) = a.poll_out() {
            wire.extend(b);
        }
        assert!(
            wire.len() >= 4 + 37 && wire.len() % 4 == 0,
            "ChannelData padded to 4 bytes on a stream ({} bytes)",
            wire.len()
        );
        assert_eq!(wire[0] & 0xC0, 0x40, "a ChannelData message");

        // Peer to client: the server's ChannelData, delivered in odd pieces, comes out whole.
        let t = a.sans(now);
        let from_peer = Transmit::new(&payload[..], TransportType::Udp, peer, relayed);
        let to_client = fake
            .server
            .recv(from_peer, t)
            .expect("relayed to the client")
            .build()
            .data;
        assert_eq!(to_client.len() % 4, 0);
        let mut got = Vec::new();
        for piece in to_client.chunks(3) {
            got.extend(a.unwrap(piece, now));
        }
        assert_eq!(got, vec![(peer, payload.clone())]);

        // Two messages in one read.
        let twice = [to_client.clone(), to_client].concat();
        assert_eq!(a.unwrap(&twice, now).len(), 2);
    }

    #[test]
    fn refresh_schedule_follows_lifetime() {
        let t0 = Instant::now();
        let mut fake = Fake::new(TransportType::Udp);
        let mut a = alloc(TurnTransport::Udp, t0);
        let now = fake.settle(&mut a, t0);
        assert!(a.relayed().is_some(), "allocated over UDP");
        // The client asks for 1800 s; the refresh is due 60 s before the granted lifetime ends.
        let next = a.poll_timeout(now);
        let refresh = next.duration_since(t0).as_secs_f64();
        assert!(
            (1739.0..=1741.0).contains(&refresh),
            "refresh after {refresh} s"
        );

        // A permission (300 s) is refreshed at 240 s, a channel (600 s) at 540 s.
        let peer: SocketAddr = PEER.parse().unwrap();
        let asked = now;
        a.wrap(peer, b"x", now);
        let now = fake.settle(&mut a, now);
        let next = a.poll_timeout(now).duration_since(asked).as_secs_f64();
        assert!(
            (239.0..=241.0).contains(&next),
            "permission refresh after {next} s"
        );

        // At the refresh time the client sends a Refresh and stays allocated.
        let later = t0 + Duration::from_secs(1741);
        a.handle_timeout(later);
        let mut sent = 0;
        let t = a.sans(later);
        while let Some(b) = a.poll_out() {
            sent += 1;
            let tx = Transmit::new(b.as_slice(), TransportType::Udp, a.local, a.server);
            if let Some(r) = fake.server.recv(tx, t) {
                let ans = r.build().data;
                a.unwrap(&ans, later);
            }
        }
        assert!(sent > 0, "refreshes went out");
        assert!(!a.failed());
        assert!(a.relayed().is_some());
    }

    #[test]
    fn debug_never_shows_credentials() {
        let a = alloc(TurnTransport::Udp, Instant::now());
        let s = format!("{a:?}");
        assert!(!s.contains("secret-pass") && !s.contains("mb_x"), "{s}");
    }
}
