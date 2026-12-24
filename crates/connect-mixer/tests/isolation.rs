//! Isolation proof: for random shows, sessions, keys, listens, calls, feeds, IFBs and config changes,
//! every listener hears a lone talker (and a lone feed publisher) exactly when the spec's rules say
//! so, at the loudest route's gain (for a feed: its listen level times the settled IFB duck).
//!
//! The model below is a plain transcription of the rules in the phase 0 Task 4 brief and the phase 1
//! Task 1 brief (spec sections 6-7). It never calls mixer internals; the mixer is only driven
//! through its public API and compared.

mod common;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use connect_mixer::{FRAME, MixError, Mixer};
use connect_proto::{
    Assign, CallId, ChannelId, FeedAssign, FeedId, IfbId, KeyAction, MemberConfig, SessionId,
    ShowConfig,
};
use proptest::prelude::*;

const UNKNOWN_SESSION: SessionId = 999_999;
const UNKNOWN_CHANNEL: ChannelId = 200;
const UNKNOWN_FEED: FeedId = 65;
const UNKNOWN_IFB: IfbId = 33;
/// Most feeds and IFBs a generated show has.
const FEED_SLOTS: usize = 4;
const IFB_SLOTS: usize = 3;

// Cases in which the final check reached each kind of call route.
static COVER_CALL: AtomicUsize = AtomicUsize::new(0);
static COVER_CALL_AND_CHANNEL: AtomicUsize = AtomicUsize::new(0);
static COVER_CALL_LOUDER: AtomicUsize = AtomicUsize::new(0);
static COVER_CHANNEL_LOUDER: AtomicUsize = AtomicUsize::new(0);
// Cases in which the final check reached each feed / IFB path.
static COVER_FEED_HEARD: AtomicUsize = AtomicUsize::new(0);
static COVER_FEED_DUCKED: AtomicUsize = AtomicUsize::new(0);
static COVER_FEED_ASSIGNED_NOT_HEARD: AtomicUsize = AtomicUsize::new(0);
static COVER_FEED_SELF_BLOCKED: AtomicUsize = AtomicUsize::new(0);
static COVER_IFB_ROUTE: AtomicUsize = AtomicUsize::new(0);
static COVER_IFB_AND_CHANNEL: AtomicUsize = AtomicUsize::new(0);
static COVER_IFB_SELF_BLOCKED: AtomicUsize = AtomicUsize::new(0);
static COVER_BUSY: AtomicUsize = AtomicUsize::new(0);
static COVER_FEED_SWITCH: AtomicUsize = AtomicUsize::new(0);
static COVER_DUCK_SELF_ONLY: AtomicUsize = AtomicUsize::new(0);
static COVER_PUBLISH_REVOKED: AtomicUsize = AtomicUsize::new(0);
static COVER_IFB_KEY_REVOKED: AtomicUsize = AtomicUsize::new(0);

// ---------------------------------------------------------------- scenario generation

#[derive(Clone, Debug)]
struct AssignSpec {
    talk: bool,
    listen: bool,
    level_db: f32,
    pan: f32,
}

/// The parts of a member's config that can change between the two configs.
#[derive(Clone, Debug)]
struct Grants {
    /// One slot per show channel (by index); `None` = no assign.
    assigns: Vec<Option<AssignSpec>>,
    /// One slot per show feed (by index): `(level_db, pan)`; `None` = no feed assign.
    feeds: Vec<Option<(f32, f32)>>,
    /// One slot per show IFB (by index): may key it.
    ifb_talk: Vec<bool>,
}

#[derive(Clone, Debug)]
struct MemberSpec {
    person: bool,
    grants: Grants,
}

/// A feed (or IFB): its id, its publisher (talent) member index in each config, and whether it
/// is still in the second config.
#[derive(Clone, Debug)]
struct RouteSpec {
    id: u16,
    owner: usize,
    owner2: usize,
    present2: bool,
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
    IfbKey {
        s: usize,
        i: usize,
        a: u8,
    },
    FeedListen {
        s: usize,
        f: usize,
        on: bool,
        level_db: f32,
        pan: f32,
    },
    FeedPublish {
        s: usize,
        f: usize,
        on: bool,
    },
    /// Alternate between the first and second config.
    Config,
}

#[derive(Clone, Debug)]
struct Scenario {
    channels: Vec<ChannelId>,
    feeds: Vec<RouteSpec>,
    ifbs: Vec<RouteSpec>,
    /// `ifb_duck_db` of each config.
    duck_db: [f32; 2],
    members: Vec<MemberSpec>,
    /// Second config: new grants per member and whether the member survives.
    members2: Vec<(Grants, bool)>,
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

/// Feed listen levels and pans from the client: in range, out of range (clamped) or NaN (assign).
fn client_level() -> impl Strategy<Value = f32> {
    prop_oneof![8 => level(), 1 => Just(f32::NAN), 1 => Just(-90.0f32), 1 => Just(12.0f32)]
}

fn client_pan() -> impl Strategy<Value = f32> {
    prop_oneof![8 => pan(), 1 => Just(f32::NAN), 1 => Just(-3.0f32), 1 => Just(2.0f32)]
}

fn duck_db() -> impl Strategy<Value = f32> {
    prop_oneof![Just(-12.0f32), Just(-40.0), Just(0.0), -40.0f32..=0.0]
}

fn grants() -> impl Strategy<Value = Grants> {
    (
        proptest::collection::vec(assign_spec(), 8),
        proptest::collection::vec(
            proptest::option::weighted(0.6, (level(), pan())),
            FEED_SLOTS,
        ),
        proptest::collection::vec(proptest::bool::weighted(0.5), IFB_SLOTS),
    )
        .prop_map(|(assigns, feeds, ifb_talk)| Grants {
            assigns,
            feeds,
            ifb_talk,
        })
}

fn routes(max_id: u16, slots: usize) -> impl Strategy<Value = Vec<RouteSpec>> {
    (
        proptest::sample::subsequence((1..=max_id).collect::<Vec<_>>(), 0..=slots),
        proptest::collection::vec(
            (0usize..12, 0usize..12, proptest::bool::weighted(0.85)),
            slots,
        ),
    )
        .prop_map(|(ids, owners)| {
            ids.into_iter()
                .zip(owners)
                .map(|(id, (owner, owner2, present2))| RouteSpec {
                    id,
                    owner,
                    owner2,
                    present2,
                })
                .collect()
        })
}

fn op() -> impl Strategy<Value = Op> {
    let i = 0usize..64;
    prop_oneof![
        5 => (i.clone(), i.clone(), 0u8..4).prop_map(|(s, i, a)| Op::IfbKey { s, i, a }),
        3 => (i.clone(), i.clone(), any::<bool>(), client_level(), client_pan())
            .prop_map(|(s, f, on, level_db, pan)| Op::FeedListen { s, f, on, level_db, pan }),
        5 => (i.clone(), i.clone(), proptest::bool::weighted(0.8))
            .prop_map(|(s, f, on)| Op::FeedPublish { s, f, on }),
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
    let member =
        (any::<bool>(), grants()).prop_map(|(person, grants)| MemberSpec { person, grants });
    let member2 = (grants(), proptest::bool::weighted(0.85));
    (
        (
            channels,
            routes(64, FEED_SLOTS),
            routes(32, IFB_SLOTS),
            duck_db(),
            duck_db(),
        ),
        proptest::collection::vec(member, 1..=12),
        proptest::collection::vec(member2, 12),
        proptest::collection::vec(0usize..12, 1..=16),
        proptest::collection::vec(op(), 0..=128),
    )
        .prop_map(
            |((channels, feeds, ifbs, duck1, duck2), members, members2, sessions, ops)| Scenario {
                channels,
                feeds,
                ifbs,
                duck_db: [duck1, duck2],
                members,
                members2,
                sessions,
                ops,
            },
        )
}

fn member_id(i: usize) -> String {
    format!("mb_{i:02}")
}

/// Whether member `i` is in the given config.
fn member_present(sc: &Scenario, i: usize, second: bool) -> bool {
    i < sc.members.len() && (!second || sc.members2[i].1)
}

/// The feeds (or IFBs) of one config as `(slot, id, owner member index)`: a route whose owner is
/// not in the config is left out, so every generated config is valid.
fn present_routes(sc: &Scenario, list: &[RouteSpec], second: bool) -> Vec<(usize, u16, usize)> {
    list.iter()
        .enumerate()
        .filter_map(|(slot, r)| {
            let owner = if second { r.owner2 } else { r.owner } % sc.members.len();
            let present = (!second || r.present2) && member_present(sc, owner, second);
            present.then_some((slot, r.id, owner))
        })
        .collect()
}

fn build_config(sc: &Scenario, second: bool) -> ShowConfig {
    let feeds = present_routes(sc, &sc.feeds, second);
    let ifbs = present_routes(sc, &sc.ifbs, second);
    let mut members = Vec::new();
    for (i, m) in sc.members.iter().enumerate() {
        let grants = if second {
            if !sc.members2[i].1 {
                continue;
            }
            &sc.members2[i].0
        } else {
            &m.grants
        };
        let assigns = sc
            .channels
            .iter()
            .zip(&grants.assigns)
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
        let mut mc = if m.person {
            person(&id, assigns)
        } else {
            guest(&id, assigns)
        };
        mc.feeds = feeds
            .iter()
            .filter_map(|&(slot, feed, _)| {
                grants.feeds[slot].map(|(level_db, pan)| FeedAssign {
                    feed,
                    level_db,
                    pan,
                })
            })
            .collect();
        mc.ifb_talk = ifbs
            .iter()
            .filter(|&&(slot, _, _)| grants.ifb_talk[slot])
            .map(|&(_, ifb, _)| ifb)
            .collect();
        members.push(mc);
    }
    let mut cfg = show(&sc.channels, members);
    cfg.feeds = feeds
        .iter()
        .map(|&(_, id, owner)| feed(id, &member_id(owner)))
        .collect();
    cfg.ifbs = ifbs
        .iter()
        .map(|&(_, id, owner)| ifb(id, &member_id(owner)))
        .collect();
    cfg.ifb_duck_db = sc.duck_db[second as usize];
    cfg.version = if second { 2 } else { 1 };
    assert_eq!(connect_proto::validate(&cfg), Ok(()), "generated config");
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
    ifb_down: BTreeSet<IfbId>,
    ifb_latched: BTreeSet<IfbId>,
    /// Feeds this session listens to, with its level (dB) and pan.
    feed_listen: BTreeMap<FeedId, (f32, f32)>,
    /// Feeds whose level and pan the session set itself with `feed_listen`.
    feed_overridden: BTreeSet<FeedId>,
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
    /// The session publishing each feed.
    publishers: BTreeMap<FeedId, SessionId>,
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

    /// The session's member's feed assign for `f`, if the show has feed `f`.
    fn feed_assign(&self, s: SessionId, f: FeedId) -> Option<&FeedAssign> {
        if !self.cfg.feeds.iter().any(|x| x.id == f) {
            return None;
        }
        let member = self.member(&self.sessions.get(&s)?.member)?;
        member.feeds.iter().find(|a| a.feed == f)
    }

    /// The session's member is feed `f`'s publisher.
    fn may_publish(&self, s: SessionId, f: FeedId) -> bool {
        let Some(sm) = self.sessions.get(&s) else {
            return false;
        };
        self.cfg
            .feeds
            .iter()
            .any(|x| x.id == f && x.publisher == sm.member)
    }

    /// The show has IFB `i` and the session's member has it in `ifb_talk`.
    fn may_key_ifb(&self, s: SessionId, i: IfbId) -> bool {
        let Some(sm) = self.sessions.get(&s) else {
            return false;
        };
        self.cfg.ifbs.iter().any(|x| x.id == i)
            && self
                .member(&sm.member)
                .is_some_and(|m| m.ifb_talk.contains(&i))
    }

    /// Talker `t` keys IFB `i`: permitted, and its key is down or latched.
    fn keys_ifb(&self, t: SessionId, i: IfbId) -> bool {
        let Some(s) = self.sessions.get(&t) else {
            return false;
        };
        self.may_key_ifb(t, i) && (s.ifb_down.contains(&i) || s.ifb_latched.contains(&i))
    }

    /// `l`'s member is IFB `i`'s talent.
    fn is_talent(&self, l: SessionId, i: IfbId) -> bool {
        let Some(sm) = self.sessions.get(&l) else {
            return false;
        };
        self.cfg
            .ifbs
            .iter()
            .any(|x| x.id == i && x.talent == sm.member)
    }

    /// An IFB route from `t` into `l`'s ear (self not excluded here).
    fn ifb_carries(&self, l: SessionId, t: SessionId) -> bool {
        self.cfg
            .ifbs
            .iter()
            .any(|i| self.is_talent(l, i.id) && self.keys_ifb(t, i.id))
    }

    /// A session that is not `l`'s self (same session, or same Person member) keys an IFB whose
    /// talent is `l`'s member: the voice route's self rule.
    fn ducked(&self, l: SessionId) -> bool {
        self.cfg.ifbs.iter().any(|i| {
            self.is_talent(l, i.id)
                && self
                    .sessions
                    .keys()
                    .any(|&t| !self.is_self(l, t) && self.keys_ifb(t, i.id))
        })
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
        let ifb = self.cfg.ifbs.iter().any(|i| self.keys_ifb(s, i.id));
        keyed || call || ifb
    }
}

/// Listener `l` hears talker `t` iff `t` is not `l`'s self and some route joins them: a channel `t`
/// talks on (talk assign + key down or latched) that `l` listens on (listen assign + listening), an
/// active call between them with `t`'s call key down, or an IFB whose talent is `l`'s member that `t`
/// may key (in its member's `ifb_talk`) and keys (down or latched).
fn reference_hears(state: &State, l: SessionId, t: SessionId) -> bool {
    if state.is_self(l, t) {
        return false;
    }
    let channel_route = state
        .cfg
        .channels
        .iter()
        .any(|c| state.talks_on(t, c.id) && state.listens_on(l, c.id));
    channel_route || state.call_carries(l, t) || state.ifb_carries(l, t)
}

/// Linear gain of the loudest route from `t` to `l` (call and IFB routes are 0 dB), or `None`
/// with no route.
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
    if state.call_carries(l, t) || state.ifb_carries(l, t) {
        best = Some(best.map_or(1.0, |b| b.max(1.0)));
    }
    best
}

/// Listener `l` hears the feed input of session `p` iff `p` publishes a feed `f`, `l`'s member has a
/// feed assign for `f`, `l` listens to it, and `p` is not `l`'s self. Returns the expected linear
/// gain: the listen level, times the show's IFB duck when any session keys an IFB whose talent is
/// `l`'s member (the duck has settled: the mixer ran two ticks).
fn reference_hears_feed(state: &State, l: SessionId, p: SessionId) -> Option<f32> {
    if state.is_self(l, p) {
        return None;
    }
    let published: Vec<FeedId> = state
        .publishers
        .iter()
        .filter(|&(_, &s)| s == p)
        .map(|(&f, _)| f)
        .collect();
    assert!(published.len() <= 1, "one feed per session");
    let f = *published.first()?;
    state.feed_assign(l, f)?;
    let &(level_db, _) = state.sessions[&l].feed_listen.get(&f)?;
    let duck = if state.ducked(l) {
        10f32.powf(state.cfg.ifb_duck_db / 20.0)
    } else {
        1.0
    };
    Some(10f32.powf(level_db / 20.0) * duck)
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

fn pick_feed(sc: &Scenario, f: usize) -> FeedId {
    let i = f % (sc.feeds.len() + 1);
    if i == sc.feeds.len() {
        UNKNOWN_FEED
    } else {
        sc.feeds[i].id
    }
}

fn pick_ifb(sc: &Scenario, i: usize) -> IfbId {
    let n = i % (sc.ifbs.len() + 1);
    if n == sc.ifbs.len() {
        UNKNOWN_IFB
    } else {
        sc.ifbs[n].id
    }
}

/// A client level: clamped to `-60..=6`; NaN = `fallback`.
fn clamp_level(db: f32, fallback: f32) -> f32 {
    if db.is_nan() {
        fallback
    } else {
        db.clamp(-60.0, 6.0)
    }
}

/// A client pan: clamped to `-1..=1`; NaN = `fallback`.
fn clamp_pan(pan: f32, fallback: f32) -> f32 {
    if pan.is_nan() {
        fallback
    } else {
        pan.clamp(-1.0, 1.0)
    }
}

/// Joining listens to every channel with a listen assign and every assigned feed, at the assign's
/// level (and, for feeds, pan).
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
    let feed_listen = m
        .feeds
        .iter()
        .map(|a| (a.feed, (a.level_db, a.pan)))
        .collect();
    state.sessions.insert(
        s,
        SessionModel {
            member: member.to_string(),
            listen,
            feed_listen,
            ..Default::default()
        },
    );
    Ok(())
}

/// Leaving ends the session's calls and releases its IFB keys (they go with it) and its feed.
fn leave(state: &mut State, s: SessionId) {
    state.sessions.remove(&s);
    state.calls.retain(|_, c| c.from != s && c.to != s);
    state.publishers.retain(|_, &mut p| p != s);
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
        publishers: BTreeMap::new(),
    };
    let mut issued: Vec<CallId> = Vec::new();
    let mut busy = false;
    let mut switched = false;
    let mut publish_revoked = false;
    let mut ifb_key_revoked = false;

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
            Op::IfbKey { s, i, a } => {
                let s = pick_session(sc, s);
                // Half the time an IFB the session may key; otherwise any (or unknown).
                let keyable: Vec<IfbId> = sc
                    .ifbs
                    .iter()
                    .map(|r| r.id)
                    .filter(|&id| state.may_key_ifb(s, id))
                    .collect();
                let i = if i % 2 == 0 && !keyable.is_empty() {
                    keyable[(i / 2) % keyable.len()]
                } else {
                    pick_ifb(sc, i)
                };
                let action = [
                    KeyAction::Down,
                    KeyAction::Up,
                    KeyAction::Latch,
                    KeyAction::Unlatch,
                ][a as usize];
                let want = if !state.sessions.contains_key(&s) {
                    Err(MixError::UnknownSession)
                } else if !state.may_key_ifb(s, i) {
                    Err(MixError::NotPermitted)
                } else {
                    let sm = state.sessions.get_mut(&s).unwrap();
                    match action {
                        KeyAction::Down => sm.ifb_down.insert(i),
                        KeyAction::Up => sm.ifb_down.remove(&i),
                        KeyAction::Latch => sm.ifb_latched.insert(i),
                        KeyAction::Unlatch => sm.ifb_latched.remove(&i),
                    };
                    Ok(())
                };
                prop_assert_eq!(mixer.ifb_key(s, i, action), want);
            }
            Op::FeedListen {
                s,
                f,
                on,
                level_db,
                pan,
            } => {
                let (s, f) = (pick_session(sc, s), pick_feed(sc, f));
                let want = if !state.sessions.contains_key(&s) {
                    Err(MixError::UnknownSession)
                } else if let Some(a) = state.feed_assign(s, f).cloned() {
                    let sm = state.sessions.get_mut(&s).unwrap();
                    if on {
                        sm.feed_listen.insert(
                            f,
                            (clamp_level(level_db, a.level_db), clamp_pan(pan, a.pan)),
                        );
                        sm.feed_overridden.insert(f);
                    } else {
                        sm.feed_listen.remove(&f);
                    }
                    Ok(())
                } else {
                    Err(MixError::NotPermitted)
                };
                prop_assert_eq!(mixer.feed_listen(s, f, on, level_db, pan), want);
            }
            Op::FeedPublish { s, f, on } => {
                // Mostly a session whose member publishes some feed, so publishing happens.
                let publishers: Vec<SessionId> = state
                    .sessions
                    .keys()
                    .copied()
                    .filter(|&x| sc.feeds.iter().any(|r| state.may_publish(x, r.id)))
                    .collect();
                let s = if s % 4 != 3 && !publishers.is_empty() {
                    publishers[s % publishers.len()]
                } else {
                    pick_session(sc, s)
                };
                // Half the time a feed this session's member publishes.
                let own: Vec<FeedId> = sc
                    .feeds
                    .iter()
                    .map(|r| r.id)
                    .filter(|&id| state.may_publish(s, id))
                    .collect();
                let f = if f % 2 == 0 && !own.is_empty() {
                    own[(f / 2) % own.len()]
                } else {
                    pick_feed(sc, f)
                };
                let want = if !state.sessions.contains_key(&s) {
                    Err(MixError::UnknownSession)
                } else if !state.may_publish(s, f) {
                    Err(MixError::NotPermitted)
                } else if on {
                    // Busy only while another session holds this feed; publishing a different
                    // feed releases the one this session published (one feed track per session).
                    if state.publishers.get(&f).is_some_and(|&p| p != s) {
                        Err(MixError::Busy)
                    } else {
                        switched |= state.publishers.iter().any(|(&g, &p)| p == s && g != f);
                        state.publishers.retain(|_, &mut p| p != s);
                        state.publishers.insert(f, s);
                        Ok(())
                    }
                } else {
                    if state.publishers.get(&f) == Some(&s) {
                        state.publishers.remove(&f);
                    }
                    Ok(())
                };
                busy |= want == Err(MixError::Busy);
                prop_assert_eq!(mixer.feed_publish(s, f, on), want);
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
                    publishers: BTreeMap::new(),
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

                    // IFB keys the member may no longer key are dropped.
                    let before = sm.ifb_down.len() + sm.ifb_latched.len();
                    let new_member = state.member(&member).unwrap().clone();
                    let new_ifbs: BTreeSet<IfbId> = state
                        .cfg
                        .ifbs
                        .iter()
                        .map(|i| i.id)
                        .filter(|id| new_member.ifb_talk.contains(id))
                        .collect();
                    let sm = state.sessions.get_mut(&s).unwrap();
                    sm.ifb_down.retain(|i| new_ifbs.contains(i));
                    sm.ifb_latched.retain(|i| new_ifbs.contains(i));
                    ifb_key_revoked |= sm.ifb_down.len() + sm.ifb_latched.len() < before;

                    // Feed listens without a feed assign are dropped; listens the session never
                    // set itself follow the new assign's level and pan; newly assigned feeds start
                    // listening at the assign's level and pan.
                    let new_feeds: BTreeMap<FeedId, FeedAssign> = new_member
                        .feeds
                        .iter()
                        .filter(|a| state.cfg.feeds.iter().any(|f| f.id == a.feed))
                        .map(|a| (a.feed, a.clone()))
                        .collect();
                    let old_feeds: BTreeSet<FeedId> = old_state
                        .member(&member)
                        .map(|m| {
                            m.feeds
                                .iter()
                                .filter(|a| old_state.cfg.feeds.iter().any(|f| f.id == a.feed))
                                .map(|a| a.feed)
                                .collect()
                        })
                        .unwrap_or_default();
                    let sm = state.sessions.get_mut(&s).unwrap();
                    sm.feed_listen.retain(|f, _| new_feeds.contains_key(f));
                    sm.feed_overridden.retain(|f| new_feeds.contains_key(f));
                    for (f, v) in sm.feed_listen.iter_mut() {
                        if !sm.feed_overridden.contains(f) {
                            *v = (new_feeds[f].level_db, new_feeds[f].pan);
                        }
                    }
                    for (f, a) in &new_feeds {
                        if !old_feeds.contains(f) {
                            sm.feed_listen.insert(*f, (a.level_db, a.pan));
                        }
                    }
                }
                // A publisher whose member is no longer the feed's publisher stops publishing.
                let before = state.publishers.len();
                let keep: BTreeMap<FeedId, SessionId> = state
                    .publishers
                    .iter()
                    .filter(|&(&f, &p)| state.may_publish(p, f))
                    .map(|(&f, &p)| (f, p))
                    .collect();
                state.publishers = keep;
                publish_revoked |= state.publishers.len() < before;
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
    let mut want_ifbs = Vec::new();
    let mut ifb_ids: Vec<IfbId> = state.cfg.ifbs.iter().map(|i| i.id).collect();
    ifb_ids.sort_unstable();
    for i in ifb_ids {
        let talkers: Vec<SessionId> = live
            .iter()
            .copied()
            .filter(|&s| state.keys_ifb(s, i))
            .collect();
        if !talkers.is_empty() {
            want_ifbs.push((i, talkers));
        }
    }
    let talking = mixer.talking();
    prop_assert_eq!(talking.channels, want_talking);
    prop_assert_eq!(talking.ifbs, want_ifbs);
    let want_publishers: Vec<(FeedId, SessionId)> =
        state.publishers.iter().map(|(&f, &s)| (f, s)).collect();
    prop_assert_eq!(mixer.feed_publishers(), want_publishers);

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
    let mut ifb_route = false;
    let mut ifb_and_channel = false;
    let mut ifb_self_blocked = false;
    let mut feed_heard = false;
    let mut feed_ducked = false;
    let mut feed_assigned_not_heard = false;
    let mut feed_self_blocked = false;
    // Only the listener's own self keys an IFB to its member: no duck.
    let duck_self_only =
        live.iter().any(|&l| {
            !state.ducked(l)
                && state.cfg.ifbs.iter().any(|i| {
                    state.is_talent(l, i.id) && live.iter().any(|&t| state.keys_ifb(t, i.id))
                })
        });
    for &l in &live {
        for &t in &live {
            if state.ifb_carries(l, t) {
                if state.is_self(l, t) {
                    ifb_self_blocked = true;
                } else {
                    ifb_route = true;
                    ifb_and_channel |= state
                        .cfg
                        .channels
                        .iter()
                        .any(|c| state.talks_on(t, c.id) && state.listens_on(l, c.id));
                }
            }
            for (&f, &p) in &state.publishers {
                if p != t || state.feed_assign(l, f).is_none() {
                    continue;
                }
                if state.is_self(l, p) {
                    feed_self_blocked = true;
                } else if reference_hears_feed(&state, l, p).is_some() {
                    feed_heard = true;
                    feed_ducked |= state.ducked(l) && state.cfg.ifb_duck_db < 0.0;
                } else {
                    feed_assigned_not_heard = true;
                }
            }
        }
    }
    for (hit, counter) in [
        (any_call, &COVER_CALL),
        (call_and_channel, &COVER_CALL_AND_CHANNEL),
        (call_louder, &COVER_CALL_LOUDER),
        (channel_louder, &COVER_CHANNEL_LOUDER),
        (feed_heard, &COVER_FEED_HEARD),
        (feed_ducked, &COVER_FEED_DUCKED),
        (feed_assigned_not_heard, &COVER_FEED_ASSIGNED_NOT_HEARD),
        (feed_self_blocked, &COVER_FEED_SELF_BLOCKED),
        (ifb_route, &COVER_IFB_ROUTE),
        (ifb_and_channel, &COVER_IFB_AND_CHANNEL),
        (ifb_self_blocked, &COVER_IFB_SELF_BLOCKED),
        (duck_self_only, &COVER_DUCK_SELF_ONLY),
        (busy, &COVER_BUSY),
        (switched, &COVER_FEED_SWITCH),
        (publish_revoked, &COVER_PUBLISH_REVOKED),
        (ifb_key_revoked, &COVER_IFB_KEY_REVOKED),
    ] {
        if hit {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    }

    // The isolation property: each talker alone, every listener.
    let mut out = HashMap::new();
    let none: HashMap<SessionId, [f32; FRAME]> = HashMap::new();
    for &t in live.iter().chain(std::iter::once(&UNKNOWN_SESSION)) {
        let inputs = HashMap::from([(t, [0.25f32; FRAME])]);
        mixer.mix(&inputs, &none, &mut out);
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

    // The same for feeds: each session's feed input alone (no voice), every listener. Two ticks,
    // so the one-tick duck ramp has settled.
    for &p in live.iter().chain(std::iter::once(&UNKNOWN_SESSION)) {
        let feeds = HashMap::from([(p, [0.25f32; FRAME])]);
        mixer.mix(&none, &feeds, &mut out);
        mixer.mix(&none, &feeds, &mut out);
        for &l in &live {
            let got = peak(&out[&l]);
            match reference_hears_feed(&state, l, p) {
                Some(gain) => prop_assert!(
                    (got - 0.25 * gain).abs() <= 1e-4 && got > 1e-6,
                    "feed of {} listener {}: peak {} want {}",
                    p,
                    l,
                    got,
                    0.25 * gain
                ),
                None => prop_assert!(
                    got < 1e-6,
                    "feed of {} listener {}: heard {} but must not",
                    p,
                    l,
                    got
                ),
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
    println!(
        "coverage (cases): feed heard {}; feed heard ducked {}; feed assigned but not heard {}; publisher's own person assigned {}; IFB route {}; IFB and channel route on one pair {}; IFB to own person {}; duck keyed only by self {}; Busy {}; feed switch {}; publish revoked by config {}; IFB key revoked by config {}",
        COVER_FEED_HEARD.load(Ordering::Relaxed),
        COVER_FEED_DUCKED.load(Ordering::Relaxed),
        COVER_FEED_ASSIGNED_NOT_HEARD.load(Ordering::Relaxed),
        COVER_FEED_SELF_BLOCKED.load(Ordering::Relaxed),
        COVER_IFB_ROUTE.load(Ordering::Relaxed),
        COVER_IFB_AND_CHANNEL.load(Ordering::Relaxed),
        COVER_IFB_SELF_BLOCKED.load(Ordering::Relaxed),
        COVER_DUCK_SELF_ONLY.load(Ordering::Relaxed),
        COVER_BUSY.load(Ordering::Relaxed),
        COVER_FEED_SWITCH.load(Ordering::Relaxed),
        COVER_PUBLISH_REVOKED.load(Ordering::Relaxed),
        COVER_IFB_KEY_REVOKED.load(Ordering::Relaxed),
    );
    // Every new path is exercised, not just compiled.
    for (name, c) in [
        ("feed heard", &COVER_FEED_HEARD),
        ("feed ducked", &COVER_FEED_DUCKED),
        ("feed assigned not heard", &COVER_FEED_ASSIGNED_NOT_HEARD),
        ("feed self blocked", &COVER_FEED_SELF_BLOCKED),
        ("IFB route", &COVER_IFB_ROUTE),
        ("IFB and channel", &COVER_IFB_AND_CHANNEL),
        ("Busy", &COVER_BUSY),
        ("feed switch", &COVER_FEED_SWITCH),
        ("duck keyed only by self", &COVER_DUCK_SELF_ONLY),
        ("publish revoked", &COVER_PUBLISH_REVOKED),
        ("IFB key revoked", &COVER_IFB_KEY_REVOKED),
    ] {
        assert!(
            c.load(Ordering::Relaxed) >= 50,
            "{name} reached in only {} cases",
            c.load(Ordering::Relaxed)
        );
    }
}
