mod common;

use common::*;
use connect_mixer::{MixError, Mixer};
use connect_proto::{CallState, KeyAction};

/// Three people on no common channel listening: only a call can join them.
fn three() -> Mixer {
    let cfg = show(
        &[1, 2],
        vec![
            person("a", vec![talk_only(1)]),
            person("b", vec![listen_only(2)]),
            person("c", vec![both(1)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"a".into()).unwrap();
    m.add_session(2, &"b".into()).unwrap();
    m.add_session(3, &"c".into()).unwrap();
    m
}

#[test]
fn call_only_callee_can_answer() {
    let mut m = three();
    let c = m.call_start(1, 2).unwrap();
    assert_eq!(m.calls_of(2), vec![(c, 1, CallState::Ringing)]);
    assert_eq!(m.calls_of(1), vec![(c, 2, CallState::Ringing)]);
    assert_eq!(
        m.call_answer(1, c),
        Err(MixError::NotPermitted),
        "caller answered"
    );
    assert_eq!(
        m.call_answer(3, c),
        Err(MixError::NotPermitted),
        "third party answered"
    );
    assert_eq!(m.call_answer(2, c + 1000), Err(MixError::NoSuchCall));
    assert_eq!(m.call_answer(99, c), Err(MixError::UnknownSession));
    assert_eq!(m.calls_of(2), vec![(c, 1, CallState::Ringing)]);
    m.call_answer(2, c).unwrap();
    assert_eq!(m.calls_of(1), vec![(c, 2, CallState::Active)]);
}

#[test]
fn call_key_gates_voice() {
    let mut m = three();
    let c = m.call_start(1, 2).unwrap();

    // Ringing: a keyed caller is not heard.
    m.call_key(1, c, true).unwrap();
    assert!(!m.is_transmitting(1));
    let out = tick(&mut m, &[(1, 0.25), (2, 0.25)]);
    assert!(!heard(&out, 2));
    assert!(!heard(&out, 1));

    m.call_answer(2, c).unwrap();
    assert!(m.is_transmitting(1));
    assert!(!m.is_transmitting(2));
    let out = tick(&mut m, &[(1, 0.25), (2, 0.25)]);
    assert!(heard(&out, 2), "callee hears the keyed caller");
    assert!(!heard(&out, 1), "caller hears the unkeyed callee");
    assert!(!heard(&out, 3), "third party hears the call");
    // A call route is 0 dB centre.
    assert!(out[&2].iter().all(|&s| s == 0.25));

    m.call_key(1, c, false).unwrap();
    m.call_key(2, c, true).unwrap();
    let out = tick(&mut m, &[(1, 0.25), (2, 0.25)]);
    assert!(heard(&out, 1));
    assert!(!heard(&out, 2));
    assert!(!heard(&out, 3));

    assert_eq!(m.call_key(3, c, true), Err(MixError::NotPermitted));
}

#[test]
fn either_side_may_end() {
    let mut m = three();
    let c1 = m.call_start(1, 2).unwrap();
    assert_eq!(m.call_end(3, c1), Err(MixError::NotPermitted));
    m.call_end(1, c1).unwrap();
    assert!(m.calls_of(2).is_empty());
    assert_eq!(m.call_end(2, c1), Err(MixError::NoSuchCall));

    let c2 = m.call_start(1, 2).unwrap();
    assert_ne!(c1, c2);
    m.call_answer(2, c2).unwrap();
    m.call_end(2, c2).unwrap();
    assert!(m.calls_of(1).is_empty());
}

#[test]
fn call_start_rejects_bad_peers() {
    let cfg = show(
        &[1],
        vec![person("p", vec![both(1)]), person("q", vec![both(1)])],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"p".into()).unwrap();
    m.add_session(2, &"p".into()).unwrap();
    m.add_session(3, &"q".into()).unwrap();
    assert_eq!(
        m.call_start(1, 1),
        Err(MixError::NotPermitted),
        "call to self"
    );
    assert_eq!(
        m.call_start(1, 2),
        Err(MixError::NotPermitted),
        "call to own other device"
    );
    assert_eq!(m.call_start(1, 9), Err(MixError::UnknownSession));
    assert_eq!(m.call_start(9, 1), Err(MixError::UnknownSession));
    m.call_start(1, 3).unwrap();
    assert_eq!(
        m.call_start(3, 1),
        Err(MixError::NotPermitted),
        "second call between one pair"
    );
}

#[test]
fn at_most_four_calls_per_session() {
    let members = (0..6)
        .map(|i| person(&format!("m{i}"), vec![both(1)]))
        .collect();
    let mut m = Mixer::new(&show(&[1], members));
    for i in 0..6u32 {
        m.add_session(i, &format!("m{i}")).unwrap();
    }
    for to in 1..=4 {
        m.call_start(0, to).unwrap();
    }
    assert_eq!(m.call_start(0, 5), Err(MixError::NotPermitted));
    assert_eq!(
        m.call_start(5, 0),
        Err(MixError::NotPermitted),
        "callee full"
    );
    let calls = m.calls_of(0);
    assert_eq!(calls.len(), 4);
    m.call_end(0, calls[0].0).unwrap();
    m.call_start(5, 0).unwrap();
}

#[test]
fn remove_session_ends_calls_and_keys() {
    let cfg = show(
        &[1],
        vec![person("a", vec![both(1)]), person("b", vec![both(1)])],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"a".into()).unwrap();
    m.add_session(2, &"b".into()).unwrap();
    m.key(1, 1, KeyAction::Latch).unwrap();
    let c = m.call_start(1, 2).unwrap();
    m.call_answer(2, c).unwrap();
    m.call_key(1, c, true).unwrap();
    assert_eq!(m.talking().channels, vec![(1, vec![1])]);

    m.remove_session(1);
    assert!(m.talking().channels.is_empty());
    assert!(m.calls_of(2).is_empty());
    assert!(!m.is_transmitting(1));
    assert_eq!(m.call_end(2, c), Err(MixError::NoSuchCall));
    assert_eq!(m.key(1, 1, KeyAction::Down), Err(MixError::UnknownSession));
    // Stray input from the removed session is not mixed.
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(!heard(&out, 2));
    assert!(!out.contains_key(&1));

    // The same id rejoining starts clean: no latch carried over.
    m.add_session(1, &"a".into()).unwrap();
    assert!(!m.is_transmitting(1));
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
}

/// `a` talks to `b` on channel 1 and through an active call with its call key down.
fn call_and_channel(level_db: f32, pan: f32) -> Mixer {
    let cfg = show(
        &[1],
        vec![
            person("a", vec![talk_only(1)]),
            person("b", vec![assign(1, false, true, level_db, pan)]),
        ],
    );
    let mut m = Mixer::new(&cfg);
    m.add_session(1, &"a".into()).unwrap();
    m.add_session(2, &"b".into()).unwrap();
    m.key(1, 1, KeyAction::Down).unwrap();
    let c = m.call_start(1, 2).unwrap();
    m.call_answer(2, c).unwrap();
    m.call_key(1, c, true).unwrap();
    m
}

#[test]
fn call_louder_than_channel_wins_at_0db_centre() {
    let mut m = call_and_channel(-6.0, -1.0);
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(
        out[&2].iter().all(|&s| s == 0.25),
        "want 0.25 centre (call route), got {:?}",
        &out[&2][..2]
    );
}

#[test]
fn channel_louder_than_call_wins_with_its_pan() {
    let mut m = call_and_channel(6.0, -1.0);
    let out = tick(&mut m, &[(1, 0.25)]);
    let want = 0.25 * 10f32.powf(0.3);
    for i in 0..connect_mixer::FRAME {
        assert!(
            (out[&2][2 * i] - want).abs() < 1e-6,
            "left {}",
            out[&2][2 * i]
        );
        assert_eq!(out[&2][2 * i + 1], 0.0, "right sample {i}");
    }
}
