//! What a native panel draws: [`snapshot`] flattens a [`PanelState`] into one UniFFI record, with
//! names resolved from the roster and the time-dependent indications (call signal flash, ringing,
//! a controller's kill confirmation) worked out at `now`, as `web/src/pages/Panel.tsx` does.

use connect_proto::{CallId, ChannelId, FeedId, IfbId, Reply, SessionId, TallyState};

use super::{
    CallDir, CallPhase, LinkState, Mic, PanelState, SIGNAL_EVERY_MS, Talk, call_signal_flashing,
    can_talk, ifb_to_me, keyed_sessions, name_of, ringing_from, tx_enabled,
};

/// A controller's Mic off shows on the killed crew member this long (`Panel.tsx` `KILL_SHOWN_MS`).
pub const KILL_SHOWN_MS: f64 = 3_000.0;

/// A key as drawn: off, held, or latched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum KeyState {
    Off,
    Held,
    Latched,
}

impl From<Option<&Talk>> for KeyState {
    fn from(t: Option<&Talk>) -> KeyState {
        match t {
            None => KeyState::Off,
            Some(Talk::Momentary { .. }) => KeyState::Held,
            Some(Talk::Latched) => KeyState::Latched,
        }
    }
}

/// Tally of the bound source (`TallyState`, for Swift).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Tally {
    Program,
    Preview,
    Clear,
    /// No fresh, live tally data: never shown as a colour.
    NoSignal,
}

impl From<TallyState> for Tally {
    fn from(t: TallyState) -> Tally {
        match t {
            TallyState::Program => Tally::Program,
            TallyState::Preview => Tally::Preview,
            TallyState::Clear => Tally::Clear,
            TallyState::NoSignal => Tally::NoSignal,
        }
    }
}

/// One channel strip, in show order.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct StripSnapshot {
    /// 1-based strip number (the hotkey).
    pub strip: u32,
    pub channel: ChannelId,
    pub name: String,
    /// `"#rrggbb"`.
    pub color: String,
    /// The member may talk here (the grant).
    pub talk_allowed: bool,
    /// The talk key may be pressed now (grant, link up, mic present).
    pub can_talk: bool,
    pub talk: KeyState,
    /// The member may listen here.
    pub listen_allowed: bool,
    pub listening: bool,
    pub level_db: f64,
    /// Others talking on the channel, by name (unnamed sessions left out).
    pub talkers: Vec<String>,
    /// Anyone (this session included) talking on the channel.
    pub active: bool,
    /// Name of who sent the unacknowledged call signal here ("" when not in the roster).
    pub signal_from: Option<String>,
    pub signal_flashing: bool,
    /// The node refused the call signal sent here (within the 3 s lock).
    pub signal_refused: bool,
    /// A call signal was sent here within the last 3 s.
    pub signal_sent: bool,
    pub can_signal: bool,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CallSnapshot {
    pub call: CallId,
    pub peer: SessionId,
    pub peer_name: String,
    pub dir: CallDir,
    pub state: CallPhase,
    pub answering: bool,
    pub key: KeyState,
}

/// A feed this member may listen to.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FeedSnapshot {
    pub feed: FeedId,
    pub name: String,
    pub color: String,
    pub listening: bool,
    pub level_db: f64,
    pub pan: f64,
    /// Someone publishes it now.
    pub live: bool,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct IfbKeySnapshot {
    pub ifb: IfbId,
    pub name: String,
    /// The talent's name.
    pub talent: String,
    pub key: KeyState,
    /// Another session keys it now.
    pub busy: bool,
}

/// The reply key: who it answers now and on what.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ReplySnapshot {
    /// The target's name ("" when that session has left).
    pub who: String,
    /// The channel's name, or "Call".
    pub what: String,
    /// The channel's colour (a channel target).
    pub color: Option<String>,
    pub enabled: bool,
}

/// One other member in the show (the crew row).
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CrewSnapshot {
    pub session: SessionId,
    pub name: String,
    /// Talking on a channel or keying an IFB now.
    pub talking: bool,
    /// This panel saw its mic killed in the last `KILL_SHOWN_MS`.
    pub mic_killed: bool,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PanelSnapshot {
    pub show_name: String,
    pub role: Option<String>,
    pub link: LinkState,
    pub mic: Mic,
    /// Gate 1 ([`tx_enabled`]).
    pub tx: bool,
    /// Show order.
    pub strips: Vec<StripSnapshot>,
    pub calls: Vec<CallSnapshot>,
    /// Who rings this member now ("" when not in the roster).
    pub ringing_from: Option<String>,
    /// Listen side, show order.
    pub feeds: Vec<FeedSnapshot>,
    pub publishing: Option<FeedId>,
    pub feed_busy: Option<FeedId>,
    pub ifbs: Vec<IfbKeySnapshot>,
    /// Who keys an IFB into this member's ear (it is the talent), by name.
    pub ifb_to_me: Vec<String>,
    pub reply: Option<ReplySnapshot>,
    /// The key the reply press holds now.
    pub reply_on: KeyState,
    /// The reply key is shown (the member may talk on some channel).
    pub show_reply: bool,
    pub all_talk_grant: bool,
    pub all_talk: KeyState,
    /// Other members, roster order.
    pub crew: Vec<CrewSnapshot>,
    pub controller: bool,
    pub tally: Option<Tally>,
    /// Who killed this session's mic ("" when not in the roster), until the next press.
    pub killed_by: Option<String>,
    /// The node refused this protocol version: the app must update.
    pub reload: bool,
}

/// The panel as drawn at `now` (the clock of the events' `at`).
pub fn snapshot(s: &PanelState, now: f64) -> PanelSnapshot {
    let up = s.link == LinkState::Up;
    let signal_locked = s.signal_sent_at.is_some_and(|t| now - t < SIGNAL_EVERY_MS);
    let strips = s
        .channels
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let id = c.channel.id;
            let sessions = s.talking.get(&id).map(Vec::as_slice).unwrap_or(&[]);
            let listen = s.listen.get(&id);
            StripSnapshot {
                strip: u32::try_from(i + 1).unwrap_or(u32::MAX),
                channel: id,
                name: c.channel.name.clone(),
                color: c.channel.color.clone(),
                talk_allowed: c.talk,
                can_talk: can_talk(s, id),
                talk: s.talk.get(&id).into(),
                listen_allowed: listen.is_some(),
                listening: listen.is_some_and(|l| l.on),
                level_db: listen.map_or(0.0, |l| l.level_db),
                talkers: sessions
                    .iter()
                    .filter(|&&x| x != s.session)
                    .map(|&x| name_of(s, x))
                    .filter(|n| !n.is_empty())
                    .collect(),
                active: !sessions.is_empty(),
                signal_from: s.signals.get(&id).map(|x| name_of(s, x.from)),
                signal_flashing: call_signal_flashing(s, id, now),
                signal_refused: s.signal_refused == Some(id) && signal_locked,
                signal_sent: signal_locked && s.signal_out.is_some_and(|o| o.channel == id),
                can_signal: up && c.talk && !signal_locked,
            }
        })
        .collect();

    let calls = s
        .calls
        .iter()
        .map(|c| CallSnapshot {
            call: c.call,
            peer: c.peer,
            peer_name: name_of(s, c.peer),
            dir: c.dir,
            state: c.state,
            answering: c.answering,
            key: c.key.as_ref().into(),
        })
        .collect();

    let feeds = s
        .feeds
        .iter()
        .filter_map(|f| {
            let l = s.feed_listen.get(&f.id)?;
            Some(FeedSnapshot {
                feed: f.id,
                name: f.name.clone(),
                color: f.color.clone(),
                listening: l.on,
                level_db: l.level_db,
                pan: l.pan,
                live: s.feed_live.contains(&f.id),
            })
        })
        .collect();

    let ifbs = s
        .ifbs
        .iter()
        .map(|i| IfbKeySnapshot {
            ifb: i.id,
            name: i.name.clone(),
            talent: i.talent.clone(),
            key: s.ifb_keys.get(&i.id).into(),
            busy: s
                .ifb_talking
                .get(&i.id)
                .is_some_and(|v| v.iter().any(|&x| x != s.session)),
        })
        .collect();

    let reply = s.reply.as_ref().map(|r| match r {
        Reply::Channel { channel, from } => {
            let view = s.view(*channel);
            ReplySnapshot {
                who: name_of(s, *from),
                what: view.map(|v| v.channel.name.clone()).unwrap_or_default(),
                color: view.map(|v| v.channel.color.clone()),
                enabled: can_talk(s, *channel),
            }
        }
        Reply::Call { call, from } => ReplySnapshot {
            who: name_of(s, *from),
            what: "Call".to_owned(),
            color: None,
            enabled: s
                .calls
                .iter()
                .any(|c| c.call == *call && c.state == CallPhase::Active),
        },
    });
    let reply_on = match s.reply_held {
        None => KeyState::Off,
        Some(super::ReplyHeld::Channel { channel }) => s.talk.get(&channel).into(),
        Some(super::ReplyHeld::Call { call }) => s
            .calls
            .iter()
            .find(|c| c.call == call)
            .and_then(|c| c.key.as_ref())
            .into(),
    };

    let keyed = keyed_sessions(s);
    let crew = s
        .roster
        .iter()
        .filter(|r| r.session != s.session)
        .map(|r| CrewSnapshot {
            session: r.session,
            name: r.name.clone(),
            talking: keyed.contains(&r.session),
            mic_killed: s
                .kills
                .get(&r.session)
                .is_some_and(|&at| now - at < KILL_SHOWN_MS),
        })
        .collect();

    PanelSnapshot {
        show_name: s.show_name.clone(),
        role: s.role.clone(),
        link: s.link,
        mic: s.mic,
        tx: tx_enabled(s),
        strips,
        calls,
        ringing_from: ringing_from(s, now),
        feeds,
        publishing: s.publishing,
        feed_busy: s.feed_busy,
        ifbs,
        ifb_to_me: ifb_to_me(s).into_iter().map(|x| name_of(s, x)).collect(),
        reply,
        reply_on,
        show_reply: s.channels.iter().any(|c| c.talk),
        all_talk_grant: s.all_talk_grant,
        all_talk: s.all_talk.as_ref().into(),
        crew,
        controller: s.controller,
        tally: s.tally.map(Tally::from),
        killed_by: s.killed_by.map(|x| name_of(s, x)),
        reload: s.reload,
    }
}
