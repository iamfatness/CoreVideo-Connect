//! The panel model against the web reducer: every step of `tests/fixtures/panel-parity.json`
//! (written by `web/src/state/parity.test.ts`), every test of `web/src/state/panel.test.ts` under
//! the same name, the native-only `RouteLost`, the snapshot, and an event storm that must never
//! panic.

use std::collections::BTreeMap;
use std::path::PathBuf;

use connect_core::panel::{
    Call, CallDir, CallPhase, FeedListen, KeyState, LinkState, Listen, Mic, PanelEvent, PanelInput,
    PanelState, RING_TIMEOUT_MS, SIGNAL_FLASH_MS, TAP_LATCH_MS, Talk, Tally, active_call,
    call_signal_flashing, call_signal_from, can_talk, ifb_to_me, outbound, reduce, ringing_from,
    snapshot, strip_channel, tx_enabled,
};
use connect_core::session::Welcome;
use connect_proto::{
    CallState, Channel, ChannelView, ClientMsg, ErrorCode, FeedView, IfbView, KeyAction, Reply,
    RosterEntry, ServerMsg, ShowView, TallyState,
};
use serde_json::Value;

// --- Fixtures, as in panel.test.ts -------------------------------------------------------------

fn ch(id: u16, talk: bool, listen: bool, level_db: f32) -> ChannelView {
    ChannelView {
        channel: Channel {
            id,
            name: format!("Ch {id}"),
            color: "#3366cc".into(),
        },
        talk,
        listen,
        level_db,
        pan: 0.0,
    }
}

fn view(channels: Vec<ChannelView>) -> ShowView {
    ShowView {
        name: "Harbour Lights Live".into(),
        channels,
        feeds: vec![],
        ifbs: vec![],
        role: None,
        controller: false,
        all_talk: false,
        tally: false,
    }
}

fn show() -> Vec<ChannelView> {
    vec![
        ch(1, true, true, 0.0),
        ch(2, true, true, -6.0),
        ch(3, false, true, 0.0),
        ch(12, true, false, 0.0),
    ]
}

fn welcome(show: ShowView) -> Welcome {
    Welcome {
        session: 7,
        member: "mb_aaaaaaaaaaaaaaaa".into(),
        show,
    }
}

fn live_mic(mic: Mic) -> PanelState {
    PanelState::initial(&welcome(view(show())), mic)
}

fn live() -> PanelState {
    live_mic(Mic::Ok)
}

fn feed(id: u16, listen: bool, publish: bool, level_db: f32, pan: f32) -> FeedView {
    FeedView {
        id,
        name: format!("Feed {id}"),
        color: "#5bbd6a".into(),
        listen,
        level_db,
        pan,
        publish,
    }
}

fn ifb(id: u16, talent: &str) -> IfbView {
    IfbView {
        id,
        name: format!("IFB {id}"),
        talent: talent.into(),
    }
}

fn pro_view() -> ShowView {
    ShowView {
        feeds: vec![
            feed(1, true, false, -6.0, 0.0),
            feed(2, true, true, 0.0, 0.0),
            feed(3, false, true, 0.0, 0.0),
        ],
        ifbs: vec![ifb(1, "Eva Lind"), ifb(2, "Joe Park")],
        controller: true,
        all_talk: true,
        tally: true,
        role: Some("Producer".into()),
        ..view(show())
    }
}

fn pro_mic(mic: Mic) -> PanelState {
    PanelState::initial(&welcome(pro_view()), mic)
}

fn pro() -> PanelState {
    pro_mic(Mic::Ok)
}

struct Run {
    s: PanelState,
    sent: Vec<ClientMsg>,
}

fn run(mut s: PanelState, events: &[PanelEvent]) -> Run {
    let mut sent = Vec::new();
    for e in events {
        let next = reduce(&s, e);
        sent.extend(outbound(&s, &next));
        s = next;
    }
    Run { s, sent }
}

fn srv(msg: ServerMsg, at: f64) -> PanelEvent {
    PanelEvent::Server { msg, at }
}

fn press(channel: u16, at: f64) -> PanelEvent {
    PanelEvent::Press { channel, at }
}

fn release(channel: u16, at: f64) -> PanelEvent {
    PanelEvent::Release { channel, at }
}

fn latch(channel: u16) -> PanelEvent {
    PanelEvent::Latch { channel }
}

fn key(channel: u16, action: KeyAction) -> ClientMsg {
    ClientMsg::Key { channel, action }
}

fn roster_kim() -> ServerMsg {
    ServerMsg::Roster {
        sessions: vec![RosterEntry {
            session: 9,
            member: "mb_x".into(),
            name: "Kim Hale".into(),
        }],
    }
}

fn incoming(call: u32, from: u32) -> ServerMsg {
    ServerMsg::CallIncoming { call, from }
}

fn update(call: u32, state: CallState) -> ServerMsg {
    ServerMsg::CallUpdate { call, state }
}

fn reply_target(target: Option<Reply>) -> ServerMsg {
    ServerMsg::ReplyTarget { target }
}

fn error(code: ErrorCode, message: &str) -> ServerMsg {
    ServerMsg::Error {
        code,
        message: message.into(),
    }
}

fn feed_listen(feed: u16, on: bool, level_db: Option<f32>, pan: Option<f32>) -> ClientMsg {
    ClientMsg::FeedListen {
        feed,
        on,
        level_db,
        pan,
    }
}

fn answered_active(s: PanelState, call: u32, from: u32) -> PanelState {
    run(
        s,
        &[
            srv(incoming(call, from), 0.0),
            PanelEvent::CallAnswer { call },
            srv(update(call, CallState::Active), 0.0),
        ],
    )
    .s
}

// --- Parity with the web reducer -----------------------------------------------------------------

fn fixture() -> Value {
    let p =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/panel-parity.json");
    let text = std::fs::read_to_string(&p).expect("read panel-parity.json");
    serde_json::from_str(&text).expect("parse panel-parity.json")
}

/// A Rust value as JSON text parsed back (so an `f32` compares as its shortest decimal, as sent).
fn json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::from_str(&serde_json::to_string(v).expect("serialize")).expect("reparse")
}

/// JSON equality with numbers compared by value (`-6` == `-6.0`); `path` names the first difference.
fn same(a: &Value, b: &Value, path: &str) -> Result<(), String> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if x.as_f64() == y.as_f64() {
                Ok(())
            } else {
                Err(format!("{path}: {x} != {y}"))
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Err(format!("{path}: length {} != {}", x.len(), y.len()));
            }
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                same(p, q, &format!("{path}[{i}]"))?;
            }
            Ok(())
        }
        (Value::Object(x), Value::Object(y)) => {
            let kx: Vec<_> = x.keys().collect();
            let ky: Vec<_> = y.keys().collect();
            if kx != ky {
                return Err(format!("{path}: keys {kx:?} != {ky:?}"));
            }
            for (k, p) in x {
                same(p, &y[k], &format!("{path}.{k}"))?;
            }
            Ok(())
        }
        _ if a == b => Ok(()),
        _ => Err(format!("{path}: {a} != {b}")),
    }
}

#[test]
fn parity_fixture_matches() {
    let fx = fixture();
    let scripts = fx["scripts"].as_array().expect("scripts");
    assert_eq!(scripts.len(), 12, "twelve scripts");
    let mut steps = 0;
    for sc in scripts {
        let name = sc["name"].as_str().expect("name");
        let w = &sc["welcome"];
        let welcome = Welcome {
            session: serde_json::from_value(w["session"].clone()).expect("session"),
            member: serde_json::from_value(w["member"].clone()).expect("member"),
            show: serde_json::from_value(w["show"].clone()).expect("show"),
        };
        let mic: Mic = serde_json::from_value(sc["mic"].clone()).expect("mic");
        let mut s = PanelState::initial(&welcome, mic);
        let initial = &sc["initial"];
        if let Err(d) = same(&json(&s), &initial["state"], "state") {
            panic!("{name} initial: {d}");
        }
        assert_eq!(
            Value::Bool(tx_enabled(&s)),
            initial["tx"],
            "{name} initial tx"
        );
        for (i, step) in sc["steps"].as_array().expect("steps").iter().enumerate() {
            let e: PanelEvent = serde_json::from_value(step["event"].clone())
                .unwrap_or_else(|err| panic!("{name} step {i}: event {}: {err}", step["event"]));
            let next = reduce(&s, &e);
            let out = outbound(&s, &next);
            if let Err(d) = same(&json(&out), &step["outbound"], "outbound") {
                panic!("{name} step {i} ({}): {d}", step["event"]);
            }
            assert_eq!(
                Value::Bool(tx_enabled(&next)),
                step["tx"],
                "{name} step {i} ({}): tx",
                step["event"]
            );
            if let Err(d) = same(&json(&next), &step["state"], "state") {
                panic!("{name} step {i} ({}): {d}", step["event"]);
            }
            // The state reads back from its own JSON (what the fixture holds).
            let back: PanelState = serde_json::from_value(step["state"].clone())
                .unwrap_or_else(|err| panic!("{name} step {i}: state does not parse: {err}"));
            assert_eq!(
                json(&back),
                json(&next),
                "{name} step {i}: state round trip"
            );
            s = next;
            steps += 1;
        }
    }
    assert!(steps > 150, "{steps} steps");
}

// --- panel.test.ts: panelReducer -----------------------------------------------------------------

#[test]
fn reducer_track_enabled_only_while_keyed() {
    let mut s = live();
    assert!(!tx_enabled(&s));
    s = run(s, &[press(1, 0.0)]).s;
    assert!(tx_enabled(&s));
    s = run(s, &[release(1, 1000.0)]).s;
    assert!(!tx_enabled(&s));
    // A listen-only channel never keys.
    s = run(s, &[press(3, 2000.0)]).s;
    assert!(!tx_enabled(&s));
    // Two keys: the track stays on until the last one goes up.
    s = run(s, &[press(1, 3000.0), press(2, 3000.0), release(1, 4000.0)]).s;
    assert!(tx_enabled(&s));
    s = run(s, &[release(2, 4000.0)]).s;
    assert!(!tx_enabled(&s));
}

#[test]
fn reducer_momentary_press_sends_down_then_up() {
    let r = run(live(), &[press(1, 0.0), release(1, 500.0)]);
    assert_eq!(r.sent, vec![key(1, KeyAction::Down), key(1, KeyAction::Up)]);
}

#[test]
fn reducer_latch_survives_key_up() {
    // A latch; releasing the key leaves it latched.
    let mut r = run(live(), &[latch(1), release(1, 50.0)]);
    assert_eq!(r.s.talk.get(&1), Some(&Talk::Latched));
    assert!(tx_enabled(&r.s));
    assert_eq!(r.sent, vec![key(1, KeyAction::Latch)]);
    // A tap shorter than 260 ms latches too: latch is sent before up, so the key is never off between.
    r = run(
        live(),
        &[press(2, 1000.0), release(2, 1000.0 + TAP_LATCH_MS - 1.0)],
    );
    assert_eq!(r.s.talk.get(&2), Some(&Talk::Latched));
    assert!(tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![
            key(2, KeyAction::Down),
            key(2, KeyAction::Latch),
            key(2, KeyAction::Up)
        ]
    );
    // Losing focus releases momentary keys only.
    r = run(r.s, &[press(1, 5000.0), PanelEvent::ReleaseMomentary]);
    assert_eq!(r.s.talk.get(&2), Some(&Talk::Latched));
    assert_eq!(r.s.talk.get(&1), None);
    // Pressing a latched key unlatches it and its release does not latch it again.
    r = run(r.s, &[press(2, 6000.0), release(2, 6010.0)]);
    assert_eq!(r.s.talk.get(&2), None);
    assert!(!tx_enabled(&r.s));
    assert_eq!(r.sent.last(), Some(&key(2, KeyAction::Unlatch)));
    // A latch on a latched key unlatches.
    r = run(live(), &[latch(1), latch(1)]);
    assert_eq!(r.s.talk.get(&1), None);
}

#[test]
fn reducer_no_mic_disables_talk_keys_and_sets_listen_only() {
    let s = live_mic(Mic::Missing);
    assert_eq!(s.mic, Mic::Missing);
    assert!(!can_talk(&s, 1));
    let r = run(s.clone(), &[press(1, 0.0), latch(2)]);
    assert!(r.s.talk.is_empty());
    assert!(r.sent.is_empty());
    assert!(!tx_enabled(&r.s));
    // Listening still works.
    assert_eq!(
        run(
            s,
            &[PanelEvent::Listen {
                channel: 1,
                on: false
            }]
        )
        .sent,
        vec![ClientMsg::Listen {
            channel: 1,
            on: false,
            level_db: 0.0
        }]
    );
    // Losing the mic mid-show releases every key.
    let s = run(live(), &[latch(1), press(2, 0.0)]).s;
    let lost = run(s, &[PanelEvent::Mic { ok: false }]);
    assert_eq!(lost.s.mic, Mic::Missing);
    assert!(lost.s.talk.is_empty());
    assert!(lost.sent.contains(&key(1, KeyAction::Unlatch)));
    assert!(lost.sent.contains(&key(2, KeyAction::Up)));
    assert_eq!(run(lost.s, &[PanelEvent::Mic { ok: true }]).s.mic, Mic::Ok);
}

#[test]
fn reducer_config_message_removes_lost_channel_and_its_key() {
    let mut s = run(live(), &[latch(1), latch(2)]).s;
    s = run(
        s,
        &[srv(
            ServerMsg::Talking {
                channels: vec![(1, vec![9]), (2, vec![7, 9])],
                ifbs: vec![],
            },
            0.0,
        )],
    )
    .s;
    // Channel 1 gone; channel 2 now listen-only.
    let r = run(
        s,
        &[srv(
            ServerMsg::Config {
                show: view(vec![ch(2, false, true, -6.0), ch(3, false, true, 0.0)]),
            },
            0.0,
        )],
    );
    assert_eq!(
        r.s.channels
            .iter()
            .map(|c| c.channel.id)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert!(r.s.talk.is_empty());
    assert_eq!(r.s.talking.get(&1), None);
    assert_eq!(r.s.listen.get(&1), None);
    assert!(!tx_enabled(&r.s));
    // The server already dropped those keys; nothing is sent for channels the member lost.
    assert!(r.sent.is_empty());
    // Strips follow show order.
    assert_eq!(strip_channel(&r.s, 1), Some(2));
    assert_eq!(strip_channel(&r.s, 2), Some(3));
    assert_eq!(strip_channel(&r.s, 3), None);
    assert_eq!(strip_channel(&r.s, 0), None);
}

#[test]
fn reducer_connection_lost_releases_all_keys() {
    let mut s = run(live(), &[latch(1), press(2, 0.0)]).s;
    s = answered_active(s, 4, 9);
    s = run(s, &[PanelEvent::CallPress { call: 4, at: 0.0 }]).s;
    assert!(tx_enabled(&s));
    let r = run(s, &[PanelEvent::ConnectionLost]);
    assert_eq!(r.s.link, LinkState::Lost);
    assert!(r.s.talk.is_empty());
    assert!(r.s.calls.is_empty());
    assert!(r.s.talking.is_empty());
    assert!(!tx_enabled(&r.s));
    // Nothing is sent on a dead socket, and keys cannot be pressed while lost.
    assert!(r.sent.is_empty());
    assert!(run(r.s, &[press(1, 0.0)]).s.talk.is_empty());
}

#[test]
fn reducer_listen_level_is_finite_and_in_range() {
    let r = run(
        live(),
        &[
            PanelEvent::Level {
                channel: 2,
                level_db: 40.0,
            },
            PanelEvent::Level {
                channel: 2,
                level_db: f64::NAN,
            },
            PanelEvent::Level {
                channel: 2,
                level_db: -500.0,
            },
        ],
    );
    assert_eq!(
        r.sent,
        vec![
            ClientMsg::Listen {
                channel: 2,
                on: true,
                level_db: 6.0
            },
            ClientMsg::Listen {
                channel: 2,
                on: true,
                level_db: -60.0
            },
        ]
    );
    for m in &r.sent {
        if let ClientMsg::Listen { level_db, .. } = m {
            assert!(level_db.is_finite());
        }
    }
    // Moving the level of a channel that is not being listened to keeps it off.
    let off = run(
        live(),
        &[
            PanelEvent::Listen {
                channel: 1,
                on: false,
            },
            PanelEvent::Level {
                channel: 1,
                level_db: -10.0,
            },
        ],
    );
    assert_eq!(
        off.s.listen.get(&1),
        Some(&Listen {
            on: false,
            level_db: -10.0
        })
    );
    assert_eq!(
        off.sent.last(),
        Some(&ClientMsg::Listen {
            channel: 1,
            on: false,
            level_db: -10.0
        })
    );
    // A channel without listen permission sends nothing.
    assert!(
        run(
            live(),
            &[PanelEvent::Listen {
                channel: 12,
                on: true
            }]
        )
        .sent
        .is_empty()
    );
}

#[test]
fn reducer_calls_ring_answer_key_and_end() {
    let mut r = run(
        live(),
        &[
            PanelEvent::CallStart { to: 9 },
            srv(update(3, CallState::Ringing), 100.0),
        ],
    );
    assert_eq!(r.sent, vec![ClientMsg::CallStart { to: 9 }]);
    assert_eq!(
        r.s.calls,
        vec![Call {
            call: 3,
            peer: 9,
            dir: CallDir::Out,
            state: CallPhase::Ringing,
            since: 100.0,
            key: None,
            answering: false,
        }]
    );
    r = run(
        r.s,
        &[
            srv(update(3, CallState::Active), 200.0),
            PanelEvent::CallPress { call: 3, at: 300.0 },
            PanelEvent::CallRelease {
                call: 3,
                at: 1000.0,
            },
        ],
    );
    assert_eq!(
        r.sent,
        vec![
            ClientMsg::CallKey {
                call: 3,
                down: true
            },
            ClientMsg::CallKey {
                call: 3,
                down: false
            },
        ]
    );
    assert!(!tx_enabled(&r.s));
    r = run(
        r.s,
        &[srv(
            update(
                3,
                CallState::Ended {
                    reason: "hung up".into(),
                },
            ),
            0.0,
        )],
    );
    assert!(r.s.calls.is_empty());
    // Incoming: ringing until answered; decline ends it.
    r = run(
        live(),
        &[srv(incoming(8, 11), 5.0), PanelEvent::CallEnd { call: 8 }],
    );
    assert_eq!(r.sent, vec![ClientMsg::CallEnd { call: 8 }]);
    assert!(r.s.calls.is_empty());
}

// --- panel.test.ts: comms fixes ------------------------------------------------------------------

#[test]
fn reducer_release_all_drops_every_talk_and_call_key() {
    let mut s = run(live(), &[latch(1), latch(2), press(12, 0.0)]).s;
    s = answered_active(s, 4, 9);
    s = run(
        s,
        &[
            PanelEvent::CallPress { call: 4, at: 0.0 },
            PanelEvent::CallRelease { call: 4, at: 10.0 },
        ],
    )
    .s;
    assert_eq!(s.calls[0].key, Some(Talk::Latched));
    assert!(tx_enabled(&s));
    let r = run(s, &[PanelEvent::ReleaseAll]);
    assert!(r.s.talk.is_empty());
    assert_eq!(r.s.calls[0].key, None);
    assert_eq!(r.s.calls[0].state, CallPhase::Active);
    assert!(!tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![
            key(1, KeyAction::Unlatch),
            key(2, KeyAction::Unlatch),
            key(12, KeyAction::Up),
            ClientMsg::CallKey {
                call: 4,
                down: false
            },
        ]
    );
    // Nothing on: a no-op that sends nothing.
    assert!(run(r.s, &[PanelEvent::ReleaseAll]).sent.is_empty());
}

#[test]
fn active_call_is_the_first_active_call() {
    let mut s = live();
    assert_eq!(active_call(&s), None);
    s = run(s, &[srv(incoming(4, 9), 0.0)]).s;
    assert_eq!(active_call(&s), None);
    s = run(
        s,
        &[
            PanelEvent::CallAnswer { call: 4 },
            srv(update(4, CallState::Active), 0.0),
        ],
    )
    .s;
    assert_eq!(active_call(&s), Some(4));
}

#[test]
fn ringing_from_incoming_calls_until_answered_or_timeout() {
    let mut s = run(live(), &[srv(roster_kim(), 1000.0)]).s;
    assert_eq!(ringing_from(&s, 1000.0), None);
    s = run(s, &[srv(incoming(4, 9), 1000.0)]).s;
    let kim = Some("Kim Hale".to_owned());
    assert_eq!(ringing_from(&s, 1000.0), kim);
    assert_eq!(ringing_from(&s, 1000.0 + RING_TIMEOUT_MS - 1.0), kim);
    assert_eq!(ringing_from(&s, 1000.0 + RING_TIMEOUT_MS), None);
    // Answering stops it at once (before the node confirms), and so does declining.
    assert_eq!(
        ringing_from(
            &run(s.clone(), &[PanelEvent::CallAnswer { call: 4 }]).s,
            1500.0
        ),
        None
    );
    assert_eq!(
        ringing_from(&run(s, &[PanelEvent::CallEnd { call: 4 }]).s, 1500.0),
        None
    );
    // Our own outgoing call never rings here.
    let out = run(
        live(),
        &[
            PanelEvent::CallStart { to: 9 },
            srv(update(3, CallState::Ringing), 0.0),
        ],
    )
    .s;
    assert_eq!(ringing_from(&out, 0.0), None);
}

// --- panel.test.ts: phase 1 keys, feeds and tally ------------------------------------------------

#[test]
fn reducer_tx_enabled_with_all_talk_or_ifb_key() {
    let mut r = run(pro(), &[PanelEvent::AllPress { at: 0.0 }]);
    assert!(tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![ClientMsg::AllTalk {
            action: KeyAction::Down
        }]
    );
    // All-talk is guarded: a tap never latches it.
    r = run(r.s, &[PanelEvent::AllRelease { at: 10.0 }]);
    assert_eq!(r.s.all_talk, None);
    assert!(!tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![ClientMsg::AllTalk {
            action: KeyAction::Up
        }]
    );
    // A latch on purpose.
    r = run(r.s, &[PanelEvent::AllLatch]);
    assert!(tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![ClientMsg::AllTalk {
            action: KeyAction::Latch
        }]
    );
    r = run(r.s, &[PanelEvent::AllLatch]);
    assert!(!tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![ClientMsg::AllTalk {
            action: KeyAction::Unlatch
        }]
    );
    // An IFB key: held, released.
    r = run(r.s, &[PanelEvent::IfbPress { ifb: 2, at: 0.0 }]);
    assert!(tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![ClientMsg::IfbKey {
            ifb: 2,
            action: KeyAction::Down
        }]
    );
    r = run(r.s, &[PanelEvent::IfbRelease { ifb: 2, at: 1000.0 }]);
    assert!(!tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![ClientMsg::IfbKey {
            ifb: 2,
            action: KeyAction::Up
        }]
    );
    // Hold-only (ruling R40): a tap never latches an IFB; a latch is on purpose.
    r = run(
        r.s,
        &[
            PanelEvent::IfbPress { ifb: 2, at: 2000.0 },
            PanelEvent::IfbRelease { ifb: 2, at: 2010.0 },
        ],
    );
    assert!(r.s.ifb_keys.is_empty());
    assert!(!tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![
            ClientMsg::IfbKey {
                ifb: 2,
                action: KeyAction::Down
            },
            ClientMsg::IfbKey {
                ifb: 2,
                action: KeyAction::Up
            },
        ]
    );
    r = run(
        r.s,
        &[
            PanelEvent::IfbLatch { ifb: 2 },
            PanelEvent::IfbRelease { ifb: 2, at: 3000.0 },
        ],
    );
    assert_eq!(r.s.ifb_keys.get(&2), Some(&Talk::Latched));
    assert!(
        run(r.s, &[PanelEvent::IfbLatch { ifb: 2 }])
            .s
            .ifb_keys
            .is_empty()
    );
    // Without the grants (or an IFB not in the view) nothing keys.
    let plain = run(
        live(),
        &[
            PanelEvent::AllPress { at: 0.0 },
            PanelEvent::IfbPress { ifb: 1, at: 0.0 },
        ],
    );
    assert!(!tx_enabled(&plain.s));
    assert!(plain.sent.is_empty());
    assert!(
        run(pro(), &[PanelEvent::IfbPress { ifb: 9, at: 0.0 }])
            .sent
            .is_empty()
    );
    // Listen-only: no mic, no keys.
    assert!(
        run(
            pro_mic(Mic::Missing),
            &[
                PanelEvent::AllPress { at: 0.0 },
                PanelEvent::IfbPress { ifb: 1, at: 0.0 }
            ]
        )
        .sent
        .is_empty()
    );
    // Off drops them too.
    let r = run(
        pro(),
        &[
            PanelEvent::AllLatch,
            PanelEvent::IfbLatch { ifb: 1 },
            PanelEvent::ReleaseAll,
        ],
    );
    assert!(!tx_enabled(&r.s));
    assert_eq!(
        r.sent[2..],
        [
            ClientMsg::IfbKey {
                ifb: 1,
                action: KeyAction::Unlatch
            },
            ClientMsg::AllTalk {
                action: KeyAction::Unlatch
            },
        ]
    );
}

#[test]
fn reducer_mic_killed_releases_all_and_alerts() {
    let mut s = run(
        pro(),
        &[
            latch(1),
            PanelEvent::IfbPress { ifb: 1, at: 0.0 },
            PanelEvent::AllLatch,
        ],
    )
    .s;
    s = run(s, &[srv(roster_kim(), 0.0)]).s;
    assert!(tx_enabled(&s));
    let killed = |session| ServerMsg::MicKilled { session, by: 9 };
    let mut r = run(s.clone(), &[srv(killed(7), 500.0)]);
    assert!(r.s.talk.is_empty());
    assert!(r.s.ifb_keys.is_empty());
    assert_eq!(r.s.all_talk, None);
    assert!(!tx_enabled(&r.s));
    assert_eq!(r.s.killed_by, Some(9));
    // A kill of another session changes nothing of ours.
    let other = run(s, &[srv(killed(11), 0.0)]);
    assert_eq!(other.s.killed_by, None);
    assert!(tx_enabled(&other.s));
    // The next press clears the alert; the node's repeated MicKilled (a press inside its guard)
    // clears the key again and shows the alert again.
    r = run(r.s, &[latch(2)]);
    assert_eq!(r.s.killed_by, None);
    assert!(tx_enabled(&r.s));
    r = run(r.s, &[srv(killed(7), 0.0)]);
    assert!(r.s.talk.is_empty());
    assert_eq!(r.s.killed_by, Some(9));
    assert!(!tx_enabled(&r.s));
    // Dismissed by hand.
    assert_eq!(run(r.s, &[PanelEvent::KillDismiss]).s.killed_by, None);
    // Controller: Mic off on another session sends mic_kill; never on itself, never without the grant.
    assert_eq!(
        run(pro(), &[PanelEvent::MicKill { session: 9 }]).sent,
        vec![ClientMsg::MicKill { session: 9 }]
    );
    assert!(
        run(pro(), &[PanelEvent::MicKill { session: 7 }])
            .sent
            .is_empty()
    );
    assert!(
        run(live(), &[PanelEvent::MicKill { session: 9 }])
            .sent
            .is_empty()
    );
}

#[test]
fn reducer_reply_press_binds_target_at_press() {
    let chan = |channel, from| Some(Reply::Channel { channel, from });
    let mut s = run(pro(), &[srv(reply_target(chan(2, 9)), 0.0)]).s;
    assert_eq!(
        s.reply,
        Some(Reply::Channel {
            channel: 2,
            from: 9
        })
    );
    let mut r = run(s, &[PanelEvent::ReplyPress { at: 0.0 }]);
    assert_eq!(r.sent, vec![key(2, KeyAction::Down)]);
    assert!(tx_enabled(&r.s));
    r = run(r.s, &[PanelEvent::ReplyRelease { at: 1000.0 }]);
    assert_eq!(r.sent, vec![key(2, KeyAction::Up)]);
    // No target: nothing.
    assert!(
        run(pro(), &[PanelEvent::ReplyPress { at: 0.0 }])
            .sent
            .is_empty()
    );
    // A target on a channel this member may not talk on: nothing.
    s = run(pro(), &[srv(reply_target(chan(3, 9)), 0.0)]).s;
    assert!(
        run(s, &[PanelEvent::ReplyPress { at: 0.0 }])
            .sent
            .is_empty()
    );
    // A target naming a session that has left still replies on its channel.
    s = run(pro(), &[srv(reply_target(chan(1, 404)), 0.0)]).s;
    assert_eq!(
        run(s, &[PanelEvent::ReplyPress { at: 0.0 }]).sent,
        vec![key(1, KeyAction::Down)]
    );
    // A call target keys the call.
    s = answered_active(pro(), 4, 9);
    s = run(
        s,
        &[srv(
            reply_target(Some(Reply::Call { call: 4, from: 9 })),
            0.0,
        )],
    )
    .s;
    r = run(
        s,
        &[
            PanelEvent::ReplyPress { at: 0.0 },
            PanelEvent::ReplyRelease { at: 1000.0 },
        ],
    );
    assert_eq!(
        r.sent,
        vec![
            ClientMsg::CallKey {
                call: 4,
                down: true
            },
            ClientMsg::CallKey {
                call: 4,
                down: false
            },
        ]
    );
    // Replying on a key already latched leaves it latched.
    s = run(pro(), &[latch(1), srv(reply_target(chan(1, 9)), 0.0)]).s;
    r = run(
        s,
        &[
            PanelEvent::ReplyPress { at: 0.0 },
            PanelEvent::ReplyRelease { at: 1000.0 },
        ],
    );
    assert!(r.sent.is_empty());
    assert_eq!(r.s.talk.get(&1), Some(&Talk::Latched));
}

#[test]
fn reducer_reply_release_releases_bound_target_after_target_change() {
    let chan = |channel, from| Some(Reply::Channel { channel, from });
    let mut s = run(pro(), &[srv(reply_target(chan(1, 9)), 0.0)]).s;
    s = run(s, &[PanelEvent::ReplyPress { at: 0.0 }]).s;
    let r = run(
        s,
        &[
            srv(reply_target(chan(2, 11)), 0.0),
            PanelEvent::ReplyRelease { at: 1000.0 },
        ],
    );
    assert_eq!(r.sent, vec![key(1, KeyAction::Up)]);
    assert!(r.s.talk.is_empty());
    assert_eq!(r.s.reply_held, None);
    assert!(!tx_enabled(&r.s));
    // The target is cleared by the node mid-press: the bound key still goes up.
    s = run(
        pro(),
        &[
            srv(reply_target(chan(2, 9)), 0.0),
            PanelEvent::ReplyPress { at: 0.0 },
        ],
    )
    .s;
    assert_eq!(
        run(
            s,
            &[
                srv(reply_target(None), 0.0),
                PanelEvent::ReplyRelease { at: 900.0 }
            ]
        )
        .sent,
        vec![key(2, KeyAction::Up)]
    );
}

#[test]
fn reducer_call_signal_holds_until_acknowledged() {
    let sig = |channel, from| ServerMsg::CallSignal { channel, from };
    let s = run(pro(), &[srv(sig(2, 9), 1000.0)]).s;
    assert_eq!(call_signal_from(&s, 2), Some(9));
    assert_eq!(call_signal_from(&s, 1), None);
    // Flashes 3 s, then holds a steady indication until acknowledged (ruling R41).
    assert!(call_signal_flashing(&s, 2, 1000.0 + SIGNAL_FLASH_MS - 1.0));
    assert!(!call_signal_flashing(&s, 2, 1000.0 + SIGNAL_FLASH_MS));
    assert_eq!(call_signal_from(&s, 2), Some(9));
    // A second signal restarts the flash and names the new caller.
    let again = run(s.clone(), &[srv(sig(2, 11), 60_000.0)]).s;
    assert_eq!(call_signal_from(&again, 2), Some(11));
    assert!(call_signal_flashing(&again, 2, 61_000.0));
    // Acknowledged by a click on the strip, or by talking on it (key, latch or reply).
    let after = |e: PanelEvent| call_signal_from(&run(s.clone(), &[e]).s, 2);
    assert_eq!(after(PanelEvent::SignalAck { channel: 2 }), None);
    assert_eq!(after(press(2, 5000.0)), None);
    assert_eq!(after(latch(2)), None);
    let rep = run(
        s.clone(),
        &[
            srv(
                reply_target(Some(Reply::Channel {
                    channel: 2,
                    from: 9,
                })),
                0.0,
            ),
            PanelEvent::ReplyPress { at: 0.0 },
        ],
    );
    assert_eq!(call_signal_from(&rep.s, 2), None);
    // Talking on another strip leaves it.
    assert_eq!(after(press(1, 5000.0)), Some(9));
    // A lost link clears it.
    assert_eq!(after(PanelEvent::ConnectionLost), None);
    // Sending: once per 3 s, only on a channel this member may talk on.
    let mut r = run(
        pro(),
        &[PanelEvent::CallSignal {
            channel: 1,
            at: 0.0,
        }],
    );
    assert_eq!(r.sent, vec![ClientMsg::CallSignal { channel: 1 }]);
    r = run(
        r.s,
        &[PanelEvent::CallSignal {
            channel: 2,
            at: 2999.0,
        }],
    );
    assert!(r.sent.is_empty());
    r = run(
        r.s,
        &[PanelEvent::CallSignal {
            channel: 2,
            at: 3000.0,
        }],
    );
    assert_eq!(r.sent, vec![ClientMsg::CallSignal { channel: 2 }]);
    assert!(
        run(
            pro(),
            &[PanelEvent::CallSignal {
                channel: 3,
                at: 0.0
            }]
        )
        .sent
        .is_empty()
    );
    // The node's RateLimited refusal marks that strip's signal as not sent.
    r = run(
        r.s,
        &[srv(error(ErrorCode::RateLimited, "call signal"), 0.0)],
    );
    assert_eq!(r.s.signal_refused, Some(2));
    assert_eq!(r.s.link, LinkState::Up);
    assert_eq!(
        run(
            r.s,
            &[PanelEvent::CallSignal {
                channel: 1,
                at: 7000.0
            }]
        )
        .s
        .signal_refused,
        None
    );
}

#[test]
fn reducer_tally_no_signal_never_keeps_colour() {
    let tally = |state| srv(ServerMsg::Tally { state }, 0.0);
    let mut s = pro();
    assert_eq!(s.tally, Some(TallyState::NoSignal));
    s = run(s, &[tally(Some(TallyState::Program))]).s;
    assert_eq!(s.tally, Some(TallyState::Program));
    s = run(s, &[tally(Some(TallyState::NoSignal))]).s;
    assert_eq!(s.tally, Some(TallyState::NoSignal));
    s = run(s, &[tally(Some(TallyState::Preview))]).s;
    assert_eq!(s.tally, Some(TallyState::Preview));
    // A lost link never keeps the colour.
    assert_eq!(
        run(s.clone(), &[PanelEvent::ConnectionLost]).s.tally,
        Some(TallyState::NoSignal)
    );
    // Unbound: nothing, ever.
    assert_eq!(live().tally, None);
    assert_eq!(run(s.clone(), &[tally(None)]).s.tally, None);
    // Unbound by config while on air: the colour goes.
    let unbound = ShowView {
        tally: false,
        ..pro_view()
    };
    assert_eq!(
        run(s, &[srv(ServerMsg::Config { show: unbound }, 0.0)])
            .s
            .tally,
        None
    );
}

#[test]
fn reducer_feed_state_marks_feed_not_live() {
    let state = |live: Vec<u16>| srv(ServerMsg::FeedState { live }, 0.0);
    let mut s = run(pro(), &[state(vec![1, 2])]).s;
    assert_eq!(s.feed_live, vec![1, 2]);
    s = run(s, &[state(vec![2])]).s;
    assert_eq!(s.feed_live, vec![2]);
    assert!(run(s, &[PanelEvent::ConnectionLost]).s.feed_live.is_empty());
    // Publishing: on and off are sent; a busy refusal drops the intent and marks the feed.
    let publish = |feed, on| PanelEvent::FeedPublish { feed, on };
    let mut r = run(pro(), &[publish(2, true)]);
    assert_eq!(r.sent, vec![ClientMsg::FeedPublish { feed: 2, on: true }]);
    assert_eq!(r.s.publishing, Some(2));
    r = run(r.s, &[srv(error(ErrorCode::Busy, "feed busy"), 0.0)]);
    assert_eq!(r.s.publishing, None);
    assert_eq!(r.s.feed_busy, Some(2));
    assert!(r.sent.is_empty());
    r = run(pro(), &[publish(2, true), publish(3, true)]);
    assert_eq!(
        r.sent,
        vec![
            ClientMsg::FeedPublish { feed: 2, on: true },
            ClientMsg::FeedPublish { feed: 2, on: false },
            ClientMsg::FeedPublish { feed: 3, on: true },
        ]
    );
    // A feed this member may not publish: nothing.
    assert!(run(pro(), &[publish(1, true)]).sent.is_empty());
    // Talent: an IFB keyed to me (not one I may key) ducks my feeds.
    s = run(pro(), &[srv(roster_kim(), 0.0)]).s;
    s = run(
        s,
        &[srv(
            ServerMsg::Talking {
                channels: vec![],
                ifbs: vec![(5, vec![9]), (1, vec![11])],
            },
            0.0,
        )],
    )
    .s;
    assert_eq!(ifb_to_me(&s), vec![9]);
}

#[test]
fn reducer_bad_version_shows_reload() {
    let s = run(
        pro(),
        &[srv(error(ErrorCode::BadVersion, "protocol 3"), 0.0)],
    )
    .s;
    assert!(s.reload);
    assert!(
        !run(pro(), &[srv(error(ErrorCode::NotPermitted, ""), 0.0)])
            .s
            .reload
    );
}

#[test]
fn outbound_feed_listen_pan_and_level_clamped() {
    let level = |feed, level_db| PanelEvent::FeedLevel { feed, level_db };
    let pan = |feed, pan| PanelEvent::FeedPan { feed, pan };
    // Listening follows the assign at join; toggling sends no level or pan until one was set.
    let mut r = run(pro(), &[PanelEvent::FeedListen { feed: 1, on: false }]);
    assert_eq!(r.sent, vec![feed_listen(1, false, None, None)]);
    r = run(r.s, &[level(1, 40.0), pan(1, -7.0), level(1, f64::NAN)]);
    assert_eq!(
        r.sent,
        vec![
            feed_listen(1, false, Some(6.0), Some(0.0)),
            feed_listen(1, false, Some(6.0), Some(-1.0)),
        ]
    );
    for m in &r.sent {
        if let ClientMsg::FeedListen { level_db, pan, .. } = m {
            assert!(level_db.is_some_and(f32::is_finite) && pan.is_some_and(f32::is_finite));
        }
    }
    r = run(r.s, &[pan(1, 0.25), level(1, -500.0)]);
    assert_eq!(
        r.sent,
        vec![
            feed_listen(1, false, Some(6.0), Some(0.25)),
            feed_listen(1, false, Some(-60.0), Some(0.25)),
        ]
    );
    // A feed without a listen grant sends nothing.
    assert!(
        run(
            pro(),
            &[PanelEvent::FeedListen { feed: 3, on: true }, level(3, 0.0)]
        )
        .sent
        .is_empty()
    );
    // The assign's values are the starting point.
    assert_eq!(
        pro().feed_listen.get(&1),
        Some(&FeedListen {
            on: true,
            level_db: -6.0,
            pan: 0.0,
            set: false
        })
    );
}

// --- Native only ---------------------------------------------------------------------------------

#[test]
fn route_lost_releases_every_key() {
    let mut s = run(
        pro(),
        &[latch(1), latch(2), PanelEvent::IfbLatch { ifb: 1 }],
    )
    .s;
    s = answered_active(s, 4, 9);
    s = run(
        s,
        &[
            PanelEvent::AllLatch,
            PanelEvent::CallPress { call: 4, at: 0.0 },
        ],
    )
    .s;
    assert!(tx_enabled(&s));
    let r = run(s, &[PanelEvent::RouteLost]);
    assert!(!tx_enabled(&r.s));
    assert_eq!(
        r.sent,
        vec![
            key(1, KeyAction::Unlatch),
            key(2, KeyAction::Unlatch),
            ClientMsg::IfbKey {
                ifb: 1,
                action: KeyAction::Unlatch
            },
            ClientMsg::AllTalk {
                action: KeyAction::Unlatch
            },
            ClientMsg::CallKey {
                call: 4,
                down: false
            },
        ]
    );
    // Calls stay up.
    assert_eq!(r.s.calls.len(), 1);
    assert_eq!(r.s.calls[0].state, CallPhase::Active);
    assert_eq!(r.s.link, LinkState::Up);
    // The same as release_all, step for step.
    assert_eq!(
        reduce(&r.s, &PanelEvent::RouteLost),
        reduce(&r.s, &PanelEvent::ReleaseAll)
    );
}

#[test]
fn snapshot_orders_strips_by_show() {
    let channels = vec![
        ch(12, true, false, 0.0),
        ch(2, true, true, -6.0),
        ch(5, false, true, 3.0),
    ];
    let mut s = PanelState::initial(&welcome(ShowView { ..pro_view() }), Mic::Ok);
    let roster = ServerMsg::Roster {
        sessions: vec![
            RosterEntry {
                session: 7,
                member: "mb_me".into(),
                name: "Me".into(),
            },
            RosterEntry {
                session: 9,
                member: "mb_x".into(),
                name: "Kim Hale".into(),
            },
        ],
    };
    s = run(
        s,
        &[
            srv(
                ServerMsg::Config {
                    show: ShowView {
                        channels,
                        ..pro_view()
                    },
                },
                0.0,
            ),
            srv(roster, 0.0),
            srv(
                ServerMsg::Talking {
                    channels: vec![(2, vec![7, 9])],
                    ifbs: vec![],
                },
                0.0,
            ),
            srv(
                ServerMsg::CallSignal {
                    channel: 2,
                    from: 9,
                },
                1000.0,
            ),
            srv(ServerMsg::MicKilled { session: 9, by: 7 }, 1000.0),
            latch(12),
        ],
    )
    .s;
    let snap = snapshot(&s, 2000.0);
    let order: Vec<_> = snap.strips.iter().map(|x| (x.strip, x.channel)).collect();
    assert_eq!(order, vec![(1, 12), (2, 2), (3, 5)]);
    assert_eq!(strip_channel(&s, 1), Some(12));
    let (a, b, c) = (&snap.strips[0], &snap.strips[1], &snap.strips[2]);
    assert_eq!(a.talk, KeyState::Latched);
    assert!(a.can_talk && !a.listen_allowed);
    assert_eq!(b.talkers, vec!["Kim Hale".to_owned()]);
    assert!(b.active && b.listening && b.level_db == -6.0);
    assert_eq!(b.signal_from.as_deref(), Some("Kim Hale"));
    assert!(b.signal_flashing);
    assert!(!snapshot(&s, 4000.0).strips[1].signal_flashing);
    assert!(!c.can_talk && c.listen_allowed && c.level_db == 3.0);
    assert!(snap.tx);
    assert_eq!(snap.tally, Some(Tally::NoSignal));
    assert_eq!(snap.crew.len(), 1);
    assert!(snap.crew[0].talking && snap.crew[0].mic_killed);
    assert!(!snapshot(&s, 4000.0).crew[0].mic_killed);
    assert_eq!(snap.ifbs.len(), 2);
    assert_eq!(snap.feeds.len(), 2, "listen side only");
    assert_eq!(snap.role.as_deref(), Some("Producer"));
}

#[test]
fn input_stamps_the_time() {
    assert_eq!(
        PanelEvent::input(PanelInput::Press { channel: 3 }, 42.0),
        press(3, 42.0)
    );
    assert_eq!(
        PanelEvent::input(PanelInput::AllPress, 7.0),
        PanelEvent::AllPress { at: 7.0 }
    );
    assert_eq!(
        PanelEvent::input(PanelInput::ReleaseAll, 7.0),
        PanelEvent::ReleaseAll
    );
}

/// Every latched key of a state (talk, IFB, All talk, call keys).
fn latches(s: &PanelState) -> Vec<String> {
    let mut v: Vec<String> = s
        .talk
        .iter()
        .filter(|(_, t)| **t == Talk::Latched)
        .map(|(c, _)| format!("talk {c}"))
        .collect();
    v.extend(
        s.ifb_keys
            .iter()
            .filter(|(_, t)| **t == Talk::Latched)
            .map(|(i, _)| format!("ifb {i}")),
    );
    if s.all_talk == Some(Talk::Latched) {
        v.push("all".into());
    }
    v.extend(
        s.calls
            .iter()
            .filter(|c| c.key == Some(Talk::Latched))
            .map(|c| format!("call {}", c.call)),
    );
    v
}

/// Unknown ids, non-finite levels and times, events in any order: never a panic, and Gate 1 never
/// on without a mic or a link.
#[test]
fn event_storm_never_panics() {
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut rnd = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let nums = [
        0.0,
        -0.0,
        1.5,
        -500.0,
        40.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    let mut s = pro();
    let mut maps: BTreeMap<u64, usize> = BTreeMap::new();
    for i in 0..20_000u32 {
        let id = rnd(20) as u16;
        let sess = rnd(15) as u32;
        let at = f64::from(i) * 7.0;
        let x = nums[rnd(nums.len() as u64) as usize];
        let kind = rnd(43);
        *maps.entry(kind).or_default() += 1;
        let e = match kind {
            0 => press(id, at),
            1 => release(id, at),
            2 => latch(id),
            3 => PanelEvent::ReleaseMomentary,
            4 => PanelEvent::ReleaseAll,
            5 => PanelEvent::Listen {
                channel: id,
                on: rnd(2) == 0,
            },
            6 => PanelEvent::Level {
                channel: id,
                level_db: x,
            },
            7 => PanelEvent::CallStart { to: sess },
            8 => PanelEvent::CallAnswer { call: sess },
            9 => PanelEvent::CallEnd { call: sess },
            10 => PanelEvent::CallPress { call: sess, at },
            11 => PanelEvent::CallRelease { call: sess, at },
            12 => PanelEvent::Mic { ok: rnd(4) != 0 },
            13 => {
                if rnd(20) == 0 {
                    PanelEvent::ConnectionLost
                } else {
                    PanelEvent::RouteLost
                }
            }
            14 => PanelEvent::FeedListen {
                feed: id,
                on: rnd(2) == 0,
            },
            15 => PanelEvent::FeedLevel {
                feed: id,
                level_db: x,
            },
            16 => PanelEvent::FeedPan { feed: id, pan: x },
            17 => PanelEvent::FeedPublish {
                feed: id,
                on: rnd(2) == 0,
            },
            18 => PanelEvent::IfbPress { ifb: id, at },
            19 => PanelEvent::IfbRelease { ifb: id, at },
            20 => PanelEvent::IfbLatch { ifb: id },
            21 => PanelEvent::AllPress { at },
            22 => PanelEvent::AllRelease { at },
            23 => PanelEvent::AllLatch,
            24 => PanelEvent::ReplyPress { at },
            25 => PanelEvent::ReplyRelease { at },
            26 => PanelEvent::CallSignal { channel: id, at },
            27 => PanelEvent::SignalAck { channel: id },
            28 => PanelEvent::MicKill { session: sess },
            29 => PanelEvent::KillDismiss,
            30 => srv(incoming(sess, rnd(15) as u32), at),
            31 => srv(
                update(
                    sess,
                    match rnd(3) {
                        0 => CallState::Ringing,
                        1 => CallState::Active,
                        _ => CallState::Ended { reason: "x".into() },
                    },
                ),
                at,
            ),
            32 => srv(
                reply_target(match rnd(3) {
                    0 => None,
                    1 => Some(Reply::Channel {
                        channel: id,
                        from: sess,
                    }),
                    _ => Some(Reply::Call {
                        call: sess,
                        from: sess,
                    }),
                }),
                at,
            ),
            33 => srv(
                ServerMsg::Talking {
                    channels: vec![(id, vec![sess, 7])],
                    ifbs: vec![(id, vec![sess])],
                },
                at,
            ),
            34 => srv(
                ServerMsg::MicKilled {
                    session: sess,
                    by: 9,
                },
                at,
            ),
            35 => srv(
                error(
                    [
                        ErrorCode::Busy,
                        ErrorCode::RateLimited,
                        ErrorCode::NotPermitted,
                        ErrorCode::Internal,
                    ][rnd(4) as usize],
                    "",
                ),
                at,
            ),
            36 => srv(
                ServerMsg::Config {
                    show: if rnd(2) == 0 {
                        pro_view()
                    } else {
                        view(vec![ch(id, rnd(2) == 0, rnd(2) == 0, x as f32)])
                    },
                },
                at,
            ),
            37 => srv(
                ServerMsg::FeedState {
                    live: vec![id, 3, id],
                },
                at,
            ),
            38 => srv(
                ServerMsg::CallSignal {
                    channel: id,
                    from: sess,
                },
                at,
            ),
            39 => PanelEvent::Cancel { channel: id },
            40 => PanelEvent::CallCancel { call: sess },
            41 => PanelEvent::ReplyCancel,
            _ => {
                // Come back: a fresh join after a lost link.
                if s.link == LinkState::Lost {
                    s = pro();
                }
                PanelEvent::Press { channel: 1, at: x }
            }
        };
        let next = reduce(&s, &e);
        let out = outbound(&s, &next);
        let _ = snapshot(&next, at);
        if next.mic != Mic::Ok || next.link != LinkState::Up {
            assert!(
                !tx_enabled(&next),
                "Gate 1 on without mic or link at {i}: {e:?}"
            );
        }
        // Off, Esc and a lost route never leave a key open, from any state.
        if matches!(e, PanelEvent::ReleaseAll | PanelEvent::RouteLost) {
            assert!(!tx_enabled(&next), "a key stayed open after {e:?} at {i}");
            assert!(next.talk.is_empty() && next.ifb_keys.is_empty() && next.all_talk.is_none());
            assert!(next.reply_held.is_none() && next.calls.iter().all(|c| c.key.is_none()));
            assert!(
                out.iter().all(|m| matches!(
                    m,
                    ClientMsg::Key {
                        action: KeyAction::Up | KeyAction::Unlatch,
                        ..
                    } | ClientMsg::IfbKey {
                        action: KeyAction::Up | KeyAction::Unlatch,
                        ..
                    } | ClientMsg::AllTalk {
                        action: KeyAction::Up | KeyAction::Unlatch
                    } | ClientMsg::CallKey { down: false, .. }
                )),
                "{e:?} sent more than key releases: {out:?}"
            );
        }
        // A cancelled touch (native only) never latches or keys anything: at most that key's up.
        if matches!(
            e,
            PanelEvent::Cancel { .. } | PanelEvent::CallCancel { .. } | PanelEvent::ReplyCancel
        ) {
            assert!(
                out.iter().all(|m| matches!(
                    m,
                    ClientMsg::Key {
                        action: KeyAction::Up,
                        ..
                    } | ClientMsg::CallKey { down: false, .. }
                )),
                "{e:?} sent more than one key's up: {out:?}"
            );
            assert!(out.len() <= 1, "{e:?} released more than one key: {out:?}");
            assert_eq!(latches(&next), latches(&s), "{e:?} changed a latch at {i}");
        }
        for m in &out {
            match m {
                ClientMsg::Listen { level_db, .. } => assert!(level_db.is_finite()),
                ClientMsg::FeedListen { level_db, pan, .. } => {
                    assert!(level_db.is_none_or(f32::is_finite));
                    assert!(pan.is_none_or(f32::is_finite));
                }
                _ => {}
            }
        }
        s = next;
    }
    assert_eq!(maps.len(), 43, "every event kind ran");
}

#[test]
fn cancel_turns_one_momentary_key_off_and_never_latches() {
    // Talk on 1 and 2 held, IFB 1 held, a call key held: cancelling channel 1 inside the tap window
    // turns only that key off (no latch), every other key stays.
    let mut s = answered_active(pro(), 4, 9);
    s = run(
        s,
        &[
            press(1, 0.0),
            press(2, 0.0),
            PanelEvent::IfbPress { ifb: 1, at: 0.0 },
            PanelEvent::CallPress { call: 4, at: 0.0 },
        ],
    )
    .s;
    let r = run(s, &[PanelEvent::Cancel { channel: 1 }]);
    assert_eq!(r.sent, vec![key(1, KeyAction::Up)]);
    assert!(!r.s.talk.contains_key(&1));
    assert!(matches!(r.s.talk.get(&2), Some(Talk::Momentary { .. })));
    assert!(matches!(r.s.ifb_keys.get(&1), Some(Talk::Momentary { .. })));
    assert!(matches!(r.s.calls[0].key, Some(Talk::Momentary { .. })));

    // The call key the same way: only it goes off.
    let r = run(r.s, &[PanelEvent::CallCancel { call: 4 }]);
    assert_eq!(
        r.sent,
        vec![ClientMsg::CallKey {
            call: 4,
            down: false
        }]
    );
    assert_eq!(r.s.calls[0].key, None);
    assert!(matches!(r.s.talk.get(&2), Some(Talk::Momentary { .. })));

    // A latched key is left latched; a cancel for a key that is not on, or a call that is gone,
    // does nothing.
    let s = run(pro(), &[latch(1)]).s;
    let r = run(
        s,
        &[
            PanelEvent::Cancel { channel: 1 },
            PanelEvent::Cancel { channel: 3 },
            PanelEvent::CallCancel { call: 77 },
            PanelEvent::ReplyCancel,
        ],
    );
    assert!(r.sent.is_empty());
    assert_eq!(r.s.talk.get(&1), Some(&Talk::Latched));
}

#[test]
fn reply_cancel_turns_the_bound_key_off_without_latching() {
    let chan = |channel, from| Some(Reply::Channel { channel, from });
    let mut s = run(pro(), &[srv(reply_target(chan(1, 9)), 0.0), press(2, 0.0)]).s;
    s = run(s, &[PanelEvent::ReplyPress { at: 0.0 }]).s;
    // Inside the tap window, and the target moved: only the bound key goes off, not latched.
    let r = run(
        s,
        &[srv(reply_target(chan(2, 11)), 0.0), PanelEvent::ReplyCancel],
    );
    assert_eq!(r.sent, vec![key(1, KeyAction::Up)]);
    assert!(!r.s.talk.contains_key(&1));
    assert!(matches!(r.s.talk.get(&2), Some(Talk::Momentary { .. })));
    assert_eq!(r.s.reply_held, None);
}

#[test]
fn panel_input_cancels_map_to_their_events() {
    assert_eq!(
        PanelEvent::input(PanelInput::Cancel { channel: 3 }, 5.0),
        PanelEvent::Cancel { channel: 3 }
    );
    assert_eq!(
        PanelEvent::input(PanelInput::CallCancel { call: 4 }, 5.0),
        PanelEvent::CallCancel { call: 4 }
    );
    assert_eq!(
        PanelEvent::input(PanelInput::ReplyCancel, 5.0),
        PanelEvent::ReplyCancel
    );
}
