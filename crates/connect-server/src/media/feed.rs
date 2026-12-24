//! The feed uplink (spec 7, plan decision 6): a session's second audio m-line carries the program
//! audio it publishes as a feed. It is decoded only while the session publishes: the jitter buffer
//! and Opus decoder exist from `FeedPublish { on: true }` until it stops publishing, and only
//! publishing sessions have an entry in the show's feed input map (the `feeds` input of
//! `Mixer::mix`). Packets on the feed m-line of a session that does not publish are dropped.
//!
//! Liveness (Review Focus 2): a publishing session whose feed m-line has carried no audio for
//! [`FEED_STALL`] stops publishing (every listener is told by `FeedState`); the session stays.

use std::time::{Duration, Instant};

use anyhow::Result;
use str0m::media::Mid;

use super::codec;
use super::jitter::JitterBuffer;

/// A publishing session with no feed audio for this long stops publishing.
pub const FEED_STALL: Duration = Duration::from_secs(3);

/// A session's feed m-line.
pub struct FeedTrack {
    pub mid: Mid,
    /// Present only while the session publishes a feed.
    pub input: Option<Box<FeedInput>>,
}

impl FeedTrack {
    pub fn new(mid: Mid) -> FeedTrack {
        FeedTrack { mid, input: None }
    }
}

/// Decode state of a publishing session's feed m-line (the phase 0 jitter buffer type).
pub struct FeedInput {
    pub jitter: JitterBuffer,
    pub dec: opus::Decoder,
    /// Publishing since.
    pub since: Instant,
    /// Last feed audio packet.
    pub last_audio: Option<Instant>,
}

impl FeedInput {
    pub fn new(now: Instant) -> Result<FeedInput> {
        Ok(FeedInput {
            jitter: JitterBuffer::new(),
            dec: codec::decoder()?,
            since: now,
            last_audio: None,
        })
    }

    /// Whether the feed has stalled: no audio for [`FEED_STALL`] since the latest of publishing
    /// started, media connected (`connected_at`) and the last feed packet. Never before media has
    /// connected (the node's connect limit covers that).
    pub fn stalled(&self, connected_at: Option<Instant>, now: Instant) -> bool {
        let Some(up) = connected_at else {
            return false;
        };
        let heard = self
            .last_audio
            .map_or(self.since, |a| a.max(self.since))
            .max(up);
        now.saturating_duration_since(heard) > FEED_STALL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stall_counts_from_the_latest_of_publish_connect_and_audio() {
        let t0 = Instant::now();
        let mut f = FeedInput::new(t0).unwrap();
        // Media not connected: never stalled.
        assert!(!f.stalled(None, t0 + Duration::from_secs(60)));
        let up = Some(t0);
        assert!(!f.stalled(up, t0 + FEED_STALL));
        assert!(f.stalled(up, t0 + FEED_STALL + Duration::from_millis(10)));
        f.last_audio = Some(t0 + Duration::from_secs(2));
        assert!(!f.stalled(up, t0 + Duration::from_secs(5)));
        assert!(f.stalled(up, t0 + Duration::from_millis(5_010)));
        // Connected after publishing began: counted from the connect.
        let late = Some(t0 + Duration::from_secs(10));
        assert!(!f.stalled(late, t0 + Duration::from_secs(12)));
    }
}
