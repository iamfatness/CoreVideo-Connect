//! Isolation proof: for random shows, sessions, keys, listens, calls and config changes, every
//! listener hears a lone talker exactly when the spec's rules say so, at the loudest route's gain.
//!
//! The model below is a plain transcription of the rules in the Task 4 brief (spec sections 6-7). It
//! never calls mixer internals; the mixer is only driven through its public API and compared.

mod common;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use connect_mixer::{FRAME, MixError, Mixer};
use connect_proto::{Assign, CallId, ChannelId, KeyAction, MemberConfig, SessionId, ShowConfig};
use proptest::prelude::*;

const UNKNOWN_SESSION: SessionId = 999_999;
const UNKNOWN_CHANNEL: ChannelId = 200;

// Cases in which the final check reached each kind of call route.
static COVER_CALL: AtomicUsize = AtomicUsize::new(0);
static COVER_CALL_AND_CHANNEL: AtomicUsize = AtomicUsize::new(0);
static COVER_CALL_LOUDER: AtomicUsize = AtomicUsize::new(0);
static COVER_CHANNEL_LOUDER: AtomicUsize = AtomicUsize::new(0);

// ---------------------------------------------------------------- scenario generation

#[derive(Clone, Debug)]
struct AssignSpec {
    talk: bool,
    listen: bool,
    level_db: f32,
    pan: f32,
}

#[derive(Clone, Debug)]
struct MemberSpec {
    person: bool,
    /// One slot per show channel (by index); `None` = no assign.
    assigns: Vec<Option<AssignSpec>>,
}

#[derive(Clone, Debug)]
enum Op {
    Key {
        s: usize,
        ch: usize,
        a: u8,
    },
    Listen {
        s: usize,
        ch: usize,
        on: bool,
        level_db: f32,
    },
    CallStart {
        a: usize,
        b: usize,
    },
    CallAnswer {
        s: usize,
        c: usize,
    },
    CallEnd {
        s: usize,
        c: usize,
    },
    CallKey {
        s: usize,
        c: usize,
        down: bool,
    },
    Remove {
        s: usize,
    },
    Rejoin {
        s: usize,
    },
    /// Alternate between the first and second config.
    Config,
}

#[derive(Clone, Debug)]
struct Scenario {
    channels: Vec<ChannelId>,
    members: Vec<MemberSpec>,
    /// Second config: new assigns per member and whether the member survives.
    members2: Vec<(Vec<Option<AssignSpec>>, bool)>,
    /// Member index (mod members) for each session.
    sessions: Vec<usize>,
    ops: Vec<Op>,
}

fn level() -> impl Strategy<Value = f32> {
    prop_oneof![
        Just(-60.0f32),
        Just(-6.0),
        Just(0.0),
        Just(6.0),
        -60.0f32..=6.0
    ]
}

fn pan() -> impl Strategy<Value = f32> {
    prop_oneof![Just(-1.0f32), Just(0.0), Just(1.0), -1.0f32..=1.0]
}

fn assign_spec() -> impl Strategy<Value = Option<AssignSpec>> {
    proptest::option::weighted(
        0.7,
        (any::<bool>(), any::<bool>(), level(), pan()).prop_map(|(talk, listen, level_db, pan)| {
            AssignSpec {
                talk,
                listen,
                level_db,
                pan,
            }
        }),
    )
}

fn op() -> impl Strategy<Value = Op> {
    let i = 0usize..64;
    prop_oneof![
        6 => (i.clone(), i.clone(), 0u8..4).prop_map(|(s, ch, a)| Op::Key { s, ch, a }),
        3 => (i.clone(), i.clone(), any::<bool>(), level()).prop_map(|(s, ch, on, level_db)| Op::Listen { s, ch, on, level_db }),
        3 => (i.clone(), i.clone()).prop_map(|(a, b)| Op::CallStart { a, b }),
        5 => (i.clone(), i.clone()).prop_map(|(s, c)| Op::CallAnswer { s, c }),
        1 => (i.clone(), i.clone()).prop_map(|(s, c)| Op::CallEnd { s, c }),
        6 => (i.clone(), i.clone(), any::<bool>()).prop_map(|(s, c, down)| Op::CallKey { s, c, down }),
        1 => i.clone().prop_map(|s| Op::Remove { s }),
        1 => i.clone().prop_map(|s| Op::Rejoin { s }),
        1 => Just(Op::Config),
    ]
}

fn scenario() -> impl Strategy<Value = Scenario> {
    let channels = proptest::sample::subsequence((1..=128u16).collect::<Vec<_>>(), 1..=8);
    let member = (any::<bool>(), proptest::collection::vec(assign_spec(), 8))
        .prop_map(|(person, assigns)| MemberSpec { person, assigns });
    let member2 = (
        proptest::collection::vec(assign_spec(), 8),
        proptest::bool::weighted(0.85),
    );
    (
        channels,
        proptest::collection::vec(member, 1..=12),
        proptest::collection::vec(member2, 12),
        proptest::collection::vec(0usize..12, 1..=16),
        proptest::collection::vec(op(), 0..=96),
    )
        .prop_map(|(channels, members, members2, sessions, ops)| Scenario {
            channels,
            members,
            members2,
            sessions,
            ops,
        })
}

fn member_id(i: usize) -> String {
    format!("mb_{i:02}")
}

fn build_config(sc: &Scenario, second: bool) -> ShowConfig {
    let mut members = Vec::new();
    for (i, m) in sc.members.iter().enumerate() {
        let assigns = if second {
            if !sc.members2[i].1 {
                continue;
            }
            &sc.members2[i].0
        } else {
            &m.assigns
        };
        let assigns = sc
            .channels
            .iter()
            .zip(assigns)
            .filter_map(|(&channel, a)| {
                a.as_ref().map(|a| Assign {
                    channel,
                    talk: a.talk,
                    listen: a.listen,
                    level_db: a.level_db,
                    pan: a.pan,
                })
            })
            .collect();
        let id = member_id(i);
        members.push(if m.person {
            person(&id, assigns)
        } else {
            guest(&id, assigns)
        });
    }
    let mut cfg = show(&sc.channels, members);
    cfg.version = if second { 2 } else { 1 };
    cfg
}

// ---------------------------------------------------------------- the reference model

#[derive(Debug, Default)]
struct SessionModel {
    member: String,
    down: BTreeSet<ChannelId>,
    latched: BTreeSet<ChannelId>,
    /// Channels this session listens to, with its listen level.
    listen: BTreeMap<ChannelId, f32>,
    /// Channels whose level the session set itself with `listen`; the rest follow the config.
    overridden: BTreeSet<ChannelId>,
}

#[derive(Debug)]
struct CallModel {
    from: SessionId,
    to: SessionId,
    active: bool,
    from_key: bool,
    to_key: bool,
}

struct State {
    cfg: ShowConfig,
    sessions: BTreeMap<SessionId, SessionModel>,
    calls: BTreeMap<CallId, CallModel>,
}

impl State {
    fn member(&self, id: &str) -> Option<&MemberConfig> {
        self.cfg.members.iter().find(|m| m.id == id)
    }

    fn assign(&self, s: SessionId, ch: ChannelId) -> Option<&Assign> {
        let member = self.member(&self.sessions.get(&s)?.member)?;
        member.assigns.iter().find(|a| a.channel == ch)
    }

    fn may_talk(&self, s: SessionId, ch: ChannelId) -> bool {
        self.assign(s, ch).is_some_and(|a| a.talk)
    }

    fn may_listen(&self, s: SessionId, ch: ChannelId) -> bool {
        self.assign(s, ch).is_some_and(|a| a.listen)
    }

    /// Same session, or two sessions of one Person member. Guest-link sessions are distinct people.
    fn is_self(&self, a: SessionId, b: SessionId) -> bool {
        if a == b {
            return true;
        }
        let (Some(sa), Some(sb)) = (self.sessions.get(&a), self.sessions.get(&b)) else {
            return false;
        };
        let person = |id: &str| {
            self.member(id)
                .is_some_and(|m| m.kind == connect_proto::MemberKind::Person)
        };
        sa.member == sb.member && person(&sa.member) && person(&sb.member)
    }

    fn talks_on(&self, t: SessionId, ch: ChannelId) -> bool {
        let Some(s) = self.sessions.get(&t) else {
            return false;
        };
        self.may_talk(t, ch) && (s.down.contains(&ch) || s.latched.contains(&ch))
    }

    fn listens_on(&self, l: SessionId, ch: ChannelId) -> bool {
        self.may_listen(l, ch) && self.sessions[&l].listen.contains_key(&ch)
    }

    /// An active call between `l` and `t` with `t`'s call key down.
    fn call_carries(&self, l: SessionId, t: SessionId) -> bool {
        self.calls.values().any(|c| {
            c.active
                && ((c.from == t && c.to == l && c.from_key)
                    || (c.to == t && c.from == l && c.to_key))
        })
    }

    fn calls_count(&self, s: SessionId) -> usize {
        self.calls
            .values()
            .filter(|c| c.from == s || c.to == s)
            .count()
    }

    fn transmitting(&self, s: SessionId) -> bool {
        if !self.sessions.contains_key(&s) {
            return false;
        }
        let keyed = self.cfg.channels.iter().any(|c| self.talks_on(s, c.id));
        let call = self
            .calls
            .values()
            .any(|c| c.active && ((c.from == s && c.from_key) || (c.to == s && c.to_key)));
        keyed || call
    }
}

/// Listener `l` hears talker `t` iff `t` is not `l`'s self and some route joins them: a channel `t`
/// talks on (talk assign + key down or latched) that `l` listens on (listen assign + listening), or
/// an active call between them with `t`'s call key down.
fn reference_hears(state: &State, l: SessionId, t: SessionId) -> bool {
    if state.is_self(l, t) {
        return false;
    }
    let channel_route = state
        .cfg
        .channels
        .iter()
        .any(|c| state.talks_on(t, c.id) && state.listens_on(l, c.id));
    channel_route || state.call_carries(l, t)
}

/// Linear gain of the loudest route from `t` to `l` (a call route is 0 dB), or `None` with no route.
fn reference_loudest_gain(state: &State, l: SessionId, t: SessionId) -> Option<f32> {
    if state.is_self(l, t) {
        return None;
    }
    let mut best: Option<f32> = None;
    for c in &state.cfg.channels {
        if state.talks_on(t, c.id) && state.listens_on(l, c.id) {
            let g = 10f32.powf(state.sessions[&l].listen[&c.id] / 20.0);
            best = Some(best.map_or(g, |b| b.max(g)));
        }
    }
    if state.call_carries(l, t) {
        best = Some(best.map_or(1.0, |b| b.max(1.0)));
    }
    best
}

// ---------------------------------------------------------------- driving both

fn session_id(i: usize) -> SessionId {
    1000 + 7 * i as SessionId
}

fn pick_session(sc: &Scenario, s: usize) -> SessionId {
    let i = s % (sc.sessions.len() + 1);
    if i == sc.sessions.len() {
        UNKNOWN_SESSION
    } else {
        session_id(i)
    }
}

fn pick_channel(sc: &Scenario, ch: usize) -> ChannelId {
    let i = ch % (sc.channels.len() + 1);
    if i == sc.channels.len() {
        UNKNOWN_CHANNEL
    } else {
        sc.channels[i]
    }
}

fn join(state: &mut State, s: SessionId, member: &str) -> Result<(), MixError> {
    let Some(m) = state.member(member) else {
        return Err(MixError::UnknownMember);
    };
    let listen = m
        .assigns
        .iter()
        .filter(|a| a.listen)
        .map(|a| (a.channel, a.level_db))
        .collect();
    state.sessions.insert(
        s,
        SessionModel {
            member: member.to_string(),
            listen,
            ..Default::default()
        },
    );
    Ok(())
}

fn leave(state: &mut State, s: SessionId) {
    state.sessions.remove(&s);
    state.calls.retain(|_, c| c.from != s && c.to != s);
}

fn check_call(state: &State, s: SessionId, c: CallId) -> Result<(), MixError> {
    if !state.sessions.contains_key(&s) {
        return Err(MixError::UnknownSession);
    }
    let Some(call) = state.calls.get(&c) else {
        return Err(MixError::NoSuchCall);
    };
    if call.from != s && call.to != s {
        return Err(MixError::NotPermitted);
    }
    Ok(())
}

fn run(sc: &Scenario) -> Result<(), TestCaseError> {
    let cfgs = [build_config(sc, false), build_config(sc, true)];
    let mut which = 0;
    let mut mixer = Mixer::new(&cfgs[0]);
    let mut state = State {
        cfg: cfgs[0].clone(),
        sessions: BTreeMap::new(),
        calls: BTreeMap::new(),
    };
    let mut issued: Vec<CallId> = Vec::new();

    for (i, &m) in sc.sessions.iter().enumerate() {
        let member = member_id(m % sc.members.len());
        let got = mixer.add_session(session_id(i), &member).map(|_| ());
        prop_assert_eq!(got, join(&mut state, session_id(i), &member));
    }

    for op in &sc.ops {
        match *op {
            Op::Key { s, ch, a } => {
                let s = pick_session(sc, s);
                // Half the time a channel the session may talk on; otherwise any (or unknown).
                let talkable: Vec<ChannelId> = sc
                    .channels
                    .iter()
                    .copied()
                    .filter(|&c| state.may_talk(s, c))
                    .collect();
                let ch = if ch % 2 == 0 && !talkable.is_empty() {
                    talkable[(ch / 2) % talkable.len()]
                } else {
                    pick_channel(sc, ch)
                };
                let action = [
                    KeyAction::Down,
                    KeyAction::Up,
                    KeyAction::Latch,
                    KeyAction::Unlatch,
                ][a as usize];
                let want = if !state.sessions.contains_key(&s) {
                    Err(MixError::UnknownSession)
                } else if !state.may_talk(s, ch) {
                    Err(MixError::NotPermitted)
                } else {
                    let sm = state.sessions.get_mut(&s).unwrap();
                    match action {
                        KeyAction::Down => sm.down.insert(ch),
                        KeyAction::Up => sm.down.remove(&ch),
                        KeyAction::Latch => sm.latched.insert(ch),
                        KeyAction::Unlatch => sm.latched.remove(&ch),
                    };
                    Ok(())
                };
                prop_assert_eq!(mixer.key(s, ch, action), want);
            }
            Op::Listen {
                s,
                ch,
                on,
                level_db,
            } => {
                let (s, ch) = (pick_session(sc, s), pick_channel(sc, ch));
                let want = if !state.sessions.contains_key(&s) {
                    Err(MixError::UnknownSession)
                } else if !state.may_listen(s, ch) {
                    Err(MixError::NotPermitted)
                } else {
                    let sm = state.sessions.get_mut(&s).unwrap();
                    if on {
                        sm.listen.insert(ch, level_db);
                        sm.overridden.insert(ch);
                    } else {
                        sm.listen.remove(&ch);
                    }
                    Ok(())
                };
                prop_assert_eq!(mixer.listen(s, ch, on, level_db), want);
            }
            Op::CallStart { a, b } => {
                let a = pick_session(sc, a);
                // 40% of the time call someone `a` could also reach on a channel, so call and channel
                // routes meet on one pair; otherwise any session.
                let reachable: Vec<SessionId> = state
                    .sessions
                    .keys()
                    .copied()
                    .filter(|&l| {
                        l != a
                            && state
                                .cfg
                                .channels
                                .iter()
                                .any(|c| state.may_talk(a, c.id) && state.may_listen(l, c.id))
                    })
                    .collect();
                let b = if b % 5 < 2 && !reachable.is_empty() {
                    reachable[b % reachable.len()]
                } else {
                    pick_session(sc, b)
                };
                let got = mixer.call_start(a, b);
                if !state.sessions.contains_key(&a) || !state.sessions.contains_key(&b) {
                    prop_assert_eq!(got, Err(MixError::UnknownSession));
                } else if state.is_self(a, b)
                    || state
                        .calls
                        .values()
                        .any(|c| (c.from == a && c.to == b) || (c.from == b && c.to == a))
                    || state.calls_count(a) >= 4
                    || state.calls_count(b) >= 4
                {
                    prop_assert_eq!(got, Err(MixError::NotPermitted));
                } else {
                    let Ok(id) = got else {
                        return Err(TestCaseError::fail(format!(
                            "call_start({a}, {b}) = {got:?}, want Ok"
                        )));
                    };
                    prop_assert!(
                        !state.calls.contains_key(&id),
                        "call id {} reused while live",
                        id
                    );
                    state.calls.insert(
                        id,
                        CallModel {
                            from: a,
                            to: b,
                            active: false,
                            from_key: false,
                            to_key: false,
                        },
                    );
                    issued.push(id);
                }
            }
            Op::CallAnswer { s, c } | Op::CallEnd { s, c } | Op::CallKey { s, c, .. } => {
                // The call first: mostly issued ids (live or ended), sometimes one never issued.
                let c = if issued.is_empty() || c % 8 == 7 {
                    77_777
                } else {
                    issued[c % issued.len()]
                };
                // Then the session: for a live call, one of its two parties 80% of the time, else
                // any session (including unknown).
                let s = match state.calls.get(&c) {
                    Some(call) if s % 10 < 8 => {
                        if (s / 10) % 2 == 0 {
                            call.from
                        } else {
                            call.to
                        }
                    }
                    _ => pick_session(sc, s),
                };
                let mut want = check_call(&state, s, c);
                match *op {
                    Op::CallAnswer { .. } => {
                        if want.is_ok() {
                            if state.calls[&c].to == s {
                                state.calls.get_mut(&c).unwrap().active = true;
                            } else {
                                want = Err(MixError::NotPermitted);
                            }
                        }
                        prop_assert_eq!(mixer.call_answer(s, c), want);
                    }
                    Op::CallEnd { .. } => {
                        if want.is_ok() {
                            state.calls.remove(&c);
                        }
                        prop_assert_eq!(mixer.call_end(s, c), want);
                    }
                    Op::CallKey { down, .. } => {
                        if want.is_ok() {
                            let call = state.calls.get_mut(&c).unwrap();
                            if call.from == s {
                                call.from_key = down;
                            } else {
                                call.to_key = down;
                            }
                        }
                        prop_assert_eq!(mixer.call_key(s, c, down), want);
                    }
                    _ => unreachable!(),
                }
            }
            Op::Remove { s } => {
                let s = pick_session(sc, s);
                mixer.remove_session(s);
                leave(&mut state, s);
            }
            Op::Rejoin { s } => {
                let i = s % sc.sessions.len();
                let sid = session_id(i);
                if !state.sessions.contains_key(&sid) {
                    let member = member_id(sc.sessions[i] % sc.members.len());
                    let got = mixer.add_session(sid, &member).map(|_| ());
                    prop_assert_eq!(got, join(&mut state, sid, &member));
                }
            }
            Op::Config => {
                which = 1 - which;
                let new = cfgs[which].clone();
                // Sessions whose member is gone leave (ending their calls).
                let gone: Vec<SessionId> = state
                    .sessions
                    .iter()
                    .filter(|(_, sm)| !new.members.iter().any(|m| m.id == sm.member))
                    .map(|(&s, _)| s)
                    .collect();
                for &s in &gone {
                    leave(&mut state, s);
                }
                // Remaining sessions: keys and listens the new config no longer allows are dropped;
                // channels newly allowed to listen start listening at the assign's level, as on join;
                // listens the session never set itself take the new assign level.
                let old = std::mem::replace(&mut state.cfg, new);
                let old_state = State {
                    cfg: old,
                    sessions: BTreeMap::new(),
                    calls: BTreeMap::new(),
                };
                let ids: Vec<SessionId> = state.sessions.keys().copied().collect();
                for s in ids {
                    let member = state.sessions[&s].member.clone();
                    let new_assigns = state.member(&member).unwrap().assigns.clone();
                    let old_listen: BTreeSet<ChannelId> = old_state
                        .member(&member)
                        .map(|m| {
                            m.assigns
                                .iter()
                                .filter(|a| a.listen)
                                .map(|a| a.channel)
                                .collect()
                        })
                        .unwrap_or_default();
                    let talk =
                        |ch: &ChannelId| new_assigns.iter().any(|a| a.channel == *ch && a.talk);
                    let listen =
                        |ch: &ChannelId| new_assigns.iter().any(|a| a.channel == *ch && a.listen);
                    let sm = state.sessions.get_mut(&s).unwrap();
                    sm.down.retain(talk);
                    sm.latched.retain(talk);
                    sm.listen.retain(|ch, _| listen(ch));
                    sm.overridden.retain(listen);
                    for (ch, level) in sm.listen.iter_mut() {
                        if !sm.overridden.contains(ch) {
                            *level = new_assigns
                                .iter()
                                .find(|a| a.channel == *ch)
                                .unwrap()
                                .level_db;
                        }
                    }
                    for a in new_assigns
                        .iter()
                        .filter(|a| a.listen && !old_listen.contains(&a.channel))
                    {
                        sm.listen.insert(a.channel, a.level_db);
                    }
                }
                prop_assert_eq!(mixer.apply_config(&state.cfg), gone);
            }
        }
    }

    // Transmit and talking state agree with the rules.
    let live: Vec<SessionId> = state.sessions.keys().copied().collect();
    for &s in &live {
        prop_assert_eq!(
            mixer.is_transmitting(s),
            state.transmitting(s),
            "is_transmitting({})",
            s
        );
    }
    let mut want_talking = Vec::new();
    for c in &state.cfg.channels {
        let talkers: Vec<SessionId> = live
            .iter()
            .copied()
            .filter(|&s| state.talks_on(s, c.id))
            .collect();
        if !talkers.is_empty() {
            want_talking.push((c.id, talkers));
        }
    }
    prop_assert_eq!(mixer.talking(), want_talking);

    // Coverage: how often the final check reaches call routes.
    let mut any_call = false;
    let mut call_and_channel = false;
    let mut call_louder = false;
    let mut channel_louder = false;
    for &l in &live {
        for &t in &live {
            if state.is_self(l, t) || !state.call_carries(l, t) {
                continue;
            }
            any_call = true;
            let best_channel = state
                .cfg
                .channels
                .iter()
                .filter(|c| state.talks_on(t, c.id) && state.listens_on(l, c.id))
                .map(|c| state.sessions[&l].listen[&c.id])
                .fold(None, |b: Option<f32>, db| Some(b.map_or(db, |b| b.max(db))));
            if let Some(db) = best_channel {
                call_and_channel = true;
                if db < 0.0 {
                    call_louder = true;
                } else if db > 0.0 {
                    channel_louder = true;
                }
            }
        }
    }
    for (hit, counter) in [
        (any_call, &COVER_CALL),
        (call_and_channel, &COVER_CALL_AND_CHANNEL),
        (call_louder, &COVER_CALL_LOUDER),
        (channel_louder, &COVER_CHANNEL_LOUDER),
    ] {
        if hit {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    }

    // The isolation property: each talker alone, every listener.
    let mut out = HashMap::new();
    for &t in live.iter().chain(std::iter::once(&UNKNOWN_SESSION)) {
        let inputs = HashMap::from([(t, [0.25f32; FRAME])]);
        mixer.mix(&inputs, &mut out);
        let mut keys: Vec<SessionId> = out.keys().copied().collect();
        keys.sort();
        prop_assert_eq!(&keys, &live, "output sessions");
        for &l in &live {
            let heard = out[&l].iter().any(|s| s.abs() > 1e-6);
            prop_assert_eq!(
                heard,
                reference_hears(&state, l, t),
                "talker {} listener {}",
                t,
                l
            );
            if t != UNKNOWN_SESSION {
                let want = reference_loudest_gain(&state, l, t).map_or(0.0, |g| 0.25 * g);
                let got = peak(&out[&l]);
                prop_assert!(
                    (got - want).abs() <= 1e-6,
                    "talker {} listener {}: peak {} want {}",
                    t,
                    l,
                    got,
                    want
                );
            }
        }
    }
    Ok(())
}

#[test]
fn nobody_hears_what_they_are_not_assigned() {
    use proptest::test_runner::{Config, TestRunner};
    use std::cell::Cell;

    const CASES: u32 = 10_000;
    let cases = Cell::new(0u32);
    let mut runner = TestRunner::new(Config {
        cases: CASES,
        failure_persistence: None,
        ..Config::default()
    });
    let result = runner.run(&scenario(), |sc| {
        cases.set(cases.get() + 1);
        run(&sc)
    });
    if let Err(e) = result {
        panic!("{e}");
    }
    // Every generated case runs (nothing is filtered), so this counts real cases, not attempts.
    assert!(cases.get() >= CASES, "only {} cases ran", cases.get());
    println!("isolation: {} cases passed", cases.get());
    println!(
        "coverage (cases): active call carrying voice {}; call and channel route on one pair {}; call louder than channel {}; channel louder than call {}",
        COVER_CALL.load(Ordering::Relaxed),
        COVER_CALL_AND_CHANNEL.load(Ordering::Relaxed),
        COVER_CALL_LOUDER.load(Ordering::Relaxed),
        COVER_CHANNEL_LOUDER.load(Ordering::Relaxed),
    );
}
