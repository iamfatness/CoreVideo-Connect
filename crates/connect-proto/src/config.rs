//! Show config: channels, feeds, IFBs, members and what each member may do.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ChannelId, FeedId, IfbId, MemberId, ShowId};

/// Most channels a show may have.
pub const MAX_CHANNELS: usize = 128;
/// Most members a show may have.
pub const MAX_MEMBERS: usize = 100;
/// Lowest valid channel id.
pub const MIN_CHANNEL_ID: ChannelId = 1;
/// Highest valid channel id.
pub const MAX_CHANNEL_ID: ChannelId = 128;
/// Lowest assign level, dB.
pub const MIN_LEVEL_DB: f32 = -60.0;
/// Highest assign level, dB.
pub const MAX_LEVEL_DB: f32 = 6.0;
/// Most program feeds a show may have; feed ids are `1..=64`.
pub const MAX_FEEDS: usize = 64;
/// Most IFBs a show may have; IFB ids are `1..=32`.
pub const MAX_IFBS: usize = 32;
/// Lowest IFB duck, dB.
pub const MIN_DUCK_DB: f32 = -40.0;
/// Highest IFB duck, dB (0 = no duck).
pub const MAX_DUCK_DB: f32 = 0.0;
/// IFB duck when the show does not set one, dB.
pub const DEFAULT_DUCK_DB: f32 = -12.0;
/// Highest tally PIN (panelist number).
pub const MAX_TALLY_PIN: u32 = 99_999_999;

fn default_duck_db() -> f32 {
    DEFAULT_DUCK_DB
}

/// The fields added in protocol v2 default to "nothing granted" (and the default duck), so a
/// config written before v2 still parses and grants exactly what it did.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct ShowConfig {
    pub show: ShowId,
    pub org: String,
    pub name: String,
    pub version: u64,
    pub channels: Vec<Channel>,
    pub members: Vec<MemberConfig>,
    #[serde(default)]
    pub feeds: Vec<Feed>,
    #[serde(default)]
    pub ifbs: Vec<Ifb>,
    /// How far an IFB ducks its talent's feeds, `-40.0..=0.0` dB.
    #[serde(default = "default_duck_db")]
    pub ifb_duck_db: f32,
    /// The platform show's slug, which is also its tally show name. A node reopens its tally relay
    /// only when this changes (the Worker opens the stream under the slug current at connect).
    /// Absent from an older Worker: the node then reopens on every config version bump.
    #[serde(default)]
    pub slug: Option<String>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct Channel {
    pub id: ChannelId,
    pub name: String,
    /// `"#rrggbb"`.
    pub color: String,
}

/// A listen-only program feed, published by one member.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct Feed {
    pub id: FeedId,
    pub name: String,
    /// `"#rrggbb"`.
    pub color: String,
    /// The member allowed to publish it.
    pub publisher: MemberId,
}

/// An IFB: a key that talks into one talent member's ear and ducks that talent's feeds.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct Ifb {
    pub id: IfbId,
    pub name: String,
    pub talent: MemberId,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemberKind {
    Person,
    GuestLink,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct MemberConfig {
    pub id: MemberId,
    pub kind: MemberKind,
    /// Platform person id, or null for a guest link.
    pub person: Option<String>,
    pub name: String,
    pub assigns: Vec<Assign>,
    /// Role template name, for display.
    #[serde(default)]
    pub role: Option<String>,
    /// Feeds the member may listen to.
    #[serde(default)]
    pub feeds: Vec<FeedAssign>,
    /// IFBs the member may key.
    #[serde(default)]
    pub ifb_talk: Vec<IfbId>,
    /// May use the controller keys (remote mic kill).
    #[serde(default)]
    pub controller: bool,
    /// May key all-talk.
    #[serde(default)]
    pub all_talk: bool,
    /// Tally PIN (panelist number) this member is bound to, `0..=99_999_999`.
    #[serde(default)]
    pub tally_pin: Option<u32>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct Assign {
    pub channel: ChannelId,
    pub talk: bool,
    pub listen: bool,
    /// `-60.0..=6.0`.
    pub level_db: f32,
    /// `-1.0..=1.0`, left to right.
    pub pan: f32,
}

/// Permission to listen to a feed, with its default level and pan.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct FeedAssign {
    pub feed: FeedId,
    /// `-60.0..=6.0`.
    pub level_db: f32,
    /// `-1.0..=1.0`, left to right.
    pub pan: f32,
}

#[derive(thiserror::Error, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    #[error("channel id outside 1..=128")]
    ChannelId,
    #[error("duplicate channel id")]
    DuplicateChannelId,
    #[error("more than 128 channels")]
    TooManyChannels,
    #[error("more than 100 members")]
    TooManyMembers,
    #[error("duplicate member id")]
    DuplicateMemberId,
    #[error("assign references a channel the show does not have")]
    MissingChannel,
    #[error("level outside -60.0..=6.0 dB")]
    Level,
    #[error("pan outside -1.0..=1.0")]
    Pan,
    #[error("feed id outside 1..=64")]
    FeedId,
    #[error("duplicate feed id")]
    DuplicateFeedId,
    #[error("more than 64 feeds")]
    TooManyFeeds,
    #[error("feed assign references a feed the show does not have")]
    MissingFeed,
    #[error("IFB id outside 1..=32")]
    IfbId,
    #[error("duplicate IFB id")]
    DuplicateIfbId,
    #[error("more than 32 IFBs")]
    TooManyIfbs,
    #[error("ifb_talk references an IFB the show does not have")]
    MissingIfb,
    #[error("feed publisher or IFB talent is not a member of the show")]
    MissingMember,
    #[error("IFB duck outside -40.0..=0.0 dB")]
    Duck,
    #[error("tally PIN above 99999999")]
    TallyPin,
}

fn level_ok(db: f32) -> bool {
    (MIN_LEVEL_DB..=MAX_LEVEL_DB).contains(&db)
}

fn pan_ok(pan: f32) -> bool {
    (-1.0..=1.0).contains(&pan)
}

/// Checks a show config before anything uses it: ids unique and in range (channels `1..=128`,
/// feeds `1..=64`, IFBs `1..=32`), at most 128 channels, 100 members, 64 feeds and 32 IFBs, every
/// feed publisher and IFB talent a member, levels and pans in range, every assign, feed assign and
/// `ifb_talk` entry referencing something the show has, the IFB duck in `-40..=0` dB and tally PINs
/// at most 99999999. NaN levels, pans and ducks are rejected.
pub fn validate(cfg: &ShowConfig) -> Result<(), ConfigError> {
    if cfg.channels.len() > MAX_CHANNELS {
        return Err(ConfigError::TooManyChannels);
    }
    if cfg.members.len() > MAX_MEMBERS {
        return Err(ConfigError::TooManyMembers);
    }
    if cfg.feeds.len() > MAX_FEEDS {
        return Err(ConfigError::TooManyFeeds);
    }
    if cfg.ifbs.len() > MAX_IFBS {
        return Err(ConfigError::TooManyIfbs);
    }
    if !(MIN_DUCK_DB..=MAX_DUCK_DB).contains(&cfg.ifb_duck_db) {
        return Err(ConfigError::Duck);
    }

    let mut channels = HashSet::with_capacity(cfg.channels.len());
    for ch in &cfg.channels {
        if !(MIN_CHANNEL_ID..=MAX_CHANNEL_ID).contains(&ch.id) {
            return Err(ConfigError::ChannelId);
        }
        if !channels.insert(ch.id) {
            return Err(ConfigError::DuplicateChannelId);
        }
    }

    let mut members = HashSet::with_capacity(cfg.members.len());
    for m in &cfg.members {
        if !members.insert(m.id.as_str()) {
            return Err(ConfigError::DuplicateMemberId);
        }
    }

    let mut feeds = HashSet::with_capacity(cfg.feeds.len());
    for f in &cfg.feeds {
        if f.id == 0 || f.id as usize > MAX_FEEDS {
            return Err(ConfigError::FeedId);
        }
        if !feeds.insert(f.id) {
            return Err(ConfigError::DuplicateFeedId);
        }
        if !members.contains(f.publisher.as_str()) {
            return Err(ConfigError::MissingMember);
        }
    }

    let mut ifbs = HashSet::with_capacity(cfg.ifbs.len());
    for i in &cfg.ifbs {
        if i.id == 0 || i.id as usize > MAX_IFBS {
            return Err(ConfigError::IfbId);
        }
        if !ifbs.insert(i.id) {
            return Err(ConfigError::DuplicateIfbId);
        }
        if !members.contains(i.talent.as_str()) {
            return Err(ConfigError::MissingMember);
        }
    }

    for m in &cfg.members {
        for a in &m.assigns {
            if !channels.contains(&a.channel) {
                return Err(ConfigError::MissingChannel);
            }
            if !level_ok(a.level_db) {
                return Err(ConfigError::Level);
            }
            if !pan_ok(a.pan) {
                return Err(ConfigError::Pan);
            }
        }
        for a in &m.feeds {
            if !feeds.contains(&a.feed) {
                return Err(ConfigError::MissingFeed);
            }
            if !level_ok(a.level_db) {
                return Err(ConfigError::Level);
            }
            if !pan_ok(a.pan) {
                return Err(ConfigError::Pan);
            }
        }
        if m.ifb_talk.iter().any(|i| !ifbs.contains(i)) {
            return Err(ConfigError::MissingIfb);
        }
        if m.tally_pin.is_some_and(|p| p > MAX_TALLY_PIN) {
            return Err(ConfigError::TallyPin);
        }
    }
    Ok(())
}
