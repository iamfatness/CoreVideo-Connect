//! One 10 ms tick for a large show: 100 sessions, 32 channels, 10 talkers. Budget: under 1 ms.

use std::collections::HashMap;
use std::hint::black_box;

use connect_mixer::{FRAME, Mixer};
use connect_proto::{Assign, Channel, KeyAction, MemberConfig, MemberKind, SessionId, ShowConfig};
use criterion::{Criterion, criterion_group, criterion_main};

fn show() -> ShowConfig {
    let channels = (1..=32u16)
        .map(|id| Channel {
            id,
            name: format!("ch{id}"),
            color: "#336699".into(),
        })
        .collect();
    let members = (0..100)
        .map(|i| MemberConfig {
            id: format!("mb_{i:03}"),
            kind: MemberKind::Person,
            person: Some(format!("p_{i}")),
            name: format!("m{i}"),
            // Everyone listens to all 32 channels at varied levels and pans; talk on all.
            assigns: (1..=32u16)
                .map(|ch| Assign {
                    channel: ch,
                    talk: true,
                    listen: true,
                    level_db: -((ch % 7) as f32),
                    pan: ((ch as f32) / 16.0) - 1.0,
                })
                .collect(),
        })
        .collect();
    ShowConfig {
        show: "sh_bench".into(),
        org: "org".into(),
        name: "Bench".into(),
        version: 1,
        channels,
        members,
    }
}

fn bench_mix(c: &mut Criterion) {
    let cfg = show();
    let mut m = Mixer::new(&cfg);
    for i in 0..100u32 {
        m.add_session(i, &format!("mb_{i:03}")).unwrap();
    }
    // Ten talkers, each keyed on three channels.
    let mut inputs: HashMap<SessionId, [f32; FRAME]> = HashMap::new();
    for t in 0..10u32 {
        for k in 0..3u16 {
            m.key(t, 1 + ((t as u16 * 3 + k) % 32), KeyAction::Down)
                .unwrap();
        }
        let mut frame = [0.0f32; FRAME];
        for (n, s) in frame.iter_mut().enumerate() {
            *s = 0.2 * ((n as f32 + t as f32 * 13.0) * 0.05).sin();
        }
        inputs.insert(t, frame);
    }
    let mut out: HashMap<SessionId, [f32; 2 * FRAME]> = HashMap::new();
    m.mix(&inputs, &mut out);

    c.bench_function("mix_100_sessions_32_channels_10_talkers", |b| {
        b.iter(|| {
            m.mix(black_box(&inputs), &mut out);
            black_box(&out);
        })
    });
}

criterion_group!(benches, bench_mix);
criterion_main!(benches);
