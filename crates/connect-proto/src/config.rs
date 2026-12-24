//! Show config: channels, members and their channel assignments.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ChannelId, MemberId, ShowId};

/// Most channels a show may have.
pub const MAX_CHANNELS: usize = 128;
/// Most members a show may have.
pub const MAX_MEMBERS: usize = 28;
/// Lowest valid channel id.
pub const MIN_CHANNEL_ID: ChannelId = 1;
/// Highest valid channel id.
pub const MAX_CHANNEL_ID: ChannelId = 128;
/// Lowest assign level, dB.
pub const MIN_LEVEL_DB: f32 = -60.0;
/// Highest assign level, dB.
pub const MAX_LEVEL_DB: f32 = 6.0;

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct ShowConfig {
    pub show: ShowId,
    pub org: String,
    pub name: String,
    pub version: u64,
    pub channels: Vec<Channel>,
    pub members: Vec<MemberConfig>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct Channel {
    pub id: ChannelId,
    pub name: String,
    /// `"#rrggbb"`.
    pub color: String,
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

#[derive(thiserror::Error, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    #[error("channel id outside 1..=128")]
    ChannelId,
    #[error("duplicate channel id")]
    DuplicateChannelId,
    #[error("more than 128 channels")]
    TooManyChannels,
    #[error("more than {} members", MAX_MEMBERS)]
    TooManyMembers,
    #[error("duplicate member id")]
    DuplicateMemberId,
    #[error("assign references a channel the show does not have")]
    MissingChannel,
    #[error("assign level outside -60.0..=6.0 dB")]
    Level,
    #[error("assign pan outside -1.0..=1.0")]
    Pan,
}

/// Checks a show config before anything uses it: ids unique, channel ids `1..=128`,
/// at most 128 channels and [`MAX_MEMBERS`] members, levels and pans in range, and every assign
/// referencing a channel the show has. NaN levels and pans are rejected.
pub fn validate(cfg: &ShowConfig) -> Result<(), ConfigError> {
    if cfg.channels.len() > MAX_CHANNELS {
        return Err(ConfigError::TooManyChannels);
    }
    if cfg.members.len() > MAX_MEMBERS {
        return Err(ConfigError::TooManyMembers);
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
        for a in &m.assigns {
            if !channels.contains(&a.channel) {
                return Err(ConfigError::MissingChannel);
            }
            if !(MIN_LEVEL_DB..=MAX_LEVEL_DB).contains(&a.level_db) {
                return Err(ConfigError::Level);
            }
            if !(-1.0..=1.0).contains(&a.pan) {
                return Err(ConfigError::Pan);
            }
        }
    }
    Ok(())
}
