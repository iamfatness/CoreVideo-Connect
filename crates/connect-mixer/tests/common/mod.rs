#![allow(dead_code)]

use std::collections::HashMap;

use connect_mixer::{FRAME, Mixer};
use connect_proto::{Assign, Channel, ChannelId, MemberConfig, MemberKind, SessionId, ShowConfig};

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
    }
}

pub fn guest(id: &str, assigns: Vec<Assign>) -> MemberConfig {
    MemberConfig {
        id: id.to_string(),
        kind: MemberKind::GuestLink,
        person: None,
        name: id.to_string(),
        assigns,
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
    let inputs: HashMap<SessionId, [f32; FRAME]> =
        talkers.iter().map(|&(s, v)| (s, [v; FRAME])).collect();
    m.mix(&inputs, out);
}

pub fn peak(frame: &[f32; 2 * FRAME]) -> f32 {
    frame.iter().fold(0.0f32, |a, s| a.max(s.abs()))
}

pub fn heard(out: &Out, s: SessionId) -> bool {
    out[&s].iter().any(|v| v.abs() > 1e-6)
}
