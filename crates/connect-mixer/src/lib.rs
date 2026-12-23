//! Per-listener mix-minus mixer for CoreVideo Connect. Pure: no I/O, no clocks, no threads.
//!
//! Every 10 ms tick builds one personal stereo mix per listener from the talkers routed to it. Channel
//! access comes only from the show config: a talker counts on channel `c` only while its member's
//! assign for `c` has `talk` and its key is down or latched, and a listener hears `c` only while its
//! assign has `listen` and it listens. A listener never hears itself or another device of the same
//! person. A talker reachable through several routes is summed once, at the loudest route's gain and
//! pan; an active private call with the talker's call key down is a 0 dB centre route. Each output is
//! limited to -1 dBFS.

mod calls;
mod limiter;
mod mix;
mod state;

use std::collections::HashMap;

use connect_proto::{
    CallId, CallState, ChannelId, KeyAction, MemberId, SessionId, ShowConfig, ShowView,
};

pub use calls::MAX_CALLS;
pub use limiter::{CEILING, RELEASE_S};

use calls::Calls;
use limiter::Release;
use mix::Scratch;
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
}

pub struct Mixer {
    show: Show,
    sessions: Vec<Session>,
    /// Session id to index in `sessions`.
    index: HashMap<SessionId, usize>,
    calls: Calls,
    release: Release,
    scratch: Scratch,
}

impl Mixer {
    pub fn new(cfg: &ShowConfig) -> Self {
        Mixer {
            show: Show::build(cfg),
            sessions: Vec::new(),
            index: HashMap::new(),
            calls: Calls::new(),
            release: Release::new(),
            scratch: Scratch::new(),
        }
    }

    /// Replaces the show config. Sessions stay, except those whose member is gone: they are removed
    /// (keys released, calls ended) and their ids returned, sorted. For the rest, keys on channels the
    /// member may no longer talk on are dropped (not suspended: a later grant does not restore them),
    /// listens it may no longer hear are dropped, and channels newly granted listen start listening at
    /// the assign's level, as on join. A listen level persists only where the session itself set it
    /// with [`Mixer::listen`]; every other listened channel takes the new assign's `level_db`. Pan
    /// always follows the config.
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
            s.member = member;
            s.person = new.person.then_some(member);
        }
        self.show = show;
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

    /// Removes a session: its keys go with it and its calls end. Unknown ids are ignored.
    pub fn remove_session(&mut self, s: SessionId) {
        let Some(slot) = self.index.remove(&s) else {
            return;
        };
        self.sessions.swap_remove(slot);
        if let Some(moved) = self.sessions.get(slot) {
            self.index.insert(moved.id, slot);
        }
        self.calls.end_all(s);
    }

    pub fn view(&self, s: SessionId) -> Option<ShowView> {
        let slot = *self.index.get(&s)?;
        Some(self.show.view(self.sessions[slot].member))
    }

    fn slot(&self, s: SessionId) -> Result<usize, MixError> {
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
        Ok(())
    }

    /// Each side's call key gates its own voice into the call. Voice flows only once answered.
    pub fn call_key(&mut self, s: SessionId, c: CallId, down: bool) -> Result<(), MixError> {
        self.slot(s)?;
        let call = self.calls.get_mut(c).ok_or(MixError::NoSuchCall)?;
        if call.from == s {
            call.from_key = down;
        } else if call.to == s {
            call.to_key = down;
        } else {
            return Err(MixError::NotPermitted);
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

    /// Whether `s`'s input can reach anyone: a permitted talk key down or latched, or an active call
    /// with its call key down.
    pub fn is_transmitting(&self, s: SessionId) -> bool {
        let Some(&slot) = self.index.get(&s) else {
            return false;
        };
        let session = &self.sessions[slot];
        session.talk_mask(&self.show.members[session.member]) != 0
            || self.calls.list.iter().any(|c| c.carries_from(s))
    }

    /// Sessions keyed on each channel (channels with nobody keyed are left out), sorted by channel and
    /// then session.
    pub fn talking(&self) -> Vec<(ChannelId, Vec<SessionId>)> {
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
        talking
    }
}
