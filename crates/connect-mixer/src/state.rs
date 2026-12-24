//! Show tables and per-session state.
//!
//! Channel ids are `1..=128`, so every per-channel set is one `u128` bit mask (bit `id - 1`); feeds
//! (`1..=64`) are a `u64` mask and IFBs (`1..=32`) a `u32` mask the same way. Every mask a session
//! holds is intersected with its member's masks wherever it is read, so a stale bit can never open a
//! route the show config does not grant.

use std::collections::HashMap;

use connect_proto::{
    Channel, ChannelId, ChannelView, DEFAULT_DUCK_DB, Feed, FeedView, Ifb, IfbView, KeyAction,
    MAX_CHANNEL_ID, MAX_DUCK_DB, MAX_LEVEL_DB, MIN_CHANNEL_ID, MIN_DUCK_DB, MIN_LEVEL_DB, MemberId,
    MemberKind, Reply, SessionId, ShowConfig, ShowView,
};

use crate::feeds::{FEEDS, FeedMask, feed_bit};
use crate::ifb::{IfbMask, ifb_bit};
use crate::limiter::Limiter;
use crate::mix::Stream;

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

/// A pan in range; NaN falls back to `fallback`.
pub(crate) fn clamp_pan(pan: f32, fallback: f32) -> f32 {
    if pan.is_nan() {
        fallback
    } else {
        pan.clamp(-1.0, 1.0)
    }
}

/// One member's grants, flattened for the mix.
pub(crate) struct MemberTable {
    pub id: MemberId,
    pub name: String,
    pub person: bool,
    /// Channels the member has any assign on.
    pub assigned: Mask,
    pub talk: Mask,
    pub listen: Mask,
    pub level_db: [f32; CHANNELS],
    pub pan: [f32; CHANNELS],
    /// Feeds the member has a feed assign for.
    pub feeds: FeedMask,
    pub feed_level_db: [f32; FEEDS],
    pub feed_pan: [f32; FEEDS],
    /// Feeds whose publisher is this member.
    pub publishes: FeedMask,
    /// IFBs the member may key.
    pub ifb_talk: IfbMask,
    /// IFBs whose talent is this member.
    pub talent_of: IfbMask,
    pub role: Option<String>,
    pub controller: bool,
    pub all_talk: bool,
    pub tally: bool,
}

/// The show config as the mixer uses it.
pub(crate) struct Show {
    pub name: String,
    /// Sorted by id; only valid ids.
    pub channels: Vec<Channel>,
    /// Sorted by id; only valid ids whose publisher is a member.
    pub feeds: Vec<Feed>,
    /// Sorted by id; only valid ids whose talent is a member, with the talent's member index.
    pub ifbs: Vec<(Ifb, usize)>,
    pub members: Vec<MemberTable>,
    pub by_id: HashMap<MemberId, usize>,
    /// Linear gain an IFB applies to its talent's feeds.
    pub duck_gain: f32,
}

impl Show {
    /// Builds the tables. The config should already pass `connect_proto::validate`; anything it would
    /// reject is dropped here rather than trusted: channel, feed and IFB ids out of range or repeated
    /// (the first wins), feeds whose publisher and IFBs whose talent is not a member, assigns, feed
    /// assigns and `ifb_talk` entries for things the show does not have, repeated assigns on one
    /// channel or feed (the first wins), and repeated member ids (the first wins). Levels are clamped
    /// to `-60..=6` dB and pans to `-1..=1`; NaN becomes -60 dB / 0. The duck is clamped to
    /// `-40..=0` dB; NaN becomes the default -12 dB.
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

        // Members first (feeds and IFBs name them), remembering which config entry each came from.
        let mut members = Vec::with_capacity(cfg.members.len());
        let mut by_id = HashMap::with_capacity(cfg.members.len());
        let mut sources = Vec::with_capacity(cfg.members.len());
        for m in &cfg.members {
            if by_id.contains_key(&m.id) {
                continue;
            }
            let mut t = MemberTable {
                id: m.id.clone(),
                name: m.name.clone(),
                person: m.kind == MemberKind::Person,
                assigned: 0,
                talk: 0,
                listen: 0,
                level_db: [0.0; CHANNELS],
                pan: [0.0; CHANNELS],
                feeds: 0,
                feed_level_db: [0.0; FEEDS],
                feed_pan: [0.0; FEEDS],
                publishes: 0,
                ifb_talk: 0,
                talent_of: 0,
                role: m.role.clone(),
                controller: m.controller,
                all_talk: m.all_talk,
                tally: m.tally_pin.is_some(),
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
                t.pan[i] = clamp_pan(a.pan, 0.0);
            }
            by_id.insert(m.id.clone(), members.len());
            members.push(t);
            sources.push(m);
        }

        let mut feeds: Vec<Feed> = Vec::new();
        let mut feed_mask: FeedMask = 0;
        for f in &cfg.feeds {
            let (Some(b), Some(&publisher)) = (feed_bit(f.id), by_id.get(&f.publisher)) else {
                continue;
            };
            if feed_mask & b != 0 {
                continue;
            }
            feed_mask |= b;
            members[publisher].publishes |= b;
            feeds.push(f.clone());
        }
        feeds.sort_by_key(|f| f.id);

        let mut ifbs: Vec<(Ifb, usize)> = Vec::new();
        let mut ifb_mask: IfbMask = 0;
        for i in &cfg.ifbs {
            let (Some(b), Some(&talent)) = (ifb_bit(i.id), by_id.get(&i.talent)) else {
                continue;
            };
            if ifb_mask & b != 0 {
                continue;
            }
            ifb_mask |= b;
            members[talent].talent_of |= b;
            ifbs.push((i.clone(), talent));
        }
        ifbs.sort_by_key(|(i, _)| i.id);

        for (t, m) in members.iter_mut().zip(sources) {
            for a in &m.feeds {
                let Some(b) = feed_bit(a.feed) else { continue };
                if feed_mask & b == 0 || t.feeds & b != 0 {
                    continue;
                }
                let i = (a.feed - 1) as usize;
                t.feeds |= b;
                t.feed_level_db[i] = clamp_level(a.level_db, MIN_LEVEL_DB);
                t.feed_pan[i] = clamp_pan(a.pan, 0.0);
            }
            for &i in &m.ifb_talk {
                if let Some(b) = ifb_bit(i) {
                    t.ifb_talk |= b & ifb_mask;
                }
            }
        }

        let duck_db = if cfg.ifb_duck_db.is_nan() {
            DEFAULT_DUCK_DB
        } else {
            cfg.ifb_duck_db.clamp(MIN_DUCK_DB, MAX_DUCK_DB)
        };
        Show {
            name: cfg.name.clone(),
            channels,
            feeds,
            ifbs,
            members,
            by_id,
            duck_gain: db_to_gain(duck_db),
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
        let feeds = self
            .feeds
            .iter()
            .filter_map(|f| {
                let b = feed_bit(f.id)?;
                let listen = t.feeds & b != 0;
                let publish = t.publishes & b != 0;
                let i = (f.id - 1) as usize;
                (listen || publish).then(|| FeedView {
                    id: f.id,
                    name: f.name.clone(),
                    color: f.color.clone(),
                    listen,
                    level_db: if listen { t.feed_level_db[i] } else { 0.0 },
                    pan: if listen { t.feed_pan[i] } else { 0.0 },
                    publish,
                })
            })
            .collect();
        let ifbs = self
            .ifbs
            .iter()
            .filter(|(i, _)| ifb_bit(i.id).is_some_and(|b| t.ifb_talk & b != 0))
            .map(|(i, talent)| IfbView {
                id: i.id,
                name: i.name.clone(),
                talent: self.members[*talent].name.clone(),
            })
            .collect();
        ShowView {
            name: self.name.clone(),
            channels,
            feeds,
            ifbs,
            role: t.role.clone(),
            controller: t.controller,
            all_talk: t.all_talk,
            tally: t.tally,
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
    pub ifb_down: IfbMask,
    pub ifb_latched: IfbMask,
    pub feed_listen: FeedMask,
    /// Feeds whose level and pan the session set itself with `Mixer::feed_listen`. The others follow
    /// the feed assign when the config changes.
    pub feed_overridden: FeedMask,
    /// Linear listen gain and pan per feed (index `id - 1`).
    pub feed_gain: [f32; FEEDS],
    pub feed_pan: [f32; FEEDS],
    /// Linear gain applied to every feed this session hears: 1.0, or the show's IFB duck while an
    /// IFB to this session's member is keyed. Ramped across one tick on every change.
    pub duck: f32,
    /// All-talk key down / latched (talks on every channel in the member's `talk` while it has
    /// `all_talk`).
    pub all_down: bool,
    pub all_latched: bool,
    /// Held muted by a remote mic kill: no key counts until the session presses Down or Latch on a
    /// key, or puts a call key down.
    pub killed: bool,
    /// Who the reply key answers (updated by `Mixer::mix`).
    pub reply: Option<Reply>,
    pub limiter: Limiter,
    /// The mix its downlink carried at the last tick.
    pub stream: Stream,
    /// It has been through at least one mix (its downlink has a stream).
    pub mixed: bool,
    /// Consecutive ticks its output was under -50 dBFS.
    pub quiet: u8,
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
            ifb_down: 0,
            ifb_latched: 0,
            feed_listen: 0,
            feed_overridden: 0,
            feed_gain: [1.0; FEEDS],
            feed_pan: [0.0; FEEDS],
            duck: 1.0,
            all_down: false,
            all_latched: false,
            killed: false,
            reply: None,
            limiter: Limiter::new(),
            stream: Stream::Own,
            mixed: false,
            quiet: 0,
        };
        s.start_listening(t, t.listen);
        s.start_feed_listening(t, t.feeds);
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

    /// Listens to every feed in `feeds` at the feed assign's level and pan.
    pub fn start_feed_listening(&mut self, t: &MemberTable, feeds: FeedMask) {
        let mut m = feeds & t.feeds;
        self.feed_listen |= m;
        while m != 0 {
            let i = m.trailing_zeros() as usize;
            m &= m - 1;
            self.feed_gain[i] = db_to_gain(t.feed_level_db[i]);
            self.feed_pan[i] = t.feed_pan[i];
        }
    }

    /// Channels this session is talking on right now, as permitted by its member's assigns: its
    /// channel keys, plus every talk channel while all-talk is keyed and the member has it. None
    /// while killed.
    pub fn talk_mask(&self, t: &MemberTable) -> Mask {
        if self.killed {
            return 0;
        }
        let all = if t.all_talk && (self.all_down || self.all_latched) {
            Mask::MAX
        } else {
            0
        };
        (self.down | self.latched | all) & t.talk
    }

    /// IFBs this session is keying right now, as permitted by its member's `ifb_talk`. None while
    /// killed.
    pub fn ifb_mask(&self, t: &MemberTable) -> IfbMask {
        if self.killed {
            return 0;
        }
        (self.ifb_down | self.ifb_latched) & t.ifb_talk
    }

    /// A permitted Down or Latch on any key clears a mic kill.
    pub fn unkill(&mut self, a: KeyAction) {
        if matches!(a, KeyAction::Down | KeyAction::Latch) {
            self.killed = false;
        }
    }
}
