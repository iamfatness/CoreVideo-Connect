//! Node tally (phase 1 Task 6): members bound to a tally PIN get `Tally { state }` from the CVP
//! tally service's show-wide stream, relayed by the Connect Worker; members without a PIN get
//! `Tally { state: None }` once. A colour is never shown from stale data (Review Focus 3).

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use connect_proto::{ServerMsg, ShowConfig, TallyState};
use connect_server::session::CONFIG_POLL;
use connect_server::tally::{
    HttpTallySource, REFUSED_BACKOFF, StaticTallySource, TALLY_STALE, TallyFeed, TallySource,
    tally_state,
};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

const FIXTURE: &str = include_str!("../../../tests/fixtures/tally-watch-all.json");

fn fixture() -> Vec<serde_json::Value> {
    serde_json::from_str(FIXTURE).expect("fixture parses")
}

/// A fresh feed as the tally service would send it now.
fn feed(status: &str, program: &[u32], preview: &[u32], known: &[u32]) -> TallyFeed {
    TallyFeed {
        status: status.into(),
        program: program.to_vec(),
        preview: preview.to_vec(),
        known: known.to_vec(),
        at: Instant::now(),
    }
}

/// The same as an internal stream message (ageMs 0).
fn msg(status: &str, program: &[u32], preview: &[u32], known: &[u32]) -> String {
    serde_json::json!({ "v": 1, "status": status, "program": program, "preview": preview, "known": known, "ageMs": 0 })
        .to_string()
}

/// [`show_config`] with Alice and Bob bound to these PINs.
fn pins(version: u64, alice: Option<u32>, bob: Option<u32>) -> ShowConfig {
    let mut c = show_config(version);
    for m in &mut c.members {
        if m.id == ALICE {
            m.tally_pin = alice;
        }
        if m.id == BOB {
            m.tally_pin = bob;
        }
    }
    c
}

async fn server_tally(cfg: ShowConfig, tally: Arc<dyn TallySource>) -> Server {
    server_with_tally(
        test_config(),
        Arc::new(connect_server::StaticShowSource::new(vec![cfg])),
        tally,
    )
    .await
}

fn tally_of(m: &ServerMsg) -> Option<Option<TallyState>> {
    match m {
        ServerMsg::Tally { state } => Some(*state),
        _ => None,
    }
}

/// The next `Tally` message within `t`.
async fn next_tally(ws: &mut Ws, t: Duration) -> Option<TallyState> {
    tally_of(&ws.until(t, |m| tally_of(m).is_some()).await).unwrap()
}

/// Skips `Tally` messages until one says `want` (within `t`).
async fn tally_until(ws: &mut Ws, t: Duration, want: Option<TallyState>) {
    ws.until(t, |m| tally_of(m) == Some(want)).await;
}

fn tallies(ms: &[ServerMsg]) -> Vec<Option<TallyState>> {
    ms.iter().filter_map(tally_of).collect()
}

async fn wait_for(t: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + t;
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    cond()
}

// ---- the rule ----

#[test]
fn tally_state_rule() {
    use TallyState::*;
    let now = Instant::now();
    let msgs: Vec<TallyFeed> = fixture()
        .iter()
        .map(|m| TallyFeed::parse(&m.to_string(), now).expect("fixture message parses"))
        .collect();
    assert_eq!(msgs.len(), 6, "one fixture message per status");
    let live = &msgs[0];
    assert_eq!(live.status, "live");
    // live + program, live + preview, live + neither, a PIN the show does not know.
    assert_eq!(tally_state(Some(live), 1685, now), Program);
    assert_eq!(tally_state(Some(live), 2201, now), Preview);
    assert_eq!(tally_state(Some(live), 3310, now), Clear);
    assert_eq!(tally_state(Some(live), 4242, now), NoSignal);
    // no-core, no-meeting, off, stale, no-show: never a colour, whatever the PIN.
    for m in &msgs[1..] {
        for pin in [1685, 2201, 3310, 4242] {
            assert_eq!(
                tally_state(Some(m), pin, now),
                NoSignal,
                "{} pin {pin}",
                m.status
            );
        }
    }
    // Nothing yet.
    assert_eq!(tally_state(None, 1685, now), NoSignal);
    // A live message 6 s old is no signal; just under 6 s it still counts.
    assert_eq!(TALLY_STALE, Duration::from_secs(6));
    let mut old = live.clone();
    old.at = now - Duration::from_secs(6);
    assert_eq!(tally_state(Some(&old), 1685, now), NoSignal);
    old.at = now - Duration::from_millis(5_900);
    assert_eq!(tally_state(Some(&old), 1685, now), Program);
    // A message's own age (ageMs) counts toward the 6 s.
    let aged = |age: u64| {
        let mut v = fixture()[0].clone();
        v["ageMs"] = age.into();
        TallyFeed::parse(&v.to_string(), now).unwrap()
    };
    assert_eq!(tally_state(Some(&aged(6_000)), 1685, now), NoSignal);
    assert_eq!(tally_state(Some(&aged(5_000)), 1685, now), Program);
    // After a tally restart: the first message may be stale with a large age.
    let restart = TallyFeed::parse(
        &msg("stale", &[], &[], &[]).replace("\"ageMs\":0", "\"ageMs\":86400000"),
        now,
    )
    .unwrap();
    assert_eq!(tally_state(Some(&restart), 1685, now), NoSignal);
}

#[test]
fn tally_message_parse_follows_contract() {
    let now = Instant::now();
    let ok = msg("live", &[1], &[2], &[1, 2]);
    assert!(TallyFeed::parse(&ok, now).is_ok());
    let bad = [
        // Lists only while live.
        r#"{"v":1,"status":"off","program":[3],"preview":[],"known":[3],"ageMs":0}"#.to_string(),
        r#"{"v":1,"status":"stale","program":[3],"preview":[7],"known":[3,7,12],"ageMs":9000}"#.to_string(),
        // Ascending, no duplicates.
        r#"{"v":1,"status":"live","program":[7,3],"preview":[],"known":[3,7],"ageMs":0}"#.to_string(),
        r#"{"v":1,"status":"live","program":[3,3],"preview":[],"known":[3],"ageMs":0}"#.to_string(),
        // PIN range.
        r#"{"v":1,"status":"live","program":[100000000],"preview":[],"known":[100000000],"ageMs":0}"#.to_string(),
        r#"{"v":1,"status":"live","program":[-1],"preview":[],"known":[],"ageMs":0}"#.to_string(),
        // Version, status, keys, age.
        r#"{"v":2,"status":"live","program":[],"preview":[],"known":[],"ageMs":0}"#.to_string(),
        r#"{"v":1,"status":"on-air","program":[],"preview":[],"known":[],"ageMs":0}"#.to_string(),
        r#"{"v":1,"status":"live","program":[],"preview":[],"known":[]}"#.to_string(),
        r#"{"v":1,"status":"live","program":[],"preview":[],"known":[],"ageMs":0,"extra":1}"#.to_string(),
        r#"{"v":1,"status":"live","program":[],"preview":[],"known":[],"ageMs":-1}"#.to_string(),
        r#"{"v":1,"status":"live","program":[],"preview":[],"known":[],"ageMs":1.5}"#.to_string(),
        "state".to_string(),
    ];
    for b in bad {
        assert!(TallyFeed::parse(&b, now).is_err(), "accepted {b}");
    }
}

// ---- the node, with a static source ----

#[tokio::test(flavor = "multi_thread")]
async fn unbound_member_gets_none_once() {
    let tally = Arc::new(StaticTallySource::default());
    tally.publish(&SHOW.into(), feed("live", &[1685], &[], &[1685]));
    let s = server_tally(pins(1, Some(1685), None), tally.clone()).await;
    let mut alice = join(s.ws(), ALICE).await;
    tally_until(&mut alice.ws, RECV_TIMEOUT, Some(TallyState::Program)).await;
    let mut bob = join(s.ws(), BOB).await;
    // The tally keeps changing while Bob is on the show; he is told once that he is not bound.
    for (i, p) in [&[2201u32][..], &[1685], &[3310]].iter().enumerate() {
        tokio::time::sleep(Duration::from_millis(150 * i as u64)).await;
        tally.publish(&SHOW.into(), feed("live", p, &[], &[1685, 2201, 3310]));
    }
    let got = tallies(&drain_for(&mut bob.ws, Duration::from_millis(1500)).await);
    assert_eq!(got, vec![None], "Bob: exactly one Tally {{ state: None }}");
}

#[tokio::test(flavor = "multi_thread")]
async fn tally_sent_only_on_change() {
    let tally = Arc::new(StaticTallySource::default());
    tally.publish(&SHOW.into(), feed("live", &[1685], &[], &[1685]));
    let s = server_tally(pins(1, Some(1685), None), tally.clone()).await;
    let mut alice = join(s.ws(), ALICE).await;
    tally_until(&mut alice.ws, RECV_TIMEOUT, Some(TallyState::Program)).await;
    // Heartbeats (same lists, fresh each time) change nothing she sees.
    let beats = {
        let tally = tally.clone();
        tokio::spawn(async move {
            for _ in 0..6 {
                tokio::time::sleep(Duration::from_millis(200)).await;
                tally.publish(&SHOW.into(), feed("live", &[1685], &[], &[1685]));
            }
        })
    };
    let got = tallies(&drain_for(&mut alice.ws, Duration::from_millis(1400)).await);
    beats.await.unwrap();
    assert_eq!(got, vec![], "no Tally while nothing changed");
    tally.publish(&SHOW.into(), feed("live", &[], &[1685], &[1685]));
    let got = tallies(&drain_for(&mut alice.ws, Duration::from_millis(600)).await);
    assert_eq!(got, vec![Some(TallyState::Preview)], "one Tally per change");
}

#[tokio::test(flavor = "multi_thread")]
async fn source_silent_6s_goes_no_signal() {
    // Review Focus 3: CVP closed, tally stale or the relay dropped without a word. The last live
    // message is never held past 6 s.
    let tally = Arc::new(StaticTallySource::default());
    let s = server_tally(pins(1, Some(1685), None), tally.clone()).await;
    let mut alice = join(s.ws(), ALICE).await;
    let f = feed("live", &[1685], &[], &[1685]);
    let sent = f.at;
    tally.publish(&SHOW.into(), f);
    tally_until(&mut alice.ws, RECV_TIMEOUT, Some(TallyState::Program)).await;
    tally.silence(&SHOW.into());
    let state = next_tally(&mut alice.ws, Duration::from_secs(8)).await;
    let after = sent.elapsed();
    assert_eq!(state, Some(TallyState::NoSignal));
    assert!(
        after >= Duration::from_millis(5_900) && after <= Duration::from_millis(6_400),
        "no signal {after:?} after the last message (want 6 s, within one 100 ms re-evaluation)"
    );
    // And it stays so: nothing else from a silent source.
    assert_eq!(
        tallies(&drain_for(&mut alice.ws, Duration::from_millis(500)).await),
        vec![]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pin_change_in_config_applies_within_poll() {
    let tally = Arc::new(StaticTallySource::default());
    tally.publish(&SHOW.into(), feed("live", &[1685], &[2201], &[1685, 2201]));
    let shows = Arc::new(connect_server::StaticShowSource::new(vec![pins(
        1,
        Some(1685),
        None,
    )]));
    let s = server_with_tally(test_config(), shows.clone(), tally.clone()).await;
    let mut alice = join(s.ws(), ALICE).await;
    tally_until(&mut alice.ws, RECV_TIMEOUT, Some(TallyState::Program)).await;
    let within = CONFIG_POLL + Duration::from_secs(1);
    // Keep the source fresh while the polls run.
    let beats = {
        let tally = tally.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                tally.publish(&SHOW.into(), feed("live", &[1685], &[2201], &[1685, 2201]));
            }
        })
    };
    shows.set(pins(2, Some(2201), None));
    assert_eq!(
        next_tally(&mut alice.ws, within).await,
        Some(TallyState::Preview)
    );
    shows.set(pins(3, None, None));
    assert_eq!(
        next_tally(&mut alice.ws, within).await,
        None,
        "unbound: Tally {{ state: None }}"
    );
    shows.set(pins(4, Some(1685), None));
    assert_eq!(
        next_tally(&mut alice.ws, within).await,
        Some(TallyState::Program)
    );
    beats.abort();
}

// ---- the node, through a fake Connect Worker relay ----

#[derive(Default)]
struct RelayState {
    /// Upgrade requests seen (429s included).
    attempts: usize,
    /// Sockets accepted.
    opened: usize,
    /// Sockets open now.
    open: usize,
    paths: Vec<String>,
    auths: Vec<String>,
    /// Sent on connect and on "state".
    initial: Option<String>,
    /// Refuse upgrades with this status (429 carries retry-after 30).
    reject: Option<u16>,
    conns: Vec<tokio::sync::mpsc::UnboundedSender<Option<String>>>,
}

/// `GET /internal/shows/:id/tally` as the Worker serves it: a WebSocket relaying tally messages.
struct FakeRelay {
    addr: SocketAddr,
    st: Arc<Mutex<RelayState>>,
}

impl FakeRelay {
    async fn start(initial: Option<String>) -> FakeRelay {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let st = Arc::new(Mutex::new(RelayState {
            initial,
            ..Default::default()
        }));
        let st2 = st.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = l.accept().await {
                tokio::spawn(serve_relay(tcp, st2.clone()));
            }
        });
        FakeRelay { addr, st }
    }

    fn source(&self) -> Arc<dyn TallySource> {
        Arc::new(
            HttpTallySource::new(
                format!("http://{}/", self.addr).parse().unwrap(),
                NODE_SECRET.into(),
            )
            .unwrap(),
        )
    }

    fn with<T>(&self, f: impl FnOnce(&mut RelayState) -> T) -> T {
        f(&mut self.st.lock().unwrap())
    }

    /// Drops every socket without a close frame (a dead relay).
    fn drop_all(&self) {
        for c in self.with(|s| std::mem::take(&mut s.conns)) {
            let _ = c.send(None);
        }
    }
}

async fn serve_relay(tcp: tokio::net::TcpStream, st: Arc<Mutex<RelayState>>) {
    let cb_st = st.clone();
    let cb = move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        let mut s = cb_st.lock().unwrap();
        s.attempts += 1;
        s.paths.push(req.uri().path().to_string());
        s.auths.push(
            req.headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string(),
        );
        if let Some(code) = s.reject {
            let mut r = ErrorResponse::new(Some("{\"error\":\"refused\"}".into()));
            *r.status_mut() = StatusCode::from_u16(code).unwrap();
            if code == 429 {
                r.headers_mut().insert("retry-after", "30".parse().unwrap());
            }
            return Err(r);
        }
        Ok(resp)
    };
    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(tcp, cb).await else {
        return;
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let initial = {
        let mut s = st.lock().unwrap();
        s.opened += 1;
        s.open += 1;
        s.conns.push(tx);
        s.initial.clone()
    };
    if let Some(i) = initial {
        let _ = ws.send(Message::Text(i.into())).await;
    }
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Some(Some(t)) => { let _ = ws.send(Message::Text(t.into())).await; }
                _ => break,
            },
            m = ws.next() => match m {
                Some(Ok(Message::Text(t))) if t.as_str() == "state" => {
                    let i = st.lock().unwrap().initial.clone();
                    if let Some(i) = i { let _ = ws.send(Message::Text(i.into())).await; }
                }
                Some(Ok(_)) => {}
                _ => break,
            },
        }
    }
    st.lock().unwrap().open -= 1;
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnect_after_relay_drop_resumes_states() {
    let relay = FakeRelay::start(Some(msg("live", &[1685], &[], &[1685]))).await;
    let s = server_tally(pins(1, Some(1685), None), relay.source()).await;
    let mut alice = join(s.ws(), ALICE).await;
    tally_until(&mut alice.ws, RECV_TIMEOUT, Some(TallyState::Program)).await;
    // The node opened the Worker's relay for its show, with its node secret.
    relay.with(|r| {
        assert_eq!(r.paths, vec![format!("/internal/shows/{SHOW}/tally")]);
        assert_eq!(r.auths, vec![format!("Bearer {NODE_SECRET}")]);
    });
    // The relay drops; the tally moved meanwhile. The node reconnects (first retry 0.5 s) and the
    // new state reaches Alice.
    relay.with(|r| r.initial = Some(msg("live", &[], &[1685], &[1685])));
    relay.drop_all();
    assert_eq!(
        next_tally(&mut alice.ws, Duration::from_secs(3)).await,
        Some(TallyState::Preview)
    );
    relay.with(|r| assert_eq!((r.opened, r.open), (2, 1)));
    // Messages on the new socket keep flowing.
    for c in relay.with(|r| r.conns.clone()) {
        let _ = c.send(Some(msg("live", &[1685], &[], &[1685])));
    }
    assert_eq!(
        next_tally(&mut alice.ws, RECV_TIMEOUT).await,
        Some(TallyState::Program)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn node_subscribes_to_tally_only_with_a_bound_pin() {
    let relay = FakeRelay::start(Some(msg("live", &[1685], &[], &[1685]))).await;
    let shows = Arc::new(connect_server::StaticShowSource::new(vec![pins(
        1, None, None,
    )]));
    let s = server_with_tally(test_config(), shows.clone(), relay.source()).await;
    let mut alice = join(s.ws(), ALICE).await;
    assert_eq!(next_tally(&mut alice.ws, RECV_TIMEOUT).await, None);
    // Nobody bound: no relay connection at all.
    tokio::time::sleep(CONFIG_POLL + Duration::from_secs(1)).await;
    relay.with(|r| {
        assert_eq!(
            r.attempts, 0,
            "no relay connection while no member has a PIN"
        )
    });
    // A PIN is bound: the node subscribes within a poll. The config reaches the media thread and the
    // relay's first message reaches it on separate paths, in either order: the newly bound member is
    // told Program, or first NoSignal (no feed message yet), then Program; never any other state.
    shows.set(pins(2, Some(1685), None));
    let mut seen = Vec::new();
    loop {
        let t = next_tally(&mut alice.ws, CONFIG_POLL + Duration::from_secs(2)).await;
        seen.push(t);
        if t == Some(TallyState::Program) {
            break;
        }
        assert_eq!(
            t,
            Some(TallyState::NoSignal),
            "only NoSignal before the relay's first message: {seen:?}"
        );
    }
    println!("tally after binding a PIN: {seen:?}");
    relay.with(|r| assert_eq!((r.opened, r.open), (1, 1)));
    // The last PIN is removed: the connection closes.
    shows.set(pins(3, None, None));
    assert_eq!(
        next_tally(&mut alice.ws, CONFIG_POLL + Duration::from_secs(2)).await,
        None
    );
    assert!(
        wait_for(Duration::from_secs(2), || relay.with(|r| r.open == 0)).await,
        "relay connection closed when the last PIN is removed"
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    relay.with(|r| assert_eq!(r.opened, 1, "no reconnect while unbound"));
}

#[tokio::test(flavor = "multi_thread")]
async fn slug_change_moves_tally_subscription() {
    // The Worker opens the tally stream under the slug current when the relay connects, and serves
    // the slug in the show config: when it changes the node reconnects, so the new relay follows
    // the new slug.
    let relay = FakeRelay::start(Some(msg("live", &[1685], &[], &[1685]))).await;
    let shows = Arc::new(connect_server::StaticShowSource::new(vec![pins(
        1,
        Some(1685),
        None,
    )]));
    let s = server_with_tally(test_config(), shows.clone(), relay.source()).await;
    let mut alice = join(s.ws(), ALICE).await;
    tally_until(&mut alice.ws, RECV_TIMEOUT, Some(TallyState::Program)).await;
    relay.with(|r| assert_eq!(r.opened, 1));
    let mut reslugged = pins(2, Some(1685), None);
    reslugged.slug = Some("late-show".into());
    shows.set(reslugged);
    assert!(
        wait_for(CONFIG_POLL + Duration::from_secs(2), || relay
            .with(|r| r.opened == 2 && r.open == 1))
        .await,
        "a new relay connection replaces the old one after the slug change: {:?}",
        relay.with(|r| (r.opened, r.open))
    );
    // Still bound, still on air; no colour flicker on the way.
    assert_eq!(
        tallies(&drain_for(&mut alice.ws, Duration::from_millis(500)).await),
        vec![]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn config_change_without_slug_change_keeps_tally_socket() {
    // Admin edits during a show (a rename, another member's PIN, a version bump) never reopen the
    // tally relay: only a slug change does.
    let relay = FakeRelay::start(Some(msg("live", &[1685], &[], &[1685]))).await;
    let shows = Arc::new(connect_server::StaticShowSource::new(vec![pins(
        1,
        Some(1685),
        None,
    )]));
    let s = server_with_tally(test_config(), shows.clone(), relay.source()).await;
    let mut alice = join(s.ws(), ALICE).await;
    tally_until(&mut alice.ws, RECV_TIMEOUT, Some(TallyState::Program)).await;
    let mut renamed = pins(2, Some(1685), Some(2201));
    renamed.name = "Renamed show".into();
    shows.set(renamed);
    let mut again = pins(3, Some(1685), None);
    again.name = "Renamed again".into();
    tokio::time::sleep(CONFIG_POLL + Duration::from_millis(500)).await;
    shows.set(again);
    tokio::time::sleep(CONFIG_POLL + Duration::from_secs(1)).await;
    relay.with(|r| assert_eq!((r.opened, r.open), (1, 1), "one relay socket throughout"));
    // Still on air.
    for c in relay.with(|r| r.conns.clone()) {
        let _ = c.send(Some(msg("live", &[], &[1685], &[1685])));
    }
    assert_eq!(
        next_tally(&mut alice.ws, RECV_TIMEOUT).await,
        Some(TallyState::Preview)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_lasting_refusal_backs_off_slowly() {
    // A refusal retrying will not fix soon (4xx but 429, 500, 502: wrong secret, show no longer
    // placed here, misconfigured Worker) waits 30 s, then 60 s, instead of the 0.5 s backoff.
    assert_eq!(
        REFUSED_BACKOFF,
        [Duration::from_secs(30), Duration::from_secs(60)]
    );
    let mut runs = Vec::new();
    for code in [401u16, 403, 404, 500, 502] {
        runs.push(tokio::spawn(async move {
            let relay = FakeRelay::start(Some(msg("live", &[1685], &[], &[1685]))).await;
            relay.with(|r| r.reject = Some(code));
            let s = server_tally(pins(1, Some(1685), None), relay.source()).await;
            let mut alice = join(s.ws(), ALICE).await;
            assert!(
                wait_for(Duration::from_secs(3), || relay.with(|r| r.attempts == 1)).await,
                "{code}: first attempt"
            );
            tokio::time::sleep(Duration::from_secs(4)).await;
            relay.with(|r| assert_eq!(r.attempts, 1, "{code}: no fast retry"));
            assert!(
                tallies(&drain_for(&mut alice.ws, Duration::from_millis(200)).await)
                    .iter()
                    .all(|t| *t == Some(TallyState::NoSignal)),
                "{code}: never a colour"
            );
        }));
    }
    for r in runs {
        r.await.unwrap();
    }
    // A 503 (transient) still retries on the fast backoff.
    let relay = FakeRelay::start(Some(msg("live", &[1685], &[], &[1685]))).await;
    relay.with(|r| r.reject = Some(503));
    let s = server_tally(pins(1, Some(1685), None), relay.source()).await;
    let _alice = join(s.ws(), ALICE).await;
    assert!(
        wait_for(Duration::from_secs(4), || relay.with(|r| r.attempts >= 3)).await,
        "503 retried on the 0.5/1/2 s backoff"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_429_waits_retry_after() {
    // The tally service allows 16 internal sockets per show; a 429 says retry after 30 s, which
    // the node honours instead of its 0.5 s backoff.
    let relay = FakeRelay::start(Some(msg("live", &[1685], &[], &[1685]))).await;
    relay.with(|r| r.reject = Some(429));
    let s = server_tally(pins(1, Some(1685), None), relay.source()).await;
    let mut alice = join(s.ws(), ALICE).await;
    assert!(wait_for(Duration::from_secs(3), || relay.with(|r| r.attempts == 1)).await);
    tokio::time::sleep(Duration::from_secs(3)).await;
    relay.with(|r| assert_eq!(r.attempts, 1, "no retry before retry-after"));
    // Meanwhile Alice is told there is no signal, never a colour.
    assert_eq!(
        tallies(&drain_for(&mut alice.ws, Duration::from_millis(200)).await)
            .into_iter()
            .filter(|t| *t != Some(TallyState::NoSignal))
            .count(),
        0
    );
}
