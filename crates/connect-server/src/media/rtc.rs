//! WebRTC plumbing: one str0m `Rtc` per session (ICE-lite, Opus only), the SDP answer, and the
//! shared UDP socket demultiplexed to shows by ICE ufrag, then by remote address.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use connect_proto::SessionId;
use crossbeam_channel::{Sender, TrySendError};
use str0m::change::SdpOffer;
use str0m::media::Mid;
use str0m::{Candidate, Rtc};
use tokio_util::sync::CancellationToken;

/// A datagram for one session's `Rtc`.
pub struct Packet {
    pub session: SessionId,
    pub source: SocketAddr,
    pub at: Instant,
    pub data: Vec<u8>,
    /// The binding of `source` to `session`, when there is one: the media thread stamps it with
    /// [`Demux::mark_seen`] once the session's `Rtc` accepted the datagram.
    pub seen: Option<Arc<AtomicU64>>,
}

/// Packets queued per show before the UDP reader starts dropping (about 1 s of audio at 100 sessions).
pub const PACKET_QUEUE: usize = 16_384;

/// A session's `Rtc` built from the client's offer.
pub struct Accepted {
    pub rtc: Rtc,
    /// The answer, with `a=ptime:10`.
    pub answer: String,
    /// The local ICE ufrag.
    pub ufrag: String,
    /// The first audio m-line (by SDP order): the mic uplink and the mix downlink.
    pub voice: Mid,
    /// The second audio m-line, when offered: the feed uplink, answered `recvonly`.
    pub feed: Option<Mid>,
}

/// Most audio m-lines in an offer: voice, then the feed uplink.
pub const MAX_AUDIO_MLINES: usize = 2;

/// Checks the offer's audio m-lines and makes the feed line (the second) send-only from the
/// client, so the answer receives on it and never sends. Returns the offer to accept and the
/// audio mids in SDP order. Refused: no audio m-line, more than [`MAX_AUDIO_MLINES`], one
/// without `a=mid`, or a feed line the client will not send on (`recvonly` or `inactive`).
pub fn prepare_offer(sdp: &str) -> Result<(String, Vec<String>)> {
    let lines: Vec<&str> = sdp
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !l.is_empty())
        .collect();
    // (index of the m= line, its section's end) per audio section.
    let mut audio: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<usize> = None;
    for (i, l) in lines.iter().enumerate() {
        if l.starts_with("m=") {
            if let Some(start) = open.take() {
                audio.push((start, i));
            }
            if l.starts_with("m=audio ") {
                open = Some(i);
            }
        }
    }
    if let Some(start) = open {
        audio.push((start, lines.len()));
    }
    if audio.is_empty() {
        bail!("offer has no audio m-line");
    }
    if audio.len() > MAX_AUDIO_MLINES {
        bail!(
            "offer has {} audio m-lines (at most {MAX_AUDIO_MLINES})",
            audio.len()
        );
    }
    let mut mids = Vec::with_capacity(audio.len());
    for &(start, end) in &audio {
        let mid = lines[start..end]
            .iter()
            .find_map(|l| l.strip_prefix("a=mid:"))
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .context("audio m-line without a=mid")?;
        mids.push(mid.to_owned());
    }
    let mut out: Vec<String> = lines.iter().map(|l| (*l).to_owned()).collect();
    if let Some(&(start, end)) = audio.get(1) {
        let dir = (start..end).find(|&i| {
            matches!(
                lines[i],
                "a=sendrecv" | "a=sendonly" | "a=recvonly" | "a=inactive"
            )
        });
        match dir.map(|i| (i, lines[i])) {
            Some((_, "a=sendonly")) => {}
            Some((i, "a=sendrecv")) => out[i] = "a=sendonly".into(),
            None => out.insert(start + 1, "a=sendonly".into()),
            Some((_, d)) => bail!("feed m-line must send ({d})"),
        }
    }
    let mut s = out.join("\r\n");
    s.push_str("\r\n");
    Ok((s, mids))
}

/// Builds a session's `Rtc` from the client's offer: one audio m-line (voice) or two (voice, then
/// the feed uplink, answered `recvonly`).
pub fn accept_offer(offer: &str, candidate: SocketAddr) -> Result<Accepted> {
    let (offer, mids) = prepare_offer(offer)?;
    let offer = SdpOffer::from_sdp_string(&offer).context("SDP offer does not parse")?;
    let mut rtc = Rtc::builder()
        // A server with a public host candidate answers checks; it never starts them.
        .set_ice_lite(true)
        // Audio is reordered by our own jitter buffer, never held back by str0m.
        .set_reordering_size_audio(0)
        .clear_codecs()
        .enable_opus(true, false)
        .build(Instant::now());
    if rtc
        .add_local_candidate(Candidate::host(candidate, "udp").context("host candidate")?)
        .is_none()
    {
        bail!("host candidate {candidate} refused");
    }
    let answer = rtc
        .sdp_api()
        .accept_offer(offer)
        .context("SDP offer refused")?;
    let answer = with_ptime_10(&answer.to_sdp_string());
    if !answer.to_ascii_lowercase().contains("opus/48000") {
        bail!("offer has no Opus audio");
    }
    let ufrag = rtc.direct_api().local_ice_credentials().ufrag;
    let voice = Mid::from(mids[0].as_str());
    let feed = mids.get(1).map(|m| Mid::from(m.as_str()));
    Ok(Accepted {
        rtc,
        answer,
        ufrag,
        voice,
        feed,
    })
}

/// Adds `a=ptime:10` after every Opus rtpmap (spike: without it Chrome sends 20 ms packets).
pub fn with_ptime_10(sdp: &str) -> String {
    let mut out = String::with_capacity(sdp.len() + 32);
    for line in sdp.split("\r\n").filter(|l| !l.is_empty()) {
        if line.starts_with("a=ptime:") {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
        if line.starts_with("a=rtpmap:") && line.to_ascii_lowercase().contains("opus/48000") {
            out.push_str("a=ptime:10\r\n");
        }
    }
    out
}

const STUN_MAGIC: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
const ATTR_USERNAME: u16 = 0x0006;

/// Whether a datagram is STUN (RFC 7983 first byte 0..=3, RFC 5389 magic cookie).
pub fn is_stun(d: &[u8]) -> bool {
    d.len() >= 20 && d[0] <= 3 && d[4..8] == STUN_MAGIC
}

/// For a STUN message (RFC 5389 framing), the local ufrag from `USERNAME` (`local:remote`).
pub fn stun_local_ufrag(d: &[u8]) -> Option<&str> {
    // RFC 7983: STUN is 0..=3 in the first byte.
    if d.len() < 20 || d[0] > 3 || d[4..8] != STUN_MAGIC {
        return None;
    }
    let len = u16::from_be_bytes([d[2], d[3]]) as usize;
    let body = d.get(20..20 + len)?;
    let mut i = 0;
    while i + 4 <= body.len() {
        let t = u16::from_be_bytes([body[i], body[i + 1]]);
        let l = u16::from_be_bytes([body[i + 2], body[i + 3]]) as usize;
        let v = body.get(i + 4..i + 4 + l)?;
        if t == ATTR_USERNAME {
            let user = std::str::from_utf8(v).ok()?;
            return user.split(':').next().filter(|u| !u.is_empty());
        }
        i += 4 + l.div_ceil(4) * 4;
    }
    None
}

#[derive(Clone)]
struct Route {
    session: SessionId,
    show: Sender<Packet>,
    /// Address bindings only: when the session's `Rtc` last accepted a datagram from this address
    /// (milliseconds since the demux epoch plus one; 0 = never).
    seen: Option<Arc<AtomicU64>>,
}

/// Most remote addresses one session may hold; a new one evicts the oldest.
pub const MAX_ADDRS_PER_SESSION: usize = 8;

/// A connected session that accepted a datagram from an address this recently keeps it: an
/// authenticated check for another session cannot move it away (a member replaying a captured
/// check, or two clients racing for one NAT mapping, never cuts a live listener's media).
pub const ADDR_HOLD: Duration = Duration::from_secs(10);

/// Routes datagrams on the shared socket to the media thread that owns their session.
///
/// STUN is routed by the local ufrag in `USERNAME` and never teaches an address here: anyone can
/// name a known ufrag from a spoofed source. Only the media thread binds an address, with
/// [`Demux::bind`], after the session's `Rtc` has accepted a STUN check from it (ufrag and
/// MESSAGE-INTEGRITY verified by str0m). DTLS and RTP are routed by bound address only.
pub struct Demux {
    inner: RwLock<Routes>,
    full_drops: AtomicU64,
    last_warn: Mutex<Option<Instant>>,
    epoch: Instant,
}

impl Default for Demux {
    fn default() -> Self {
        Demux {
            inner: RwLock::default(),
            full_drops: AtomicU64::new(0),
            last_warn: Mutex::new(None),
            epoch: Instant::now(),
        }
    }
}

#[derive(Default)]
struct Routes {
    by_ufrag: HashMap<String, Route>,
    by_addr: HashMap<SocketAddr, Route>,
    /// Bound addresses per session, oldest first.
    addrs: HashMap<SessionId, VecDeque<SocketAddr>>,
    /// Sessions whose `Rtc` is connected (ICE and DTLS up, not since disconnected).
    connected: HashSet<SessionId>,
}

impl Demux {
    pub fn add(&self, ufrag: String, session: SessionId, show: Sender<Packet>) {
        self.inner.write().unwrap().by_ufrag.insert(
            ufrag,
            Route {
                session,
                show,
                seen: None,
            },
        );
    }

    /// Records whether `session`'s `Rtc` is connected (its addresses are then held, [`ADDR_HOLD`]).
    pub fn set_connected(&self, session: SessionId, connected: bool) {
        let mut r = self.inner.write().unwrap();
        if connected {
            r.connected.insert(session);
        } else {
            r.connected.remove(&session);
        }
    }

    /// Stamps a binding: its session's `Rtc` accepted a datagram from that address at `at`.
    pub fn mark_seen(&self, seen: &AtomicU64, at: Instant) {
        seen.fetch_max(self.stamp(at), Ordering::Relaxed);
    }

    fn stamp(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.epoch).as_millis() as u64 + 1
    }

    pub fn remove(&self, session: SessionId) {
        let mut r = self.inner.write().unwrap();
        r.by_ufrag.retain(|_, v| v.session != session);
        r.connected.remove(&session);
        if let Some(addrs) = r.addrs.remove(&session) {
            for a in addrs {
                if r.by_addr.get(&a).is_some_and(|v| v.session == session) {
                    r.by_addr.remove(&a);
                }
            }
        }
    }

    /// Binds `source` to `session` once its `Rtc` has authenticated a STUN check from there (at
    /// `now`). An address another session held moves to this one (the newer authenticated check
    /// wins) unless that session is connected and accepted a datagram from it within
    /// [`ADDR_HOLD`]: then the bind is refused and `false` returned. A session already holding
    /// [`MAX_ADDRS_PER_SESSION`] addresses drops its oldest.
    pub fn bind(
        &self,
        source: SocketAddr,
        session: SessionId,
        show: Sender<Packet>,
        now: Instant,
    ) -> bool {
        let mut r = self.inner.write().unwrap();
        if let Some(cur) = r.by_addr.get(&source) {
            if cur.session == session {
                return true;
            }
            let seen = cur.seen.as_ref().map_or(0, |s| s.load(Ordering::Relaxed));
            let held = r.connected.contains(&cur.session)
                && seen > 0
                && self.stamp(now).saturating_sub(seen) < ADDR_HOLD.as_millis() as u64;
            if held {
                tracing::debug!(
                    %source,
                    holder = cur.session,
                    session,
                    "address held by a live session; bind refused"
                );
                return false;
            }
        }
        let seen = Some(Arc::new(AtomicU64::new(self.stamp(now))));
        if let Some(prev) = r.by_addr.insert(
            source,
            Route {
                session,
                show,
                seen,
            },
        ) && let Some(list) = r.addrs.get_mut(&prev.session)
        {
            list.retain(|a| *a != source);
        }
        let list = r.addrs.entry(session).or_default();
        list.push_back(source);
        let evicted = if list.len() > MAX_ADDRS_PER_SESSION {
            list.pop_front()
        } else {
            None
        };
        if let Some(old) = evicted {
            r.by_addr.remove(&old);
        }
        true
    }

    /// How many addresses are bound to `session`.
    pub fn bound(&self, session: SessionId) -> usize {
        self.inner
            .read()
            .unwrap()
            .addrs
            .get(&session)
            .map_or(0, |l| l.len())
    }

    /// Where `data` from `source` goes: STUN by ufrag, everything else by bound address. A STUN
    /// route carries the address binding's stamp only when that binding is the same session's.
    fn route(&self, source: SocketAddr, data: &[u8]) -> Option<Route> {
        let r = self.inner.read().unwrap();
        match stun_local_ufrag(data) {
            Some(ufrag) => {
                let mut route = r.by_ufrag.get(ufrag).cloned()?;
                route.seen = r
                    .by_addr
                    .get(&source)
                    .filter(|b| b.session == route.session)
                    .and_then(|b| b.seen.clone());
                Some(route)
            }
            None => r.by_addr.get(&source).cloned(),
        }
    }

    /// At most one warning per second, with the count since the last one.
    fn warn_drops(&self) {
        let mut last = self.last_warn.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(Instant::now());
        let n = self.full_drops.swap(0, Ordering::Relaxed);
        tracing::warn!(dropped = n, "media thread queue full: datagrams dropped");
    }

    /// Hands one datagram to its media thread. Never blocks.
    pub fn deliver(&self, source: SocketAddr, data: &[u8], at: Instant) -> bool {
        let Some(route) = self.route(source, data) else {
            return false;
        };
        let p = Packet {
            session: route.session,
            source,
            at,
            data: data.to_vec(),
            seen: route.seen,
        };
        match route.show.try_send(p) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.full_drops.fetch_add(1, Ordering::Relaxed);
                self.warn_drops();
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }
}

/// Binds the shared media socket: non-blocking, so a media thread's `send_to` never stalls a tick
/// (a full send buffer drops the datagram instead).
pub fn bind_udp(addr: SocketAddr) -> Result<UdpSocket> {
    let s = UdpSocket::bind(addr).with_context(|| format!("bind UDP {addr}"))?;
    s.set_nonblocking(true)?;
    Ok(s)
}

/// Reads the shared socket until `stop`, on its own thread (a current-thread tokio runtime, so WebSocket
/// load on the main runtime never delays media input).
pub fn spawn_reader(
    socket: &UdpSocket,
    demux: Arc<Demux>,
    stop: CancellationToken,
) -> Result<std::thread::JoinHandle<()>> {
    let std_socket = socket.try_clone()?;
    let handle = std::thread::Builder::new()
        .name("udp-rx".into())
        .spawn(move || {
            crate::media::clock::set_thread_role(crate::media::clock::Role::UdpRx);
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::error!("udp-rx runtime: {e}");
                    return;
                }
            };
            rt.block_on(async move {
                let sock = match tokio::net::UdpSocket::from_std(std_socket) {
                    Ok(s) => s,
                    Err(e) => {
                        tracing::error!("udp-rx socket: {e}");
                        return;
                    }
                };
                let mut buf = vec![0u8; 2048];
                loop {
                    tokio::select! {
                        _ = stop.cancelled() => return,
                        r = sock.recv_from(&mut buf) => match r {
                            Ok((n, source)) => {
                                demux.deliver(source, &buf[..n], Instant::now());
                            }
                            // ICMP port unreachable surfaces as a reset on Windows; keep reading.
                            Err(e) => tracing::debug!("udp recv: {e}"),
                        }
                    }
                }
            });
        })?;
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stun(username: &str) -> Vec<u8> {
        let u = username.as_bytes();
        let padded = u.len().div_ceil(4) * 4;
        let mut attrs = vec![0x80, 0x22, 0x00, 0x04, b't', b'e', b's', b't'];
        attrs.extend_from_slice(&ATTR_USERNAME.to_be_bytes());
        attrs.extend_from_slice(&(u.len() as u16).to_be_bytes());
        attrs.extend_from_slice(u);
        attrs.resize(attrs.len() + padded - u.len(), 0);
        let mut m = vec![0x00, 0x01];
        m.extend_from_slice(&(attrs.len() as u16).to_be_bytes());
        m.extend_from_slice(&STUN_MAGIC);
        m.extend_from_slice(&[7; 12]);
        m.extend_from_slice(&attrs);
        m
    }

    #[test]
    fn parses_stun_username() {
        assert_eq!(stun_local_ufrag(&stun("srvU:cliU")), Some("srvU"));
        assert_eq!(stun_local_ufrag(&stun("abcde:x")), Some("abcde"));
        let mut rtp = stun("a:b");
        rtp[0] = 0x80;
        assert_eq!(stun_local_ufrag(&rtp), None);
        assert_eq!(stun_local_ufrag(&stun("a:b")[..10]), None);
        let mut bad = stun("a:b");
        bad[3] = 0xff; // length past the end
        assert_eq!(stun_local_ufrag(&bad), None);
    }

    fn sdp(sections: &[&str]) -> String {
        let mut s = String::from("v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n");
        for (i, body) in sections.iter().enumerate() {
            s.push_str(&format!("{body}\r\na=mid:{i}\r\n"));
        }
        s
    }

    const AUDIO: &str = "m=audio 9 UDP/TLS/RTP/SAVPF 111";

    #[test]
    fn prepare_offer_counts_audio_lines_and_makes_the_feed_send_only() {
        // One line: voice only, untouched.
        let (out, mids) = prepare_offer(&sdp(&[&format!("{AUDIO}\r\na=sendrecv")])).unwrap();
        assert_eq!(mids, vec!["0"]);
        assert!(out.contains("a=sendrecv"));
        // Two: the feed line becomes sendonly (so it is answered recvonly), whatever it said.
        for dir in ["a=sendrecv", "a=sendonly"] {
            let (out, mids) = prepare_offer(&sdp(&[
                &format!("{AUDIO}\r\na=sendrecv"),
                &format!("{AUDIO}\r\n{dir}"),
            ]))
            .unwrap();
            assert_eq!(mids, vec!["0", "1"]);
            let feed = &out[out.rfind("m=audio").unwrap()..];
            assert!(
                feed.contains("a=sendonly") && !feed.contains("a=sendrecv"),
                "{out}"
            );
            assert!(out[..out.rfind("m=audio").unwrap()].contains("a=sendrecv"));
        }
        // No direction attribute (sendrecv by default): sendonly added.
        let (out, _) = prepare_offer(&sdp(&[&format!("{AUDIO}\r\na=sendrecv"), AUDIO])).unwrap();
        assert!(out[out.rfind("m=audio").unwrap()..].contains("a=sendonly"));
        // Other m-lines are not audio and do not count.
        let (_, mids) = prepare_offer(&sdp(&[
            "m=application 9 UDP/DTLS/SCTP webrtc-datachannel",
            &format!("{AUDIO}\r\na=sendrecv"),
        ]))
        .unwrap();
        assert_eq!(mids, vec!["1"]);
    }

    #[test]
    fn prepare_offer_refusals() {
        assert!(prepare_offer(&sdp(&["m=video 9 UDP/TLS/RTP/SAVPF 96"])).is_err());
        let three = [AUDIO, AUDIO, AUDIO];
        assert!(prepare_offer(&sdp(&three)).is_err());
        for dir in ["a=recvonly", "a=inactive"] {
            assert!(
                prepare_offer(&sdp(&[AUDIO, &format!("{AUDIO}\r\n{dir}")])).is_err(),
                "{dir}"
            );
        }
        let no_mid = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=sendrecv\r\n";
        assert!(prepare_offer(no_mid).is_err());
    }

    #[test]
    fn ptime_added_once_after_opus() {
        let sdp = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=rtpmap:111 opus/48000/2\r\na=ptime:20\r\na=fmtp:111 minptime=10\r\n";
        let out = with_ptime_10(sdp);
        assert_eq!(out.matches("a=ptime:").count(), 1);
        assert!(out.contains("a=rtpmap:111 opus/48000/2\r\na=ptime:10\r\n"));
    }

    #[test]
    fn demux_routes_stun_by_ufrag_and_media_by_bound_address() {
        let d = Demux::default();
        let (tx1, rx1) = crossbeam_channel::bounded(64);
        let (tx2, rx2) = crossbeam_channel::bounded(64);
        d.add("u1".into(), 1, tx1.clone());
        d.add("u2".into(), 2, tx2.clone());
        let a: SocketAddr = "198.51.100.1:5000".parse().unwrap();
        let b: SocketAddr = "198.51.100.2:5000".parse().unwrap();
        let now = Instant::now();
        // Unknown address, not STUN: dropped.
        assert!(!d.deliver(a, &[0x80, 0, 0, 0], now));
        // STUN goes to its ufrag's session but binds nothing by itself.
        assert!(d.deliver(a, &stun("u1:x"), now));
        assert_eq!(rx1.len(), 1);
        assert!(!d.deliver(a, &[0x80, 0, 0, 0], now));
        assert_eq!(d.bound(1), 0);
        // Once session 1's Rtc has authenticated a check from `a`, media from `a` is session 1's.
        d.bind(a, 1, tx1.clone(), Instant::now());
        assert!(d.deliver(a, &[0x80, 0, 0, 0], now));
        assert_eq!(rx1.len(), 2);
        d.bind(b, 2, tx2.clone(), Instant::now());
        assert!(d.deliver(b, &[0x80, 0, 0, 0], now));
        assert_eq!(rx2.len(), 1);
        d.remove(1);
        assert!(!d.deliver(a, &[0x80, 0, 0, 0], now));
        assert!(!d.deliver(a, &stun("u1:x"), now));
        assert!(
            d.deliver(b, &[0x80, 0, 0, 0], now),
            "another session's binding survives"
        );
    }

    #[test]
    fn spoofed_stun_cannot_take_an_address() {
        let d = Demux::default();
        let (tx1, rx1) = crossbeam_channel::bounded(64);
        let (tx2, rx2) = crossbeam_channel::bounded(64);
        d.add("u1".into(), 1, tx1.clone());
        d.add("u2".into(), 2, tx2);
        let alice: SocketAddr = "198.51.100.1:5000".parse().unwrap();
        d.bind(alice, 1, tx1, Instant::now());
        let now = Instant::now();
        // A member sprays checks naming its own ufrag with Alice's source address.
        for _ in 0..10 {
            d.deliver(alice, &stun("u2:x"), now);
        }
        assert_eq!(
            rx2.len(),
            10,
            "routed to the sprayer's own Rtc, which refuses them"
        );
        assert!(d.deliver(alice, &[0x80, 0, 0, 0], now));
        assert_eq!(rx1.len(), 1, "Alice's media still reaches Alice");
        assert_eq!(d.bound(2), 0);
    }

    /// What the media thread does when session `who`'s `Rtc` accepts a datagram it was handed.
    fn accept(d: &Demux, rx: &crossbeam_channel::Receiver<Packet>) {
        while let Ok(p) = rx.try_recv() {
            if let Some(seen) = &p.seen {
                d.mark_seen(seen, p.at);
            }
        }
    }

    #[test]
    fn live_session_keeps_its_address() {
        let d = Demux::default();
        let (tx1, rx1) = crossbeam_channel::bounded(64);
        let (tx2, rx2) = crossbeam_channel::bounded(64);
        d.add("u1".into(), 1, tx1.clone());
        d.add("u2".into(), 2, tx2.clone());
        let a: SocketAddr = "198.51.100.1:5000".parse().unwrap();
        let t0 = Instant::now();
        assert!(d.bind(a, 1, tx1.clone(), t0));
        d.set_connected(1, true);
        // Session 1 keeps hearing from `a` (media and its own consent checks).
        let t1 = t0 + Duration::from_secs(5);
        assert!(d.deliver(a, &[0x80, 0, 0, 0], t1));
        assert!(d.deliver(a, &stun("u1:x"), t1));
        accept(&d, &rx1);
        // An authenticated check for session 2 from `a` (a replayed check, a NAT mapping race)
        // within ADDR_HOLD of session 1's last accepted datagram: refused.
        let t2 = t1 + ADDR_HOLD - Duration::from_millis(5);
        assert!(!d.bind(a, 2, tx2.clone(), t2));
        assert!(d.deliver(a, &[0x80, 0, 0, 0], t2));
        assert_eq!(rx1.len(), 1, "media from `a` still reaches session 1");
        assert_eq!(rx2.len(), 0);
        assert_eq!((d.bound(1), d.bound(2)), (1, 0));
        // Session 1 went quiet for ADDR_HOLD: the address moves (the client really did move).
        let t3 = t1 + ADDR_HOLD + Duration::from_millis(5);
        assert!(d.bind(a, 2, tx2, t3));
        assert!(d.deliver(a, &[0x80, 0, 0, 0], t3));
        assert_eq!(rx2.len(), 1);
        assert_eq!((d.bound(1), d.bound(2)), (0, 1));
    }

    #[test]
    fn unconnected_or_stamped_only_by_others_does_not_hold() {
        let d = Demux::default();
        let (tx1, rx1) = crossbeam_channel::bounded(64);
        let (tx2, rx2) = crossbeam_channel::bounded(64);
        d.add("u1".into(), 1, tx1.clone());
        d.add("u2".into(), 2, tx2.clone());
        let a: SocketAddr = "198.51.100.1:5000".parse().unwrap();
        let t0 = Instant::now();
        // Bound and fresh, but the Rtc never connected: the newer check wins.
        assert!(d.bind(a, 1, tx1.clone(), t0));
        assert!(d.deliver(a, &[0x80, 0, 0, 0], t0));
        accept(&d, &rx1);
        assert!(d.bind(a, 2, tx2.clone(), t0 + Duration::from_secs(1)));
        assert_eq!(d.bound(1), 0);
        // A STUN check naming session 2's ufrag from an address bound to session 1 carries no
        // stamp: session 2's checks cannot refresh session 1's hold, nor session 1's its own
        // from someone else's binding.
        let b: SocketAddr = "198.51.100.2:5000".parse().unwrap();
        assert!(d.bind(b, 1, tx1.clone(), t0));
        d.set_connected(1, true);
        assert!(d.deliver(b, &stun("u2:x"), t0));
        let p = rx2.try_recv().unwrap();
        assert!(p.seen.is_none());
        // Disconnected again: the hold ends at once.
        d.set_connected(1, false);
        assert!(d.bind(b, 2, tx2, t0 + Duration::from_secs(2)));
    }

    #[test]
    fn bound_addresses_are_capped_per_session() {
        let d = Demux::default();
        let (tx, _rx) = crossbeam_channel::bounded(64);
        d.add("u1".into(), 1, tx.clone());
        let addr = |i: u16| SocketAddr::from(([198, 51, 100, 9], 6000 + i));
        for i in 0..20 {
            d.bind(addr(i), 1, tx.clone(), Instant::now());
            assert!(d.bound(1) <= MAX_ADDRS_PER_SESSION);
        }
        assert_eq!(d.bound(1), MAX_ADDRS_PER_SESSION);
        let now = Instant::now();
        assert!(!d.deliver(addr(0), &[0x80, 0, 0, 0], now), "oldest evicted");
        assert!(d.deliver(addr(19), &[0x80, 0, 0, 0], now));
        assert_eq!(d.inner.read().unwrap().by_addr.len(), MAX_ADDRS_PER_SESSION);
    }

    #[test]
    fn queue_full_warnings_are_rate_limited() {
        let d = Demux::default();
        let (tx, _rx) = crossbeam_channel::bounded(1);
        d.add("u1".into(), 1, tx.clone());
        let a: SocketAddr = "198.51.100.1:5000".parse().unwrap();
        d.bind(a, 1, tx, Instant::now());
        let now = Instant::now();
        assert!(d.deliver(a, &[0x80, 0, 0, 0], now));
        for _ in 0..100 {
            assert!(!d.deliver(a, &[0x80, 0, 0, 0], now));
        }
        // The first drop logged (and reset the count); the other 99 wait for the next second.
        assert_eq!(d.full_drops.load(Ordering::Relaxed), 99);
    }
}
