//! In-process server tests: a `StaticShowSource`, a raw WebSocket client, SDP offers from a str0m
//! peer. Covers the join path, permissions, Review Focus 1 (dropped connections release keys),
//! 3 (config changes apply within one poll), 6 (draining), and the capacity manager contract.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::post;
use common::*;
use connect_proto::{
    CallState, ClientMsg, ErrorCode, KeyAction, PROTOCOL_VERSION, Reply, ServerMsg,
};
use connect_server::StaticShowSource;
use str0m::media::Direction;
use tokio::sync::mpsc;

fn error_code(m: &ServerMsg) -> Option<ErrorCode> {
    match m {
        ServerMsg::Error { code, .. } => Some(*code),
        _ => None,
    }
}

async fn expect_error_then_close(ws: &mut Ws, code: ErrorCode) {
    let m = ws.recv().await;
    assert_eq!(error_code(&m), Some(code), "got {m:?}");
    assert!(
        ws.closed_within(Duration::from_secs(2)).await,
        "socket closes after the error"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_version_rejected() {
    let s = server().await;
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&ClientMsg::Hello {
        v: PROTOCOL_VERSION + 1,
        token: token(ALICE),
        sdp_offer: offer_sdp(),
    })
    .await;
    expect_error_then_close(&mut ws, ErrorCode::BadVersion).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_token_rejected() {
    let s = server().await;
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&hello("not.a.token".into(), offer_sdp())).await;
    expect_error_then_close(&mut ws, ErrorCode::BadToken).await;

    // A valid token is single use: the replay is refused.
    let t = token(ALICE);
    let mut first = Ws::connect(s.ws()).await;
    first.send(&hello(t.clone(), offer_sdp())).await;
    assert!(matches!(first.recv().await, ServerMsg::Welcome { .. }));
    let mut again = Ws::connect(s.ws()).await;
    again.send(&hello(t, offer_sdp())).await;
    expect_error_then_close(&mut again, ErrorCode::BadToken).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_member_rejected() {
    let s = server().await;
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&hello(token("mb_mallory"), offer_sdp())).await;
    expect_error_then_close(&mut ws, ErrorCode::NotAMember).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn _101st_session_gets_show_full() {
    let s = server().await;
    // Each joined socket keeps reading (answering the server's pings) on its own task: a slow
    // runner can take longer to join 100 than the server's 15 s idle limit.
    // Joined in parallel batches: well inside the 20 s media-connect limit even on slow runners.
    let mut joined = Vec::new();
    for _ in 0..10 {
        let batch: Vec<_> = (0..10).map(|_| tokio::spawn(join(s.ws(), CAROL))).collect();
        for j in batch {
            joined.push(j.await.unwrap().ws.keep_reading());
        }
    }
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&hello(token(CAROL), offer_sdp())).await;
    expect_error_then_close(&mut ws, ErrorCode::ShowFull).await;
    // A leaver frees a place.
    joined.pop().unwrap().abort();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let mut ws = Ws::connect(s.ws()).await;
        ws.send(&hello(token(CAROL), offer_sdp())).await;
        match ws.recv().await {
            ServerMsg::Welcome { .. } => break,
            m if error_code(&m) == Some(ErrorCode::ShowFull) && Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            m => panic!("expected Welcome after a leave, got {m:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn welcome_carries_show_view_for_member() {
    let s = server().await;
    let a = join(s.ws(), ALICE).await;
    assert_eq!(a.show.name, "Test show");
    let ids: Vec<_> = a.show.channels.iter().map(|c| c.channel.id).collect();
    assert_eq!(ids, [1, 2], "only the member's channels");
    assert!(a.show.channels.iter().all(|c| c.talk && c.listen));

    let b = join(s.ws(), BOB).await;
    let ch1 = &b.show.channels[0];
    let ch2 = &b.show.channels[1];
    assert_eq!((ch1.channel.id, ch1.talk, ch1.listen), (1, false, true));
    assert_eq!((ch2.channel.id, ch2.talk, ch2.listen), (2, true, false));
    assert_ne!(a.session, b.session);
}

#[tokio::test(flavor = "multi_thread")]
async fn roster_sent_on_join_and_leave() {
    let s = server().await;
    let mut a = join(s.ws(), ALICE).await;
    let m =
        a.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::Roster { .. }))
            .await;
    let ServerMsg::Roster { sessions } = m else {
        unreachable!()
    };
    assert_eq!(sessions.len(), 1);
    let b = join(s.ws(), BOB).await;
    a.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::Roster { sessions } if sessions.len() == 2 && sessions.iter().any(|e| e.member == BOB && e.session == b.session)))
        .await;
    b.ws.close().await;
    a.ws.until(
        RECV_TIMEOUT,
        |m| matches!(m, ServerMsg::Roster { sessions } if sessions.len() == 1),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn key_without_permission_returns_not_permitted() {
    let s = server().await;
    let mut b = join(s.ws(), BOB).await;
    // Bob only listens on 1.
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Down,
    })
    .await;
    let m = b.ws.until(RECV_TIMEOUT, |m| error_code(m).is_some()).await;
    assert_eq!(error_code(&m), Some(ErrorCode::NotPermitted));
    // The socket stays open.
    b.ws.send(&ClientMsg::Ping { t: 12.5 }).await;
    let m =
        b.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::Pong { .. }))
            .await;
    assert!(matches!(m, ServerMsg::Pong { t, .. } if t == 12.5));
}

#[tokio::test(flavor = "multi_thread")]
async fn listen_level_out_of_range_or_not_finite_refused() {
    let s = server().await;
    let mut a = join(s.ws(), ALICE).await;
    for level in ["7.0", "-61", "1e39", "-1e39"] {
        a.ws.send_raw(&format!(
            r#"{{"type":"listen","channel":1,"on":true,"level_db":{level}}}"#
        ))
        .await;
        let m = a.ws.until(RECV_TIMEOUT, |m| error_code(m).is_some()).await;
        assert_eq!(
            error_code(&m),
            Some(ErrorCode::NotPermitted),
            "level {level}"
        );
    }
    // In range is fine (no error before the pong).
    a.ws.send(&ClientMsg::Listen {
        channel: 1,
        on: true,
        level_db: -6.0,
    })
    .await;
    a.ws.send(&ClientMsg::Ping { t: 1.0 }).await;
    let m =
        a.ws.until(RECV_TIMEOUT, |m| {
            matches!(m, ServerMsg::Pong { .. } | ServerMsg::Error { .. })
        })
        .await;
    assert!(matches!(m, ServerMsg::Pong { .. }), "got {m:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ws_close_releases_latched_key() {
    let s = server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    a.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    let alice = a.session;
    b.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![alice]))
        .await;
    drop(a);
    let t0 = Instant::now();
    b.ws.until(Duration::from_millis(500), |m| {
        talking_on(m, 1) == Some(vec![])
    })
    .await;
    assert!(t0.elapsed() <= Duration::from_millis(500));
}

#[tokio::test(flavor = "multi_thread")]
async fn silent_media_while_keyed_removes_session_after_3s() {
    let s = server().await;
    let o = offerer();
    let sdp = o.sdp.clone();
    let mut a = join_with(s.ws(), ALICE, sdp).await;
    // Alice's media is up, then nothing: her connection is gone while the key is latched.
    let peer = MediaPeer::start(o, &a.sdp_answer);
    assert!(peer.wait_connected(Duration::from_secs(5)));
    let mut b = join(s.ws(), BOB).await;
    a.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    let alice = a.session;
    b.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![alice]))
        .await;
    let t0 = Instant::now();
    // No RTP ever arrives from Alice.
    b.ws.until(Duration::from_secs(5), |m| talking_on(m, 1) == Some(vec![]))
        .await;
    let took = t0.elapsed();
    assert!(
        took >= Duration::from_millis(2_500),
        "removed too early: {took:?}"
    );
    assert!(a.ws.closed_within(Duration::from_secs(2)).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn keyed_before_media_connects_is_not_removed_at_3s() {
    // A panel may key while ICE is still connecting: no media yet is not a dropped connection.
    let s = server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    a.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    let alice = a.session;
    b.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![alice]))
        .await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    a.ws.send(&ClientMsg::Ping { t: 4.0 }).await;
    let m =
        a.ws.until(RECV_TIMEOUT, |m| {
            matches!(m, ServerMsg::Pong { .. } | ServerMsg::Error { .. })
        })
        .await;
    assert!(matches!(m, ServerMsg::Pong { .. }), "got {m:?}");
    // Bob never heard Alice stop talking.
    assert!(
        b.ws.try_recv(Duration::from_millis(300))
            .await
            .is_none_or(|m| talking_on(&m, 1) != Some(vec![]))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_org_rejected() {
    let s = server().await;
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&hello(
        token_custom(ALICE, SHOW, "o_otherorg", "connect-test-1"),
        offer_sdp(),
    ))
    .await;
    expect_error_then_close(&mut ws, ErrorCode::NotAMember).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stalled_reader_is_fully_removed() {
    let (s, _rx) = agent_server().await;
    let mut a = join(s.ws(), ALICE).await;
    // Bob joins on a socket with a tiny receive buffer, then never reads again while flooding
    // requests that each earn an error reply.
    let ws = Ws::connect_small_buffer(s.ws()).await;
    let b = join_on(ws, BOB, token(BOB), offer_sdp()).await;
    let bob = b.session;
    a.ws.until(RECV_TIMEOUT, |m| {
        matches!(m, ServerMsg::Roster { sessions } if sessions.iter().any(|e| e.session == bob))
    })
    .await;
    let flood =
        b.ws.flood(r#"{"type":"key","channel":1,"action":"down"}"#.to_owned());
    // Gone from the roster, and its place given back, within the idle limit (plus margin).
    a.ws.until(
        Duration::from_secs(40),
        |m| matches!(m, ServerMsg::Roster { sessions } if sessions.len() == 1),
    )
    .await;
    let (status, body) = post_internal(&s, "/internal/drain", Some(NODE_SECRET)).await;
    assert_eq!((status, body), (409, serde_json::json!({ "sessions": 1 })));
    flood.abort();
    a.ws.close().await;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, _) = post_internal(&s, "/internal/drain", Some(NODE_SECRET)).await;
        if status == 200 {
            break;
        }
        assert!(Instant::now() < deadline, "drain never succeeded");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn media_thread_panic_closes_sessions_and_show_restarts() {
    // Its own show id: the panic hook is process-wide.
    const PANIC_SHOW: &str = "s_panicshow";
    let s = server_with(
        test_config(),
        Arc::new(StaticShowSource::new(vec![show_config_for(PANIC_SHOW, 1)])),
    )
    .await;
    let join_panic = |sub: &'static str| {
        let addr = s.ws();
        async move {
            join_on(
                Ws::connect(addr).await,
                sub,
                token_for(sub, PANIC_SHOW),
                offer_sdp(),
            )
            .await
        }
    };
    let mut a = join_panic(ALICE).await;
    let mut b = join_panic(BOB).await;
    connect_server::media::test_hooks::panic_media_thread(PANIC_SHOW);
    for j in [&mut a, &mut b] {
        let m = j.ws.until(RECV_TIMEOUT, |m| error_code(m).is_some()).await;
        assert_eq!(error_code(&m), Some(ErrorCode::Internal));
        assert!(j.ws.closed_within(Duration::from_secs(2)).await);
    }
    // The show is not wedged: a new join gets a new media thread that works.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut c = loop {
        let mut ws = Ws::connect(s.ws()).await;
        ws.send(&hello(token_for(BOB, PANIC_SHOW), offer_sdp()))
            .await;
        match ws.recv().await {
            ServerMsg::Welcome { .. } => break ws,
            m if Instant::now() < deadline => {
                eprintln!("retrying after {m:?}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            m => panic!("show did not restart: {m:?}"),
        }
    };
    c.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Down,
    })
    .await;
    let m = c.until(RECV_TIMEOUT, |m| error_code(m).is_some()).await;
    assert_eq!(
        error_code(&m),
        Some(ErrorCode::NotPermitted),
        "media thread answers"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn config_version_bump_applies_within_3s() {
    let s = server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    a.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    let alice = a.session;
    b.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![alice]))
        .await;

    // The admin takes Alice's talk on channel 1 away while it is latched.
    let mut v2 = show_config(2);
    v2.members[0].assigns[0].talk = false;
    s.shows.set(v2);
    let t0 = Instant::now();
    let m =
        a.ws.until(Duration::from_secs(3), |m| {
            matches!(m, ServerMsg::Config { .. })
        })
        .await;
    let ServerMsg::Config { show } = m else {
        unreachable!()
    };
    let ch1 = show.channels.iter().find(|c| c.channel.id == 1).unwrap();
    assert!(!ch1.talk && ch1.listen);
    b.ws.until(
        Duration::from_secs(3).saturating_sub(t0.elapsed()) + Duration::from_millis(200),
        |m| talking_on(m, 1) == Some(vec![]),
    )
    .await;
    // The dropped key is not restored by a later grant.
    s.shows.set(show_config(3));
    a.ws.until(Duration::from_secs(3), |m| {
        matches!(m, ServerMsg::Config { .. })
    })
    .await;
    a.ws.send(&ClientMsg::Ping { t: 0.0 }).await;
    a.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::Pong { .. }))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_member_gets_error_and_calls_end_for_both() {
    let s = server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    a.ws.send(&ClientMsg::CallStart { to: b.session }).await;
    let m =
        b.ws.until(RECV_TIMEOUT, |m| {
            matches!(m, ServerMsg::CallIncoming { .. })
        })
        .await;
    let ServerMsg::CallIncoming { call, from } = m else {
        unreachable!()
    };
    assert_eq!(from, a.session);
    a.ws.until(
        RECV_TIMEOUT,
        |m| matches!(m, ServerMsg::CallUpdate { call: c, state: CallState::Ringing } if *c == call),
    )
    .await;
    b.ws.send(&ClientMsg::CallAnswer { call }).await;
    a.ws.until(
        RECV_TIMEOUT,
        |m| matches!(m, ServerMsg::CallUpdate { call: c, state: CallState::Active } if *c == call),
    )
    .await;

    // Bob is deleted from the show.
    let mut v2 = show_config(2);
    v2.members.retain(|m| m.id != BOB);
    s.shows.set(v2);
    a.ws.until(Duration::from_secs(3), |m| matches!(m, ServerMsg::CallUpdate { call: c, state: CallState::Ended { .. } } if *c == call))
        .await;
    b.ws.until(Duration::from_secs(3), |m| matches!(m, ServerMsg::CallUpdate { call: c, state: CallState::Ended { .. } } if *c == call))
        .await;
    let m = b.ws.until(RECV_TIMEOUT, |m| error_code(m).is_some()).await;
    assert_eq!(error_code(&m), Some(ErrorCode::NotAMember));
    assert!(b.ws.closed_within(Duration::from_secs(2)).await);
    a.ws.until(
        RECV_TIMEOUT,
        |m| matches!(m, ServerMsg::Roster { sessions } if sessions.len() == 1),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn call_end_notifies_both_and_leaver_ends_calls() {
    let s = server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    a.ws.send(&ClientMsg::CallStart { to: b.session }).await;
    let m =
        b.ws.until(RECV_TIMEOUT, |m| {
            matches!(m, ServerMsg::CallIncoming { .. })
        })
        .await;
    let ServerMsg::CallIncoming { call, .. } = m else {
        unreachable!()
    };
    // Only the callee may answer.
    a.ws.send(&ClientMsg::CallAnswer { call }).await;
    let m = a.ws.until(RECV_TIMEOUT, |m| error_code(m).is_some()).await;
    assert_eq!(error_code(&m), Some(ErrorCode::NotPermitted));
    b.ws.send(&ClientMsg::CallEnd { call }).await;
    for ws in [&mut a.ws, &mut b.ws] {
        ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::CallUpdate { call: c, state: CallState::Ended { .. } } if *c == call))
            .await;
    }
    // A second call; the caller's socket drops: the callee hears it ended.
    a.ws.send(&ClientMsg::CallStart { to: b.session }).await;
    let m =
        b.ws.until(RECV_TIMEOUT, |m| {
            matches!(m, ServerMsg::CallIncoming { .. })
        })
        .await;
    let ServerMsg::CallIncoming { call, .. } = m else {
        unreachable!()
    };
    drop(a);
    b.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::CallUpdate { call: c, state: CallState::Ended { .. } } if *c == call))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn jwks_refresh_with_no_usable_key_keeps_old_set() {
    // The issuer answers with a set that has no usable key (empty, here).
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app = axum::Router::new()
        .route(
            "/.well-known/jwks.json",
            axum::routing::get(
                |State(hits): State<Arc<std::sync::atomic::AtomicUsize>>| async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    r#"{"keys":[]}"#
                },
            ),
        )
        .with_state(hits.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let jwks = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut cfg = test_config();
    cfg.jwks_url = format!("http://{jwks}/.well-known/jwks.json")
        .parse()
        .unwrap();
    let s = server_with(cfg, Arc::new(StaticShowSource::new(vec![show_config(1)]))).await;

    // An unknown kid makes the node refresh its keys...
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&hello(
        token_with_kid(ALICE, SHOW, "rotated-2"),
        offer_sdp(),
    ))
    .await;
    expect_error_then_close(&mut ws, ErrorCode::BadToken).await;
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "unknown kid triggers one refresh"
    );
    // ...which must not replace the working set with an empty one.
    let _a = join(s.ws(), ALICE).await;
}

#[test]
fn test_builds_trust_the_test_key() {
    // The node binary refuses to start when this is true; test builds need it.
    assert!(connect_server::trusts_test_key());
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_ws_refused_on_non_loopback_bind() {
    let mut cfg = test_config();
    cfg.http_addr = "0.0.0.0:0".parse().unwrap();
    let shows = Arc::new(StaticShowSource::new(vec![show_config(1)]));
    let tally = Arc::new(connect_server::StaticTallySource::default());
    let r = connect_server::start(cfg, shows, tally, verifier(), Default::default()).await;
    let err = r
        .err()
        .expect("non-loopback plain WebSocket bind is refused");
    assert!(err.to_string().contains("loopback"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn answer_carries_ptime_10() {
    let s = server().await;
    let a = join(s.ws(), ALICE).await;
    assert!(a.sdp_answer.contains("a=ptime:10\r\n"), "{}", a.sdp_answer);
    assert!(a.sdp_answer.to_lowercase().contains("opus/48000/2"));
}

#[tokio::test(flavor = "multi_thread")]
async fn padding_only_rtp_is_not_decoded() {
    let s = server().await;
    let o = offerer();
    let sdp = o.sdp.clone();
    let mut a = join_with(s.ws(), ALICE, sdp).await;
    let peer = MediaPeer::start(o, &a.sdp_answer);
    assert!(
        peer.wait_connected(Duration::from_secs(5)),
        "ICE + DTLS connect"
    );
    a.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    // Chrome sends padding-only packets about every 5 s; decoding them as loss pushed 120 ms into
    // the spike's buffer. Interleave them with real audio.
    let stats = s.started.stats.clone();
    let frames = opus_frames(40);
    for (i, f) in frames.into_iter().enumerate() {
        if i % 8 == 4 {
            peer.send_rtp(Vec::new());
        }
        peer.send_rtp(f);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        stats.padding_dropped.load(Ordering::Relaxed),
        5,
        "every padding packet seen and dropped"
    );
    assert_eq!(stats.audio_packets.load(Ordering::Relaxed), 40);
    assert!(stats.max_jitter_extra.load(Ordering::Relaxed) <= 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_reaches_listener() {
    let s = server().await;
    let (oa, ob) = (offerer(), offerer());
    let (sa, sb) = (oa.sdp.clone(), ob.sdp.clone());
    let mut a = join_with(s.ws(), ALICE, sa).await;
    let b = join_with(s.ws(), BOB, sb).await;
    let pa = MediaPeer::start(oa, &a.sdp_answer);
    let pb = MediaPeer::start(ob, &b.sdp_answer);
    assert!(pa.wait_connected(Duration::from_secs(5)));
    assert!(pb.wait_connected(Duration::from_secs(5)));
    a.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    for f in opus_frames(50) {
        pa.send_rtp(f);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Every listener gets a 10 ms frame every tick, talking or not.
    let got = pb.received.load(Ordering::Relaxed);
    assert!(got >= 30, "Bob received {got} frames");
    assert!(s.started.stats.decoded.load(Ordering::Relaxed) >= 30);
}

// --- capacity manager contract (Review Focus 6) ---

async fn agent_server() -> (
    Server,
    mpsc::UnboundedReceiver<(String, String, serde_json::Value)>,
) {
    let (tx, rx) = mpsc::unbounded_channel();
    let app = axum::Router::new()
        .route(
            "/internal/nodes/{id}/report",
            post(
                |State(tx): State<mpsc::UnboundedSender<(String, String, serde_json::Value)>>,
                 Path(id): Path<String>,
                 headers: HeaderMap,
                 body: String| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    let _ = tx.send((id, auth, serde_json::from_str(&body).unwrap()));
                    "ok"
                },
            ),
        )
        .with_state(tx);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let worker = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut cfg = test_config();
    cfg.node_id = Some("n_test1".into());
    cfg.worker_url = format!("http://{worker}/").parse().unwrap();
    let s = server_with(cfg, Arc::new(StaticShowSource::new(vec![show_config(1)]))).await;
    (s, rx)
}

async fn post_internal(s: &Server, path: &str, secret: Option<&str>) -> (u16, serde_json::Value) {
    let mut req = reqwest::Client::new().post(format!("http://{}{path}", s.ws()));
    if let Some(secret) = secret {
        req = req.header("authorization", format!("Bearer {secret}"));
    }
    let res = req.send().await.unwrap();
    let status = res.status().as_u16();
    let body = res.text().await.unwrap();
    (
        status,
        serde_json::from_str(&body).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn drain_refused_with_sessions_409() {
    let (s, _rx) = agent_server().await;
    let _a = join(s.ws(), ALICE).await;
    let (status, body) = post_internal(&s, "/internal/drain", Some(NODE_SECRET)).await;
    assert_eq!(status, 409);
    assert_eq!(body, serde_json::json!({ "sessions": 1 }));
    // Not draining: joins still work.
    let _b = join(s.ws(), BOB).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn drain_ok_when_empty_then_hello_gets_draining() {
    let (s, _rx) = agent_server().await;
    let a = join(s.ws(), ALICE).await;
    a.ws.close().await;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (status, body) = post_internal(&s, "/internal/drain", Some(NODE_SECRET)).await;
        if status == 200 {
            assert_eq!(body, serde_json::json!({ "drained": true }));
            break;
        }
        assert_eq!(status, 409);
        assert!(Instant::now() < deadline, "session never released");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&hello(token(ALICE), offer_sdp())).await;
    expect_error_then_close(&mut ws, ErrorCode::Draining).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn undrain_accepts_hello_again() {
    let (s, _rx) = agent_server().await;
    assert_eq!(
        post_internal(&s, "/internal/drain", Some(NODE_SECRET))
            .await
            .0,
        200
    );
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&hello(token(ALICE), offer_sdp())).await;
    expect_error_then_close(&mut ws, ErrorCode::Draining).await;
    assert_eq!(
        post_internal(&s, "/internal/undrain", Some(NODE_SECRET))
            .await
            .0,
        200
    );
    let _a = join(s.ws(), ALICE).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn drain_requires_node_secret() {
    let (s, _rx) = agent_server().await;
    // Cases are labelled by index, never by the secret value.
    for (case, secret) in [None, Some("wrong"), Some("")].into_iter().enumerate() {
        assert_eq!(
            post_internal(&s, "/internal/drain", secret).await.0,
            401,
            "drain case {case}"
        );
        assert_eq!(
            post_internal(&s, "/internal/undrain", secret).await.0,
            401,
            "undrain case {case}"
        );
    }
    // Still not draining.
    let _a = join(s.ws(), ALICE).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn drain_disabled_without_node_id() {
    let s = server().await;
    assert_eq!(
        post_internal(&s, "/internal/drain", Some(NODE_SECRET))
            .await
            .0,
        404
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn report_counts_sessions_per_show() {
    let (s, mut rx) = agent_server().await;
    let _a = join(s.ws(), ALICE).await;
    let _b = join(s.ws(), BOB).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(11);
    loop {
        let (id, auth, body) = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("a report with both sessions within 11 s")
            .unwrap();
        assert_eq!(id, "n_test1");
        assert_eq!(auth, format!("Bearer {NODE_SECRET}"));
        assert!(body["overruns_per_min"].is_number(), "{body}");
        assert!(body["cpu"].is_number(), "{body}");
        if body["sessions"] == serde_json::json!({ SHOW: 2 }) {
            break;
        }
    }
}

async fn get_stats(s: &Server, secret: Option<&str>) -> (u16, serde_json::Value) {
    let mut req = reqwest::Client::new().get(format!("http://{}/internal/stats", s.ws()));
    if let Some(secret) = secret {
        req = req.header("authorization", format!("Bearer {secret}"));
    }
    let res = req.send().await.unwrap();
    let status = res.status().as_u16();
    let body = res.text().await.unwrap();
    (
        status,
        serde_json::from_str(&body).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn stats_need_the_node_secret_and_count_ticks() {
    // Served with a node secret even without a node id (the local load-test node).
    let s = server().await;
    // Cases are labelled by index, never by the secret value.
    for (case, secret) in [None, Some("wrong"), Some("")].into_iter().enumerate() {
        assert_eq!(get_stats(&s, secret).await.0, 401, "stats case {case}");
    }
    let _a = join(s.ws(), ALICE).await;
    let (status, first) = get_stats(&s, Some(NODE_SECRET)).await;
    assert_eq!(status, 200);
    assert_eq!(first["sessions"], 1, "{first}");
    assert_eq!(first["shows"], serde_json::json!({ SHOW: 1 }), "{first}");
    assert!(first["overruns"].is_u64(), "{first}");
    assert!(
        ["realtime", "default"].contains(&first["rt"].as_str().unwrap()),
        "{first}"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (_, later) = get_stats(&s, Some(NODE_SECRET)).await;
    assert!(
        later["ticks"].as_u64().unwrap() >= first["ticks"].as_u64().unwrap() + 10,
        "{first} -> {later}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn healthz_ok() {
    let s = server().await;
    let res = reqwest::get(format!("http://{}/healthz", s.ws()))
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(res.text().await.unwrap(), "ok");
}

// --- protocol v2: feeds, IFB, pro keys (phase 1 Task 3) ---

fn is_error(m: &ServerMsg, code: ErrorCode) -> bool {
    error_code(m) == Some(code)
}

/// The next `Error` within 2 s (other messages skipped).
async fn next_error(ws: &mut Ws) -> ErrorCode {
    let m = ws
        .until(Duration::from_secs(2), |m| {
            matches!(m, ServerMsg::Error { .. })
        })
        .await;
    error_code(&m).unwrap()
}

/// Whether any message within `t` matches `pred`.
async fn sees(ws: &mut Ws, t: Duration, pred: impl Fn(&ServerMsg) -> bool) -> bool {
    drain_for(ws, t).await.iter().any(pred)
}

fn feed_live(m: &ServerMsg, want: &[u16]) -> bool {
    matches!(m, ServerMsg::FeedState { live } if live.as_slice() == want)
}

#[tokio::test(flavor = "multi_thread")]
async fn hello_v1_gets_bad_version() {
    let s = pro_server().await;
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&ClientMsg::Hello {
        v: 1,
        token: token(ALICE),
        sdp_offer: offer_sdp(),
    })
    .await;
    expect_error_then_close(&mut ws, ErrorCode::BadVersion).await;
}

/// The audio m-sections of an SDP, in order.
fn audio_sections(sdp: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for line in sdp.split("\r\n") {
        if line.starts_with("m=") {
            v.push(String::new());
        }
        if let Some(cur) = v.last_mut() {
            cur.push_str(line);
            cur.push('\n');
        }
    }
    v.retain(|s| s.starts_with("m=audio"));
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_with_two_audio_mlines_accepted() {
    let s = pro_server().await;
    // As the web panel offers it (feed sendonly) and as a careless client might (feed sendrecv):
    // either way the feed m-line is answered recvonly, and media connects.
    for dir in [Direction::SendOnly, Direction::SendRecv] {
        let o = offerer_with(&[dir]);
        let sdp = o.sdp.clone();
        let mut p = join_with(s.ws(), PUB, sdp).await;
        let sections = audio_sections(&p.sdp_answer);
        assert_eq!(sections.len(), 2, "{}", p.sdp_answer);
        assert!(sections[0].contains("a=sendrecv"), "{}", sections[0]);
        assert!(sections[1].contains("a=recvonly"), "{}", sections[1]);
        assert!(sections[1].contains("a=ptime:10"), "{}", sections[1]);
        let peer = MediaPeer::start(o, &p.sdp_answer);
        assert!(peer.wait_connected(Duration::from_secs(5)));
        assert!(p.show.feeds.iter().any(|f| f.id == 1 && f.publish));
        p.ws.send(&ClientMsg::FeedPublish { feed: 1, on: true })
            .await;
        p.ws.until(RECV_TIMEOUT, |m| feed_live(m, &[1])).await;
        p.ws.close().await;
        drop(peer);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_with_three_audio_mlines_refused() {
    let s = pro_server().await;
    let o = offerer_with(&[Direction::SendOnly, Direction::SendOnly]);
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&hello(token(PUB), o.sdp.clone())).await;
    expect_error_then_close(&mut ws, ErrorCode::Internal).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_with_receive_only_feed_mline_refused() {
    let s = pro_server().await;
    let o = offerer_with(&[Direction::RecvOnly]);
    let mut ws = Ws::connect(s.ws()).await;
    ws.send(&hello(token(PUB), o.sdp.clone())).await;
    expect_error_then_close(&mut ws, ErrorCode::Internal).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_publish_by_non_publisher_not_permitted() {
    let s = pro_server().await;
    let mut b = join_with(s.ws(), BOB, offerer_with_feed().sdp).await;
    b.ws.send(&ClientMsg::FeedPublish { feed: 1, on: true })
        .await;
    assert_eq!(next_error(&mut b.ws).await, ErrorCode::NotPermitted);
    // A feed the show does not have.
    let mut p = join_with(s.ws(), PUB, offerer_with_feed().sdp).await;
    p.ws.send(&ClientMsg::FeedPublish { feed: 9, on: true })
        .await;
    assert_eq!(next_error(&mut p.ws).await, ErrorCode::NotPermitted);
    // The publisher without a feed m-line has nothing to publish.
    let mut p1 = join(s.ws(), PUB).await;
    p1.ws
        .send(&ClientMsg::FeedPublish { feed: 1, on: true })
        .await;
    assert_eq!(next_error(&mut p1.ws).await, ErrorCode::NotPermitted);
    // Refusals never cost the session.
    assert!(still_up(&mut b.ws).await);
    assert!(still_up(&mut p.ws).await);
    assert!(still_up(&mut p1.ws).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_publish_busy_while_another_session_holds_it() {
    let s = pro_server().await;
    let mut p1 = join_with(s.ws(), PUB, offerer_with_feed().sdp).await;
    let mut p2 = join_with(s.ws(), PUB, offerer_with_feed().sdp).await;
    p1.ws
        .send(&ClientMsg::FeedPublish { feed: 1, on: true })
        .await;
    p1.ws.until(RECV_TIMEOUT, |m| feed_live(m, &[1])).await;
    p2.ws
        .send(&ClientMsg::FeedPublish { feed: 1, on: true })
        .await;
    assert_eq!(next_error(&mut p2.ws).await, ErrorCode::Busy);
    assert!(still_up(&mut p2.ws).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_state_on_publish_and_stop() {
    let s = pro_server().await;
    let mut b = join(s.ws(), BOB).await;
    let mut c = join(s.ws(), CAROL).await;
    let mut t = join(s.ws(), TALENT).await;
    let mut p = join_with(s.ws(), PUB, offerer_with_feed().sdp).await;
    p.ws.send(&ClientMsg::FeedPublish { feed: 1, on: true })
        .await;
    for ws in [&mut b.ws, &mut t.ws, &mut p.ws] {
        ws.until(RECV_TIMEOUT, |m| feed_live(m, &[1])).await;
    }
    p.ws.send(&ClientMsg::FeedPublish { feed: 1, on: false })
        .await;
    for ws in [&mut b.ws, &mut t.ws, &mut p.ws] {
        ws.until(RECV_TIMEOUT, |m| feed_live(m, &[])).await;
    }
    // Carol has no access to feed 1: she is never told about it.
    assert!(
        !sees(&mut c.ws, Duration::from_millis(300), |m| matches!(
            m,
            ServerMsg::FeedState { .. }
        ))
        .await
    );
    // Leaving releases the feed (Review Focus 2: a closed tab).
    p.ws.send(&ClientMsg::FeedPublish { feed: 1, on: true })
        .await;
    b.ws.until(RECV_TIMEOUT, |m| feed_live(m, &[1])).await;
    drop(p);
    let t0 = Instant::now();
    b.ws.until(Duration::from_secs(1), |m| feed_live(m, &[]))
        .await;
    assert!(t0.elapsed() < Duration::from_millis(500));
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_listen_takes_assign_values_and_checks_permission() {
    let s = pro_server().await;
    let mut b = join(s.ws(), BOB).await;
    // Level and pan left out: the assign's values. Accepted, no error.
    b.ws.send_raw(r#"{"type":"feed_listen","feed":1,"on":true}"#)
        .await;
    b.ws.send(&ClientMsg::FeedListen {
        feed: 1,
        on: true,
        level_db: Some(-6.0),
        pan: Some(0.5),
    })
    .await;
    b.ws.send(&ClientMsg::FeedListen {
        feed: 1,
        on: false,
        level_db: None,
        pan: None,
    })
    .await;
    assert!(
        !sees(&mut b.ws, Duration::from_millis(300), |m| matches!(
            m,
            ServerMsg::Error { .. }
        ))
        .await
    );
    // Carol has no feed assign.
    let mut c = join(s.ws(), CAROL).await;
    c.ws.send(&ClientMsg::FeedListen {
        feed: 1,
        on: true,
        level_db: None,
        pan: None,
    })
    .await;
    assert_eq!(next_error(&mut c.ws).await, ErrorCode::NotPermitted);
    // A level that is not a finite number is refused at the wire.
    b.ws.send_raw(r#"{"type":"feed_listen","feed":1,"on":true,"level_db":1e40}"#)
        .await;
    assert_eq!(next_error(&mut b.ws).await, ErrorCode::NotPermitted);
    assert!(still_up(&mut b.ws).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_stall_3s_turns_feed_off_session_stays() {
    let s = pro_server().await;
    let o = offerer_with_feed();
    let sdp = o.sdp.clone();
    let mut p = join_with(s.ws(), PUB, sdp).await;
    let peer = MediaPeer::start(o, &p.sdp_answer);
    assert!(peer.wait_connected(Duration::from_secs(5)));
    let mut b = join(s.ws(), BOB).await;
    p.ws.send(&ClientMsg::FeedPublish { feed: 1, on: true })
        .await;
    b.ws.until(RECV_TIMEOUT, |m| feed_live(m, &[1])).await;
    // A second of program audio, then the uplink stalls (the voice m-line stays up).
    for f in opus_frames(100) {
        peer.send_feed_rtp(f);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let stalled = Instant::now();
    b.ws.until(Duration::from_secs(5), |m| feed_live(m, &[]))
        .await;
    let took = stalled.elapsed();
    assert!(
        took >= Duration::from_millis(2_500) && took <= Duration::from_millis(3_600),
        "feed turned off after {took:?}"
    );
    // The feed audio reached the node, and the publisher's session stays.
    assert!(s.started.stats.audio_packets.load(Ordering::Relaxed) >= 90);
    assert!(still_up(&mut p.ws).await);
    assert!(!p.ws.closed_within(Duration::from_millis(300)).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn call_signal_reaches_listen_permitted_only() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    let mut c = join(s.ws(), CAROL).await;
    let mut t = join(s.ws(), TALENT).await;
    let mut p = join(s.ws(), PUB).await;
    let alice = a.session;
    a.ws.send(&ClientMsg::CallSignal { channel: 1 }).await;
    for ws in [&mut b.ws, &mut t.ws, &mut p.ws] {
        let m = ws
            .until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::CallSignal { .. }))
            .await;
        assert_eq!(
            m,
            ServerMsg::CallSignal {
                channel: 1,
                from: alice
            }
        );
    }
    let is_signal = |m: &ServerMsg| matches!(m, ServerMsg::CallSignal { .. });
    assert!(!sees(&mut c.ws, Duration::from_millis(300), is_signal).await);
    assert!(!sees(&mut a.ws, Duration::from_millis(100), is_signal).await);
    // Only a member that may talk on the channel signals it.
    c.ws.send(&ClientMsg::CallSignal { channel: 3 }).await;
    assert_eq!(next_error(&mut c.ws).await, ErrorCode::NotPermitted);
}

#[tokio::test(flavor = "multi_thread")]
async fn call_signal_rate_limited_3s() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut a2 = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    a.ws.send(&ClientMsg::CallSignal { channel: 1 }).await;
    b.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::CallSignal { .. }))
        .await;
    let t0 = Instant::now();
    a.ws.send(&ClientMsg::CallSignal { channel: 2 }).await;
    assert_eq!(next_error(&mut a.ws).await, ErrorCode::RateLimited);
    // Per member: the same member on another device is limited too.
    a2.ws.send(&ClientMsg::CallSignal { channel: 1 }).await;
    assert_eq!(next_error(&mut a2.ws).await, ErrorCode::RateLimited);
    // Another member is not limited by Alice.
    b.ws.send(&ClientMsg::CallSignal { channel: 1 }).await;
    a.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::CallSignal { .. }))
        .await;
    assert!(
        !sees(&mut b.ws, Duration::from_millis(200), |m| is_error(
            m,
            ErrorCode::RateLimited
        ))
        .await
    );
    // Three seconds after the first, Alice may signal again.
    tokio::time::sleep_until((t0 + Duration::from_millis(3_100)).into()).await;
    a.ws.send(&ClientMsg::CallSignal { channel: 1 }).await;
    let m =
        b.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::CallSignal { .. }))
            .await;
    assert_eq!(
        m,
        ServerMsg::CallSignal {
            channel: 1,
            from: a.session
        }
    );
    assert!(still_up(&mut a.ws).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn mic_kill_broadcast_and_target_keys_released() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    let mut c = join(s.ws(), CAROL).await;
    let bob = b.session;
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    a.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![bob]))
        .await;
    // A non-controller may not kill.
    c.ws.send(&ClientMsg::MicKill { session: a.session }).await;
    assert_eq!(next_error(&mut c.ws).await, ErrorCode::NotPermitted);

    a.ws.send(&ClientMsg::MicKill { session: bob }).await;
    let killed = ServerMsg::MicKilled {
        session: bob,
        by: a.session,
    };
    for ws in [&mut a.ws, &mut b.ws, &mut c.ws] {
        let m = ws
            .until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::MicKilled { .. }))
            .await;
        assert_eq!(m, killed);
    }
    a.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![]))
        .await;
    // A press already in flight when the kill landed does not undo it.
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Down,
    })
    .await;
    assert!(
        !sees(&mut a.ws, Duration::from_millis(300), |m| talking_on(m, 1)
            .is_some_and(|t| !t.is_empty()))
        .await
    );
    // Past 500 ms a new press clears the kill.
    tokio::time::sleep(Duration::from_millis(300)).await;
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Down,
    })
    .await;
    a.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![bob]))
        .await;
    assert!(still_up(&mut b.ws).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_session_not_in_talking() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    let bob = b.session;
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    a.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![bob]))
        .await;
    a.ws.send(&ClientMsg::MicKill { session: bob }).await;
    a.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![]))
        .await;
    // Up and Unlatch never clear a kill: the killed session stays out of Talking.
    tokio::time::sleep(Duration::from_millis(600)).await;
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Unlatch,
    })
    .await;
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Up,
    })
    .await;
    assert!(
        !sees(&mut a.ws, Duration::from_millis(700), |m| talking_on(m, 1)
            .is_some_and(|t| t.contains(&bob)))
        .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_session_is_not_transmitting_so_liveness_never_removes_it() {
    let s = pro_server().await;
    let o = offerer();
    let sdp = o.sdp.clone();
    let mut b = join_with(s.ws(), BOB, sdp).await;
    let peer = MediaPeer::start(o, &b.sdp_answer);
    assert!(peer.wait_connected(Duration::from_secs(5)));
    let mut a = join(s.ws(), ALICE).await;
    let bob = b.session;
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    a.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![bob]))
        .await;
    a.ws.send(&ClientMsg::MicKill { session: bob }).await;
    b.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::MicKilled { .. }))
        .await;
    // No RTP from Bob for 5 s: killed is not keyed, so the keyed-silence rule never fires.
    assert!(!b.ws.closed_within(Duration::from_secs(5)).await);
    assert!(still_up(&mut b.ws).await);
    assert!(still_up(&mut a.ws).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn all_talk_keys_every_talk_channel_with_permission() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    let alice = a.session;
    b.ws.send(&ClientMsg::AllTalk {
        action: KeyAction::Down,
    })
    .await;
    assert_eq!(next_error(&mut b.ws).await, ErrorCode::NotPermitted);
    a.ws.send(&ClientMsg::AllTalk {
        action: KeyAction::Down,
    })
    .await;
    b.ws.until(RECV_TIMEOUT, |m| {
        talking_on(m, 1) == Some(vec![alice]) && talking_on(m, 2) == Some(vec![alice])
    })
    .await;
    a.ws.send(&ClientMsg::AllTalk {
        action: KeyAction::Up,
    })
    .await;
    b.ws.until(RECV_TIMEOUT, |m| {
        talking_on(m, 1) == Some(vec![]) && talking_on(m, 2) == Some(vec![])
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ifb_key_permission_and_talking_filtered_to_parties() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    let mut t = join(s.ws(), TALENT).await;
    let alice = a.session;
    b.ws.send(&ClientMsg::IfbKey {
        ifb: 1,
        action: KeyAction::Down,
    })
    .await;
    assert_eq!(next_error(&mut b.ws).await, ErrorCode::NotPermitted);
    a.ws.send(&ClientMsg::IfbKey {
        ifb: 1,
        action: KeyAction::Down,
    })
    .await;
    // The keyer and the talent see it; Bob is not party to IFB 1.
    for ws in [&mut a.ws, &mut t.ws] {
        ws.until(RECV_TIMEOUT, |m| ifb_talking(m, 1) == Some(vec![alice]))
            .await;
    }
    assert!(
        !sees(&mut b.ws, Duration::from_millis(300), |m| matches!(
            m,
            ServerMsg::Talking { ifbs, .. } if !ifbs.is_empty()
        ))
        .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ws_close_releases_ifb_key_and_duck() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut t = join(s.ws(), TALENT).await;
    let alice = a.session;
    a.ws.send(&ClientMsg::IfbKey {
        ifb: 1,
        action: KeyAction::Latch,
    })
    .await;
    t.ws.until(RECV_TIMEOUT, |m| ifb_talking(m, 1) == Some(vec![alice]))
        .await;
    drop(a);
    let t0 = Instant::now();
    t.ws.until(
        Duration::from_millis(500),
        |m| matches!(m, ServerMsg::Talking { ifbs, .. } if ifbs.is_empty()),
    )
    .await;
    assert!(t0.elapsed() <= Duration::from_millis(500));
}

#[tokio::test(flavor = "multi_thread")]
async fn reply_target_sent_on_change() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    let alice = a.session;
    a.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    let m =
        b.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::ReplyTarget { .. }))
            .await;
    assert_eq!(
        m,
        ServerMsg::ReplyTarget {
            target: Some(Reply::Channel {
                channel: 1,
                from: alice
            })
        }
    );
    // Unchanged: not sent again.
    assert!(
        !sees(&mut b.ws, Duration::from_millis(400), |m| matches!(
            m,
            ServerMsg::ReplyTarget { .. }
        ))
        .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reply_target_naming_departed_session_never_fails() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    let alice = a.session;
    a.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    b.ws.until(RECV_TIMEOUT, |m| {
        matches!(
            m,
            ServerMsg::ReplyTarget { target: Some(Reply::Channel { from, .. }) } if *from == alice
        )
    })
    .await;
    a.ws.close().await;
    // The talker leaves the roster. The reply target still names it (the panel shows no name
    // for a session not in the roster) and answering on its channel works: nothing fails.
    b.ws.until(RECV_TIMEOUT, |m| {
        matches!(m, ServerMsg::Roster { sessions } if sessions.iter().all(|r| r.session != alice))
    })
    .await;
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Down,
    })
    .await;
    let bob = b.session;
    let mut t = join(s.ws(), TALENT).await;
    t.ws.until(RECV_TIMEOUT, |m| talking_on(m, 1) == Some(vec![bob]))
        .await;
    assert!(still_up(&mut b.ws).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_member_feed_keeps_publishing() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    let mut p = join_with(s.ws(), PUB, offerer_with_feed().sdp).await;
    p.ws.send(&ClientMsg::FeedPublish { feed: 1, on: true })
        .await;
    b.ws.until(RECV_TIMEOUT, |m| feed_live(m, &[1])).await;
    a.ws.send(&ClientMsg::MicKill { session: p.session }).await;
    p.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::MicKilled { .. }))
        .await;
    // R29: the kill mutes the mic, never the feed.
    assert!(
        !sees(&mut b.ws, Duration::from_secs(1), |m| matches!(
            m,
            ServerMsg::FeedState { .. }
        ))
        .await
    );
    assert!(still_up(&mut p.ws).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn press_inside_kill_guard_gets_mic_killed_again() {
    let s = pro_server().await;
    let mut a = join(s.ws(), ALICE).await;
    let mut b = join(s.ws(), BOB).await;
    let (alice, bob) = (a.session, b.session);
    a.ws.send(&ClientMsg::MicKill { session: bob }).await;
    a.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::MicKilled { .. }))
        .await;
    let killed = ServerMsg::MicKilled {
        session: bob,
        by: alice,
    };
    assert_eq!(
        b.ws.until(RECV_TIMEOUT, |m| matches!(m, ServerMsg::MicKilled { .. }))
            .await,
        killed
    );
    // A press inside the 500 ms guard is dropped, never silently: the panel is told again.
    b.ws.send(&ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    assert_eq!(
        b.ws.until(Duration::from_millis(400), |m| matches!(
            m,
            ServerMsg::MicKilled { .. }
        ))
        .await,
        killed
    );
    // Only the pressing session is told again, and the press stays dropped.
    assert!(
        !sees(&mut a.ws, Duration::from_millis(300), |m| {
            matches!(m, ServerMsg::MicKilled { .. })
                || talking_on(m, 1).is_some_and(|t| t.contains(&bob))
        })
        .await
    );
    assert!(still_up(&mut b.ws).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_rtp_from_a_session_not_publishing_is_never_buffered() {
    let s = pro_server().await;
    let mut b = join(s.ws(), BOB).await;
    let mut peers = Vec::new();
    // Bob may not publish; Pub may but does not. Both have a feed m-line and send on it.
    for who in [BOB, PUB] {
        let o = offerer_with_feed();
        let sdp = o.sdp.clone();
        let j = join_with(s.ws(), who, sdp).await;
        let peer = MediaPeer::start(o, &j.sdp_answer);
        assert!(peer.wait_connected(Duration::from_secs(5)));
        peers.push((j, peer));
    }
    let stats = s.started.stats.clone();
    for f in opus_frames(50) {
        for (_, peer) in &peers {
            peer.send_feed_rtp(f.clone());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        stats.audio_packets.load(Ordering::Relaxed),
        0,
        "no feed packet reached a jitter buffer"
    );
    assert_eq!(stats.decoded.load(Ordering::Relaxed), 0);
    assert!(
        !sees(&mut b.ws, Duration::from_millis(300), |m| matches!(
            m,
            ServerMsg::FeedState { .. }
        ))
        .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn voice_rtp_never_keeps_a_feed_alive() {
    let s = pro_server().await;
    let o = offerer_with_feed();
    let sdp = o.sdp.clone();
    let mut p = join_with(s.ws(), PUB, sdp).await;
    let peer = MediaPeer::start(o, &p.sdp_answer);
    assert!(peer.wait_connected(Duration::from_secs(5)));
    let mut b = join(s.ws(), BOB).await;
    p.ws.send(&ClientMsg::FeedPublish { feed: 1, on: true })
        .await;
    b.ws.until(RECV_TIMEOUT, |m| feed_live(m, &[1])).await;
    let published = Instant::now();
    // Voice packets the whole time, never a feed packet: the feed stalls at 3 s all the same.
    let sender = tokio::spawn(async move {
        for f in opus_frames(450) {
            peer.send_rtp(f);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        peer
    });
    b.ws.until(Duration::from_secs(5), |m| feed_live(m, &[]))
        .await;
    let took = published.elapsed();
    assert!(
        took >= Duration::from_millis(2_500) && took <= Duration::from_millis(3_600),
        "feed turned off after {took:?}"
    );
    assert!(s.started.stats.audio_packets.load(Ordering::Relaxed) >= 200);
    assert!(still_up(&mut p.ws).await);
    drop(sender.await.unwrap());
}
