mod common;

use common::*;
use connect_mixer::{FRAME, Mixer};
use connect_proto::KeyAction;

const CEILING: f32 = 0.891;

/// Ten talkers and one listener, all on channel 1 at 0 dB centre.
fn ten_talkers() -> Mixer {
    let mut members: Vec<_> = (0..10)
        .map(|i| person(&format!("t{i}"), vec![talk_only(1)]))
        .collect();
    members.push(person("l", vec![listen_only(1)]));
    let mut m = Mixer::new(&show(&[1], members));
    for i in 0..10u32 {
        m.add_session(i + 1, &format!("t{i}")).unwrap();
        m.key(i + 1, 1, KeyAction::Down).unwrap();
    }
    m.add_session(100, &"l".into()).unwrap();
    m
}

#[test]
fn limiter_caps_at_minus_1_dbfs() {
    let mut m = ten_talkers();
    let talkers: Vec<_> = (1..=10).map(|s| (s, 0.9)).collect();
    for _ in 0..20 {
        let out = tick(&mut m, &talkers);
        let p = peak(&out[&100]);
        assert!(p <= CEILING, "peak {p} above -1 dBFS");
        assert!(p > 0.8, "limiter over-attenuates: {p}");
    }
    // Negative full-scale too.
    let talkers: Vec<_> = (1..=10).map(|s| (s, -0.9)).collect();
    let out = tick(&mut m, &talkers);
    assert!(peak(&out[&100]) <= CEILING);
}

#[test]
fn limiter_releases_in_50ms() {
    let mut m = ten_talkers();
    let loud: Vec<_> = (1..=10).map(|s| (s, 0.9)).collect();
    for _ in 0..5 {
        tick(&mut m, &loud);
    }
    // Gain while limiting: ceiling / 9.0.
    let g0 = CEILING / 9.0;

    // One talker at 0.25 needs no limiting; the gain recovers towards unity.
    let quiet = [(1, 0.25)];
    let gain_after = |out: &Out| out[&100][2 * FRAME - 1] / 0.25;

    let g10 = gain_after(&tick(&mut m, &quiet));
    assert!(g10 < 0.5, "release is not instant: gain {g10} after 10 ms");

    for _ in 0..3 {
        tick(&mut m, &quiet);
    }
    // 50 ms = one time constant: at least 1 - 1/e of the way back (small tolerance).
    let g50 = gain_after(&tick(&mut m, &quiet));
    let want = 1.0 - (1.0 - g0) * (-1.0f32).exp();
    assert!(
        (g50 - want).abs() < 0.01,
        "gain {g50} after 50 ms, want {want}"
    );

    for _ in 0..25 {
        tick(&mut m, &quiet);
    }
    let g300 = gain_after(&tick(&mut m, &quiet));
    assert!(g300 > 0.997, "gain {g300} not back to unity after 300 ms");
}

#[test]
fn limiter_recovers_while_listener_hears_nothing() {
    let mut m = ten_talkers();
    let loud: Vec<_> = (1..=10).map(|s| (s, 0.9)).collect();
    tick(&mut m, &loud);
    for _ in 0..30 {
        tick(&mut m, &[]);
    }
    let out = tick(&mut m, &[(1, 0.25)]);
    assert!(out[&100][0] / 0.25 > 0.997);
}
