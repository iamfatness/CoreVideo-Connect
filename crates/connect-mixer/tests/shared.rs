//! Shared mixes (spec section 6: listeners whose mix would be identical share one encoder).
//!
//! Against the same mixer with sharing off, over random shows with channels, calls, program feeds,
//! IFBs (and their duck), all-talk keys, mic kills and rejoins:
//! - while no limiter works, every session gets exactly the same samples, and the same reply target;
//! - while limiters work, a session that joins a shared mix takes that mix's limiter state, so only
//!   the limiter gain may differ: every sample is still silent exactly when it is without sharing;
//! - the sessions on one shared mix carry exactly that mix's samples;
//! - a session's stream never switches onto a shared mix in use unless both its own output and the
//!   mix were under -50 dBFS for the previous `QUIET_TICKS` ticks, and a new shared mix only takes sessions
//!   whose stream it continues (or that had none).

mod common;

use std::collections::{BTreeMap, HashMap, HashSet};

use common::*;
use connect_mixer::{CEILING, FRAME, Mixer, Origin, QUIET_TICKS, Stream};
use connect_proto::{KeyAction, MemberConfig, SessionId};
use proptest::prelude::*;

/// -50 dBFS.
const QUIET: f32 = 0.003_162_278;

/// A small deterministic generator, so one proptest seed drives a whole scenario.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

const KEYS: [KeyAction; 4] = [
    KeyAction::Down,
    KeyAction::Up,
    KeyAction::Latch,
    KeyAction::Unlatch,
];

/// Drives `on` (sharing) and `off` (no sharing) identically and checks every tick. `loud` inputs
/// make the limiters work.
fn run(seed: u64, loud: bool) -> Result<(), TestCaseError> {
    let mut r = Rng(seed | 1);
    let channels: Vec<u16> = (1..=1 + r.below(3) as u16).collect();
    let n_members = 2 + r.below(8) as usize;
    let n_feeds = r.below(3) as u16;
    let n_ifbs = r.below(3) as u16;
    let mut members: Vec<MemberConfig> = (0..n_members)
        .map(|i| {
            let mut assigns = Vec::new();
            for &c in &channels {
                if r.chance(80) {
                    // Few distinct levels and pans, so listeners often share.
                    let level = [0.0, -6.0, 3.0][r.below(3) as usize];
                    let pan = [0.0, -0.5, 1.0][r.below(3) as usize];
                    assigns.push(assign(c, r.chance(70), r.chance(85), level, pan));
                }
            }
            let mut m = if r.chance(50) {
                person(&format!("m{i}"), assigns)
            } else {
                guest(&format!("m{i}"), assigns)
            };
            for f in 1..=n_feeds {
                if r.chance(70) {
                    let level = [0.0, -6.0][r.below(2) as usize];
                    m.feeds.push(feed_assign(f, level, 0.0));
                }
            }
            for b in 1..=n_ifbs {
                if r.chance(40) {
                    m.ifb_talk.push(b);
                }
            }
            m.controller = r.chance(30);
            m.all_talk = r.chance(30);
            m
        })
        .collect();
    let mut cfg = show(&channels, std::mem::take(&mut members));
    for f in 1..=n_feeds {
        cfg.feeds
            .push(feed(f, &format!("m{}", r.below(n_members as u64))));
    }
    for b in 1..=n_ifbs {
        cfg.ifbs
            .push(ifb(b, &format!("m{}", r.below(n_members as u64))));
    }
    let mut on = Mixer::new(&cfg);
    let mut off = Mixer::new(&cfg);
    off.set_sharing(false);
    let n_sessions = 2 + r.below(12) as u32;
    let join = |r: &mut Rng, on: &mut Mixer, off: &mut Mixer, s: SessionId| {
        // Several sessions per member: devices of one person.
        let m = format!("m{}", r.below(n_members as u64));
        let a = on.add_session(s, &m).is_ok();
        let b = off.add_session(s, &m).is_ok();
        assert_eq!(a, b);
    };
    for s in 0..n_sessions {
        join(&mut r, &mut on, &mut off, s);
    }
    let mut out_on = Out::new();
    let mut out_off = Out::new();
    let levels = if loud {
        [0.0, 0.2, 0.7]
    } else {
        // Under the limiter's ceiling even when every session talks and every feed plays at +3 dB.
        [0.0, 0.004, 0.012]
    };
    let mut level: BTreeMap<SessionId, f32> = BTreeMap::new();
    // Peaks of each session's output and each shared mix, newest last.
    let mut session_peaks: HashMap<SessionId, Vec<f32>> = HashMap::new();
    let mut mix_peaks: HashMap<u64, Vec<f32>> = HashMap::new();
    let mut streams: HashMap<SessionId, Stream> = HashMap::new();
    let mut had_stream: HashSet<SessionId> = HashSet::new();
    for tick in 0..80 {
        for _ in 0..r.below(4) {
            let s = r.below(n_sessions as u64) as u32;
            let ch = channels[r.below(channels.len() as u64) as usize];
            match r.below(11) {
                0 | 1 => {
                    let a = KEYS[r.below(4) as usize];
                    prop_assert_eq!(on.key(s, ch, a).is_ok(), off.key(s, ch, a).is_ok());
                }
                2 => {
                    let db = [-6.0, 0.0, f32::NAN][r.below(3) as usize];
                    let lis = r.chance(70);
                    prop_assert_eq!(
                        on.listen(s, ch, lis, db).is_ok(),
                        off.listen(s, ch, lis, db).is_ok()
                    );
                }
                3 => {
                    let to = r.below(n_sessions as u64) as u32;
                    if let (Ok(c), Ok(c2)) = (on.call_start(s, to), off.call_start(s, to)) {
                        prop_assert_eq!(c, c2);
                        let _ = (on.call_answer(to, c), off.call_answer(to, c));
                        let _ = (on.call_key(s, c, true), off.call_key(s, c, true));
                    }
                }
                4 => {
                    on.remove_session(s);
                    off.remove_session(s);
                    session_peaks.remove(&s);
                    had_stream.remove(&s);
                    streams.remove(&s);
                    join(&mut r, &mut on, &mut off, s);
                }
                5 if n_feeds > 0 => {
                    let f = 1 + r.below(n_feeds as u64) as u16;
                    let p = r.chance(80);
                    prop_assert_eq!(
                        on.feed_publish(s, f, p).is_ok(),
                        off.feed_publish(s, f, p).is_ok()
                    );
                }
                6 if n_feeds > 0 => {
                    let f = 1 + r.below(n_feeds as u64) as u16;
                    let lis = r.chance(70);
                    let db = [f32::NAN, -6.0, 3.0][r.below(3) as usize];
                    let pan = [f32::NAN, 0.5][r.below(2) as usize];
                    prop_assert_eq!(
                        on.feed_listen(s, f, lis, db, pan).is_ok(),
                        off.feed_listen(s, f, lis, db, pan).is_ok()
                    );
                }
                7 if n_ifbs > 0 => {
                    let b = 1 + r.below(n_ifbs as u64) as u16;
                    let a = KEYS[r.below(4) as usize];
                    prop_assert_eq!(on.ifb_key(s, b, a).is_ok(), off.ifb_key(s, b, a).is_ok());
                }
                8 => {
                    let a = KEYS[r.below(4) as usize];
                    prop_assert_eq!(on.all_talk(s, a).is_ok(), off.all_talk(s, a).is_ok());
                }
                9 => {
                    let t = r.below(n_sessions as u64) as u32;
                    prop_assert_eq!(on.mic_kill(s, t).is_ok(), off.mic_kill(s, t).is_ok());
                }
                _ => {
                    level.insert(s, levels[r.below(3) as usize]);
                }
            }
        }
        let frames = |phase: f32| -> HashMap<SessionId, [f32; FRAME]> {
            (0..n_sessions)
                .map(|s| {
                    let v = level.get(&s).copied().unwrap_or(levels[1]);
                    let mut f = [0.0f32; FRAME];
                    for (i, x) in f.iter_mut().enumerate() {
                        *x = v * (((tick * FRAME + i) as f32) * 0.07 + s as f32 + phase).sin();
                    }
                    (s, f)
                })
                .collect()
        };
        let (voice, feeds) = (frames(0.0), frames(1.3));
        on.mix(&voice, &feeds, &mut out_on);
        off.mix(&voice, &feeds, &mut out_off);
        prop_assert_eq!(out_on.len(), out_off.len());
        let live: HashSet<u64> = on.shared().map(|g| g.0).collect();
        for (s, a) in &out_on {
            let b = &out_off[s];
            if loud {
                prop_assert!(
                    a.iter()
                        .zip(b.iter())
                        .all(|(x, y)| (*x == 0.0) == (*y == 0.0) && x.abs() <= CEILING),
                    "seed {seed} tick {tick}: session {s} hears differently with sharing on"
                );
            } else {
                prop_assert!(
                    a == b,
                    "seed {seed} tick {tick}: session {s} differs with sharing on"
                );
            }
            prop_assert_eq!(on.reply_target(*s), off.reply_target(*s), "reply of {}", s);
            prop_assert_eq!(off.stream(*s), Some(Stream::Own));
            let now = on.stream(*s).unwrap();
            if let Stream::Shared(id) = now {
                prop_assert!(
                    on.shared_mix(id) == Some(a),
                    "session {s} is not its shared mix"
                );
            }
            // The switch rule.
            let before = streams.get(s).copied();
            if let (Stream::Shared(id), Some(before)) = (now, before)
                && before != now
                && had_stream.contains(s)
            {
                match mix_peaks.get(&id) {
                    Some(gp) => {
                        let sp = &session_peaks[s];
                        let n = QUIET_TICKS as usize;
                        prop_assert!(
                            sp.len() >= n
                                && gp.len() >= n
                                && sp[sp.len() - n..].iter().all(|&p| p < QUIET)
                                && gp[gp.len() - n..].iter().all(|&p| p < QUIET),
                            "seed {seed} tick {tick}: session {s} switched from {before:?} onto mix {id} above -50 dBFS: own {:?} mix {:?}",
                            &sp[sp.len().saturating_sub(3)..],
                            &gp[gp.len().saturating_sub(3)..]
                        );
                    }
                    None => {
                        let from = match before {
                            Stream::Own => Origin::Own(*s),
                            Stream::Shared(p) => Origin::Shared(p),
                        };
                        prop_assert_eq!(on.shared_origin(id), Some(from));
                    }
                }
            }
        }
        for (s, a) in &out_on {
            let p = session_peaks.entry(*s).or_default();
            p.push(peak(a));
            streams.insert(*s, on.stream(*s).unwrap());
            had_stream.insert(*s);
        }
        mix_peaks.retain(|id, _| live.contains(id));
        for (id, buf, _) in on.shared() {
            mix_peaks.entry(id).or_default().push(peak(buf));
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn sharing_never_changes_what_anyone_hears(seed in any::<u64>()) {
        run(seed, false)?;
    }

    #[test]
    fn sharing_with_limiting_changes_only_the_limiter_gain(seed in any::<u64>()) {
        run(seed, true)?;
    }
}

/// The load-test shape (one channel, everyone talks and listens, 1 in 10 keyed): the listeners
/// share one mix and each talker mixes alone, so 100 sessions need 11 encodes, not 100.
#[test]
fn load_shape_needs_one_mix_per_talker_plus_one() {
    let members = (0..100)
        .map(|i| guest(&format!("g{i}"), vec![both(1)]))
        .collect();
    let mut m = Mixer::new(&show(&[1], members));
    for i in 0..100u32 {
        m.add_session(i, &format!("g{i}")).unwrap();
    }
    let talkers: Vec<(SessionId, f32)> = (0..10u32).map(|t| (t * 10 + 9, 0.1)).collect();
    for &(t, _) in &talkers {
        m.key(t, 1, KeyAction::Latch).unwrap();
    }
    let out = tick(&mut m, &talkers);
    assert_eq!(out.len(), 100);
    let shared: Vec<_> = m.shared().collect();
    assert_eq!(shared.len(), 1, "one shared mix for every listener");
    assert_eq!(shared[0].2, 90);
    let own = (0..100u32)
        .filter(|&s| m.stream(s) == Some(Stream::Own))
        .count();
    assert_eq!(own, 10, "each talker hears everyone but itself");
}

/// A talker that stops while others still talk keeps its own mix (joining would switch its stream
/// under live audio); once the mix and its own output are silent for `QUIET_TICKS` ticks it joins.
#[test]
fn a_session_joins_a_busy_mix_only_in_silence() {
    let members = (0..4)
        .map(|i| guest(&format!("g{i}"), vec![both(1)]))
        .collect();
    let mut m = Mixer::new(&show(&[1], members));
    for i in 0..4u32 {
        m.add_session(i, &format!("g{i}")).unwrap();
    }
    m.key(0, 1, KeyAction::Latch).unwrap();
    m.key(3, 1, KeyAction::Latch).unwrap();
    tick(&mut m, &[(0, 0.3), (3, 0.3)]);
    let busy = m.stream(1);
    assert!(matches!(busy, Some(Stream::Shared(_))));
    assert_eq!(m.stream(3), Some(Stream::Own));
    // 3 unlatches while 0 still talks: its mix equals the shared one, but it stays alone.
    m.key(3, 1, KeyAction::Unlatch).unwrap();
    for _ in 0..5 {
        tick(&mut m, &[(0, 0.3), (3, 0.3)]);
        assert_eq!(m.stream(3), Some(Stream::Own));
    }
    // 0 stops: QUIET_TICKS silent ticks, then 3 joins.
    m.key(0, 1, KeyAction::Unlatch).unwrap();
    for _ in 0..QUIET_TICKS {
        tick(&mut m, &[]);
        assert_eq!(m.stream(3), Some(Stream::Own));
    }
    tick(&mut m, &[]);
    assert_eq!(m.stream(3), busy);
}

/// Feeds: listeners of the same feeds at the same levels share; the publisher's own person, a
/// ducked talent and an IFB talent mix alone.
#[test]
fn feeds_share_but_publisher_and_talent_mix_alone() {
    let mut members: Vec<MemberConfig> = (0..4)
        .map(|i| guest(&format!("g{i}"), vec![listen_only(1)]))
        .collect();
    for m in &mut members {
        m.feeds.push(feed_assign(1, 0.0, 0.0));
    }
    members[0].ifb_talk.push(1);
    let mut cfg = show(&[1], members);
    cfg.feeds.push(feed(1, "g1"));
    cfg.ifbs.push(ifb(1, "g2"));
    let mut m = Mixer::new(&cfg);
    for i in 0..4u32 {
        m.add_session(i, &format!("g{i}")).unwrap();
    }
    m.feed_publish(1, 1, true).unwrap();
    tick_feeds(&mut m, &[], &[(1, 0.2)]);
    assert_eq!(
        m.stream(1),
        Some(Stream::Own),
        "the publisher never hears its feed"
    );
    assert_eq!(m.stream(0), m.stream(2));
    assert_eq!(m.stream(0), m.stream(3));
    // An IFB to g2 ducks its feed: g2 mixes alone while keyed.
    m.ifb_key(0, 1, KeyAction::Latch).unwrap();
    tick_feeds(&mut m, &[(0, 0.2)], &[(1, 0.2)]);
    assert_eq!(m.stream(2), Some(Stream::Own));
    assert_ne!(m.stream(0), Some(Stream::Own));
}
