//! Pro panel keys (spec 7): all-talk, remote mic kill, call signal and the reply target.

mod common;

use common::*;
use connect_mixer::{MixError, Mixer};
use connect_proto::{KeyAction, Reply, ShowConfig};

/// Channels 1-3, IFB 1 into "talent", feed 1 published by "cam".
///
/// - prod: talk+listen 1 and 2, listen-only 3; controller, all-talk; may key IFB 1.
/// - cam: talk+listen 1, listen-only 2; publishes feed 1.
/// - talent: listen-only 1 and 2; hears feed 1.
/// - a1: talk+listen 3 only.
/// - dir: listen-only 1, talk+listen 2; controller.
fn cfg() -> ShowConfig {
    let mut c = show(
        &[1, 2, 3],
        vec![
            person("prod", vec![both(1), both(2), listen_only(3)]),
            person("cam", vec![both(1), listen_only(2)]),
            person("talent", vec![listen_only(1), listen_only(2)]),
            person("a1", vec![both(3)]),
            person("dir", vec![listen_only(1), both(2)]),
        ],
    );
    c.members[0].controller = true;
    c.members[0].all_talk = true;
    c.members[0].ifb_talk = vec![1];
    c.members[4].controller = true;
    c.ifbs = vec![ifb(1, "talent")];
    c.feeds = vec![feed(1, "cam")];
    c.members[2].feeds = vec![feed_assign(1, 0.0, 0.0)];
    c
}

/// Sessions: 1 = prod, 2 = cam, 3 = talent, 4 = a1, 5 = prod's second device, 6 = dir.
fn mixer(cfg: &ShowConfig) -> Mixer {
    let mut m = Mixer::new(cfg);
    for (s, id) in [
        (1, "prod"),
        (2, "cam"),
        (3, "talent"),
        (4, "a1"),
        (5, "prod"),
        (6, "dir"),
    ] {
        m.add_session(s, &id.into()).unwrap();
    }
    m
}

#[test]
fn all_talk_talks_on_every_talk_channel_only() {
    let mut m = mixer(&cfg());
    for (a, on) in [
        (KeyAction::Down, true),
        (KeyAction::Up, false),
        (KeyAction::Latch, true),
        (KeyAction::Unlatch, false),
    ] {
        m.all_talk(1, a).unwrap();
        let talking = m.talking();
        if on {
            // Channels 1 and 2 (talk); never 3 (listen only).
            assert_eq!(talking.channels, vec![(1, vec![1]), (2, vec![1])], "{a:?}");
            assert!(talking.ifbs.is_empty(), "all-talk is channels only");
            assert!(m.is_transmitting(1));
        } else {
            assert!(talking.channels.is_empty(), "{a:?}");
            assert!(!m.is_transmitting(1));
        }
        let out = tick(&mut m, &[(1, 0.25)]);
        assert_eq!(heard(&out, 2), on, "cam on 1");
        assert_eq!(heard(&out, 3), on, "talent on 1 and 2 (not by IFB)");
        assert_eq!(heard(&out, 6), on, "dir on 1 and 2");
        assert!(!heard(&out, 4), "a1 only on 3, where prod may not talk");
        assert!(!heard(&out, 5), "never self");
    }
}

#[test]
fn all_talk_not_permitted_without_flag() {
    let mut m = mixer(&cfg());
    assert_eq!(m.all_talk(2, KeyAction::Down), Err(MixError::NotPermitted));
    assert_eq!(m.all_talk(2, KeyAction::Latch), Err(MixError::NotPermitted));
    assert!(m.talking().channels.is_empty());
    assert!(!m.is_transmitting(2));
    assert_eq!(
        m.all_talk(99, KeyAction::Down),
        Err(MixError::UnknownSession)
    );
}

#[test]
fn mic_kill_drops_latched_and_silences() {
    let mut m = mixer(&cfg());
    m.key(1, 1, KeyAction::Down).unwrap();
    m.key(1, 2, KeyAction::Latch).unwrap();
    m.all_talk(1, KeyAction::Latch).unwrap();
    m.ifb_key(1, 1, KeyAction::Latch).unwrap();
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 3));

    assert_eq!(m.mic_kill(6, 1), Ok(()));
    assert!(m.is_killed(1));
    assert!(!m.is_killed(6));
    assert!(!m.is_transmitting(1));
    let talking = m.talking();
    assert!(talking.channels.is_empty());
    assert!(talking.ifbs.is_empty());
    let out = tick(&mut m, &[(1, 0.25)]);
    for l in [2, 3, 4, 5, 6] {
        assert!(!heard(&out, l), "listener {l}");
    }
    // Releasing keys while killed changes nothing and does not clear the kill.
    m.key(1, 2, KeyAction::Unlatch).unwrap();
    m.all_talk(1, KeyAction::Up).unwrap();
    m.ifb_key(1, 1, KeyAction::Up).unwrap();
    assert!(m.is_killed(1));
    assert!(!m.is_transmitting(1));
    // Killing again is fine.
    assert_eq!(m.mic_kill(6, 1), Ok(()));
    assert!(m.is_killed(1));
}

#[test]
fn mic_kill_by_non_controller_not_permitted() {
    let mut m = mixer(&cfg());
    m.key(1, 1, KeyAction::Latch).unwrap();
    assert_eq!(m.mic_kill(2, 1), Err(MixError::NotPermitted));
    assert!(!m.is_killed(1));
    assert!(m.is_transmitting(1));
    assert_eq!(m.mic_kill(99, 1), Err(MixError::UnknownSession));
    assert_eq!(m.mic_kill(1, 99), Err(MixError::UnknownSession));
    assert!(!m.is_killed(99));
}

#[test]
fn mic_kill_self_not_permitted() {
    let mut m = mixer(&cfg());
    m.key(1, 1, KeyAction::Latch).unwrap();
    assert_eq!(m.mic_kill(1, 1), Err(MixError::NotPermitted));
    // Another device of the same person is self too.
    assert_eq!(m.mic_kill(5, 1), Err(MixError::NotPermitted));
    assert!(!m.is_killed(1));
    assert!(m.is_transmitting(1));
}

#[test]
fn killed_session_resumes_on_next_key_down() {
    let mut m = mixer(&cfg());

    // Channel key down.
    m.key(2, 1, KeyAction::Latch).unwrap();
    m.mic_kill(1, 2).unwrap();
    m.key(2, 1, KeyAction::Up).unwrap();
    m.key(2, 1, KeyAction::Unlatch).unwrap();
    assert!(m.is_killed(2), "releases do not clear the kill");
    m.key(2, 1, KeyAction::Down).unwrap();
    assert!(!m.is_killed(2));
    assert!(m.is_transmitting(2));
    assert!(heard(&tick(&mut m, &[(2, 0.25)]), 3));

    // A refused key leaves the kill in place.
    m.mic_kill(1, 2).unwrap();
    assert_eq!(m.key(2, 3, KeyAction::Down), Err(MixError::NotPermitted));
    assert!(m.is_killed(2));
    // Channel latch.
    m.key(2, 1, KeyAction::Latch).unwrap();
    assert!(!m.is_killed(2));
    assert!(m.is_transmitting(2));

    // All-talk and IFB keys.
    m.mic_kill(6, 1).unwrap();
    m.all_talk(1, KeyAction::Down).unwrap();
    assert!(!m.is_killed(1));
    assert_eq!(m.talking().channels, vec![(1, vec![1, 2]), (2, vec![1])]);
    m.mic_kill(6, 1).unwrap();
    m.ifb_key(1, 1, KeyAction::Latch).unwrap();
    assert!(!m.is_killed(1));
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 3));

    // Call key down (not up).
    let c = m.call_start(2, 4).unwrap();
    m.call_answer(4, c).unwrap();
    m.mic_kill(1, 2).unwrap();
    m.call_key(2, c, false).unwrap();
    assert!(m.is_killed(2));
    m.call_key(2, c, true).unwrap();
    assert!(!m.is_killed(2));
    assert!(heard(&tick(&mut m, &[(2, 0.25)]), 4));
}

#[test]
fn killed_session_not_in_talking() {
    let mut m = mixer(&cfg());
    m.key(2, 1, KeyAction::Down).unwrap();
    m.all_talk(1, KeyAction::Latch).unwrap();
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    assert_eq!(m.talking().channels, vec![(1, vec![1, 2]), (2, vec![1])]);

    m.mic_kill(6, 1).unwrap();
    let talking = m.talking();
    assert_eq!(talking.channels, vec![(1, vec![2])]);
    assert!(talking.ifbs.is_empty());
    m.mic_kill(1, 2).unwrap();
    assert!(m.talking().channels.is_empty());
}

#[test]
fn killed_session_is_not_transmitting_so_liveness_never_removes_it() {
    // The node removes a keyed session that sends no audio for 3 s; a killed session is never
    // keyed, so a muted input can never get it disconnected.
    let mut m = mixer(&cfg());
    m.key(2, 1, KeyAction::Latch).unwrap();
    let c = m.call_start(2, 4).unwrap();
    m.call_answer(4, c).unwrap();
    m.call_key(2, c, true).unwrap();
    assert!(m.is_transmitting(2));
    m.mic_kill(1, 2).unwrap();
    assert!(!m.is_transmitting(2));
    for _ in 0..300 {
        let out = tick(&mut m, &[]);
        assert!(out.contains_key(&2), "still connected");
        assert!(!m.is_transmitting(2));
    }
    assert!(m.view(2).is_some());
}

#[test]
fn killed_session_still_hears_and_publishes_feed() {
    let mut m = mixer(&cfg());
    m.feed_publish(2, 1, true).unwrap();
    m.key(2, 1, KeyAction::Latch).unwrap();
    m.mic_kill(1, 2).unwrap();
    assert_eq!(m.feed_publishers(), vec![(1, 2)]);
    // The talent still hears cam's feed (feed input only), never its voice.
    let out = tick_feeds(&mut m, &[(2, 0.25)], &[(2, 0.25)]);
    assert!(heard(&out, 3), "feed still heard");
    assert!(!heard(&tick(&mut m, &[(2, 0.25)]), 3), "voice silenced");
    // cam still hears prod on channel 1.
    m.key(1, 1, KeyAction::Down).unwrap();
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 2));
    assert!(m.is_killed(2));
}

#[test]
fn mic_kill_ends_call_key_not_call() {
    let mut m = mixer(&cfg());
    let c = m.call_start(2, 4).unwrap();
    m.call_answer(4, c).unwrap();
    m.call_key(2, c, true).unwrap();
    m.call_key(4, c, true).unwrap();
    m.mic_kill(1, 2).unwrap();
    assert_eq!(
        m.calls_of(2),
        vec![(c, 4, connect_proto::CallState::Active)],
        "the call stays"
    );
    assert!(!heard(&tick(&mut m, &[(2, 0.25)]), 4), "cam's call key up");
    assert!(heard(&tick(&mut m, &[(4, 0.25)]), 2), "a1's key untouched");
}

#[test]
fn call_signal_recipients_have_listen_permission_even_if_off() {
    let mut m = mixer(&cfg());
    m.listen(3, 1, false, 0.0).unwrap();
    // Listen on 1: cam, talent (listening off), dir; never prod's own devices; not a1.
    assert_eq!(m.call_signal(1, 1), Ok(vec![2, 3, 6]));
    assert_eq!(m.call_signal(2, 1), Ok(vec![1, 3, 5, 6]));
    assert_eq!(m.call_signal(6, 2), Ok(vec![1, 2, 3, 5]));
    // A killed session may still signal.
    m.mic_kill(1, 2).unwrap();
    assert_eq!(m.call_signal(2, 1), Ok(vec![1, 3, 5, 6]));
}

#[test]
fn call_signal_without_talk_not_permitted() {
    let m = mixer(&cfg());
    assert_eq!(m.call_signal(3, 1), Err(MixError::NotPermitted));
    assert_eq!(m.call_signal(1, 3), Err(MixError::NotPermitted));
    assert_eq!(m.call_signal(1, 200), Err(MixError::NotPermitted));
    assert_eq!(m.call_signal(99, 1), Err(MixError::UnknownSession));
}

#[test]
fn reply_target_is_last_talkable_channel() {
    let mut m = mixer(&cfg());
    assert_eq!(m.reply_target(1), None);
    m.key(2, 1, KeyAction::Down).unwrap();
    tick(&mut m, &[(2, 0.25)]);
    assert_eq!(
        m.reply_target(1),
        Some(Reply::Channel {
            channel: 1,
            from: 2
        })
    );
    // Second device of the same person too.
    assert_eq!(
        m.reply_target(5),
        Some(Reply::Channel {
            channel: 1,
            from: 2
        })
    );
    // Talent and dir may not talk on 1: no target.
    assert_eq!(m.reply_target(3), None);
    assert_eq!(m.reply_target(6), None);
    // Never self.
    assert_eq!(m.reply_target(2), None);

    // Persists after the talker stops.
    m.key(2, 1, KeyAction::Up).unwrap();
    tick(&mut m, &[(2, 0.25)]);
    tick(&mut m, &[]);
    assert_eq!(
        m.reply_target(1),
        Some(Reply::Channel {
            channel: 1,
            from: 2
        })
    );

    // The last talker wins.
    m.key(6, 2, KeyAction::Down).unwrap();
    tick(&mut m, &[(6, 0.25)]);
    assert_eq!(
        m.reply_target(1),
        Some(Reply::Channel {
            channel: 2,
            from: 6
        })
    );
    // A keyed session that sends no voice this tick is not a talker.
    m.key(2, 1, KeyAction::Down).unwrap();
    tick(&mut m, &[]);
    assert_eq!(
        m.reply_target(1),
        Some(Reply::Channel {
            channel: 2,
            from: 6
        })
    );
    assert_eq!(m.reply_target(99), None);
}

#[test]
fn reply_target_ignores_listen_only_channel() {
    let mut m = mixer(&cfg());
    m.key(4, 3, KeyAction::Down).unwrap();
    let out = tick(&mut m, &[(4, 0.25)]);
    assert!(heard(&out, 1), "prod hears a1 on 3");
    assert_eq!(m.reply_target(1), None, "but may not talk on 3");

    // An IFB into talent's ear is not a reply route either.
    m.ifb_key(1, 1, KeyAction::Down).unwrap();
    assert!(heard(&tick(&mut m, &[(1, 0.25)]), 3));
    assert_eq!(m.reply_target(3), None);

    // The loudest talkable route wins, even when a louder listen-only route carries the voice.
    let mut c = cfg();
    c.members[0].assigns = vec![assign(1, true, true, -6.0, 0.0), both(2), listen_only(3)];
    c.members[4].assigns = vec![both(1), both(2), both(3)];
    let mut m = mixer(&c);
    m.key(6, 1, KeyAction::Down).unwrap();
    m.key(6, 3, KeyAction::Down).unwrap();
    tick(&mut m, &[(6, 0.25)]);
    assert_eq!(
        m.reply_target(1),
        Some(Reply::Channel {
            channel: 1,
            from: 6
        })
    );
}

#[test]
fn reply_call_beats_channel_only_when_louder() {
    let mut m = mixer(&cfg());
    // cam reaches prod on channel 1 at 0 dB and through an active call.
    let c = m.call_start(1, 2).unwrap();
    m.call_answer(2, c).unwrap();
    m.call_key(2, c, true).unwrap();
    m.key(2, 1, KeyAction::Down).unwrap();
    tick(&mut m, &[(2, 0.25)]);
    assert_eq!(
        m.reply_target(1),
        Some(Reply::Channel {
            channel: 1,
            from: 2
        }),
        "equal gain: the channel"
    );
    m.listen(1, 1, true, -6.0).unwrap();
    tick(&mut m, &[(2, 0.25)]);
    assert_eq!(m.reply_target(1), Some(Reply::Call { call: c, from: 2 }));
    // Call only.
    m.key(2, 1, KeyAction::Up).unwrap();
    m.listen(1, 1, true, 0.0).unwrap();
    tick(&mut m, &[(2, 0.25)]);
    assert_eq!(m.reply_target(1), Some(Reply::Call { call: c, from: 2 }));
    // The other device of prod is not in the call.
    assert_eq!(
        m.reply_target(5),
        Some(Reply::Channel {
            channel: 1,
            from: 2
        })
    );
}

#[test]
fn reply_target_call_cleared_when_call_ends() {
    let mut m = mixer(&cfg());
    let c = m.call_start(1, 4).unwrap();
    m.call_answer(4, c).unwrap();
    m.call_key(4, c, true).unwrap();
    tick(&mut m, &[(4, 0.25)]);
    assert_eq!(m.reply_target(1), Some(Reply::Call { call: c, from: 4 }));
    // The key going up keeps it.
    m.call_key(4, c, false).unwrap();
    tick(&mut m, &[(4, 0.25)]);
    assert_eq!(m.reply_target(1), Some(Reply::Call { call: c, from: 4 }));
    m.call_end(4, c).unwrap();
    assert_eq!(m.reply_target(1), None);

    // A call ended by the other side leaving.
    let c = m.call_start(1, 4).unwrap();
    m.call_answer(4, c).unwrap();
    m.call_key(4, c, true).unwrap();
    tick(&mut m, &[(4, 0.25)]);
    assert_eq!(m.reply_target(1), Some(Reply::Call { call: c, from: 4 }));
    m.remove_session(4);
    assert_eq!(m.reply_target(1), None);
}

#[test]
fn reply_target_cleared_when_talk_revoked() {
    let c = cfg();
    let mut m = mixer(&c);
    m.key(2, 1, KeyAction::Down).unwrap();
    tick(&mut m, &[(2, 0.25)]);
    m.key(6, 2, KeyAction::Down).unwrap();
    tick(&mut m, &[(6, 0.25)]);
    // cam's target: dir? cam listens on 2 but may not talk there.
    assert_eq!(m.reply_target(2), None);
    assert_eq!(
        m.reply_target(1),
        Some(Reply::Channel {
            channel: 2,
            from: 6
        })
    );
    assert_eq!(
        m.reply_target(6),
        None,
        "dir listens on 1 but may not talk there"
    );

    // Talk on 1 kept, talk on 2 revoked for prod: its channel-2 target goes.
    let mut next = c.clone();
    next.version = 2;
    next.members[0].assigns = vec![both(1), listen_only(2), listen_only(3)];
    m.apply_config(&next);
    assert_eq!(m.reply_target(1), None);

    // A target on a channel the member keeps talk on stays.
    m.key(2, 1, KeyAction::Down).unwrap();
    tick(&mut m, &[(2, 0.25)]);
    let mut again = next.clone();
    again.version = 3;
    again.members[0].assigns = vec![both(1), both(2), listen_only(3)];
    m.apply_config(&again);
    assert_eq!(
        m.reply_target(1),
        Some(Reply::Channel {
            channel: 1,
            from: 2
        })
    );
}

#[test]
fn config_change_revokes_all_talk_and_controller() {
    let c = cfg();
    let mut m = mixer(&c);
    m.all_talk(1, KeyAction::Latch).unwrap();
    m.all_talk(1, KeyAction::Down).unwrap();
    assert!(!m.talking().channels.is_empty());

    let mut next = c.clone();
    next.version = 2;
    next.members[0].all_talk = false;
    next.members[0].controller = false;
    assert!(m.apply_config(&next).is_empty());
    assert!(m.talking().channels.is_empty());
    assert!(!m.is_transmitting(1));
    assert!(!heard(&tick(&mut m, &[(1, 0.25)]), 2));
    assert_eq!(m.all_talk(1, KeyAction::Down), Err(MixError::NotPermitted));
    m.key(2, 1, KeyAction::Latch).unwrap();
    assert_eq!(m.mic_kill(1, 2), Err(MixError::NotPermitted));
    assert!(!m.is_killed(2));
    let view = m.view(1).unwrap();
    assert!(!view.all_talk && !view.controller);

    // Granting all-talk again does not restore the dropped key: dropped, not suspended.
    let mut back = c.clone();
    back.version = 3;
    m.apply_config(&back);
    assert!(m.talking().channels == vec![(1, vec![2])]);
    assert!(!m.is_transmitting(1));
    assert_eq!(m.mic_kill(1, 2), Ok(()));
}
