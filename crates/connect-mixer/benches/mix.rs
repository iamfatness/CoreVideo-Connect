//! One 10 ms tick for a large show: 100 sessions, 32 channels, 10 talkers; then the same with 8
//! program feeds (every session hears all 8) and 2 IFBs keyed (ducking their talents). Budget: under
//! 1 ms.

use std::collections::HashMap;
use std::hint::black_box;

use connect_mixer::{FRAME, Mixer};
use connect_proto::{
    Assign, Channel, DEFAULT_DUCK_DB, Feed, FeedAssign, Ifb, KeyAction, MemberConfig, MemberKind,
    SessionId, ShowConfig,
};
use criterion::{Criterion, criterion_group, criterion_main};

const FEEDS: u16 = 8;

fn member_id(i: usize) -> String {
    format!("mb_{i:03}")
}

fn show(with_feeds: bool) -> ShowConfig {
    let channels = (1..=32u16)
        .map(|id| Channel {
            id,
            name: format!("ch{id}"),
            color: "#336699".into(),
        })
        .collect();
    let members = (0..100)
        .map(|i| MemberConfig {
            id: member_id(i),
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
            role: None,
            // Everyone hears every feed; sessions 0 and 1 may key both IFBs.
            feeds: if with_feeds {
                (1..=FEEDS)
                    .map(|f| FeedAssign {
                        feed: f,
                        level_db: -((f % 5) as f32),
                        pan: ((f as f32) / 4.0) - 1.0,
                    })
                    .collect()
            } else {
                vec![]
            },
            ifb_talk: if with_feeds && i < 2 {
                vec![1, 2]
            } else {
                vec![]
            },
            controller: false,
            all_talk: false,
            tally_pin: None,
        })
        .collect();
    let (feeds, ifbs) = if with_feeds {
        (
            // Published by sessions 90..=97.
            (1..=FEEDS)
                .map(|f| Feed {
                    id: f,
                    name: format!("feed{f}"),
                    color: "#aa3300".into(),
                    publisher: member_id(89 + f as usize),
                })
                .collect(),
            // Talents: sessions 98 and 99.
            vec![
                Ifb {
                    id: 1,
                    name: "ifb1".into(),
                    talent: member_id(98),
                },
                Ifb {
                    id: 2,
                    name: "ifb2".into(),
                    talent: member_id(99),
                },
            ],
        )
    } else {
        (vec![], vec![])
    };
    ShowConfig {
        show: "sh_bench".into(),
        org: "org".into(),
        name: "Bench".into(),
        version: 1,
        channels,
        members,
        feeds,
        ifbs,
        ifb_duck_db: DEFAULT_DUCK_DB,
        slug: None,
    }
}

fn bench_case(c: &mut Criterion, name: &str, with_feeds: bool) {
    let cfg = show(with_feeds);
    let mut m = Mixer::new(&cfg);
    for i in 0..100u32 {
        m.add_session(i, &member_id(i as usize)).unwrap();
    }
    // Ten talkers, each keyed on three channels.
    let mut voice: HashMap<SessionId, [f32; FRAME]> = HashMap::new();
    for t in 0..10u32 {
        for k in 0..3u16 {
            m.key(t, 1 + ((t as u16 * 3 + k) % 32), KeyAction::Down)
                .unwrap();
        }
        let mut frame = [0.0f32; FRAME];
        for (n, s) in frame.iter_mut().enumerate() {
            *s = 0.2 * ((n as f32 + t as f32 * 13.0) * 0.05).sin();
        }
        voice.insert(t, frame);
    }
    let mut feeds: HashMap<SessionId, [f32; FRAME]> = HashMap::new();
    if with_feeds {
        m.ifb_key(0, 1, KeyAction::Latch).unwrap();
        m.ifb_key(1, 2, KeyAction::Latch).unwrap();
        for f in 1..=FEEDS {
            let s = 89 + f as u32;
            m.feed_publish(s, f, true).unwrap();
            let mut frame = [0.0f32; FRAME];
            for (n, x) in frame.iter_mut().enumerate() {
                *x = 0.1 * ((n as f32 + f as f32 * 7.0) * 0.03).sin();
            }
            feeds.insert(s, frame);
        }
    }
    let mut out: HashMap<SessionId, [f32; 2 * FRAME]> = HashMap::new();
    m.mix(&voice, &feeds, &mut out);

    c.bench_function(name, |b| {
        b.iter(|| {
            m.mix(black_box(&voice), black_box(&feeds), &mut out);
            black_box(&out);
        })
    });
}

fn bench_mix(c: &mut Criterion) {
    bench_case(c, "mix_100_sessions_32_channels_10_talkers", false);
    bench_case(
        c,
        "mix_100_sessions_32_channels_10_talkers_8_feeds_2_ifbs",
        true,
    );
}

criterion_group!(benches, bench_mix);
criterion_main!(benches);
