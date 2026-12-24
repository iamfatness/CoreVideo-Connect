//! Control messages on the WebSocket between a client and a node.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{CallId, Channel, ChannelId, FeedId, IfbId, MemberId, SessionId};

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    Down,
    Up,
    Latch,
    Unlatch,
}

/// Client to node.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello {
        v: u32,
        token: String,
        sdp_offer: String,
    },
    Key {
        channel: ChannelId,
        action: KeyAction,
    },
    Listen {
        channel: ChannelId,
        on: bool,
        level_db: f32,
    },
    CallStart {
        to: SessionId,
    },
    CallAnswer {
        call: CallId,
    },
    CallEnd {
        call: CallId,
    },
    CallKey {
        call: CallId,
        down: bool,
    },
    Ping {
        t: f64,
    },
    /// Listen to a feed on or off at `level_db` (clamped to `-60..=6`) and `pan` (clamped to
    /// `-1..=1`). A level or pan left out (or null) means the feed assign's value.
    FeedListen {
        feed: FeedId,
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        level_db: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        pan: Option<f32>,
    },
    /// Start or stop publishing this session's feed track as `feed`.
    FeedPublish {
        feed: FeedId,
        on: bool,
    },
    IfbKey {
        ifb: IfbId,
        action: KeyAction,
    },
    AllTalk {
        action: KeyAction,
    },
    /// Flash the channel's key on every panel listening to it.
    CallSignal {
        channel: ChannelId,
    },
    /// Remote mic kill (controller members only).
    MicKill {
        session: SessionId,
    },
}

/// One channel as a member sees it.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct ChannelView {
    pub channel: Channel,
    pub talk: bool,
    pub listen: bool,
    pub level_db: f32,
    pub pan: f32,
}

/// One feed as a member sees it: one it may listen to, publish, or both.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct FeedView {
    pub id: FeedId,
    pub name: String,
    pub color: String,
    /// May listen (has a feed assign).
    pub listen: bool,
    /// The feed assign's level, dB (0 without one).
    pub level_db: f32,
    /// The feed assign's pan (0 without one).
    pub pan: f32,
    /// May publish (the member is the feed's publisher).
    pub publish: bool,
}

/// An IFB the member may key.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct IfbView {
    pub id: IfbId,
    pub name: String,
    /// The talent member's name.
    pub talent: String,
}

/// The show as a member sees it.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct ShowView {
    pub name: String,
    pub channels: Vec<ChannelView>,
    pub feeds: Vec<FeedView>,
    /// IFBs this member may key.
    pub ifbs: Vec<IfbView>,
    pub role: Option<String>,
    pub controller: bool,
    pub all_talk: bool,
    /// Bound to a tally PIN.
    pub tally: bool,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct RosterEntry {
    pub session: SessionId,
    pub member: MemberId,
    pub name: String,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CallState {
    Ringing,
    Active,
    Ended { reason: String },
}

/// Who the reply key answers.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Channel { channel: ChannelId, from: SessionId },
    Call { call: CallId, from: SessionId },
}

/// Tally for the source a member is bound to.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TallyState {
    Program,
    Preview,
    Clear,
    /// No fresh, live tally data: never shown as a colour.
    NoSignal,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadVersion,
    BadToken,
    NotAMember,
    ShowFull,
    NotPermitted,
    /// The node is draining: go back to the Worker to be placed on another node.
    Draining,
    Internal,
    /// Another session holds it (the feed another session publishes).
    Busy,
    RateLimited,
}

/// Node to client.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Welcome {
        session: SessionId,
        member: MemberId,
        sdp_answer: String,
        show: ShowView,
    },
    Config {
        show: ShowView,
    },
    Roster {
        sessions: Vec<RosterEntry>,
    },
    /// Who is talking on each channel and keying each IFB. Sent at most 10 Hz, only on change.
    Talking {
        channels: Vec<(ChannelId, Vec<SessionId>)>,
        ifbs: Vec<(IfbId, Vec<SessionId>)>,
    },
    CallIncoming {
        call: CallId,
        from: SessionId,
    },
    CallUpdate {
        call: CallId,
        state: CallState,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    Pong {
        t: f64,
        server_t: f64,
    },
    /// Feeds with a publishing session. Sent on change.
    FeedState {
        live: Vec<FeedId>,
    },
    CallSignal {
        channel: ChannelId,
        from: SessionId,
    },
    /// To every session, for the roster log.
    MicKilled {
        session: SessionId,
        by: SessionId,
    },
    /// Sent on change, at most 10 Hz.
    ReplyTarget {
        target: Option<Reply>,
    },
    /// `None` = not bound to a tally source. Sent on change.
    Tally {
        state: Option<TallyState>,
    },
}
