//! IFB: a keyed talker into one talent member's ear, ducking that talent's feeds.

mod common;

use common::*;
use connect_mixer::{FRAME, MixError, Mixer};
use connect_proto::{KeyAction, ShowConfig};

const DUCKED: f32 = 0.25 * 0.251_188_64; // 0.25 * 10^(-12/20)

/// IFB 1 goes to "talent"; "prod" may key it. "pub" publishes feed 1, which "talent" and "other"
/// hear at 0 dB centre. Channel 1: prod talks, talent and other listen.
fn cfg() -> ShowConfig {
    let mut c = show(
        &[1],
        vec![
            person("prod", vec![talk_only(1)]),
            person("talent", vec![listen_only(1)]),
            person("other", vec![listen_only(1)]),
            person("pub", vec![]),
        ],
    );
    c.feeds = vec![feed(1, "pub")];
    c.ifbs = vec![ifb(1, "talent"), ifb(2, "other")];
    c.members[0].ifb_talk = vec![1];
    c.members[1].feeds = vec![feed_assign(1, 0.0, 0.0)];
    c.members[2].feeds = vec![feed_assign(1, 0.0, 0.0)];
    c
}

/// Sessions: 1 = prod, 2 = talent, 3 = other, 4 = pub (publishing feed 1).
fn mixer(cfg: &ShowConfig) -> Mixer {
    let mut m = Mixer::new(cfg);
    for (s, id) in [(1, "prod"), (2, "talent"), (3, "other"), (4, "pub")] {
        m.add_session(s, &id.into()).unwrap();
    }
    m.feed_publish(4, 1, true).unwrap();
    m
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-4
}

fn non_increasing(v: &[f32]) -> bool {
    v.windows(2).all(|w| w[1] <= w[0] + 1e-7)
}

fn non_decreasing(v: &[f32]) -> bool {
    v.windows(2).all(|w| w[1] + 1e-7 >= w[0])
}

/// The talent's feed (left channel) for one tick of feed input only.
fn feed_tick(m: &mut Mixer, listener: u32) -> Vec<f32> {
    left(&tick_feeds(m, &[], &[(4, 0.25)])[&listener])
}

#[test]
fn ifb_talent_hears_keyed_talker() {
    let mut m = mixer(&cfg());
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2), "not keyed");
    assert!(!m.is_transmitting(1));

    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    assert!(m.is_transmitting(1));
    let out = tick(&mut m, &[(1, 0.25)]);
    // 0 dB centre.
    assert!(close(left(&out[&2])[0], 0.25) && close(right(&out[&2])[0], 0.25));
    assert!(!heard(&out, 3), "not the IFB's talent");
    assert!(!heard(&out, 4));
    assert!(!heard(&out, 1), "never self");
    let t = m.talking();
    assert_eq!(t.ifbs, vec![(1, vec![1])]);
    assert!(t.channels.is_empty());

    m.ifb_key(1, 1, KeyAction::Up).unwrap();
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
    assert!(m.talking().ifbs.is_empty());

    m.ifb_key(1, 1, KeyAction::Latch).unwrap();
    m.ifb_key(1, 1, KeyAction::Up).unwrap();
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 2), "latch survives up");
    m.ifb_key(1, 1, KeyAction::Unlatch).unwrap();
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));

    // Every session of the talent member hears it; the talker's own person never does.
    let mut m = mixer(&cfg());
    m.add_session(7, &"talent".into()).unwrap();
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(heard(&out, 2) && heard(&out, 7));
}

#[test]
fn ifb_talker_who_is_the_talent_does_not_hear_itself() {
    let mut c = cfg();
    c.members[1].ifb_talk = vec![1];
    let mut m = mixer(&c);
    m.add_session(7, &"talent".into()).unwrap();
    m.ifb_key(2, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(2, 0.25)]);
    assert!(!heard(&out, 2) && !heard(&out, 7));
}

#[test]
fn ifb_without_permission_not_permitted() {
    let mut m = mixer(&cfg());
    assert_eq!(
        m.ifb_key(3, 1, KeyAction::Down),
        Err(MixError::NotPermitted)
    );
    assert_eq!(
        m.ifb_key(1, 2, KeyAction::Down),
        Err(MixError::NotPermitted),
        "IFB 2 is not in prod's ifb_talk"
    );
    for bad in [0, 3, 33, 999] {
        assert_eq!(
            m.ifb_key(1, bad, KeyAction::Latch),
            Err(MixError::NotPermitted),
            "ifb {bad}"
        );
    }
    assert_eq!(
        m.ifb_key(77, 1, KeyAction::Down),
        Err(MixError::UnknownSession)
    );
    assert!(!m.is_transmitting(3));
    let out = tick(&mut m, &[(3, 0.25)]);
    assert!(!heard(&out, 2));
    // An ifb_talk entry for an IFB the show does not have grants nothing.
    let mut c = cfg();
    c.members[2].ifb_talk = vec![5];
    let mut m = mixer(&c);
    assert_eq!(
        m.ifb_key(3, 5, KeyAction::Down),
        Err(MixError::NotPermitted)
    );
}

#[test]
fn ifb_ducks_talent_feeds_by_12_db() {
    let mut m = mixer(&cfg());
    let before = feed_tick(&mut m, 2);
    assert!(before.iter().all(|&v| close(v, 0.25)));

    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    let first = feed_tick(&mut m, 2);
    assert!(non_increasing(&first), "ramp is monotone");
    assert!(
        first
            .iter()
            .all(|v| (DUCKED - 1e-6..=0.25 + 1e-6).contains(v))
    );
    assert!(first[0] > DUCKED + 1e-3, "ramps, no step: {}", first[0]);
    let second = feed_tick(&mut m, 2);
    assert!(
        close(second[FRAME - 1], DUCKED),
        "settled at -12 dB: {}",
        second[FRAME - 1]
    );
    assert!(second.iter().all(|&v| close(v, DUCKED)));
    // Right channel too (centre pan).
    let out = tick_feeds(&mut m, &[], &[(4, 0.25)]);
    assert!(close(right(&out[&2])[FRAME - 1], DUCKED));

    // The IFB voice itself is not ducked: 0.25 voice + ducked feed.
    let out = tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
    assert!(close(left(&out[&2])[FRAME - 1], 0.25 + DUCKED));

    // The show's duck setting is used.
    let mut c = cfg();
    c.ifb_duck_db = -20.0;
    let mut m = mixer(&c);
    m.ifb_key(1, 1, KeyAction::Latch).unwrap();
    feed_tick(&mut m, 2);
    let settled = feed_tick(&mut m, 2);
    assert!(close(settled[FRAME - 1], 0.025));
}

#[test]
fn duck_releases_over_one_tick_after_key_up() {
    let mut m = mixer(&cfg());
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    feed_tick(&mut m, 2);
    feed_tick(&mut m, 2);
    m.ifb_key(1, 1, KeyAction::Up).unwrap();
    let release = feed_tick(&mut m, 2);
    assert!(non_decreasing(&release));
    assert!(release[0] < 0.25 - 1e-3, "ramps, no step: {}", release[0]);
    assert!(close(release[FRAME - 1], 0.25));
    let after = feed_tick(&mut m, 2);
    assert!(after.iter().all(|&v| close(v, 0.25)));
}

#[test]
fn ifb_does_not_duck_other_listeners() {
    let mut m = mixer(&cfg());
    m.ifb_key(1, 1, KeyAction::Latch).unwrap();
    for _ in 0..3 {
        let out = tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
        assert!(
            left(&out[&3]).iter().all(|&v| close(v, 0.25)),
            "other is not IFB 1's talent: feed only, not ducked"
        );
    }
}

#[test]
fn remove_ifb_talker_releases_duck_next_tick() {
    let mut m = mixer(&cfg());
    m.ifb_key(1, 1, KeyAction::Latch).unwrap();
    tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
    let out = tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
    assert!(close(left(&out[&2])[FRAME - 1], 0.25 + DUCKED));

    // The talker's connection drops with the IFB latched.
    m.remove_session(1);
    assert!(m.talking().ifbs.is_empty());
    let out = tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
    let l = left(&out[&2]);
    assert!(non_decreasing(&l));
    assert!(
        close(l[FRAME - 1], 0.25),
        "duck released and the talker gone within one tick: {}",
        l[FRAME - 1]
    );
    let out = tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
    assert!(left(&out[&2]).iter().all(|&v| close(v, 0.25)));

    // Rejoining with the same id does not bring the key back.
    m.add_session(1, &"prod".into()).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(!heard(&out, 2));
}

#[test]
fn ifb_route_counts_once_with_channel_route() {
    let mut m = mixer(&cfg());
    m.key(1, 1, KeyAction::Down).unwrap();
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(close(peak(&out[&2]), 0.25), "once: {}", peak(&out[&2]));
    // An equal-gain (0 dB) channel route beats the IFB route: its pan is used.
    let mut c = cfg();
    c.members[1].assigns = vec![assign(1, false, true, 0.0, -1.0)];
    let mut m = mixer(&c);
    m.key(1, 1, KeyAction::Down).unwrap();
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(close(left(&out[&2])[0], 0.25));
    assert!(right(&out[&2])[0].abs() < 1e-6, "channel pan, not centre");
    // The channel route is louder: it wins (at its pan), still once.
    let mut c = cfg();
    c.members[1].assigns = vec![assign(1, false, true, 6.0, -1.0)];
    let mut m = mixer(&c);
    m.key(1, 1, KeyAction::Down).unwrap();
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(close(left(&out[&2])[0], 0.25 * 10f32.powf(0.3)));
    assert!(right(&out[&2])[0].abs() < 1e-6);
    // The IFB route is louder than a quiet channel: 0 dB centre.
    let mut c = cfg();
    c.members[1].assigns = vec![assign(1, false, true, -20.0, -1.0)];
    let mut m = mixer(&c);
    m.key(1, 1, KeyAction::Down).unwrap();
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(close(left(&out[&2])[0], 0.25) && close(right(&out[&2])[0], 0.25));
}

#[test]
fn config_change_revokes_ifb_talk_while_keyed() {
    let mut m = mixer(&cfg());
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    m.ifb_key(1, 1, KeyAction::Latch).unwrap();
    tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
    tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);

    let mut next = cfg();
    next.version = 2;
    next.members[0].ifb_talk.clear();
    assert!(m.apply_config(&next).is_empty());
    assert!(!m.is_transmitting(1));
    assert!(m.talking().ifbs.is_empty());
    assert!(m.view(1).unwrap().ifbs.is_empty());
    let out = tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
    let l = left(&out[&2]);
    assert!(
        close(l[FRAME - 1], 0.25),
        "talker gone, duck released: {}",
        l[FRAME - 1]
    );

    // Granting ifb_talk again does not restore the key: dropped, not suspended.
    let mut back = cfg();
    back.version = 3;
    m.apply_config(&back);
    assert!(!m.is_transmitting(1));
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));

    // Moving the IFB to another talent moves the route and the duck with it.
    m.ifb_key(1, 1, KeyAction::Latch).unwrap();
    let mut moved = cfg();
    moved.version = 4;
    moved.ifbs[0].talent = "other".into();
    m.apply_config(&moved);
    tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
    let out = tick_feeds(&mut m, &[(1, 0.25)], &[(4, 0.25)]);
    assert!(close(left(&out[&2])[FRAME - 1], 0.25), "talent: feed only");
    assert!(close(left(&out[&3])[FRAME - 1], 0.25 + DUCKED), "other");
}

#[test]
fn ifb_view_lists_keyable_ifbs_with_talent_name() {
    let m = mixer(&cfg());
    let v = m.view(1).unwrap();
    assert_eq!(v.ifbs.len(), 1);
    assert_eq!((v.ifbs[0].id, v.ifbs[0].talent.as_str()), (1, "talent"));
    assert!(m.view(2).unwrap().ifbs.is_empty());
}

#[test]
fn talent_keying_own_ifb_does_not_duck_own_feeds() {
    // The talent may key its own IFB; a second device of the talent keys it too.
    let mut c = cfg();
    c.members[1].ifb_talk = vec![1];
    let mut m = mixer(&c);
    m.add_session(7, &"talent".into()).unwrap();
    m.ifb_key(2, 1, KeyAction::Latch).unwrap();
    m.ifb_key(7, 1, KeyAction::Latch).unwrap();
    for _ in 0..2 {
        let out = tick_feeds(&mut m, &[], &[(4, 0.25)]);
        for s in [2, 7] {
            assert!(
                left(&out[&s]).iter().all(|&v| close(v, 0.25)),
                "session {s}: its own person keying is not a duck"
            );
        }
    }
    // A non-self session keying the same IFB ducks both of the talent's devices.
    m.ifb_key(1, 1, KeyAction::Latch).unwrap();
    feed_tick(&mut m, 2);
    let out = tick_feeds(&mut m, &[], &[(4, 0.25)]);
    for s in [2, 7] {
        assert!(close(left(&out[&s])[FRAME - 1], DUCKED), "session {s}");
    }

    // A guest-link talent's other session is a different person: it ducks.
    let mut c = cfg();
    c.members[1] = guest("talent", vec![listen_only(1)]);
    c.members[1].feeds = vec![feed_assign(1, 0.0, 0.0)];
    c.members[1].ifb_talk = vec![1];
    let mut m = mixer(&c);
    m.add_session(7, &"talent".into()).unwrap();
    m.ifb_key(7, 1, KeyAction::Latch).unwrap();
    feed_tick(&mut m, 2);
    let out = tick_feeds(&mut m, &[], &[(4, 0.25)]);
    assert!(
        close(left(&out[&2])[FRAME - 1], DUCKED),
        "the other guest keys"
    );
    assert!(
        close(left(&out[&7])[FRAME - 1], 0.25),
        "the keying session itself"
    );
}
