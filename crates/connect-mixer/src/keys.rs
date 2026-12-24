//! Pro panel keys (spec 7): all-talk, remote mic kill, call signal and the reply target.
//!
//! - **All-talk:** while down or latched, the session talks on every channel its member may talk on
//!   (only while the member has `all_talk`; revoking it in config drops the key).
//! - **Remote mic kill:** a controller member's session drops another session's channel, all-talk,
//!   IFB and call keys and holds it muted (`killed`) until that session presses Down or Latch on any
//!   key or puts a call key down. The killed session stays connected, keeps listening and keeps
//!   publishing its feed; its calls stay up.
//! - **Call signal:** recipients are every other session (not the sender's self) whose member has
//!   listen on the channel, whether it listens right now or not.
//! - **Reply target:** kept per session by `Mixer::mix`; cleared when its call ends or when the
//!   member loses talk on its channel.

use connect_proto::{ChannelId, KeyAction, Reply, SessionId};

use crate::state::bit;
use crate::{MixError, Mixer};

impl Mixer {
    /// All-talk key. `NotPermitted` (state unchanged) unless the member has `all_talk`.
    pub fn all_talk(&mut self, s: SessionId, a: KeyAction) -> Result<(), MixError> {
        let slot = self.slot(s)?;
        let session = &mut self.sessions[slot];
        if !self.show.members[session.member].all_talk {
            return Err(MixError::NotPermitted);
        }
        match a {
            KeyAction::Down => session.all_down = true,
            KeyAction::Up => session.all_down = false,
            KeyAction::Latch => session.all_latched = true,
            KeyAction::Unlatch => session.all_latched = false,
        }
        session.unkill(a);
        Ok(())
    }

    /// Remote mic kill of `target` by `by`. `NotPermitted` (state unchanged) unless `by`'s member is
    /// a controller and `target` is not `by`'s self (the same session or another device of the same
    /// person). Never disconnects anyone and never ends a call. Killing a killed session is `Ok`.
    pub fn mic_kill(&mut self, by: SessionId, target: SessionId) -> Result<(), MixError> {
        let a = self.slot(by)?;
        let b = self.slot(target)?;
        let (sa, sb) = (&self.sessions[a], &self.sessions[b]);
        if !self.show.members[sa.member].controller
            || a == b
            || (sa.person.is_some() && sa.person == sb.person)
        {
            return Err(MixError::NotPermitted);
        }
        let t = &mut self.sessions[b];
        t.down = 0;
        t.latched = 0;
        t.all_down = false;
        t.all_latched = false;
        t.ifb_down = 0;
        t.ifb_latched = 0;
        t.killed = true;
        for c in &mut self.calls.list {
            if c.from == target {
                c.from_key = false;
            }
            if c.to == target {
                c.to_key = false;
            }
        }
        Ok(())
    }

    /// Whether a remote mic kill holds `s` muted. False for unknown sessions.
    pub fn is_killed(&self, s: SessionId) -> bool {
        self.index.get(&s).is_some_and(|&i| self.sessions[i].killed)
    }

    /// The sessions a call signal from `s` on `ch` goes to, sorted: every other session whose member
    /// has listen on `ch` (listening now or not), never the sender's self. `NotPermitted` unless
    /// `s`'s member may talk on `ch`. Rate limiting is the node's.
    pub fn call_signal(&self, s: SessionId, ch: ChannelId) -> Result<Vec<SessionId>, MixError> {
        let slot = self.slot(s)?;
        let me = &self.sessions[slot];
        let b = bit(ch)
            .filter(|b| self.show.members[me.member].talk & b != 0)
            .ok_or(MixError::NotPermitted)?;
        let mut to: Vec<SessionId> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|&(i, l)| {
                i != slot
                    && !(me.person.is_some() && me.person == l.person)
                    && self.show.members[l.member].listen & b != 0
            })
            .map(|(_, l)| l.id)
            .collect();
        to.sort_unstable();
        Ok(to)
    }

    /// Who `s`'s reply key answers, if anyone.
    pub fn reply_target(&self, s: SessionId) -> Option<Reply> {
        let &slot = self.index.get(&s)?;
        self.sessions[slot].reply.clone()
    }

    /// Clears every `Call` reply target whose call has ended.
    pub(crate) fn prune_call_replies(&mut self) {
        for s in &mut self.sessions {
            if let Some(Reply::Call { call, .. }) = s.reply
                && !self.calls.contains(call)
            {
                s.reply = None;
            }
        }
    }
}
