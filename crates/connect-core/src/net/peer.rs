//! The str0m peer: one `SendRecv` audio m-line (mic up, personal mix down), Opus only, a UDP
//! socket bound `0.0.0.0:0` and its host candidates (IPv4, non-loopback; the loopback address
//! only for a loopback node); relayed candidates join as the TURN allocations come up (`cc-net`).
//! An IPv6-only network (cellular NAT64) has no IPv4 host candidate and reaches the node through
//! TURN alone. str0m never holds audio back (reordering off): the core's jitter
//! buffer orders and times the frames.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Instant;

use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::media::{Direction, MediaKind, Mid};
use str0m::{Candidate, Rtc};

pub(crate) struct Peer {
    pub rtc: Rtc,
    pub socket: UdpSocket,
    pub mid: Mid,
    pub offer: String,
    pending: Option<SdpPendingOffer>,
}

/// Host addresses to offer: every up IPv4 interface that is not loopback, or the loopback
/// address alone when the node is on loopback.
fn host_ips(loopback_node: bool) -> Vec<IpAddr> {
    if loopback_node {
        return vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
    }
    let mut ips: Vec<IpAddr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .map(|i| i.ip())
        .filter(|ip| ip.is_ipv4() && !ip.is_unspecified())
        .collect();
    ips.sort();
    ips.dedup();
    ips
}

impl Peer {
    /// `host`: offer host candidates (false: TURN relays only, a test condition).
    pub fn offer(loopback_node: bool, host: bool) -> io::Result<Peer> {
        let socket = UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0)))?;
        let port = socket.local_addr()?.port();
        let mut rtc = Rtc::builder()
            .set_reordering_size_audio(0)
            .build(Instant::now());
        let mut added = 0;
        let ips = if host {
            host_ips(loopback_node)
        } else {
            Vec::new()
        };
        for ip in ips {
            if let Ok(c) = Candidate::host(SocketAddr::new(ip, port), "udp") {
                rtc.add_local_candidate(c);
                added += 1;
            }
        }
        if added == 0 && host {
            return Err(io::Error::other("no IPv4 interface for a host candidate"));
        }
        let mut api = rtc.sdp_api();
        let mid = api.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        let (offer, pending) = api
            .apply()
            .ok_or_else(|| io::Error::other("no SDP offer"))?;
        Ok(Peer {
            rtc,
            socket,
            mid,
            offer: offer.to_sdp_string(),
            pending: Some(pending),
        })
    }

    pub fn accept(&mut self, answer: &str) -> Result<(), String> {
        let answer = SdpAnswer::from_sdp_string(answer).map_err(|e| format!("SDP answer: {e}"))?;
        let pending = self.pending.take().ok_or("answer already taken")?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(|e| format!("accept SDP answer: {e}"))
    }
}

/// The local address a datagram from `source` arrived on (the socket is bound to the wildcard
/// address, str0m needs the candidate's): loopback for loopback, else the address the OS routes
/// to `source` from, cached per source IP.
pub(crate) struct Dest {
    port: u16,
    cache: HashMap<IpAddr, SocketAddr>,
}

impl Dest {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            cache: HashMap::new(),
        }
    }

    pub fn for_source(&mut self, source: SocketAddr) -> SocketAddr {
        let port = self.port;
        if source.ip().is_loopback() {
            return SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        }
        *self.cache.entry(source.ip()).or_insert_with(|| {
            let ip = UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0)))
                .and_then(|s| {
                    s.connect(source)?;
                    s.local_addr()
                })
                .map(|a| a.ip())
                .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
            SocketAddr::new(ip, port)
        })
    }
}
