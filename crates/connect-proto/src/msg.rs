//! Control messages on the WebSocket between a client and a node.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{CallId, Channel, ChannelId, MemberId, SessionId};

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

/// The show as a member sees it.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
pub struct ShowView {
    pub name: String,
    pub channels: Vec<ChannelView>,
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
    /// Who is talking on each channel. Sent at most 10 Hz, only on change.
    Talking {
        channels: Vec<(ChannelId, Vec<SessionId>)>,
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
}
