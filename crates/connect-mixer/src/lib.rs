//! Per-listener mix-minus mixer for CoreVideo Connect. Pure: no I/O, no clocks, no threads.
//!
//! Every 10 ms tick builds one personal stereo mix per listener from the talkers routed to it. Channel
//! access comes only from the show config: a talker counts on channel `c` only while its member's
//! assign for `c` has `talk` and its key is down or latched, and a listener hears `c` only while its
//! assign has `listen` and it listens. A listener never hears itself or another device of the same
//! person. A talker reachable through several routes is summed once, at the loudest route's gain and
//! pan; an active private call with the talker's call key down is a 0 dB centre route, and so is an
//! IFB the talker keys whose talent is the listener's member. Program feeds are listen-only: a
//! listener hears a feed while its member has a feed assign for it and it listens, at its own level
//! and pan, ducked by the show's `ifb_duck_db` while any IFB to its member is keyed; never its own
//! feed. Feeds are summed after voice. Each output is limited to -1 dBFS.
//!
//! Pro keys (spec 7, `keys.rs`): all-talk keys every channel the member may talk on; a controller's
//! remote mic kill drops another session's keys and holds it muted (never disconnected) until it
//! keys again; a call signal reaches every member with listen on the channel; each listener's reply
//! target follows the loudest talkable route (or call) that reached it.

mod calls;
mod feeds;
mod ifb;
mod keys;
mod limiter;
mod mix;
mod state;

use std::collections::HashMap;

use connect_proto::{
    CallId, CallState, ChannelId, IfbId, KeyAction, MemberId, Reply, SessionId, ShowConfig,
    ShowView,
};

pub use calls::MAX_CALLS;
pub use limiter::{CEILING, RELEASE_S};
pub use mix::{Origin, QUIET_TICKS, Stream};

use calls::Calls;
use feeds::Publishers;
use ifb::ifb_bit;
use limiter::Release;
use mix::{Groups, Scratch};
use state::{Session, Show, bit, clamp_level, db_to_gain};

/// Sample rate, Hz.
pub const RATE: u32 = 48_000;
/// Samples per 10 ms tick, per channel.
pub const FRAME: usize = 480;

#[derive(Debug, PartialEq)]
pub enum MixError {
    UnknownSession,
    UnknownMember,
    NotPermitted,
    NoSuchCall,
    /// Another session holds it (the feed another session publishes).
    Busy,
}

/// Who is keyed right now: on each channel and into each IFB (only those with someone keyed),
/// sorted by id and then session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TalkingNow {
    pub channels: Vec<(ChannelId, Vec<SessionId>)>,
    pub ifbs: Vec<(IfbId, Vec<SessionId>)>,
}

pub struct Mixer {
    show: Show,
    sessions: Vec<Session>,
    /// Session id to index in `sessions`.
    index: HashMap<SessionId, usize>,
    calls: Calls,
    publishers: Publishers,
    release: Release,
    scratch: Scratch,
    groups: Groups,
}

impl Mixer {
    pub fn new(cfg: &ShowConfig) -> Self {
        Mixer {
            show: Show::build(cfg),
            sessions: Vec::new(),
            index: HashMap::new(),
            calls: Calls::new(),
            publishers: Publishers::new(),
            release: Release::new(),
            scratch: Scratch::new(),
            groups: Groups::new(),
        }
    }

    /// Replaces the show config. Sessions stay, except those whose member is gone: they are removed
    /// (keys released, calls ended) and their ids returned, sorted. For the rest, keys on channels the
    /// member may no longer talk on are dropped (not suspended: a later grant does not restore them),
    /// listens it may no longer hear are dropped, and channels newly granted listen start listening at
    /// the assign's level, as on join. A listen level persists only where the session itself set it
    /// with [`Mixer::listen`]; every other listened channel takes the new assign's `level_db`. Pan
    /// always follows the config.
    ///
    /// Feeds and IFBs the same way: IFB keys the member may no longer key and feed listens without a
    /// feed assign are dropped (not suspended); newly assigned feeds start listening at the assign's
    /// level and pan; a feed listen keeps the session's own level and pan only where it set them with
    /// [`Mixer::feed_listen`]. A session whose member is no longer a feed's publisher (or whose feed
    /// is gone) stops publishing it.
    pub fn apply_config(&mut self, cfg: &ShowConfig) -> Vec<SessionId> {
        let show = Show::build(cfg);
        let mut gone: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|s| !show.by_id.contains_key(&self.show.members[s.member].id))
            .map(|s| s.id)
            .collect();
        gone.sort_unstable();
        for &s in &gone {
            self.remove_session(s);
        }
        for s in &mut self.sessions {
            let old = &self.show.members[s.member];
            let member = show.by_id[&old.id];
            let new = &show.members[member];
            s.down &= new.talk;
            s.latched &= new.talk;
            s.listen &= new.listen;
            s.overridden &= new.listen;
            // Listened channels the session never set itself, plus newly granted ones: assign level.
            let follow = (s.listen & !s.overridden) | (new.listen & !old.listen);
            s.start_listening(new, follow);
            s.ifb_down &= new.ifb_talk;
            s.ifb_latched &= new.ifb_talk;
            if !new.all_talk {
                s.all_down = false;
                s.all_latched = false;
            }
            if let Some(Reply::Channel { channel, .. }) = s.reply
                && bit(channel).is_none_or(|b| new.talk & b == 0)
            {
                s.reply = None;
            }
            s.feed_listen &= new.feeds;
            s.feed_overridden &= new.feeds;
            let follow = (s.feed_listen & !s.feed_overridden) | (new.feeds & !old.feeds);
            s.start_feed_listening(new, follow);
            s.member = member;
            s.person = new.person.then_some(member);
        }
        self.show = show;
        for (i, p) in self.publishers.by_feed.iter_mut().enumerate() {
            let Some(s) = *p else { continue };
            let allowed = self.index.get(&s).is_some_and(|&slot| {
                self.show.members[self.sessions[slot].member].publishes & (1u64 << i) != 0
            });
            if !allowed {
                *p = None;
            }
        }
        gone
    }

    /// Joins `member` as session `s`, listening to every channel its assigns allow at their levels. An
    /// id already in use is replaced: the old session is removed first.
    pub fn add_session(&mut self, s: SessionId, member: &MemberId) -> Result<ShowView, MixError> {
        let &m = self.show.by_id.get(member).ok_or(MixError::UnknownMember)?;
        self.remove_session(s);
        self.index.insert(s, self.sessions.len());
        self.sessions
            .push(Session::new(s, m, &self.show.members[m]));
        Ok(self.show.view(m))
    }

    /// Removes a session: its keys (talk and IFB) go with it, its calls end and it stops publishing.
    /// Unknown ids are ignored.
    pub fn remove_session(&mut self, s: SessionId) {
        let Some(slot) = self.index.remove(&s) else {
            return;
        };
        self.sessions.swap_remove(slot);
        if let Some(moved) = self.sessions.get(slot) {
            self.index.insert(moved.id, slot);
        }
        self.calls.end_all(s);
        self.publishers.release(s);
        self.prune_call_replies();
    }

    pub fn view(&self, s: SessionId) -> Option<ShowView> {
        let slot = *self.index.get(&s)?;
        Some(self.show.view(self.sessions[slot].member))
    }

    pub(crate) fn slot(&self, s: SessionId) -> Result<usize, MixError> {
        self.index.get(&s).copied().ok_or(MixError::UnknownSession)
    }

    /// Talk key. `NotPermitted` (state unchanged) unless the member's assign for `ch` has talk.
    pub fn key(&mut self, s: SessionId, ch: ChannelId, a: KeyAction) -> Result<(), MixError> {
        let slot = self.slot(s)?;
        let session = &mut self.sessions[slot];
        let talk = self.show.members[session.member].talk;
        let b = bit(ch)
            .filter(|b| talk & b != 0)
            .ok_or(MixError::NotPermitted)?;
        match a {
            KeyAction::Down => session.down |= b,
            KeyAction::Up => session.down &= !b,
            KeyAction::Latch => session.latched |= b,
            KeyAction::Unlatch => session.latched &= !b,
        }
        session.unkill(a);
        Ok(())
    }

    /// Listen on or off, at `level_db` (clamped to `-60..=6`; NaN means the assign's level).
    /// `NotPermitted` (state unchanged) unless the member's assign for `ch` has listen.
    pub fn listen(
        &mut self,
        s: SessionId,
        ch: ChannelId,
        on: bool,
        level_db: f32,
    ) -> Result<(), MixError> {
        let slot = self.slot(s)?;
        let session = &mut self.sessions[slot];
        let t = &self.show.members[session.member];
        let b = bit(ch)
            .filter(|b| t.listen & b != 0)
            .ok_or(MixError::NotPermitted)?;
        if on {
            let i = (ch - 1) as usize;
            session.listen |= b;
            session.overridden |= b;
            session.gain[i] = db_to_gain(clamp_level(level_db, t.level_db[i]));
        } else {
            session.listen &= !b;
        }
        Ok(())
    }

    /// Rings `to`. `NotPermitted` for a call to self (same session or same person), a second call
    /// between the same pair, or when either side is already in `MAX_CALLS` calls.
    pub fn call_start(&mut self, from: SessionId, to: SessionId) -> Result<CallId, MixError> {
        let a = self.slot(from)?;
        let b = self.slot(to)?;
        let (sa, sb) = (&self.sessions[a], &self.sessions[b]);
        if a == b || (sa.person.is_some() && sa.person == sb.person) {
            return Err(MixError::NotPermitted);
        }
        if self.calls.between(from, to)
            || self.calls.count(from) >= MAX_CALLS
            || self.calls.count(to) >= MAX_CALLS
        {
            return Err(MixError::NotPermitted);
        }
        Ok(self.calls.start(from, to))
    }

    /// Only the callee may answer.
    pub fn call_answer(&mut self, s: SessionId, c: CallId) -> Result<(), MixError> {
        self.slot(s)?;
        let call = self.calls.get_mut(c).ok_or(MixError::NoSuchCall)?;
        if call.to != s {
            return Err(MixError::NotPermitted);
        }
        call.active = true;
        Ok(())
    }

    /// Either side may end a call, ringing or active.
    pub fn call_end(&mut self, s: SessionId, c: CallId) -> Result<(), MixError> {
        self.slot(s)?;
        let call = self.calls.get_mut(c).ok_or(MixError::NoSuchCall)?;
        if !call.has(s) {
            return Err(MixError::NotPermitted);
        }
        self.calls.end(c);
        self.prune_call_replies();
        Ok(())
    }

    /// Each side's call key gates its own voice into the call. Voice flows only once answered. A
    /// call key down clears a mic kill.
    pub fn call_key(&mut self, s: SessionId, c: CallId, down: bool) -> Result<(), MixError> {
        let slot = self.slot(s)?;
        let call = self.calls.get_mut(c).ok_or(MixError::NoSuchCall)?;
        if call.from == s {
            call.from_key = down;
        } else if call.to == s {
            call.to_key = down;
        } else {
            return Err(MixError::NotPermitted);
        }
        if down {
            // The one unkill path: a call key down counts as a press.
            self.sessions[slot].unkill(KeyAction::Down);
        }
        Ok(())
    }

    /// The calls `s` is in, in the order they started: (call, the other session, state).
    pub fn calls_of(&self, s: SessionId) -> Vec<(CallId, SessionId, CallState)> {
        self.calls
            .list
            .iter()
            .filter(|c| c.has(s))
            .map(|c| (c.id, c.peer(s), c.state()))
            .collect()
    }

    /// Whether `s`'s input can reach anyone: a permitted talk, all-talk or IFB key down or latched,
    /// or an active call with its call key down. Never while killed.
    pub fn is_transmitting(&self, s: SessionId) -> bool {
        let Some(&slot) = self.index.get(&s) else {
            return false;
        };
        let session = &self.sessions[slot];
        if session.killed {
            return false;
        }
        let t = &self.show.members[session.member];
        session.talk_mask(t) != 0
            || session.ifb_mask(t) != 0
            || self.calls.list.iter().any(|c| c.carries_from(s))
    }

    /// Sessions keyed on each channel and into each IFB (those with nobody keyed are left out),
    /// sorted by id and then session.
    pub fn talking(&self) -> TalkingNow {
        let mut talking = Vec::new();
        for ch in &self.show.channels {
            let Some(b) = bit(ch.id) else { continue };
            let mut ids: Vec<SessionId> = self
                .sessions
                .iter()
                .filter(|s| s.talk_mask(&self.show.members[s.member]) & b != 0)
                .map(|s| s.id)
                .collect();
            if !ids.is_empty() {
                ids.sort_unstable();
                talking.push((ch.id, ids));
            }
        }
        let mut ifbs = Vec::new();
        for (i, _) in &self.show.ifbs {
            let Some(b) = ifb_bit(i.id) else { continue };
            let mut ids: Vec<SessionId> = self
                .sessions
                .iter()
                .filter(|s| s.ifb_mask(&self.show.members[s.member]) & b != 0)
                .map(|s| s.id)
                .collect();
            if !ids.is_empty() {
                ids.sort_unstable();
                ifbs.push((i.id, ids));
            }
        }
        TalkingNow {
            channels: talking,
            ifbs,
        }
    }
}
