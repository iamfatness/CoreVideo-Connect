//! connect-core over TURN against a real coturn (plan Task 3; CI job `core turn`): the image
//! `infra/node/images.env` pins (`COTURN_IMAGE`), host networking, config from
//! `tests/turn/coturn.conf.tmpl`, a certificate made here and trusted through `test-roots`, and
//! credentials minted as `services/connect/src/turn.ts` mints them. Runs only with
//! `CONNECT_TURN_TEST=1` (Docker on a Linux host):
//!
//! `CONNECT_TURN_TEST=1 cargo test -p connect-core --features test-roots --test turn_e2e -- --show-output`

#![cfg(feature = "test-roots")]
// `Session::join` hands the audio pipe back by value on error (the plan's shared interface).
#![allow(clippy::result_large_err)]

#[path = "../../connect-server/tests/common/mod.rs"]
mod common;

use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use chirp::{DetectorConfig, SignalParams, detect_onsets};
use connect_core::audio::{
    AudioPipe, JitterConfig, RATE, SoftDevice, SoftRecording, Source, host_instant,
};
use connect_core::session::{
    IceServer, JoinError, MediaOptions, MediaPath, Session, SessionEvent, TestNet,
};
use connect_proto::{Channel, ClientMsg, KeyAction, ShowConfig};
use connect_server::{StaticShowSource, TestNode};
use connect_testclient::{ProbeStream, TestClient};
use url::Url;

const TT: &str = "mb_tt";
const C1: &str = "mb_c1";
const TL: &str = "mb_tl";

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn enabled() -> bool {
    if std::env::var("CONNECT_TURN_TEST").as_deref() == Ok("1") {
        return true;
    }
    println!("skipped: set CONNECT_TURN_TEST=1 (needs Docker on a Linux host)");
    false
}

fn probe() -> SignalParams {
    SignalParams {
        period_ms: 500.0,
        ..SignalParams::default()
    }
}

fn show() -> ShowConfig {
    let a = common::assign;
    let m = |id: &str, assigns| common::member(id, id, assigns);
    ShowConfig {
        show: common::SHOW.into(),
        org: common::ORG.into(),
        name: "Turn".into(),
        version: 1,
        channels: vec![Channel {
            id: 1,
            name: "Ch 1".into(),
            color: "#336699".into(),
        }],
        members: vec![
            m(TT, vec![a(1, true, false)]),
            m(C1, vec![a(1, true, true)]),
            m(TL, vec![a(1, false, true)]),
        ],
        feeds: vec![],
        ifbs: vec![],
        ifb_duck_db: connect_proto::DEFAULT_DUCK_DB,
        slug: None,
    }
}

async fn node() -> TestNode {
    let shows = Arc::new(StaticShowSource::new(vec![show()]));
    connect_server::run_for_test(shows, common::verifier()).await
}

// --- coturn -----------------------------------------------------------------------------------

/// One coturn container for one test; removed on drop.
struct Coturn {
    name: String,
    secret: String,
    /// Its config and certificate (`cert.pem`, `key.pem`, trusted through `test-roots`).
    dir: PathBuf,
}

impl Drop for Coturn {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "-f", &self.name])
            .output();
    }
}

fn coturn_image() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../infra/node/images.env");
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("COTURN_IMAGE=").map(str::to_owned))
        .expect("COTURN_IMAGE in infra/node/images.env")
}

/// A CA and a `localhost` / 127.0.0.1 leaf it signed; the CA is trusted through `test-roots`.
fn certificates(dir: &std::path::Path) {
    use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
    let ca_key = KeyPair::generate().unwrap();
    let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_cert = ca.self_signed(&ca_key).unwrap();
    let leaf_key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let issuer = rcgen::Issuer::new(ca, ca_key);
    let leaf_cert = leaf.signed_by(&leaf_key, &issuer).unwrap();
    std::fs::write(dir.join("cert.pem"), leaf_cert.pem()).unwrap();
    std::fs::write(dir.join("key.pem"), leaf_key.serialize_pem()).unwrap();
    connect_core::net::add_test_root(ca_cert.der().to_vec());
}

fn start_coturn() -> Coturn {
    start_coturn_on(3478, 5349)
}

/// coturn listening on `tcp_udp` (TURN over UDP and TCP) and `tls` instead of 3478 and 5349.
fn start_coturn_on(tcp_udp: u16, tls: u16) -> Coturn {
    let tag = format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    // The coturn container mounts this directory, so it must be a path the Docker daemon sees
    // (CONNECT_TURN_TMP overrides it when the test itself runs in a container).
    let base = std::env::var_os("CONNECT_TURN_TMP")
        .map_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")), PathBuf::from);
    let dir = base.join(format!("turn-e2e-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    certificates(&dir);
    let secret = format!("turn-e2e-secret-{tag}");
    let conf = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/turn/coturn.conf.tmpl"
    ))
    .unwrap()
    .replace("@SECRET@", &secret);
    let ports = format!("\nlistening-port={tcp_udp}\ntls-listening-port={tls}\n");
    let conf = conf.replace("\nlistening-port=3478\ntls-listening-port=5349\n", &ports);
    assert!(
        conf.contains(&ports),
        "coturn.conf.tmpl names its two listening ports"
    );
    std::fs::write(dir.join("turnserver.conf"), conf).unwrap();
    let name = format!("connect-turn-e2e-{tag}");
    let out = Command::new("docker")
        .args([
            "run",
            "-d",
            "--rm",
            "--network",
            "host",
            "--name",
            &name,
            "-v",
        ])
        .arg(format!("{}:/etc/coturn-test:ro", dir.display()))
        .arg(coturn_image())
        .args(["-c", "/etc/coturn-test/turnserver.conf"])
        .output()
        .expect("docker run");
    assert!(
        out.status.success(),
        "docker run coturn: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let c = Coturn { name, secret, dir };
    let deadline = Instant::now() + Duration::from_secs(20);
    for port in [tcp_udp, tls] {
        while TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(200),
        )
        .is_err()
        {
            assert!(Instant::now() < deadline, "coturn listening on {port}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    c
}

/// A TURN REST credential as `services/connect/src/turn.ts` mints it.
fn credential(secret: &str, member: &str) -> (String, String) {
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 86_400;
    let username = format!("{exp}:{member}");
    let key = aws_lc_rs::hmac::Key::new(
        aws_lc_rs::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        secret.as_bytes(),
    );
    let tag = aws_lc_rs::hmac::sign(&key, username.as_bytes());
    let cred = base64::engine::general_purpose::STANDARD.encode(tag.as_ref());
    (username, cred)
}

const UDP: &str = "turn:127.0.0.1:3478?transport=udp";
const TCP: &str = "turn:127.0.0.1:3478?transport=tcp";
const TLS: &str = "turns:localhost:5349?transport=tcp";
/// The node's 443 front (on 8443 here: binding 443 needs root on a developer machine).
const FRONT: &str = "turns:localhost:8443?transport=tcp";

fn ice(c: &Coturn, member: &str, urls: &[&str]) -> Vec<IceServer> {
    let (username, credential) = credential(&c.secret, member);
    vec![IceServer {
        urls: urls.iter().map(|u| u.to_string()).collect(),
        username,
        credential,
    }]
}

// --- the node's 443 front ------------------------------------------------------------------------

/// The node's Caddy (image from `infra/node/caddy`, built here when missing) running the node's
/// own `infra/node/Caddyfile` on 127.0.0.1:8443; removed on drop.
struct Front {
    name: String,
}

impl Drop for Front {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "-f", &self.name])
            .output();
    }
}

fn caddy_image() -> &'static str {
    const IMAGE: &str = "corevideo-connect/caddy:test";
    let have = Command::new("docker")
        .args(["image", "inspect", IMAGE])
        .output()
        .expect("docker image inspect");
    if !have.status.success() {
        let ctx = concat!(env!("CARGO_MANIFEST_DIR"), "/../../infra/node/caddy");
        let out = Command::new("docker")
            .args(["build", "-q", "-t", IMAGE, ctx])
            .output()
            .expect("docker build");
        assert!(
            out.status.success(),
            "docker build {ctx}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    IMAGE
}

/// The node's Caddyfile with the ACME issuer swapped for this test's certificate (the only change:
/// the listener wrapper that splits TURN from HTTP is the node's, byte for byte), sending TURN to
/// coturn's TCP listener on `turn_tcp`.
fn start_front(turn: &Coturn, turn_tcp: u16) -> Front {
    let node = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../infra/node/Caddyfile"
    ))
    .unwrap()
    .replace("\r\n", "\n");
    let acme = "\ttls {\n";
    let issuer = "\t\tissuer acme {\n\t\t\tdisable_http_challenge\n\t\t}\n";
    assert!(
        node.contains(acme) && node.contains(issuer),
        "infra/node/Caddyfile has its tls block with the ACME issuer"
    );
    let conf = node
        .replace(
            acme,
            "\ttls /etc/caddy-test/cert.pem /etc/caddy-test/key.pem {\n",
        )
        .replace(issuer, "");
    std::fs::write(turn.dir.join("Caddyfile"), conf).unwrap();
    let name = format!("{}-front", turn.name);
    let out = Command::new("docker")
        .args(["run", "-d", "--rm", "--network", "host", "--name", &name])
        .args([
            "-e",
            "CONNECT_NODE_HOST=localhost",
            "-e",
            "CONNECT_HTTPS_PORT=8443",
        ])
        .arg("-e")
        .arg(format!("CONNECT_TURN_TCP=127.0.0.1:{turn_tcp}"))
        .arg("-v")
        .arg(format!("{}:/etc/caddy-test:ro", turn.dir.display()))
        .arg("-v")
        .arg(format!(
            "{}:/etc/caddy/Caddyfile:ro",
            turn.dir.join("Caddyfile").display()
        ))
        .arg(caddy_image())
        .output()
        .expect("docker run caddy");
    assert!(
        out.status.success(),
        "docker run caddy: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let front = Front { name };
    let deadline = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], 8443)),
        Duration::from_millis(200),
    )
    .is_err()
    {
        assert!(Instant::now() < deadline, "caddy listening on 8443");
        std::thread::sleep(Duration::from_millis(100));
    }
    front
}

// --- clients ----------------------------------------------------------------------------------

struct Core {
    session: Session,
    dev: SoftDevice,
    _events: Receiver<SessionEvent>,
}

fn silence() -> Source {
    Box::new(|mic: &mut [f32]| mic.fill(0.0))
}

fn probe_source() -> Source {
    let mut p = ProbeStream::new(probe());
    Box::new(move |mic: &mut [f32]| p.fill(mic))
}

async fn try_core(
    ws: SocketAddr,
    ice: Vec<IceServer>,
    test: TestNet,
    source: Source,
) -> (Result<Core, JoinError>, Duration) {
    let (pipe, cap, ren) = AudioPipe::new(JitterConfig::DEFAULT);
    let dev = SoftDevice::start(cap, ren, 240, source);
    let (tx, events) = channel();
    let url = Url::parse(&format!("ws://{ws}/ws")).unwrap();
    let token = common::token(C1);
    let opts = MediaOptions {
        test,
        ..MediaOptions::default()
    };
    let t0 = Instant::now();
    let joined =
        tokio::task::spawn_blocking(move || Session::join(&url, &token, &ice, &opts, pipe, tx))
            .await
            .unwrap();
    let took = t0.elapsed();
    match joined {
        Ok(session) => (
            Ok(Core {
                session,
                dev,
                _events: events,
            }),
            took,
        ),
        Err((e, _pipe)) => {
            let _ = dev.stop();
            (Err(e), took)
        }
    }
}

async fn core(ws: SocketAddr, ice: Vec<IceServer>, test: TestNet, source: Source) -> Core {
    match try_core(ws, ice, test, source).await {
        (Ok(c), _) => c,
        (Err(e), _) => panic!("core joins over TURN: {e:?}"),
    }
}

impl Core {
    async fn stop(self) -> SoftRecording {
        let Core { session, dev, .. } = self;
        tokio::task::spawn_blocking(move || {
            let _ = session.close();
            dev.stop()
        })
        .await
        .unwrap()
    }
}

async fn client(ws: SocketAddr, m: &str) -> TestClient {
    TestClient::join(ws, &common::token(m))
        .await
        .unwrap_or_else(|e| panic!("{m} joins: {e:#}"))
}

/// Plays `bursts` from the test client; the onset capture times.
async fn talk(tt: &TestClient, bursts: usize) -> Vec<Instant> {
    let p = probe();
    let planned = tt.start_probe(p);
    let last = planned[bursts - 1] + Duration::from_millis(60);
    tokio::time::sleep_until(last.into()).await;
    tt.stop_probe();
    tokio::time::sleep(Duration::from_millis(150)).await;
    planned[..bursts].to_vec()
}

/// Detected bursts in what the core rendered over `[from, to)`, and each matched latency (ms).
fn core_heard(
    rec: &SoftRecording,
    from: Instant,
    to: Instant,
    emits: &[Instant],
) -> (usize, Vec<f64>) {
    let l: Vec<f32> = rec.rendered.iter().step_by(2).copied().collect();
    let n = rec.period_frames as usize;
    let lo = rec.callbacks.partition_point(|&ns| host_instant(ns) < from) * n;
    let hi = (rec.callbacks.partition_point(|&ns| host_instant(ns) < to) * n).min(l.len());
    let onsets = detect_onsets(&l[lo..hi], &probe(), &DetectorConfig::default(), RATE);
    let at: Vec<Instant> = onsets
        .iter()
        .map(|s| {
            let i = lo as f64 + s * f64::from(RATE);
            let k = ((i / n as f64) as usize).min(rec.callbacks.len() - 1);
            host_instant(rec.callbacks[k])
                + Duration::from_secs_f64((i - (k * n) as f64) / f64::from(RATE))
        })
        .collect();
    let mut used = vec![false; at.len()];
    let mut ms = Vec::new();
    for &e in emits {
        if let Some(i) = (0..at.len()).find(|&i| {
            !used[i] && at[i] >= e && at[i].duration_since(e) < Duration::from_millis(250)
        }) {
            used[i] = true;
            ms.push(at[i].duration_since(e).as_secs_f64() * 1000.0);
        }
    }
    (ms.len(), ms)
}

fn client_detections(l: &TestClient, from: Instant, to: Instant) -> usize {
    let (samples, _) = l.received();
    let lo = l.index_at(from).min(samples.len());
    let hi = l.index_at(to).min(samples.len());
    detect_onsets(&samples[lo..hi], &probe(), &DetectorConfig::default(), RATE).len()
}

fn p95(ms: &mut [f64]) -> f64 {
    ms.sort_by(f64::total_cmp);
    let rank = ((0.95 * ms.len() as f64).ceil() as usize).clamp(1, ms.len());
    ms[rank - 1]
}

/// The core hears `bursts` from the test client and is heard by the listener for `bursts`.
async fn both_ways(node: &TestNode, core: Core, bursts: usize, what: &str) {
    let tt = client(node.ws, TT).await;
    let tl = client(node.ws, TL).await;
    tt.send(ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let from = Instant::now();
    let emits = talk(&tt, bursts).await;
    let to = Instant::now();
    tt.send(ClientMsg::Key {
        channel: 1,
        action: KeyAction::Unlatch,
    })
    .await;

    // The core talks: its device's source is the probe.
    core.session.send(ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    });
    core.session.set_tx(true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let up_from = Instant::now();
    tokio::time::sleep(Duration::from_millis(500 * bursts as u64)).await;
    let up_to = Instant::now();
    let path = core.session.media_path();
    let rec = core.stop().await;

    let (heard, mut ms) = core_heard(&rec, from, to, &emits);
    let up = client_detections(&tl, up_from, up_to);
    let p = if ms.is_empty() {
        f64::INFINITY
    } else {
        p95(&mut ms)
    };
    println!(
        "{what}: path {path:?}; core heard {heard}/{bursts} (core path p95 {p:.1} ms, not gated); \
         listener heard the core {up}/{bursts}"
    );
    assert!(
        heard as f64 >= 0.9 * bursts as f64,
        "{what}: core heard {heard}/{bursts}"
    );
    assert!(
        up as f64 >= 0.9 * bursts as f64 - 1.0,
        "{what}: listener heard {up}/{bursts}"
    );
}

// --- tests ------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn relay_only_join_hears_and_is_heard() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let turn = start_coturn();
    let node = node().await;
    let core = core(
        node.ws,
        ice(&turn, C1, &[UDP]),
        TestNet::RelayOnly,
        probe_source(),
    )
    .await;
    assert_eq!(core.session.media_path(), Some(MediaPath::RelayUdp));
    both_ways(&node, core, 12, "relay only, UDP").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tcp_relay_when_udp_turn_blocked() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let turn = start_coturn();
    let node = node().await;
    // Every UDP send dropped (TURN's UDP port and the direct path): the TCP relay carries it.
    let core = core(
        node.ws,
        ice(&turn, C1, &[UDP, TCP]),
        TestNet::BlockUdp,
        probe_source(),
    )
    .await;
    assert_eq!(core.session.media_path(), Some(MediaPath::RelayTcp));
    both_ways(&node, core, 12, "UDP blocked, TCP relay").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_only_when_udp_blocked() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let turn = start_coturn();
    let node = node().await;
    // UDP blocked and only TLS offered besides UDP (plain TCP 3478 left out to pin TLS 5349).
    let core = core(
        node.ws,
        ice(&turn, C1, &[UDP, TLS]),
        TestNet::BlockUdp,
        probe_source(),
    )
    .await;
    assert_eq!(core.session.media_path(), Some(MediaPath::RelayTls));
    both_ways(&node, core, 20, "UDP blocked, TLS 5349 relay").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn late_udp_allocate_still_nominates_the_udp_relay() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let turn = start_coturn();
    let node = node().await;
    // The UDP Allocate is lost once, so the TCP relay is up about a second earlier. The Worker's
    // URL order is the preference: the UDP relay must still be the one that carries media.
    let core = core(
        node.ws,
        ice(&turn, C1, &[UDP, TCP, TLS]),
        TestNet::RelayOnlyLateUdpTurn,
        probe_source(),
    )
    .await;
    assert_eq!(core.session.media_path(), Some(MediaPath::RelayUdp));
    both_ways(&node, core, 12, "late UDP allocate, UDP relay").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_443_only_when_everything_else_blocked() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    // coturn's own listeners moved off 3478 and 5349, so of the Worker's four URLs for a node with
    // the 443 front only the front answers (UDP is dropped too): the network that allows only 443.
    let turn = start_coturn_on(3480, 5351);
    let _front = start_front(&turn, 3480);
    let node = node().await;
    let core = core(
        node.ws,
        ice(&turn, C1, &[UDP, TCP, TLS, FRONT]),
        TestNet::BlockUdp,
        probe_source(),
    )
    .await;
    assert_eq!(core.session.media_path(), Some(MediaPath::RelayTls));
    both_ways(&node, core, 20, "only the 443 front, TLS relay").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn silently_dropped_udp_costs_the_join_one_hold_at_most() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let turn = start_coturn_on(3480, 5351);
    let _front = start_front(&turn, 3480);
    let node = node().await;
    // UDP silently dropped (its Allocate never fails in time): the TCP, TLS 5349 and TLS 443 relays
    // wait one 2 s hold, counted once from the start, never one hold each. Here only the 443 front
    // answers (the last URL), the worst place in the list.
    let (r, took) = try_core(
        node.ws,
        ice(&turn, C1, &[UDP, TCP, TLS, FRONT]),
        TestNet::BlockUdp,
        silence(),
    )
    .await;
    println!("UDP silently dropped, only the 443 front: live after {took:?}");
    let core = r.unwrap_or_else(|e| panic!("joins: {e:?}"));
    assert_eq!(core.session.media_path(), Some(MediaPath::RelayTls));
    assert!(
        took <= Duration::from_millis(3000),
        "join to media up took {took:?}: more than one 2 s hold plus 1 s"
    );
    let _ = core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_connect_timeout_stops_fast() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let turn = start_coturn();
    let node = node().await;
    let (r, took) = try_core(
        node.ws,
        ice(&turn, C1, &[UDP, TCP, TLS]),
        TestNet::BlockAll,
        silence(),
    )
    .await;
    println!("everything blocked: {:?} after {took:?}", r.as_ref().err());
    assert!(matches!(r, Err(JoinError::MediaTimeout)));
    assert!(
        took >= Duration::from_secs(10) && took <= Duration::from_secs(11),
        "MediaTimeout after {took:?} (one 10 s window)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_allocation_survives_refresh() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let turn = start_coturn();
    let node = node().await;
    // Lifetime 600 s (the template; turn-client-proto ignores a Refresh answer under 600 s, its
    // minimum, so a shorter test lifetime would expire): the client refreshes at 540 s and the
    // allocation would have ended at 600 s; 660 s crosses both.
    let core = core(
        node.ws,
        ice(&turn, C1, &[UDP]),
        TestNet::RelayOnly,
        silence(),
    )
    .await;
    let tt = client(node.ws, TT).await;
    tt.send(ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let from = Instant::now();
    const BURSTS: usize = 1320; // 660 s at 500 ms, in two probes (one runs at most 600 s)
    let mut emits = talk(&tt, 1000).await;
    emits.extend(talk(&tt, BURSTS - 1000).await);
    let to = Instant::now();
    let path = core.session.media_path();
    let rec = core.stop().await;
    let (heard, _) = core_heard(&rec, from, to, &emits);
    // The last minute, past the first allocation's end, on its own.
    let late = from + Duration::from_secs(600);
    let late_emits: Vec<Instant> = emits.iter().copied().filter(|&e| e >= late).collect();
    let (late_heard, _) = core_heard(&rec, late, to, &late_emits);
    println!(
        "660 s over a 600 s allocation: path {path:?}, heard {heard}/{BURSTS}, after 600 s {late_heard}/{}",
        late_emits.len()
    );
    assert_eq!(path, Some(MediaPath::RelayUdp));
    assert!(heard as f64 >= 0.9 * BURSTS as f64);
    assert!(late_heard as f64 >= 0.9 * late_emits.len() as f64);
}
