//! The panel model: a line-for-line port of the web panel's pure reducer (`web/src/state/panel.ts`),
//! so a native app keys, listens and calls exactly as the web panel does.
//!
//! What the node is told is derived from the difference between two states ([`outbound`]), and
//! whether the mic track carries audio from the state alone ([`tx_enabled`]), so a key can never be
//! on in one place and off in another. `tests/fixtures/panel-parity.json` (written by
//! `web/src/state/parity.test.ts`) pins both implementations to the same outbound messages, Gate 1
//! and serialized state after every event: change `panel.ts` and this module together and
//! regenerate the fixture (`REGENERATE=1 npm test -w web -- parity`).
//!
//! Pure functions, no clock: every time is the `at` the caller puts on an event (milliseconds, one
//! monotonic clock). Unknown channel, call, feed, IFB and session ids are ignored, as in TS; nothing
//! here panics on any input.

mod snapshot;

use std::collections::{BTreeMap, BTreeSet};

use connect_proto::{
    CallId, CallState, ChannelId, ChannelView, ClientMsg, ErrorCode, FeedId, FeedView, IfbId,
    IfbView, KeyAction, MemberId, Reply, RosterEntry, ServerMsg, SessionId, ShowView, TallyState,
};
use serde::{Deserialize, Deserializer, Serialize};

use crate::session::Welcome;

pub use snapshot::{
    CallSnapshot, CrewSnapshot, FeedSnapshot, IfbKeySnapshot, KILL_SHOWN_MS, KeyState,
    PanelSnapshot, ReplySnapshot, StripSnapshot, Tally, snapshot,
};

/// A press shorter than this latches instead of releasing (owner ruling).
pub const TAP_LATCH_MS: f64 = 260.0;
/// Listen level range the node accepts (connect-proto `MIN_LEVEL_DB..=MAX_LEVEL_DB`).
pub const MIN_LEVEL_DB: f64 = -60.0;
pub const MAX_LEVEL_DB: f64 = 6.0;
/// An incoming call rings (tone) for at most this long.
pub const RING_TIMEOUT_MS: f64 = 30_000.0;
/// A received call signal flashes its strip this long, then holds a steady indication until the
/// recipient acknowledges it (clicks the strip or talks on it; controller ruling R41).
pub const SIGNAL_FLASH_MS: f64 = 3_000.0;
/// The node takes one call signal per member per 3 s; the panel never sends faster.
pub const SIGNAL_EVERY_MS: f64 = 3_000.0;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
/// The node link (TS `link: "up" | "lost"`). Not `Link`: that name would shadow SwiftUI's `Link`
/// in the generated Swift.
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    Up,
    Lost,
}

/// Whether this device has a usable mic (`"none"` in TS: listen-only).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Mic {
    #[serde(rename = "ok")]
    Ok,
    #[serde(rename = "none")]
    Missing,
}

/// A talk key that is on: held (since `since`, ms) or latched.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Talk {
    Momentary { since: f64 },
    Latched,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum CallDir {
    In,
    Out,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum CallPhase {
    Ringing,
    Active,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Call {
    pub call: CallId,
    /// The other session.
    pub peer: SessionId,
    pub dir: CallDir,
    pub state: CallPhase,
    /// When it started ringing (ms), then when it went active.
    pub since: f64,
    /// The call's talk key.
    pub key: Option<Talk>,
    /// Answered here; active once the node confirms. (TS `answering?: true`.)
    #[serde(default, skip_serializing_if = "is_false")]
    pub answering: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Listen {
    pub on: bool,
    pub level_db: f64,
}

/// A feed listen as this panel holds it. `set`: level or pan moved here (else the assign's values).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct FeedListen {
    pub on: bool,
    pub level_db: f64,
    pub pan: f64,
    pub set: bool,
}

/// The key a reply press bound (released on reply release whatever the target is by then).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ReplyHeld {
    Channel { channel: ChannelId },
    Call { call: CallId },
}

/// A call signal received and not yet acknowledged.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Signal {
    pub from: SessionId,
    pub at: f64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignalOut {
    pub channel: ChannelId,
    pub seq: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct KillOut {
    pub session: SessionId,
    pub seq: u32,
}

/// `PanelState` of `panel.ts`, field for field (snake_case; records are `BTreeMap`s, which iterate
/// in the same ascending order as a JS object's integer keys).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PanelState {
    pub link: LinkState,
    pub mic: Mic,
    pub session: SessionId,
    pub member: MemberId,
    pub show_name: String,
    pub role: Option<String>,
    /// Show order: strip n is `channels[n - 1]`.
    pub channels: Vec<ChannelView>,
    pub listen: BTreeMap<ChannelId, Listen>,
    pub talk: BTreeMap<ChannelId, Talk>,
    pub roster: Vec<RosterEntry>,
    /// Channel id to the sessions talking on it (from the node, includes this session).
    pub talking: BTreeMap<ChannelId, Vec<SessionId>>,
    pub calls: Vec<Call>,
    /// A call_start not yet answered by a ringing `call_update`.
    pub pending_call_to: Option<SessionId>,
    /// Calls the node ended in the last step (so `outbound` does not echo a call_end).
    pub node_ended: Vec<CallId>,

    /// Feeds this member may listen to or publish, show order.
    pub feeds: Vec<FeedView>,
    pub feed_listen: BTreeMap<FeedId, FeedListen>,
    /// Feeds with a publishing session (FeedState).
    pub feed_live: Vec<FeedId>,
    /// The feed this panel publishes (asked for), or none.
    pub publishing: Option<FeedId>,
    /// The feed the node refused as held by another session (`Busy`), or none.
    pub feed_busy: Option<FeedId>,

    /// IFBs this member may key.
    pub ifbs: Vec<IfbView>,
    pub ifb_keys: BTreeMap<IfbId, Talk>,
    /// IFB id to the sessions keying it (this member's IFBs and the IFBs it is the talent of).
    pub ifb_talking: BTreeMap<IfbId, Vec<SessionId>>,

    pub controller: bool,
    pub all_talk_grant: bool,
    pub all_talk: Option<Talk>,

    /// Who the reply key answers now (from the node).
    pub reply: Option<Reply>,
    pub reply_held: Option<ReplyHeld>,

    /// Call signals received and not yet acknowledged: channel to who and when.
    pub signals: BTreeMap<ChannelId, Signal>,
    /// The node refused the last call signal sent (`RateLimited`): that channel, until the next send.
    pub signal_refused: Option<ChannelId>,
    /// Last call signal sent, for the 3 s limit.
    pub signal_sent_at: Option<f64>,
    /// Bumped per call signal to send.
    pub signal_out: Option<SignalOut>,
    /// Bumped per mic kill to send.
    pub kill_out: Option<KillOut>,
    /// Sessions this panel saw killed, and when.
    pub kills: BTreeMap<SessionId, f64>,
    /// This session's mic was killed by that session; cleared by the next key press or by hand.
    pub killed_by: Option<SessionId>,

    /// Tally of the bound source; none when not bound. Never a colour from stale data.
    pub tally: Option<TallyState>,
    /// The node refused this protocol version: the app must update.
    pub reload: bool,
}

/// A level or pan in an event: a number, or null for a non-finite one (JSON has no NaN; the parity
/// fixture writes TS's NaN as null). Only `level_db` and `pan` read null this way; an `at` must be a
/// number.
fn num_or_nan<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
}

/// `PanelEvent` of `panel.ts`, every variant (same JSON), plus the native-only
/// [`PanelEvent::RouteLost`], [`PanelEvent::Cancel`], [`PanelEvent::CallCancel`] and
/// [`PanelEvent::ReplyCancel`].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PanelEvent {
    Server {
        msg: ServerMsg,
        at: f64,
    },
    Press {
        channel: ChannelId,
        at: f64,
    },
    Release {
        channel: ChannelId,
        at: f64,
    },
    Latch {
        channel: ChannelId,
    },
    ReleaseMomentary,
    /// "Off" / Esc: every talk key (held or latched) and every call key off at once.
    ReleaseAll,
    Listen {
        channel: ChannelId,
        on: bool,
    },
    Level {
        channel: ChannelId,
        #[serde(deserialize_with = "num_or_nan")]
        level_db: f64,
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
    CallPress {
        call: CallId,
        at: f64,
    },
    CallRelease {
        call: CallId,
        at: f64,
    },
    Mic {
        ok: bool,
    },
    ConnectionLost,
    FeedListen {
        feed: FeedId,
        on: bool,
    },
    FeedLevel {
        feed: FeedId,
        #[serde(deserialize_with = "num_or_nan")]
        level_db: f64,
    },
    FeedPan {
        feed: FeedId,
        #[serde(deserialize_with = "num_or_nan")]
        pan: f64,
    },
    FeedPublish {
        feed: FeedId,
        on: bool,
    },
    IfbPress {
        ifb: IfbId,
        at: f64,
    },
    /// IFB keys are hold-only (ruling R40): a tap never latches; a latch is on purpose.
    IfbRelease {
        ifb: IfbId,
        at: f64,
    },
    IfbLatch {
        ifb: IfbId,
    },
    /// All-talk is guarded: held only, latched only on purpose.
    AllPress {
        at: f64,
    },
    AllRelease {
        at: f64,
    },
    AllLatch,
    ReplyPress {
        at: f64,
    },
    ReplyRelease {
        at: f64,
    },
    CallSignal {
        channel: ChannelId,
        at: f64,
    },
    /// The recipient saw the call signal on this strip. Talking on it also acknowledges.
    SignalAck {
        channel: ChannelId,
    },
    MicKill {
        session: SessionId,
    },
    KillDismiss,
    /// The audio route went away (headset unplugged, Bluetooth dropped): the same as `ReleaseAll`,
    /// so a key never stays open into a speaker. Native only (not in `panel.ts`).
    RouteLost,
    /// A held talk key's touch ended without a lift (its view went away, or the system cancelled
    /// the touch): that key only goes off if it is momentary, never latched by the tap rule; a
    /// latched key and every other key stay. Native only (not in `panel.ts`).
    Cancel {
        channel: ChannelId,
    },
    /// [`PanelEvent::Cancel`] for a call's talk key. Native only.
    CallCancel {
        call: CallId,
    },
    /// [`PanelEvent::Cancel`] for the Reply press: the key it holds goes off if momentary. Native
    /// only.
    ReplyCancel,
}

/// What the operator does: the user events of [`PanelEvent`] without their time (the app stamps
/// them with [`PanelEvent::input`]). The Swift side's input type. `Cancel`, `CallCancel` and
/// `ReplyCancel`: a held key's touch ended without a lift (its view went away, or the system
/// cancelled the touch): that key off if momentary, never latched; nothing else changes.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum PanelInput {
    Press { channel: ChannelId },
    Release { channel: ChannelId },
    Latch { channel: ChannelId },
    ReleaseMomentary,
    ReleaseAll,
    Listen { channel: ChannelId, on: bool },
    Level { channel: ChannelId, level_db: f64 },
    CallStart { to: SessionId },
    CallAnswer { call: CallId },
    CallEnd { call: CallId },
    CallPress { call: CallId },
    CallRelease { call: CallId },
    FeedListen { feed: FeedId, on: bool },
    FeedLevel { feed: FeedId, level_db: f64 },
    FeedPan { feed: FeedId, pan: f64 },
    FeedPublish { feed: FeedId, on: bool },
    IfbPress { ifb: IfbId },
    IfbRelease { ifb: IfbId },
    IfbLatch { ifb: IfbId },
    AllPress,
    AllRelease,
    AllLatch,
    ReplyPress,
    ReplyRelease,
    CallSignal { channel: ChannelId },
    SignalAck { channel: ChannelId },
    MicKill { session: SessionId },
    KillDismiss,
    Cancel { channel: ChannelId },
    CallCancel { call: CallId },
    ReplyCancel,
}

impl PanelEvent {
    /// The event for an operator input at `at` (ms).
    pub fn input(i: PanelInput, at: f64) -> PanelEvent {
        use PanelInput as I;
        match i {
            I::Press { channel } => PanelEvent::Press { channel, at },
            I::Release { channel } => PanelEvent::Release { channel, at },
            I::Latch { channel } => PanelEvent::Latch { channel },
            I::ReleaseMomentary => PanelEvent::ReleaseMomentary,
            I::ReleaseAll => PanelEvent::ReleaseAll,
            I::Listen { channel, on } => PanelEvent::Listen { channel, on },
            I::Level { channel, level_db } => PanelEvent::Level { channel, level_db },
            I::CallStart { to } => PanelEvent::CallStart { to },
            I::CallAnswer { call } => PanelEvent::CallAnswer { call },
            I::CallEnd { call } => PanelEvent::CallEnd { call },
            I::CallPress { call } => PanelEvent::CallPress { call, at },
            I::CallRelease { call } => PanelEvent::CallRelease { call, at },
            I::FeedListen { feed, on } => PanelEvent::FeedListen { feed, on },
            I::FeedLevel { feed, level_db } => PanelEvent::FeedLevel { feed, level_db },
            I::FeedPan { feed, pan } => PanelEvent::FeedPan { feed, pan },
            I::FeedPublish { feed, on } => PanelEvent::FeedPublish { feed, on },
            I::IfbPress { ifb } => PanelEvent::IfbPress { ifb, at },
            I::IfbRelease { ifb } => PanelEvent::IfbRelease { ifb, at },
            I::IfbLatch { ifb } => PanelEvent::IfbLatch { ifb },
            I::AllPress => PanelEvent::AllPress { at },
            I::AllRelease => PanelEvent::AllRelease { at },
            I::AllLatch => PanelEvent::AllLatch,
            I::ReplyPress => PanelEvent::ReplyPress { at },
            I::ReplyRelease => PanelEvent::ReplyRelease { at },
            I::CallSignal { channel } => PanelEvent::CallSignal { channel, at },
            I::SignalAck { channel } => PanelEvent::SignalAck { channel },
            I::MicKill { session } => PanelEvent::MicKill { session },
            I::KillDismiss => PanelEvent::KillDismiss,
            I::Cancel { channel } => PanelEvent::Cancel { channel },
            I::CallCancel { call } => PanelEvent::CallCancel { call },
            I::ReplyCancel => PanelEvent::ReplyCancel,
        }
    }
}

/// A finite level in `MIN_LEVEL_DB..=MAX_LEVEL_DB`, or `fallback` for a non-finite one.
pub fn clamp_level(db: f64, fallback: f64) -> f64 {
    if !db.is_finite() {
        return fallback;
    }
    db.clamp(MIN_LEVEL_DB, MAX_LEVEL_DB)
}

/// A finite pan in `-1..=1`, or `fallback` for a non-finite one.
pub fn clamp_pan(pan: f64, fallback: f64) -> f64 {
    if !pan.is_finite() {
        return fallback;
    }
    pan.clamp(-1.0, 1.0)
}

fn listen_from(
    channels: &[ChannelView],
    prev: &BTreeMap<ChannelId, Listen>,
) -> BTreeMap<ChannelId, Listen> {
    let mut out = BTreeMap::new();
    for c in channels {
        if !c.listen {
            continue;
        }
        let l = prev.get(&c.channel.id).copied().unwrap_or(Listen {
            on: true,
            level_db: clamp_level(f64::from(c.level_db), 0.0),
        });
        out.insert(c.channel.id, l);
    }
    out
}

/// Feed listens: the node starts every assigned feed listening at the assign's level and pan.
fn feed_listen_from(
    feeds: &[FeedView],
    prev: &BTreeMap<FeedId, FeedListen>,
) -> BTreeMap<FeedId, FeedListen> {
    let mut out = BTreeMap::new();
    for f in feeds {
        if !f.listen {
            continue;
        }
        let p = prev.get(&f.id);
        let l = match p {
            Some(p) if p.set => *p,
            _ => FeedListen {
                on: p.is_none_or(|p| p.on),
                level_db: clamp_level(f64::from(f.level_db), 0.0),
                pan: clamp_pan(f64::from(f.pan), 0.0),
                set: false,
            },
        };
        out.insert(f.id, l);
    }
    out
}

impl PanelState {
    /// The panel right after `Welcome` (`initialPanel`).
    pub fn initial(w: &Welcome, mic: Mic) -> PanelState {
        let empty_listen = BTreeMap::new();
        let empty_feeds = BTreeMap::new();
        PanelState {
            link: LinkState::Up,
            mic,
            session: w.session,
            member: w.member.clone(),
            show_name: w.show.name.clone(),
            role: w.show.role.clone(),
            channels: w.show.channels.clone(),
            listen: listen_from(&w.show.channels, &empty_listen),
            talk: BTreeMap::new(),
            roster: Vec::new(),
            talking: BTreeMap::new(),
            calls: Vec::new(),
            pending_call_to: None,
            node_ended: Vec::new(),
            feeds: w.show.feeds.clone(),
            feed_listen: feed_listen_from(&w.show.feeds, &empty_feeds),
            feed_live: Vec::new(),
            publishing: None,
            feed_busy: None,
            ifbs: w.show.ifbs.clone(),
            ifb_keys: BTreeMap::new(),
            ifb_talking: BTreeMap::new(),
            controller: w.show.controller,
            all_talk_grant: w.show.all_talk,
            all_talk: None,
            reply: None,
            reply_held: None,
            signals: BTreeMap::new(),
            signal_refused: None,
            signal_sent_at: None,
            signal_out: None,
            kill_out: None,
            kills: BTreeMap::new(),
            killed_by: None,
            tally: w.show.tally.then_some(TallyState::NoSignal),
            reload: false,
        }
    }

    fn view(&self, ch: ChannelId) -> Option<&ChannelView> {
        self.channels.iter().find(|c| c.channel.id == ch)
    }

    /// Whether a key that opens the mic (IFB, all-talk) may be pressed now.
    fn can_key(&self) -> bool {
        self.link == LinkState::Up && self.mic == Mic::Ok
    }

    /// Every key that opens the mic, off (Off, Esc, a mic kill, a lost route).
    fn all_off(&mut self) {
        self.talk.clear();
        self.ifb_keys.clear();
        self.all_talk = None;
        self.reply_held = None;
        for c in &mut self.calls {
            c.key = None;
        }
    }

    fn any_key_on(&self) -> bool {
        !self.talk.is_empty()
            || !self.ifb_keys.is_empty()
            || self.all_talk.is_some()
            || self.reply_held.is_some()
            || self.calls.iter().any(|c| c.key.is_some())
    }

    /// A call signal on `ch` acknowledged (the strip clicked, or talked on).
    fn acked(&mut self, ch: ChannelId) {
        self.signals.remove(&ch);
    }

    /// Any key press: the mic-killed alert has done its job.
    fn touched(&mut self) {
        self.killed_by = None;
    }

    fn apply_config(&mut self, show: &ShowView) {
        let channels = &show.channels;
        self.talk.retain(|k, _| {
            channels
                .iter()
                .find(|v| v.channel.id == *k)
                .is_some_and(|c| c.talk)
        });
        self.talking
            .retain(|k, _| channels.iter().any(|c| c.channel.id == *k));
        self.ifb_keys
            .retain(|k, _| show.ifbs.iter().any(|i| i.id == *k));
        self.publishing = self
            .publishing
            .filter(|p| show.feeds.iter().any(|f| f.id == *p && f.publish));
        self.show_name = show.name.clone();
        self.role = show.role.clone();
        self.channels = show.channels.clone();
        self.listen = listen_from(&show.channels, &self.listen);
        self.feeds = show.feeds.clone();
        self.feed_listen = feed_listen_from(&show.feeds, &self.feed_listen);
        self.ifbs = show.ifbs.clone();
        self.controller = show.controller;
        self.all_talk_grant = show.all_talk;
        if !show.all_talk {
            self.all_talk = None;
        }
        self.tally = if show.tally {
            Some(self.tally.unwrap_or(TallyState::NoSignal))
        } else {
            None
        };
    }

    fn server(&mut self, msg: &ServerMsg, at: f64) {
        match msg {
            ServerMsg::Welcome { .. } | ServerMsg::Pong { .. } => {}
            ServerMsg::Config { show } => self.apply_config(show),
            ServerMsg::Roster { sessions } => self.roster = sessions.clone(),
            ServerMsg::Talking { channels, ifbs } => {
                self.talking = channels
                    .iter()
                    .filter(|(_, v)| !v.is_empty())
                    .map(|(k, v)| (*k, v.clone()))
                    .collect();
                self.ifb_talking = ifbs
                    .iter()
                    .filter(|(_, v)| !v.is_empty())
                    .map(|(k, v)| (*k, v.clone()))
                    .collect();
            }
            ServerMsg::CallIncoming { call, from } => {
                if self.calls.iter().any(|c| c.call == *call) {
                    return;
                }
                self.calls.push(Call {
                    call: *call,
                    peer: *from,
                    dir: CallDir::In,
                    state: CallPhase::Ringing,
                    since: at,
                    key: None,
                    answering: false,
                });
            }
            ServerMsg::CallUpdate { call, state } => {
                if let CallState::Ended { .. } = state {
                    self.calls.retain(|c| c.call != *call);
                    self.node_ended = vec![*call];
                    return;
                }
                let Some(known) = self.calls.iter().find(|c| c.call == *call) else {
                    // The ringing answer to our own call_start.
                    let (CallState::Ringing, Some(peer)) = (state, self.pending_call_to) else {
                        return;
                    };
                    self.pending_call_to = None;
                    self.calls.push(Call {
                        call: *call,
                        peer,
                        dir: CallDir::Out,
                        state: CallPhase::Ringing,
                        since: at,
                        key: None,
                        answering: false,
                    });
                    return;
                };
                if matches!(state, CallState::Active) && known.state != CallPhase::Active {
                    for c in self.calls.iter_mut().filter(|c| c.call == *call) {
                        c.state = CallPhase::Active;
                        c.since = at;
                    }
                }
            }
            ServerMsg::Error { code, .. } => match code {
                ErrorCode::BadVersion => self.reload = true,
                // Another session holds the feed: the publish did not happen.
                ErrorCode::Busy if self.publishing.is_some() => {
                    self.feed_busy = self.publishing.take();
                }
                // The only rate-limited message a panel sends is a call signal: it did not go.
                ErrorCode::RateLimited if self.signal_out.is_some() => {
                    self.signal_refused = self.signal_out.map(|o| o.channel);
                }
                // A refused call_start never rings.
                ErrorCode::NotPermitted => self.pending_call_to = None,
                _ => {}
            },
            ServerMsg::FeedState { live } => {
                let mut live = live.clone();
                live.sort_unstable();
                self.feed_live = live;
            }
            ServerMsg::CallSignal { channel, from } => {
                self.signals.insert(*channel, Signal { from: *from, at });
            }
            ServerMsg::MicKilled { session, by } => {
                if *session != self.session {
                    self.kills.insert(*session, at);
                    return;
                }
                // Every key off; the alert stays until the next press (the node re-sends it for a
                // press inside its 500 ms guard, which clears that key again).
                self.all_off();
                self.killed_by = Some(*by);
            }
            ServerMsg::ReplyTarget { target } => self.reply = target.clone(),
            ServerMsg::Tally { state } => self.tally = *state,
        }
    }

    /// Applies one event in place (`panelReducer` minus the copy).
    fn apply(&mut self, e: &PanelEvent) {
        self.node_ended.clear();
        match e {
            PanelEvent::Server { msg, at } => return self.server(msg, *at),
            PanelEvent::ConnectionLost => {
                self.all_off();
                self.link = LinkState::Lost;
                self.calls.clear();
                self.talking.clear();
                self.ifb_talking.clear();
                self.feed_live.clear();
                self.signals.clear();
                self.pending_call_to = None;
                // Never a tally colour from a dead link.
                if self.tally.is_some() {
                    self.tally = Some(TallyState::NoSignal);
                }
                return;
            }
            PanelEvent::Mic { ok } => {
                if *ok {
                    self.mic = Mic::Ok;
                } else {
                    self.all_off();
                    self.mic = Mic::Missing;
                }
                return;
            }
            _ => {}
        }
        if self.link != LinkState::Up {
            return;
        }
        match *e {
            PanelEvent::Server { .. } | PanelEvent::ConnectionLost | PanelEvent::Mic { .. } => {}
            PanelEvent::Press { channel, at } => {
                if !can_talk(self, channel) {
                    return;
                }
                let t = press_key(self.talk.get(&channel), at);
                // An unlatch makes the matching release a no-op. Talking answers a call signal.
                self.acked(channel);
                set_key(&mut self.talk, channel, t);
                self.touched();
            }
            PanelEvent::Release { channel, at } => {
                let t = release_key(self.talk.get(&channel), at);
                set_key(&mut self.talk, channel, t);
            }
            PanelEvent::Latch { channel } => {
                if matches!(self.talk.get(&channel), Some(Talk::Latched)) {
                    self.talk.remove(&channel);
                    return;
                }
                if !can_talk(self, channel) {
                    return;
                }
                self.acked(channel);
                self.talk.insert(channel, Talk::Latched);
                self.touched();
            }
            PanelEvent::ReleaseMomentary => {
                self.talk.retain(|_, t| *t == Talk::Latched);
                self.ifb_keys.retain(|_, t| *t == Talk::Latched);
                for c in &mut self.calls {
                    if matches!(c.key, Some(Talk::Momentary { .. })) {
                        c.key = None;
                    }
                }
                if self.all_talk != Some(Talk::Latched) {
                    self.all_talk = None;
                }
                self.reply_held = None;
            }
            PanelEvent::ReleaseAll | PanelEvent::RouteLost => {
                if self.any_key_on() {
                    self.all_off();
                }
            }
            PanelEvent::Listen { channel, on } => {
                if let Some(cur) = self.listen.get_mut(&channel) {
                    cur.on = on;
                }
            }
            PanelEvent::Level { channel, level_db } => {
                if let Some(cur) = self.listen.get_mut(&channel) {
                    // Moving the level never switches listening on (controller ruling).
                    cur.level_db = clamp_level(level_db, cur.level_db);
                }
            }
            PanelEvent::CallStart { to } => {
                if self.pending_call_to.is_some()
                    || self.calls.iter().any(|c| c.peer == to)
                    || to == self.session
                {
                    return;
                }
                self.pending_call_to = Some(to);
            }
            PanelEvent::CallAnswer { call } => {
                // Active only once the node says so; the answer itself is sent by `outbound`.
                if self.calls.iter().any(|c| {
                    c.call == call && c.dir == CallDir::In && c.state == CallPhase::Ringing
                }) {
                    for c in self.calls.iter_mut().filter(|c| c.call == call) {
                        c.answering = true;
                    }
                }
            }
            PanelEvent::CallEnd { call } => self.calls.retain(|c| c.call != call),
            PanelEvent::CallPress { call, at } => {
                if self.mic != Mic::Ok {
                    return;
                }
                for c in &mut self.calls {
                    if c.call == call && c.state == CallPhase::Active {
                        c.key = press_key(c.key.as_ref(), at);
                    }
                }
                self.touched();
            }
            PanelEvent::CallRelease { call, at } => {
                for c in &mut self.calls {
                    if c.call == call && c.key.is_some() {
                        c.key = release_key(c.key.as_ref(), at);
                    }
                }
            }

            PanelEvent::FeedListen { feed, on } => {
                if let Some(cur) = self.feed_listen.get_mut(&feed) {
                    cur.on = on;
                }
            }
            PanelEvent::FeedLevel { feed, level_db } => {
                if let Some(cur) = self.feed_listen.get_mut(&feed)
                    && level_db.is_finite()
                {
                    cur.level_db = clamp_level(level_db, cur.level_db);
                    cur.set = true;
                }
            }
            PanelEvent::FeedPan { feed, pan } => {
                if let Some(cur) = self.feed_listen.get_mut(&feed)
                    && pan.is_finite()
                {
                    cur.pan = clamp_pan(pan, cur.pan);
                    cur.set = true;
                }
            }
            PanelEvent::FeedPublish { feed, on } => {
                if !self.feeds.iter().any(|f| f.id == feed && f.publish) {
                    return;
                }
                if on {
                    self.publishing = Some(feed);
                    self.feed_busy = None;
                } else if self.publishing == Some(feed) {
                    self.publishing = None;
                }
            }

            PanelEvent::IfbPress { ifb, at } => {
                if !self.can_key() || !self.ifbs.iter().any(|i| i.id == ifb) {
                    return;
                }
                let t = press_key(self.ifb_keys.get(&ifb), at);
                set_key(&mut self.ifb_keys, ifb, t);
                self.touched();
            }
            PanelEvent::IfbRelease { ifb, .. } => {
                // Hold-only: a tap never latches an IFB into a talent's ear.
                if matches!(self.ifb_keys.get(&ifb), Some(Talk::Momentary { .. })) {
                    self.ifb_keys.remove(&ifb);
                }
            }
            PanelEvent::IfbLatch { ifb } => {
                if matches!(self.ifb_keys.get(&ifb), Some(Talk::Latched)) {
                    self.ifb_keys.remove(&ifb);
                    return;
                }
                if !self.can_key() || !self.ifbs.iter().any(|i| i.id == ifb) {
                    return;
                }
                self.ifb_keys.insert(ifb, Talk::Latched);
                self.touched();
            }

            PanelEvent::AllPress { at } => {
                if self.all_talk == Some(Talk::Latched) {
                    self.all_talk = None;
                    return;
                }
                if !self.can_key() || !self.all_talk_grant || self.all_talk.is_some() {
                    return;
                }
                self.all_talk = Some(Talk::Momentary { since: at });
                self.touched();
            }
            PanelEvent::AllRelease { .. } => {
                // Guarded: a tap never latches all-talk.
                if matches!(self.all_talk, Some(Talk::Momentary { .. })) {
                    self.all_talk = None;
                }
            }
            PanelEvent::AllLatch => {
                if self.all_talk == Some(Talk::Latched) {
                    self.all_talk = None;
                    return;
                }
                if !self.can_key() || !self.all_talk_grant {
                    return;
                }
                self.all_talk = Some(Talk::Latched);
                self.touched();
            }

            PanelEvent::ReplyPress { at } => {
                if self.reply_held.is_some() {
                    return;
                }
                match self.reply {
                    None => {}
                    Some(Reply::Channel { channel, .. }) => {
                        // A key already on stays as it is (a reply never unlatches it).
                        if !can_talk(self, channel) || self.talk.contains_key(&channel) {
                            return;
                        }
                        self.acked(channel);
                        self.talk.insert(channel, Talk::Momentary { since: at });
                        self.reply_held = Some(ReplyHeld::Channel { channel });
                        self.touched();
                    }
                    Some(Reply::Call { call, .. }) => {
                        let Some(c) = self
                            .calls
                            .iter()
                            .find(|x| x.call == call && x.state == CallPhase::Active)
                        else {
                            return;
                        };
                        if c.key.is_some() || self.mic != Mic::Ok {
                            return;
                        }
                        for x in self.calls.iter_mut().filter(|x| x.call == call) {
                            x.key = Some(Talk::Momentary { since: at });
                        }
                        self.reply_held = Some(ReplyHeld::Call { call });
                        self.touched();
                    }
                }
            }
            PanelEvent::ReplyRelease { at } => {
                let Some(h) = self.reply_held.take() else {
                    return;
                };
                match h {
                    ReplyHeld::Channel { channel } => {
                        if let Some(cur) = self.talk.get(&channel) {
                            let t = release_key(Some(cur), at);
                            set_key(&mut self.talk, channel, t);
                        }
                    }
                    ReplyHeld::Call { call } => {
                        for c in &mut self.calls {
                            if c.call == call && c.key.is_some() {
                                c.key = release_key(c.key.as_ref(), at);
                            }
                        }
                    }
                }
            }

            PanelEvent::CallSignal { channel, at } => {
                if !self.view(channel).is_some_and(|c| c.talk) {
                    return;
                }
                if self
                    .signal_sent_at
                    .is_some_and(|sent| at - sent < SIGNAL_EVERY_MS)
                {
                    return;
                }
                self.signal_sent_at = Some(at);
                self.signal_refused = None;
                let seq = self.signal_out.map_or(0, |o| o.seq).wrapping_add(1);
                self.signal_out = Some(SignalOut { channel, seq });
            }
            PanelEvent::SignalAck { channel } => self.acked(channel),
            PanelEvent::MicKill { session } => {
                if !self.controller || session == self.session {
                    return;
                }
                let seq = self.kill_out.map_or(0, |o| o.seq).wrapping_add(1);
                self.kill_out = Some(KillOut { session, seq });
            }
            PanelEvent::KillDismiss => self.touched(),
            PanelEvent::Cancel { channel } => {
                if matches!(self.talk.get(&channel), Some(Talk::Momentary { .. })) {
                    self.talk.remove(&channel);
                }
            }
            PanelEvent::CallCancel { call } => {
                for c in &mut self.calls {
                    if c.call == call && matches!(c.key, Some(Talk::Momentary { .. })) {
                        c.key = None;
                    }
                }
            }
            PanelEvent::ReplyCancel => match self.reply_held.take() {
                None => {}
                Some(ReplyHeld::Channel { channel }) => {
                    if matches!(self.talk.get(&channel), Some(Talk::Momentary { .. })) {
                        self.talk.remove(&channel);
                    }
                }
                Some(ReplyHeld::Call { call }) => {
                    for c in &mut self.calls {
                        if c.call == call && matches!(c.key, Some(Talk::Momentary { .. })) {
                            c.key = None;
                        }
                    }
                }
            },
        }
    }
}

/// The panel after `e` (`panelReducer`).
pub fn reduce(prev: &PanelState, e: &PanelEvent) -> PanelState {
    let mut s = prev.clone();
    s.apply(e);
    s
}

/// Whether a talk key on `ch` may be pressed now.
pub fn can_talk(s: &PanelState, ch: ChannelId) -> bool {
    s.link == LinkState::Up && s.mic == Mic::Ok && s.view(ch).is_some_and(|c| c.talk)
}

/// The channel id on strip `n` (1-based, show order), or none.
pub fn strip_channel(s: &PanelState, n: usize) -> Option<ChannelId> {
    let i = n.checked_sub(1)?;
    s.channels.get(i).map(|c| c.channel.id)
}

/// Gate 1: the mic track is enabled only while a talk, IFB or all-talk key is down or latched, or a
/// call key is down.
pub fn tx_enabled(s: &PanelState) -> bool {
    if s.link != LinkState::Up || s.mic != Mic::Ok {
        return false;
    }
    !s.talk.is_empty()
        || !s.ifb_keys.is_empty()
        || s.all_talk.is_some()
        || s.calls
            .iter()
            .any(|c| c.state == CallPhase::Active && c.key.is_some())
}

fn press_key(cur: Option<&Talk>, at: f64) -> Option<Talk> {
    match cur {
        // Pressing a latched key unlatches it.
        Some(Talk::Latched) => None,
        Some(t) => Some(*t),
        None => Some(Talk::Momentary { since: at }),
    }
}

fn release_key(cur: Option<&Talk>, at: f64) -> Option<Talk> {
    match cur {
        None => None,
        Some(Talk::Latched) => Some(Talk::Latched),
        Some(Talk::Momentary { since }) => (at - since < TAP_LATCH_MS).then_some(Talk::Latched),
    }
}

fn set_key(rec: &mut BTreeMap<u16, Talk>, k: u16, t: Option<Talk>) {
    match t {
        Some(t) => {
            rec.insert(k, t);
        }
        None => {
            rec.remove(&k);
        }
    }
}

/// The call the call hotkey talks on: the first active call, or none.
pub fn active_call(s: &PanelState) -> Option<CallId> {
    s.calls
        .iter()
        .find(|c| c.state == CallPhase::Active)
        .map(|c| c.call)
}

fn name_of(s: &PanelState, session: SessionId) -> String {
    s.roster
        .iter()
        .find(|r| r.session == session)
        .map(|r| r.name.clone())
        .unwrap_or_default()
}

/// Who is ringing this member (`now` in the clock of the events' `at`): the caller's name (empty
/// when not in the roster) while an incoming call rings, is not yet answered here, and is younger
/// than `RING_TIMEOUT_MS`. Otherwise none.
pub fn ringing_from(s: &PanelState, now: f64) -> Option<String> {
    let c = s.calls.iter().find(|x| {
        x.dir == CallDir::In
            && x.state == CallPhase::Ringing
            && !x.answering
            && now - x.since < RING_TIMEOUT_MS
    })?;
    Some(name_of(s, c.peer))
}

/// The session whose unacknowledged call signal is on channel `ch`, or none.
pub fn call_signal_from(s: &PanelState, ch: ChannelId) -> Option<SessionId> {
    s.signals.get(&ch).map(|x| x.from)
}

/// Whether the call signal on `ch` is still in its 3 s flash.
pub fn call_signal_flashing(s: &PanelState, ch: ChannelId, now: f64) -> bool {
    s.signals
        .get(&ch)
        .is_some_and(|x| now - x.at < SIGNAL_FLASH_MS)
}

/// Sessions keying an IFB into this member's ear (IFBs it is the talent of), in order.
pub fn ifb_to_me(s: &PanelState) -> Vec<SessionId> {
    let mut out = Vec::new();
    for (id, sessions) in &s.ifb_talking {
        if s.ifbs.iter().any(|i| i.id == *id) {
            continue;
        }
        for &x in sessions {
            if x != s.session && !out.contains(&x) {
                out.push(x);
            }
        }
    }
    out
}

/// Sessions transmitting now (talking on a channel or keying an IFB), this one included.
pub fn keyed_sessions(s: &PanelState) -> BTreeSet<SessionId> {
    s.talking
        .values()
        .chain(s.ifb_talking.values())
        .flatten()
        .copied()
        .collect()
}

/// Key messages that move one key from `a` to `b`. Latch before releasing: never off in between.
fn key_moves(a: Option<&Talk>, b: Option<&Talk>) -> impl Iterator<Item = KeyAction> {
    let was_down = matches!(a, Some(Talk::Momentary { .. }));
    let was_latched = matches!(a, Some(Talk::Latched));
    let is_down = matches!(b, Some(Talk::Momentary { .. }));
    let is_latched = matches!(b, Some(Talk::Latched));
    [
        (is_latched && !was_latched).then_some(KeyAction::Latch),
        (is_down && !was_down).then_some(KeyAction::Down),
        (was_down && !is_down).then_some(KeyAction::Up),
        (was_latched && !is_latched).then_some(KeyAction::Unlatch),
    ]
    .into_iter()
    .flatten()
}

fn ids_of<V>(a: &BTreeMap<u16, V>, b: &BTreeMap<u16, V>) -> BTreeSet<u16> {
    a.keys().chain(b.keys()).copied().collect()
}

/// What to tell the node to move it from `prev` to `next`, in order.
pub fn outbound(prev: &PanelState, next: &PanelState) -> Vec<ClientMsg> {
    let mut out = Vec::new();
    if next.link != LinkState::Up || prev.link != LinkState::Up {
        return out;
    }

    // Talk keys. Channels the member lost are skipped: the node already dropped them.
    for ch in ids_of(&prev.talk, &next.talk) {
        if !next.channels.iter().any(|c| c.talk && c.channel.id == ch) {
            continue;
        }
        for action in key_moves(prev.talk.get(&ch), next.talk.get(&ch)) {
            out.push(ClientMsg::Key {
                channel: ch,
                action,
            });
        }
    }
    // IFB keys, likewise.
    for id in ids_of(&prev.ifb_keys, &next.ifb_keys) {
        if !next.ifbs.iter().any(|i| i.id == id) {
            continue;
        }
        for action in key_moves(prev.ifb_keys.get(&id), next.ifb_keys.get(&id)) {
            out.push(ClientMsg::IfbKey { ifb: id, action });
        }
    }
    if next.all_talk_grant {
        for action in key_moves(prev.all_talk.as_ref(), next.all_talk.as_ref()) {
            out.push(ClientMsg::AllTalk { action });
        }
    }

    // Listens.
    for (&k, b) in &next.listen {
        match prev.listen.get(&k) {
            Some(a) if a != b => out.push(ClientMsg::Listen {
                channel: k,
                on: b.on,
                level_db: clamp_level(b.level_db, 0.0) as f32,
            }),
            _ => {}
        }
    }
    // Feed listens: level and pan only once set here (left out = the assign's values).
    for (&feed, b) in &next.feed_listen {
        match prev.feed_listen.get(&feed) {
            Some(a) if a != b => out.push(if b.set {
                ClientMsg::FeedListen {
                    feed,
                    on: b.on,
                    level_db: Some(clamp_level(b.level_db, 0.0) as f32),
                    pan: Some(clamp_pan(b.pan, 0.0) as f32),
                }
            } else {
                ClientMsg::FeedListen {
                    feed,
                    on: b.on,
                    level_db: None,
                    pan: None,
                }
            }),
            _ => {}
        }
    }
    // Publishing. Not echoed when the node refused it (Busy) or the grant went with a config change.
    if prev.publishing != next.publishing {
        if let Some(a) = prev.publishing {
            let refused = next.feed_busy == Some(a) && prev.feed_busy != Some(a);
            if !refused && next.feeds.iter().any(|f| f.id == a && f.publish) {
                out.push(ClientMsg::FeedPublish { feed: a, on: false });
            }
        }
        if let Some(b) = next.publishing {
            out.push(ClientMsg::FeedPublish { feed: b, on: true });
        }
    }

    // Calls.
    if let (Some(to), None) = (next.pending_call_to, prev.pending_call_to) {
        out.push(ClientMsg::CallStart { to });
    }
    for a in &prev.calls {
        let Some(b) = next.calls.iter().find(|c| c.call == a.call) else {
            // Ended here (hang up or decline), not by the node.
            if !next.node_ended.contains(&a.call) {
                out.push(ClientMsg::CallEnd { call: a.call });
            }
            continue;
        };
        if b.answering && !a.answering {
            out.push(ClientMsg::CallAnswer { call: a.call });
        }
        if a.key.is_some() != b.key.is_some() {
            out.push(ClientMsg::CallKey {
                call: a.call,
                down: b.key.is_some(),
            });
        }
    }

    // TS compares object identity; a value compare is the same because every send bumps `seq` (it
    // could only repeat after 2^32 sends, where u32 wraps and the TS number does not).
    if let Some(o) = next.signal_out
        && next.signal_out != prev.signal_out
    {
        out.push(ClientMsg::CallSignal { channel: o.channel });
    }
    if let Some(k) = next.kill_out
        && next.kill_out != prev.kill_out
    {
        out.push(ClientMsg::MicKill { session: k.session });
    }
    out
}
