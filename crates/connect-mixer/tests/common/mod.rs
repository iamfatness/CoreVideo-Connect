#![allow(dead_code)]

use std::collections::HashMap;

use connect_mixer::{FRAME, Mixer};
use connect_proto::{
    Assign, Channel, ChannelId, DEFAULT_DUCK_DB, Feed, FeedAssign, FeedId, Ifb, IfbId,
    MemberConfig, MemberKind, SessionId, ShowConfig,
};

pub fn assign(channel: ChannelId, talk: bool, listen: bool, level_db: f32, pan: f32) -> Assign {
    Assign {
        channel,
        talk,
        listen,
        level_db,
        pan,
    }
}

/// Talk and listen at 0 dB, centre.
pub fn both(channel: ChannelId) -> Assign {
    assign(channel, true, true, 0.0, 0.0)
}

pub fn talk_only(channel: ChannelId) -> Assign {
    assign(channel, true, false, 0.0, 0.0)
}

pub fn listen_only(channel: ChannelId) -> Assign {
    assign(channel, false, true, 0.0, 0.0)
}

pub fn person(id: &str, assigns: Vec<Assign>) -> MemberConfig {
    MemberConfig {
        id: id.to_string(),
        kind: MemberKind::Person,
        person: Some(format!("p_{id}")),
        name: id.to_string(),
        assigns,
        role: None,
        feeds: vec![],
        ifb_talk: vec![],
        controller: false,
        all_talk: false,
        tally_pin: None,
    }
}

pub fn guest(id: &str, assigns: Vec<Assign>) -> MemberConfig {
    MemberConfig {
        id: id.to_string(),
        kind: MemberKind::GuestLink,
        person: None,
        name: id.to_string(),
        assigns,
        role: None,
        feeds: vec![],
        ifb_talk: vec![],
        controller: false,
        all_talk: false,
        tally_pin: None,
    }
}

pub fn show(channels: &[ChannelId], members: Vec<MemberConfig>) -> ShowConfig {
    ShowConfig {
        show: "sh_test".into(),
        org: "org_test".into(),
        name: "Test show".into(),
        version: 1,
        channels: channels
            .iter()
            .map(|&id| Channel {
                id,
                name: format!("ch{id}"),
                color: "#336699".into(),
            })
            .collect(),
        members,
        feeds: vec![],
        ifbs: vec![],
        ifb_duck_db: DEFAULT_DUCK_DB,
        slug: None,
    }
}

pub fn feed(id: FeedId, publisher: &str) -> Feed {
    Feed {
        id,
        name: format!("feed{id}"),
        color: "#aa3300".into(),
        publisher: publisher.to_string(),
    }
}

pub fn ifb(id: IfbId, talent: &str) -> Ifb {
    Ifb {
        id,
        name: format!("ifb{id}"),
        talent: talent.to_string(),
    }
}

pub fn feed_assign(feed: FeedId, level_db: f32, pan: f32) -> FeedAssign {
    FeedAssign {
        feed,
        level_db,
        pan,
    }
}

pub type Out = HashMap<SessionId, [f32; 2 * FRAME]>;

/// One tick with each listed session feeding a constant frame at `level`.
pub fn tick(m: &mut Mixer, talkers: &[(SessionId, f32)]) -> Out {
    let mut out = Out::new();
    tick_into(m, talkers, &mut out);
    out
}

pub fn tick_into(m: &mut Mixer, talkers: &[(SessionId, f32)], out: &mut Out) {
    tick_feeds_into(m, talkers, &[], out);
}

/// One tick with voice from `talkers` and feed input from `feeds`, each a constant frame.
pub fn tick_feeds(m: &mut Mixer, talkers: &[(SessionId, f32)], feeds: &[(SessionId, f32)]) -> Out {
    let mut out = Out::new();
    tick_feeds_into(m, talkers, feeds, &mut out);
    out
}

pub fn tick_feeds_into(
    m: &mut Mixer,
    talkers: &[(SessionId, f32)],
    feeds: &[(SessionId, f32)],
    out: &mut Out,
) {
    let frames = |list: &[(SessionId, f32)]| -> HashMap<SessionId, [f32; FRAME]> {
        list.iter().map(|&(s, v)| (s, [v; FRAME])).collect()
    };
    m.mix(&frames(talkers), &frames(feeds), out);
}

/// Left channel of an interleaved stereo frame.
pub fn left(frame: &[f32; 2 * FRAME]) -> Vec<f32> {
    frame.iter().step_by(2).copied().collect()
}

/// Right channel of an interleaved stereo frame.
pub fn right(frame: &[f32; 2 * FRAME]) -> Vec<f32> {
    frame.iter().skip(1).step_by(2).copied().collect()
}

pub fn peak(frame: &[f32; 2 * FRAME]) -> f32 {
    frame.iter().fold(0.0f32, |a, s| a.max(s.abs()))
}

pub fn heard(out: &Out, s: SessionId) -> bool {
    out[&s].iter().any(|v| v.abs() > 1e-6)
}
