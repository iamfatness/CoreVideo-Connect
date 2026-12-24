//! Program feeds: listen-only sources. A feed is published by one session of its publisher member
//! (on that session's feed track, the `feeds` input of `Mixer::mix`) and heard by every session whose
//! member has a feed assign for it and listens, except the publisher's own self.

use connect_proto::{FeedId, MAX_FEEDS, SessionId};

use crate::state::{clamp_level, clamp_pan, db_to_gain};
use crate::{MixError, Mixer};

/// One bit per feed id: bit `id - 1`.
pub(crate) type FeedMask = u64;
pub(crate) const FEEDS: usize = MAX_FEEDS;

/// The mask bit for a feed id, or `None` outside `1..=64`.
pub(crate) fn feed_bit(f: FeedId) -> Option<FeedMask> {
    (1..=FEEDS as FeedId).contains(&f).then(|| 1u64 << (f - 1))
}

/// The session publishing each feed (index `id - 1`).
pub(crate) struct Publishers {
    pub by_feed: [Option<SessionId>; FEEDS],
}

impl Publishers {
    pub fn new() -> Publishers {
        Publishers {
            by_feed: [None; FEEDS],
        }
    }

    /// The feed `s` publishes, as its index.
    pub fn of(&self, s: SessionId) -> Option<usize> {
        self.by_feed.iter().position(|&p| p == Some(s))
    }

    pub fn release(&mut self, s: SessionId) {
        for p in self.by_feed.iter_mut().filter(|p| **p == Some(s)) {
            *p = None;
        }
    }
}

impl Mixer {
    /// Starts or stops `s` publishing its feed track as `feed`. `NotPermitted` (state unchanged)
    /// unless `s`'s member is the feed's publisher. Turning on is `Busy` while another session
    /// publishes the feed, or while `s` publishes a different feed (one feed track per session).
    /// Turning off a feed `s` does not publish is a no-op.
    pub fn feed_publish(&mut self, s: SessionId, feed: FeedId, on: bool) -> Result<(), MixError> {
        let slot = self.slot(s)?;
        let b = feed_bit(feed)
            .filter(|b| self.show.members[self.sessions[slot].member].publishes & b != 0)
            .ok_or(MixError::NotPermitted)?;
        let i = b.trailing_zeros() as usize;
        let holder = self.publishers.by_feed[i];
        if on {
            if holder.is_some_and(|p| p != s)
                || self.publishers.of(s).is_some_and(|other| other != i)
            {
                return Err(MixError::Busy);
            }
            self.publishers.by_feed[i] = Some(s);
        } else if holder == Some(s) {
            self.publishers.by_feed[i] = None;
        }
        Ok(())
    }

    /// Listen to a feed on or off at `level_db` (clamped to `-60..=6`) and `pan` (clamped to
    /// `-1..=1`); NaN means the feed assign's value. `NotPermitted` (state unchanged) without a feed
    /// assign. The session's level and pan then persist across config changes while the assign does.
    pub fn feed_listen(
        &mut self,
        s: SessionId,
        feed: FeedId,
        on: bool,
        level_db: f32,
        pan: f32,
    ) -> Result<(), MixError> {
        let slot = self.slot(s)?;
        let session = &mut self.sessions[slot];
        let t = &self.show.members[session.member];
        let b = feed_bit(feed)
            .filter(|b| t.feeds & b != 0)
            .ok_or(MixError::NotPermitted)?;
        if on {
            let i = (feed - 1) as usize;
            session.feed_listen |= b;
            session.feed_overridden |= b;
            session.feed_gain[i] = db_to_gain(clamp_level(level_db, t.feed_level_db[i]));
            session.feed_pan[i] = clamp_pan(pan, t.feed_pan[i]);
        } else {
            session.feed_listen &= !b;
        }
        Ok(())
    }

    /// Feeds with a publishing session, sorted by feed.
    pub fn feed_publishers(&self) -> Vec<(FeedId, SessionId)> {
        self.publishers
            .by_feed
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.map(|s| (i as FeedId + 1, s)))
            .collect()
    }
}
