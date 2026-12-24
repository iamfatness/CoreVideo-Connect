mod common;

use common::*;
use connect_mixer::{MixError, Mixer};
use connect_proto::KeyAction;

#[test]
fn config_change_revokes_talk_while_keyed() {
    let cfg = show(
        &[1],
        vec![person("t", vec![both(1)]), person("l", vec![both(1)])],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    m.key(1, 1, KeyAction::Latch).unwrap();
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 2));

    let mut next = show(
        &[1],
        vec![
            person("t", vec![listen_only(1)]),
            person("l", vec![both(1)]),
        ],
    );
    next.version = 2;
    assert!(m.apply_config(&next).is_empty());
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
    assert!(!m.is_transmitting(1));
    assert!(m.talking().channels.is_empty());
    assert!(!m.view(1).unwrap().channels[0].talk);

    // Restoring talk does not restore the old key: the key was dropped, not suspended.
    let mut back = cfg.clone();
    back.version = 3;
    m.apply_config(&back);
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
}

#[test]
fn config_change_revokes_listen() {
    let cfg = show(
        &[1, 2],
        vec![
            person("t", vec![both(1), both(2)]),
            person("l", vec![both(1), both(2)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 2));

    let next = show(
        &[1, 2],
        vec![
            person("t", vec![both(1), both(2)]),
            person("l", vec![talk_only(1), both(2)]),
        ],
    );
    m.apply_config(&next);
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
    assert_eq!(m.listen(2, 1, true, 0.0), Err(MixError::NotPermitted));

    // The channel disappearing from the show revokes too.
    m.key(1, 1, KeyAction::Up).unwrap();
    m.key(1, 2, KeyAction::Down).unwrap();
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 2));
    let next = show(
        &[1],
        vec![person("t", vec![both(1)]), person("l", vec![both(1)])],
    );
    m.apply_config(&next);
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
}

#[test]
fn config_change_grants_listen_at_default_level() {
    let cfg = show(
        &[1],
        vec![person("t", vec![both(1)]), person("l", vec![talk_only(1)])],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
    let next = show(
        &[1],
        vec![
            person("t", vec![both(1)]),
            person("l", vec![assign(1, false, true, -6.0, 0.0)]),
        ],
    );
    m.apply_config(&next);
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!((peak(&out[&2]) - 0.25 * 10f32.powf(-0.3)).abs() < 1e-6);
}

#[test]
fn config_change_removes_member_returns_sessions() {
    let cfg = show(
        &[1],
        vec![
            person("a", vec![both(1)]),
            person("b", vec![both(1)]),
            guest("g", vec![both(1)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(5, &"a".into()).unwrap();
    m.add_session(3, &"a".into()).unwrap();
    m.add_session(4, &"b".into()).unwrap();
    m.add_session(1, &"g".into()).unwrap();
    m.key(5, 1, KeyAction::Latch).unwrap();
    let c = m.call_start(4, 3).unwrap();
    m.call_answer(3, c).unwrap();

    let next = show(
        &[1],
        vec![person("b", vec![both(1)]), guest("g", vec![both(1)])],
    );
    assert_eq!(m.apply_config(&next), vec![3, 5]);
    assert!(m.view(5).is_none());
    assert!(m.view(3).is_none());
    assert!(m.calls_of(4).is_empty());
    assert!(m.talking().channels.is_empty());
    assert_eq!(m.key(5, 1, KeyAction::Down), Err(MixError::UnknownSession));
    assert_eq!(m.add_session(6, &"a".into()), Err(MixError::UnknownMember));
    let out = tick(&mut m, &[(5, 0.25)]);
    assert!(!heard(&out, 4));
    assert!(!out.contains_key(&5));
}

#[test]
fn config_change_moves_default_levels_but_keeps_session_overrides() {
    // Talker 1 on channel 1, talker 2 on channel 2; the listener overrides only channel 2.
    let cfg = |db: f32| {
        show(
            &[1, 2],
            vec![
                person("t1", vec![talk_only(1)]),
                person("t2", vec![talk_only(2)]),
                person(
                    "l",
                    vec![
                        assign(1, false, true, db, 0.0),
                        assign(2, false, true, db, 0.0),
                    ],
                ),
            ],
        )
    };
    let mut m = Mixer::new(&cfg(0.0));
    m.add_session(1, &"t1".into()).unwrap();
    m.add_session(2, &"t2".into()).unwrap();
    m.add_session(3, &"l".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    m.key(2, 2, KeyAction::Down).unwrap();
    m.listen(3, 2, true, -6.0).unwrap();

    m.apply_config(&cfg(-20.0));
    let ch1 = peak(&tick(&mut m, &[(1, 0.25)])[&3]);
    assert!(
        (ch1 - 0.025).abs() < 1e-6,
        "channel 1 follows the new default: {ch1}"
    );
    let ch2 = peak(&tick(&mut m, &[(2, 0.25)])[&3]);
    let want = 0.25 * 10f32.powf(-6.0 / 20.0);
    assert!(
        (ch2 - want).abs() < 1e-6,
        "channel 2 keeps the session's -6 dB: {ch2}"
    );
}

#[test]
fn config_change_grants_feed_listen_at_assign_level_and_keeps_session_overrides() {
    let cfg = |assigned: bool, db: f32| {
        let mut c = show(
            &[1],
            vec![
                person("p", vec![]),
                person("l", vec![]),
                person("k", vec![]),
            ],
        );
        c.feeds = vec![feed(1, "p"), feed(2, "k")];
        c.members[1].feeds = vec![feed_assign(2, db, 0.0)];
        if assigned {
            c.members[1].feeds.push(feed_assign(1, db, 0.5));
        }
        c
    };
    let mut m = Mixer::new(&cfg(false, 0.0));
    m.add_session(1, &"p".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    m.add_session(3, &"k".into()).unwrap();
    m.feed_publish(1, 1, true).unwrap();
    m.feed_publish(3, 2, true).unwrap();
    m.feed_listen(2, 2, true, -6.0, -1.0).unwrap();
    assert!(!heard(&tick_feeds(&mut m, &[], &[(1, 0.25)]), 2));

    // Newly granted feed 1 starts listening at the assign's level and pan; feed 2 keeps the
    // session's own level and pan.
    m.apply_config(&cfg(true, -20.0));
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!((right(&out[&2])[0] - 0.025).abs() < 1e-6);
    assert!((left(&out[&2])[0] - 0.0125).abs() < 1e-6);
    let out = tick_feeds(&mut m, &[], &[(3, 0.25)]);
    assert!((left(&out[&2])[0] - 0.25 * 10f32.powf(-0.3)).abs() < 1e-6);
    assert!(right(&out[&2])[0].abs() < 1e-6);

    // A listen the session never set follows the next assign level.
    m.apply_config(&cfg(true, -6.0));
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!((right(&out[&2])[0] - 0.25 * 10f32.powf(-0.3)).abs() < 1e-6);
}
