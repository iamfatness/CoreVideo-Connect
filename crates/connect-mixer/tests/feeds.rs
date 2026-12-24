//! Program feeds: listen-only sources routed by `FeedAssign`s, published by the feed's member.

mod common;

use common::*;
use connect_mixer::{FRAME, MixError, Mixer};
use connect_proto::{KeyAction, ShowConfig};

/// Feed 1 is published by member "p". "l1" and "l2" may listen to it at 0 dB centre; "x" has no
/// feed assign. Everyone talks and listens on channel 1.
fn cfg() -> ShowConfig {
    let mut c = show(
        &[1],
        vec![
            person("p", vec![both(1)]),
            person("l1", vec![both(1)]),
            person("l2", vec![both(1)]),
            person("x", vec![both(1)]),
        ],
    );
    c.feeds = vec![feed(1, "p"), feed(2, "p")];
    c.members[1].feeds = vec![feed_assign(1, 0.0, 0.0)];
    c.members[2].feeds = vec![feed_assign(1, 0.0, 0.0)];
    c
}

/// Sessions: 1 = p, 2 = l1, 3 = l2, 4 = x.
fn mixer(cfg: &ShowConfig) -> Mixer {
    let mut m = Mixer::new(cfg);
    for (s, id) in [(1, "p"), (2, "l1"), (3, "l2"), (4, "x")] {
        m.add_session(s, &id.into()).unwrap();
    }
    m
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-4
}

#[test]
fn feed_only_assigned_listeners_hear() {
    let mut m = mixer(&cfg());
    // Not published yet: feed input from the publisher is ignored.
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    for s in 1..=4 {
        assert!(!heard(&out, s), "session {s} heard an unpublished feed");
    }

    m.feed_publish(1, 1, true).unwrap();
    assert_eq!(m.feed_publishers(), vec![(1, 1)]);
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!(close(peak(&out[&2]), 0.25));
    assert!(close(peak(&out[&3]), 0.25));
    assert!(!heard(&out, 4), "no feed assign, must not hear");
    assert!(!heard(&out, 1), "publisher must not hear its own feed");

    // The feed is never voice: the same input on the voice map is not a feed, and an unkeyed
    // publisher's voice reaches nobody.
    let out = tick_feeds(&mut m, &[(1, 0.25)], &[]);
    for s in 1..=4 {
        assert!(!heard(&out, s), "session {s} heard voice as a feed");
    }
    // Feed input from a session that does not publish is ignored.
    let out = tick_feeds(&mut m, &[], &[(4, 0.25)]);
    for s in 1..=4 {
        assert!(
            !heard(&out, s),
            "session {s} heard a non-publisher's feed input"
        );
    }

    // Listen off silences; back on (NaN = the assign's level and pan) restores.
    m.feed_listen(2, 1, false, 0.0, 0.0).unwrap();
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!(!heard(&out, 2));
    assert!(heard(&out, 3));
    m.feed_listen(2, 1, true, f32::NAN, f32::NAN).unwrap();
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!(close(left(&out[&2])[FRAME - 1], 0.25));
    assert!(close(right(&out[&2])[FRAME - 1], 0.25));

    // Publish off: silent everywhere.
    m.feed_publish(1, 1, false).unwrap();
    assert!(m.feed_publishers().is_empty());
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!(!heard(&out, 2) && !heard(&out, 3));
}

#[test]
fn feed_sums_with_voice_before_the_limiter() {
    let mut m = mixer(&cfg());
    m.feed_publish(1, 1, true).unwrap();
    m.key(4, 1, KeyAction::Down).unwrap();
    let out = tick_feeds(&mut m, &[(4, 0.25)], &[(1, 0.25)]);
    assert!(
        close(peak(&out[&2]), 0.5),
        "voice + feed: {}",
        peak(&out[&2])
    );
    // Loud enough to hit the -1 dBFS limiter: the sum is limited, not the parts.
    let out = tick_feeds(&mut m, &[(4, 0.8)], &[(1, 0.8)]);
    assert!(peak(&out[&2]) <= connect_mixer::CEILING + 1e-6);
}

#[test]
fn publisher_never_hears_own_feed_even_when_assigned() {
    let mut c = cfg();
    c.members[0].feeds = vec![feed_assign(1, 0.0, 0.0)];
    let mut m = mixer(&c);
    // A second device of the same person.
    m.add_session(9, &"p".into()).unwrap();
    m.feed_publish(1, 1, true).unwrap();
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!(!heard(&out, 1), "publisher session");
    assert!(!heard(&out, 9), "publisher's other device");
    assert!(heard(&out, 2));

    // A guest-link member's sessions are different people: one publishes, the other hears it.
    let mut c = cfg();
    c.members[0] = guest("p", vec![both(1)]);
    c.members[0].feeds = vec![feed_assign(1, 0.0, 0.0)];
    let mut m = mixer(&c);
    m.add_session(9, &"p".into()).unwrap();
    m.feed_publish(1, 1, true).unwrap();
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!(!heard(&out, 1), "publisher session");
    assert!(heard(&out, 9), "another guest on the same link");
}

#[test]
fn second_publisher_gets_busy() {
    let mut m = mixer(&cfg());
    m.add_session(9, &"p".into()).unwrap();
    m.feed_publish(1, 1, true).unwrap();
    assert_eq!(m.feed_publish(9, 1, true), Err(MixError::Busy));
    assert_eq!(m.feed_publishers(), vec![(1, 1)]);
    // Publishing again from the same session is fine; another session's off is a no-op.
    assert_eq!(m.feed_publish(1, 1, true), Ok(()));
    assert_eq!(m.feed_publish(9, 1, false), Ok(()));
    assert_eq!(m.feed_publishers(), vec![(1, 1)]);
    // Only the input of the session that holds the feed is the feed.
    let out = tick_feeds(&mut m, &[], &[(9, 0.25)]);
    assert!(!heard(&out, 2));

    assert_eq!(m.feed_publish(9, 2, true), Ok(()));
    assert_eq!(m.feed_publishers(), vec![(1, 1), (2, 9)]);

    // Released by off and by leaving.
    m.feed_publish(1, 1, false).unwrap();
    assert_eq!(m.feed_publishers(), vec![(2, 9)]);
    m.remove_session(9);
    assert!(m.feed_publishers().is_empty());
    m.add_session(9, &"p".into()).unwrap();
    m.feed_publish(9, 1, true).unwrap();
    assert_eq!(m.feed_publish(1, 1, true), Err(MixError::Busy));
}

#[test]
fn non_publisher_member_not_permitted() {
    let mut m = mixer(&cfg());
    assert_eq!(m.feed_publish(2, 1, true), Err(MixError::NotPermitted));
    assert_eq!(m.feed_publish(1, 3, true), Err(MixError::NotPermitted));
    assert_eq!(m.feed_publish(1, 0, true), Err(MixError::NotPermitted));
    assert_eq!(m.feed_publish(1, 65, true), Err(MixError::NotPermitted));
    assert_eq!(m.feed_publish(77, 1, true), Err(MixError::UnknownSession));
    assert!(m.feed_publishers().is_empty());

    // Listening needs a feed assign.
    assert_eq!(
        m.feed_listen(4, 1, true, 0.0, 0.0),
        Err(MixError::NotPermitted)
    );
    assert_eq!(
        m.feed_listen(2, 2, true, 0.0, 0.0),
        Err(MixError::NotPermitted)
    );
    assert_eq!(
        m.feed_listen(77, 1, true, 0.0, 0.0),
        Err(MixError::UnknownSession)
    );
    m.feed_publish(1, 1, true).unwrap();
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!(!heard(&out, 4));
}

#[test]
fn feed_level_and_pan_per_listener() {
    let mut m = mixer(&cfg());
    m.feed_publish(1, 1, true).unwrap();
    m.feed_listen(2, 1, true, -6.0, -1.0).unwrap();
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    let (l1l, l1r) = (left(&out[&2]), right(&out[&2]));
    let want = 0.25 * 0.5012;
    assert!(l1l.iter().all(|&v| close(v, want)), "L1 left {}", l1l[0]);
    assert!(l1r.iter().all(|&v| v.abs() < 1e-6), "L1 right {}", l1r[0]);
    let (l2l, l2r) = (left(&out[&3]), right(&out[&3]));
    assert!(l2l.iter().chain(l2r.iter()).all(|&v| close(v, 0.25)));

    // Out-of-range level and pan are clamped to -60..=6 dB and -1..=1.
    m.feed_listen(2, 1, true, 40.0, 3.0).unwrap();
    let out = tick_feeds(&mut m, &[], &[(1, 0.1)]);
    assert!(close(right(&out[&2])[0], 0.1 * 10f32.powf(6.0 / 20.0)));
    assert!(left(&out[&2])[0].abs() < 1e-6);
    m.feed_listen(2, 1, true, -200.0, 0.0).unwrap();
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!(close(peak(&out[&2]), 0.25 * 0.001));
}

#[test]
fn config_change_revokes_feed_listen_and_publish() {
    let mut m = mixer(&cfg());
    m.add_session(5, &"l2".into()).unwrap();
    m.feed_publish(1, 1, true).unwrap();
    assert!(heard(&tick_feeds(&mut m, &[], &[(1, 0.25)]), 2));

    // l1 loses its feed assign; feed 1 moves to l2's member as publisher.
    let mut next = cfg();
    next.version = 2;
    next.members[1].feeds.clear();
    next.feeds[0].publisher = "l2".into();
    next.members[0].feeds = vec![feed_assign(1, 0.0, 0.0)];
    assert!(m.apply_config(&next).is_empty());
    assert!(
        m.feed_publishers().is_empty(),
        "p is no longer feed 1's publisher"
    );
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    for s in [1, 2, 3, 4, 5] {
        assert!(!heard(&out, s), "session {s} heard a revoked publisher");
    }
    assert_eq!(
        m.feed_listen(2, 1, true, 0.0, 0.0),
        Err(MixError::NotPermitted)
    );
    assert_eq!(m.feed_publish(1, 1, true), Err(MixError::NotPermitted));

    // The new publisher member may publish; p (newly assigned) hears it at the assign level.
    m.feed_publish(3, 1, true).unwrap();
    let out = tick_feeds(&mut m, &[], &[(3, 0.25)]);
    assert!(close(peak(&out[&1]), 0.25));
    assert!(!heard(&out, 2), "l1 lost its assign");
    assert!(!heard(&out, 3) && !heard(&out, 5), "publisher's own person");

    // Granting l1 the assign again is a new grant: it starts listening at the assign level, as
    // channels do.
    let mut back = next.clone();
    back.version = 3;
    back.members[1].feeds = vec![feed_assign(1, -6.0, 0.0)];
    m.apply_config(&back);
    let out = tick_feeds(&mut m, &[], &[(3, 0.25)]);
    assert!(close(peak(&out[&2]), 0.25 * 0.5012));

    // A feed removed from the show stops publishing and listening.
    let mut gone = back.clone();
    gone.version = 4;
    gone.feeds.remove(0);
    for mc in &mut gone.members {
        mc.feeds.clear();
    }
    m.apply_config(&gone);
    assert!(m.feed_publishers().is_empty());
    let out = tick_feeds(&mut m, &[], &[(3, 0.25)]);
    for s in [1, 2, 3, 4, 5] {
        assert!(!heard(&out, s));
    }
}

#[test]
fn feed_view_lists_assigned_and_publishable_feeds() {
    let mut c = cfg();
    c.members[1].feeds = vec![feed_assign(1, -3.0, 0.5)];
    let mut m = mixer(&c);
    let v = m.view(2).unwrap();
    assert_eq!(v.feeds.len(), 1);
    let f = &v.feeds[0];
    assert_eq!((f.id, f.listen, f.publish), (1, true, false));
    assert_eq!((f.level_db, f.pan), (-3.0, 0.5));
    // The publisher sees both feeds it may publish, without listen.
    let v = m.view(1).unwrap();
    let ids: Vec<_> = v
        .feeds
        .iter()
        .map(|f| (f.id, f.listen, f.publish))
        .collect();
    assert_eq!(ids, vec![(1, false, true), (2, false, true)]);
    // "x" sees no feeds.
    assert!(m.view(4).unwrap().feeds.is_empty());
    m.remove_session(4);
}

#[test]
fn non_finite_feed_input_is_silenced_not_spread() {
    let mut m = mixer(&cfg());
    m.add_session(9, &"x".into()).unwrap();
    m.feed_publish(1, 1, true).unwrap();
    m.key(4, 1, KeyAction::Down).unwrap();
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut out = Out::new();
        let voice = std::collections::HashMap::from([(4, [0.25; FRAME])]);
        let feeds = std::collections::HashMap::from([(1, [bad; FRAME])]);
        m.mix(&voice, &feeds, &mut out);
        assert!(
            out[&2].iter().all(|&s| s == 0.25),
            "feed {bad}: listener got {:?}, want the voice alone",
            &out[&2][..2]
        );
    }
}

#[test]
fn one_feed_per_session() {
    // l1 listens to feed 1 and feed 2; l2 only to feed 1.
    let mut c = cfg();
    c.members[1].feeds.push(feed_assign(2, 0.0, 0.0));
    let mut m = mixer(&c);
    m.feed_publish(1, 1, true).unwrap();
    assert!(heard(&tick_feeds(&mut m, &[], &[(1, 0.25)]), 3));

    // Publishing a different feed switches the session's one feed track: feed 1 is released.
    assert_eq!(m.feed_publish(1, 2, true), Ok(()));
    assert_eq!(m.feed_publishers(), vec![(2, 1)]);
    let out = tick_feeds(&mut m, &[], &[(1, 0.25)]);
    assert!(close(peak(&out[&2]), 0.25), "l1 hears it once, as feed 2");
    assert!(
        !heard(&out, 3),
        "l2 listened only to feed 1: silent next tick"
    );

    // Feed 1 is free again for another session of the publisher.
    m.add_session(9, &"p".into()).unwrap();
    assert_eq!(m.feed_publish(9, 1, true), Ok(()));
    assert_eq!(m.feed_publishers(), vec![(1, 9), (2, 1)]);
    // Busy only means another session holds the feed; a switch never steals it.
    assert_eq!(m.feed_publish(1, 1, true), Err(MixError::Busy));
    assert_eq!(
        m.feed_publishers(),
        vec![(1, 9), (2, 1)],
        "unchanged on Busy"
    );
}
