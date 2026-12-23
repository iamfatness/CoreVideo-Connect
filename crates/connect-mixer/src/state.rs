//! Show tables and per-session state.
//!
//! Channel ids are `1..=128`, so every per-channel set is one `u128` bit mask (bit `id - 1`). Every
//! mask a session holds is intersected with its member's assign masks wherever it is read, so a
//! stale bit can never open a route the show config does not grant.

use std::collections::HashMap;

use connect_proto::{
    Channel, ChannelId, ChannelView, MAX_CHANNEL_ID, MAX_LEVEL_DB, MIN_CHANNEL_ID, MIN_LEVEL_DB,
    MemberId, MemberKind, SessionId, ShowConfig, ShowView,
};

use crate::limiter::Limiter;

/// One bit per channel id: bit `id - 1`.
pub(crate) type Mask = u128;
pub(crate) const CHANNELS: usize = MAX_CHANNEL_ID as usize;

/// The mask bit for a channel id, or `None` outside `1..=128`.
pub(crate) fn bit(ch: ChannelId) -> Option<Mask> {
    (MIN_CHANNEL_ID..=MAX_CHANNEL_ID)
        .contains(&ch)
        .then(|| 1u128 << (ch - 1))
}

pub(crate) fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// A level in range; NaN falls back to `fallback`.
pub(crate) fn clamp_level(db: f32, fallback: f32) -> f32 {
    if db.is_nan() {
        fallback
    } else {
        db.clamp(MIN_LEVEL_DB, MAX_LEVEL_DB)
    }
}

/// One member's assigns, flattened for the mix.
pub(crate) struct MemberTable {
    pub id: MemberId,
    pub person: bool,
    /// Channels the member has any assign on.
    pub assigned: Mask,
    pub talk: Mask,
    pub listen: Mask,
    pub level_db: [f32; CHANNELS],
    pub pan: [f32; CHANNELS],
}

/// The show config as the mixer uses it.
pub(crate) struct Show {
    pub name: String,
    /// Sorted by id; only valid ids.
    pub channels: Vec<Channel>,
    pub members: Vec<MemberTable>,
    pub by_id: HashMap<MemberId, usize>,
}

impl Show {
    /// Builds the tables. The config should already pass `connect_proto::validate`; anything it would
    /// reject is dropped here rather than trusted: channel ids outside `1..=128`, assigns on channels the
    /// show does not have, repeated assigns on one channel (the first wins), and repeated member ids
    /// (the first wins). Levels are clamped to `-60..=6` dB and pans to `-1..=1`; NaN becomes -60 dB / 0.
    pub fn build(cfg: &ShowConfig) -> Show {
        let mut channels: Vec<Channel> = Vec::new();
        let mut show_mask: Mask = 0;
        for ch in &cfg.channels {
            if let Some(b) = bit(ch.id)
                && show_mask & b == 0
            {
                show_mask |= b;
                channels.push(ch.clone());
            }
        }
        channels.sort_by_key(|c| c.id);

        let mut members = Vec::with_capacity(cfg.members.len());
        let mut by_id = HashMap::with_capacity(cfg.members.len());
        for m in &cfg.members {
            if by_id.contains_key(&m.id) {
                continue;
            }
            let mut t = MemberTable {
                id: m.id.clone(),
                person: m.kind == MemberKind::Person,
                assigned: 0,
                talk: 0,
                listen: 0,
                level_db: [0.0; CHANNELS],
                pan: [0.0; CHANNELS],
            };
            for a in &m.assigns {
                let Some(b) = bit(a.channel) else { continue };
                if show_mask & b == 0 || t.assigned & b != 0 {
                    continue;
                }
                let i = (a.channel - 1) as usize;
                t.assigned |= b;
                if a.talk {
                    t.talk |= b;
                }
                if a.listen {
                    t.listen |= b;
                }
                t.level_db[i] = clamp_level(a.level_db, MIN_LEVEL_DB);
                t.pan[i] = if a.pan.is_nan() {
                    0.0
                } else {
                    a.pan.clamp(-1.0, 1.0)
                };
            }
            by_id.insert(m.id.clone(), members.len());
            members.push(t);
        }
        Show {
            name: cfg.name.clone(),
            channels,
            members,
            by_id,
        }
    }

    pub fn view(&self, member: usize) -> ShowView {
        let t = &self.members[member];
        let channels = self
            .channels
            .iter()
            .filter(|c| bit(c.id).is_some_and(|b| t.assigned & b != 0))
            .map(|c| {
                let b = bit(c.id).unwrap_or(0);
                let i = (c.id - 1) as usize;
                ChannelView {
                    channel: c.clone(),
                    talk: t.talk & b != 0,
                    listen: t.listen & b != 0,
                    level_db: t.level_db[i],
                    pan: t.pan[i],
                }
            })
            .collect();
        ShowView {
            name: self.name.clone(),
            channels,
        }
    }
}

/// One connected session.
pub(crate) struct Session {
    pub id: SessionId,
    /// Index into `Show::members`.
    pub member: usize,
    /// `Some(member index)` for a Person member: all sessions of one person are one self. Guest-link
    /// sessions are each their own person, so `None`.
    pub person: Option<usize>,
    pub down: Mask,
    pub latched: Mask,
    pub listen: Mask,
    /// Channels whose listen level the session set itself with `Mixer::listen`. The others follow the
    /// assign's level when the config changes.
    pub overridden: Mask,
    /// Linear listen gain per channel (index `id - 1`).
    pub gain: [f32; CHANNELS],
    pub limiter: Limiter,
}

impl Session {
    pub fn new(id: SessionId, member: usize, t: &MemberTable) -> Session {
        let mut s = Session {
            id,
            member,
            person: t.person.then_some(member),
            down: 0,
            latched: 0,
            listen: 0,
            overridden: 0,
            gain: [1.0; CHANNELS],
            limiter: Limiter::new(),
        };
        s.start_listening(t, t.listen);
        s
    }

    /// Listens on every channel in `channels` at the assign's level.
    pub fn start_listening(&mut self, t: &MemberTable, channels: Mask) {
        let mut m = channels & t.listen;
        self.listen |= m;
        while m != 0 {
            let i = m.trailing_zeros() as usize;
            m &= m - 1;
            self.gain[i] = db_to_gain(t.level_db[i]);
        }
    }

    /// Channels this session is talking on right now, as permitted by its member's assigns.
    pub fn talk_mask(&self, t: &MemberTable) -> Mask {
        (self.down | self.latched) & t.talk
    }
}
