mod common;

use common::*;
use connect_mixer::{FRAME, MixError, Mixer};
use connect_proto::KeyAction;

#[test]
fn key_without_talk_permission_is_rejected() {
    let cfg = show(
        &[1, 2],
        vec![
            person("t", vec![talk_only(1), listen_only(2)]),
            person("l", vec![both(1), both(2)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();

    assert_eq!(m.key(1, 2, KeyAction::Down), Err(MixError::NotPermitted));
    assert_eq!(m.key(1, 2, KeyAction::Latch), Err(MixError::NotPermitted));
    // A channel the show does not have at all.
    assert_eq!(m.key(1, 99, KeyAction::Down), Err(MixError::NotPermitted));
    assert_eq!(m.key(7, 1, KeyAction::Down), Err(MixError::UnknownSession));

    // State unchanged: nothing transmits, nothing is heard, nobody is talking.
    assert!(!m.is_transmitting(1));
    assert!(m.talking().channels.is_empty());
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(!heard(&out, 2));
}

#[test]
fn listen_without_listen_permission_is_rejected() {
    let cfg = show(
        &[1, 2],
        vec![
            person("t", vec![both(1), both(2)]),
            person("l", vec![listen_only(1), talk_only(2)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    assert_eq!(m.listen(2, 2, true, 0.0), Err(MixError::NotPermitted));
    assert_eq!(m.listen(2, 99, true, 0.0), Err(MixError::NotPermitted));
    assert_eq!(m.listen(9, 1, true, 0.0), Err(MixError::UnknownSession));
    m.key(1, 2, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(!heard(&out, 2));
}

#[test]
fn join_listens_to_assigned_channels_and_listen_off_silences() {
    let cfg = show(
        &[1],
        vec![
            person("t", vec![both(1)]),
            person("l", vec![listen_only(1)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 2));
    m.listen(2, 1, false, 0.0).unwrap();
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
    m.listen(2, 1, true, -6.0).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    let want = 0.25 * 10f32.powf(-6.0 / 20.0);
    assert!((peak(&out[&2]) - want).abs() < 1e-6);
}

#[test]
fn latched_key_survives_up() {
    let cfg = show(
        &[1],
        vec![person("t", vec![both(1)]), person("l", vec![both(1)])],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();

    m.key(1, 1, KeyAction::Latch).unwrap();
    m.key(1, 1, KeyAction::Up).unwrap();
    assert!(m.is_transmitting(1));
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 2));

    m.key(1, 1, KeyAction::Unlatch).unwrap();
    assert!(!m.is_transmitting(1));
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
}

#[test]
fn unkeyed_input_is_ignored() {
    let cfg = show(
        &[1],
        vec![person("t", vec![both(1)]), person("l", vec![both(1)])],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
    m.key(1, 1, KeyAction::Down).unwrap();
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 2));
    m.key(1, 1, KeyAction::Up).unwrap();
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
}

#[test]
fn two_routes_sum_once_at_loudest_gain() {
    let cfg = show(
        &[1, 2],
        vec![
            person("t", vec![talk_only(1), talk_only(2)]),
            person(
                "l",
                vec![
                    assign(1, false, true, -6.0, 0.0),
                    assign(2, false, true, 0.0, 0.0),
                ],
            ),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    m.key(1, 2, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(
        out[&2].iter().all(|&s| s == 0.25),
        "L output must be 0.25 exactly, got {:?}",
        &out[&2][..4]
    );
}

#[test]
fn pan_full_left_is_unity_left_silent_right() {
    let cfg = show(
        &[1],
        vec![
            person("t", vec![talk_only(1)]),
            person("l", vec![assign(1, false, true, 0.0, -1.0)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    for i in 0..FRAME {
        assert_eq!(out[&2][2 * i], 0.25, "left sample {i}");
        assert_eq!(out[&2][2 * i + 1], 0.0, "right sample {i}");
    }
}

#[test]
fn pan_half_right_keeps_right_unity() {
    let cfg = show(
        &[1],
        vec![
            person("t", vec![talk_only(1)]),
            person("l", vec![assign(1, false, true, 0.0, 0.5)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"t".into()).unwrap();
    m.add_session(2, &"l".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert_eq!(out[&2][0], 0.125);
    assert_eq!(out[&2][1], 0.25);
}

#[test]
fn same_person_two_devices_never_hear_each_other() {
    let cfg = show(
        &[1],
        vec![person("p", vec![both(1)]), person("other", vec![both(1)])],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"p".into()).unwrap();
    m.add_session(2, &"p".into()).unwrap();
    m.add_session(3, &"other".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(!heard(&out, 1), "talker hears itself");
    assert!(
        !heard(&out, 2),
        "second device of the same person hears the first"
    );
    assert!(heard(&out, 3));
}

#[test]
fn two_guests_on_one_link_hear_each_other() {
    let cfg = show(&[1], vec![guest("g", vec![both(1)])]);
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"g".into()).unwrap();
    m.add_session(2, &"g".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(!heard(&out, 1));
    assert!(heard(&out, 2));
}

#[test]
fn unknown_member_is_rejected() {
    let cfg = show(&[1], vec![person("p", vec![both(1)])]);
    let mut m = Mixer::new(&cfg);
    assert_eq!(
        m.add_session(1, &"nobody".into()),
        Err(MixError::UnknownMember)
    );
    assert!(m.view(1).is_none());
}

#[test]
fn view_lists_the_members_assigns() {
    let cfg = show(
        &[1, 2, 3],
        vec![person(
            "p",
            vec![assign(2, true, false, -3.0, 0.5), listen_only(1)],
        )],
    );
    let mut m = Mixer::new(&cfg);
    let v = m.add_session(1, &"p".into()).unwrap();
    assert_eq!(v.name, "Test show");
    let ids: Vec<_> = v.channels.iter().map(|c| c.channel.id).collect();
    assert_eq!(ids, vec![1, 2]);
    assert!(v.channels[1].talk && !v.channels[1].listen);
    assert_eq!(v.channels[1].level_db, -3.0);
    assert_eq!(v.channels[1].pan, 0.5);
    assert_eq!(m.view(1), Some(v));
}

#[test]
fn talking_reports_keyed_sessions_per_channel() {
    let cfg = show(
        &[1, 2, 3],
        vec![
            person("a", vec![both(1), both(2)]),
            guest("g", vec![both(1), both(2), both(3)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(9, &"g".into()).unwrap();
    m.add_session(4, &"a".into()).unwrap();
    m.add_session(5, &"g".into()).unwrap();
    m.key(9, 1, KeyAction::Down).unwrap();
    m.key(4, 1, KeyAction::Down).unwrap();
    m.key(5, 2, KeyAction::Latch).unwrap();
    assert_eq!(m.talking().channels, vec![(1, vec![4, 9]), (2, vec![5])]);
    m.key(4, 1, KeyAction::Up).unwrap();
    m.key(5, 2, KeyAction::Unlatch).unwrap();
    assert_eq!(m.talking().channels, vec![(1, vec![9])]);
}

#[test]
fn output_holds_exactly_the_live_sessions() {
    let cfg = show(
        &[1],
        vec![person("a", vec![both(1)]), person("b", vec![both(1)])],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"a".into()).unwrap();
    m.add_session(2, &"b".into()).unwrap();
    let mut out = Out::new();
    out.insert(77, [1.0; 2 * FRAME]);
    tick_into(&mut m, &[], &mut out);
    let mut keys: Vec<_> = out.keys().copied().collect();
    keys.sort();
    assert_eq!(keys, vec![1, 2]);
    m.remove_session(1);
    tick_into(&mut m, &[], &mut out);
    assert_eq!(out.keys().copied().collect::<Vec<_>>(), vec![2]);
}

#[test]
fn non_finite_input_does_not_silence_other_talkers() {
    let cfg = show(
        &[1],
        vec![
            person("a", vec![talk_only(1)]),
            person("b", vec![talk_only(1)]),
            person("l", vec![listen_only(1)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"a".into()).unwrap();
    m.add_session(2, &"b".into()).unwrap();
    m.add_session(3, &"l".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    m.key(2, 1, KeyAction::Down).unwrap();
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut out = Out::new();
        let inputs = std::collections::HashMap::from([(1, [bad; FRAME]), (2, [0.25; FRAME])]);
        m.mix(&inputs, &std::collections::HashMap::new(), &mut out);
        assert!(
            out[&3].iter().all(|&s| s == 0.25),
            "input {bad}: listener got {:?}, want 0.25",
            &out[&3][..2]
        );
    }
}
