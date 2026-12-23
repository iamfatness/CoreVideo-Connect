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
    assert!(m.talking().is_empty());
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
    assert!(m.talking().is_empty());
    assert_eq!(m.key(5, 1, KeyAction::Down), Err(MixError::UnknownSession));
    assert_eq!(m.add_session(6, &"a".into()), Err(MixError::UnknownMember));
    let out = tick(&mut m, &[(5, 0.25)]);
    assert!(!heard(&out, 4));
    assert!(!out.contains_key(&5));
}
