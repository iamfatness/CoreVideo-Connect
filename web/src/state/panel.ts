// Panel state: a pure reducer over server messages and operator input. What the node is told is
// derived from the difference between two states (`outbound`), and whether the mic track carries
// audio from the state alone (`txEnabled`), so a key can never be on in one place and off in another.

import type { ChannelView } from "../protocol/ChannelView";
import type { ClientMsg } from "../protocol/ClientMsg";
import type { FeedView } from "../protocol/FeedView";
import type { IfbView } from "../protocol/IfbView";
import type { KeyAction } from "../protocol/KeyAction";
import type { Reply } from "../protocol/Reply";
import type { RosterEntry } from "../protocol/RosterEntry";
import type { ServerMsg } from "../protocol/ServerMsg";
import type { TallyState } from "../protocol/TallyState";

/** A press shorter than this latches instead of releasing (owner ruling). */
export const TAP_LATCH_MS = 260;
/** Listen level range the node accepts (connect-proto MIN_LEVEL_DB..=MAX_LEVEL_DB). */
export const MIN_LEVEL_DB = -60;
export const MAX_LEVEL_DB = 6;
/** An incoming call rings (tone, tab title) for at most this long. */
export const RING_TIMEOUT_MS = 30_000;
/** A received call signal flashes its strip this long, then holds a steady indication until the
 *  recipient acknowledges it (clicks the strip or talks on it; controller ruling R41). */
export const SIGNAL_FLASH_MS = 3_000;
/** The node takes one call signal per member per 3 s; the panel never sends faster. */
export const SIGNAL_EVERY_MS = 3_000;

/** A talk key that is on: held (since `since`, ms) or latched. */
export type Talk = { mode: "momentary"; since: number } | { mode: "latched" };

export type Call = {
  call: number;
  /** The other session. */
  peer: number;
  dir: "in" | "out";
  state: "ringing" | "active";
  /** When it started ringing (ms), then when it went active. */
  since: number;
  /** The call's talk key. */
  key: Talk | null;
  /** Answered here; active once the node confirms. */
  answering?: true;
};

/** A feed listen as this panel holds it. `set`: level or pan moved here (else the assign's values). */
export type FeedListen = { on: boolean; level_db: number; pan: number; set: boolean };

/** The key a reply press bound (released on reply release whatever the target is by then). */
export type ReplyHeld = { type: "channel"; channel: number } | { type: "call"; call: number };

export type PanelState = {
  link: "up" | "lost";
  mic: "ok" | "none";
  session: number;
  member: string;
  showName: string;
  role: string | null;
  /** Show order: strip n is `channels[n - 1]`. */
  channels: ChannelView[];
  listen: Record<number, { on: boolean; level_db: number }>;
  talk: Record<number, Talk>;
  roster: RosterEntry[];
  /** Channel id to the sessions talking on it (from the node, includes this session). */
  talking: Record<number, number[]>;
  calls: Call[];
  /** A call_start not yet answered by a ringing `call_update`. */
  pendingCallTo: number | null;
  /** Calls the node ended in the last step (so `outbound` does not echo a call_end). */
  nodeEnded: number[];

  /** Feeds this member may listen to or publish, show order. */
  feeds: FeedView[];
  feedListen: Record<number, FeedListen>;
  /** Feeds with a publishing session (FeedState). */
  feedLive: number[];
  /** The feed this panel publishes (asked for), or null. */
  publishing: number | null;
  /** The feed the node refused as held by another session (`Busy`), or null. */
  feedBusy: number | null;

  /** IFBs this member may key. */
  ifbs: IfbView[];
  ifbKeys: Record<number, Talk>;
  /** IFB id to the sessions keying it (this member's IFBs and the IFBs it is the talent of). */
  ifbTalking: Record<number, number[]>;

  /** Grants. */
  controller: boolean;
  allTalkGrant: boolean;
  allTalk: Talk | null;

  /** Who the reply key answers now (from the node). */
  reply: Reply | null;
  replyHeld: ReplyHeld | null;

  /** Call signals received and not yet acknowledged: channel to who and when (`at` clock). */
  signals: Record<number, { from: number; at: number }>;
  /** The node refused the last call signal sent (`RateLimited`): that channel, until the next send. */
  signalRefused: number | null;
  /** Last call signal sent (`at` clock), for the 3 s limit. */
  signalSentAt: number | null;
  /** Bumped per call signal to send. */
  signalOut: { channel: number; seq: number } | null;
  /** Bumped per mic kill to send. */
  killOut: { session: number; seq: number } | null;
  /** Sessions this panel saw killed, and when (`at` clock). */
  kills: Record<number, number>;
  /** This session's mic was killed by that session; cleared by the next key press or by hand. */
  killedBy: number | null;

  /** Tally of the bound source; null when not bound. Never a colour from stale data. */
  tally: TallyState | null;
  /** The node refused this protocol version: the page must reload. */
  reload: boolean;
};

export type PanelEvent =
  | { type: "server"; msg: ServerMsg; at: number }
  | { type: "press"; channel: number; at: number }
  | { type: "release"; channel: number; at: number }
  | { type: "latch"; channel: number }
  | { type: "release_momentary" }
  /** "Off" / Esc: every talk key (held or latched) and every call key off at once. */
  | { type: "release_all" }
  | { type: "listen"; channel: number; on: boolean }
  | { type: "level"; channel: number; level_db: number }
  | { type: "call_start"; to: number }
  | { type: "call_answer"; call: number }
  | { type: "call_end"; call: number }
  | { type: "call_press"; call: number; at: number }
  | { type: "call_release"; call: number; at: number }
  | { type: "mic"; ok: boolean }
  | { type: "connection_lost" }
  | { type: "feed_listen"; feed: number; on: boolean }
  | { type: "feed_level"; feed: number; level_db: number }
  | { type: "feed_pan"; feed: number; pan: number }
  | { type: "feed_publish"; feed: number; on: boolean }
  | { type: "ifb_press"; ifb: number; at: number }
  /** IFB keys are hold-only (ruling R40): a tap never latches; Shift+key latches on purpose. */
  | { type: "ifb_release"; ifb: number; at: number }
  | { type: "ifb_latch"; ifb: number }
  /** All-talk is guarded: held only, latched only on purpose (Shift+A). */
  | { type: "all_press"; at: number }
  | { type: "all_release"; at: number }
  | { type: "all_latch" }
  | { type: "reply_press"; at: number }
  | { type: "reply_release"; at: number }
  | { type: "call_signal"; channel: number; at: number }
  /** The recipient saw the call signal on this strip (clicked it). Talking on it also acknowledges. */
  | { type: "signal_ack"; channel: number }
  | { type: "mic_kill"; session: number }
  | { type: "kill_dismiss" };

type Welcome = Extract<ServerMsg, { type: "welcome" }>;
type ShowView = Welcome["show"];

export function clampLevel(db: number, fallback: number): number {
  if (!Number.isFinite(db)) return fallback;
  return Math.min(MAX_LEVEL_DB, Math.max(MIN_LEVEL_DB, db));
}

export function clampPan(pan: number, fallback: number): number {
  if (!Number.isFinite(pan)) return fallback;
  return Math.min(1, Math.max(-1, pan));
}

function listenFrom(channels: ChannelView[], prev: PanelState["listen"] = {}): PanelState["listen"] {
  const out: PanelState["listen"] = {};
  for (const c of channels) {
    if (!c.listen) continue;
    out[c.channel.id] = prev[c.channel.id] ?? { on: true, level_db: clampLevel(c.level_db, 0) };
  }
  return out;
}

/** Feed listens: the node starts every assigned feed listening at the assign's level and pan. */
function feedListenFrom(feeds: FeedView[], prev: PanelState["feedListen"] = {}): PanelState["feedListen"] {
  const out: PanelState["feedListen"] = {};
  for (const f of feeds) {
    if (!f.listen) continue;
    const p = prev[f.id];
    if (p?.set) out[f.id] = p;
    else out[f.id] = { on: p?.on ?? true, level_db: clampLevel(f.level_db, 0), pan: clampPan(f.pan, 0), set: false };
  }
  return out;
}

export function initialPanel(w: Welcome, mic: "ok" | "none"): PanelState {
  return {
    link: "up",
    mic,
    session: w.session,
    member: w.member,
    showName: w.show.name,
    role: w.show.role,
    channels: w.show.channels,
    listen: listenFrom(w.show.channels),
    talk: {},
    roster: [],
    talking: {},
    calls: [],
    pendingCallTo: null,
    nodeEnded: [],
    feeds: w.show.feeds,
    feedListen: feedListenFrom(w.show.feeds),
    feedLive: [],
    publishing: null,
    feedBusy: null,
    ifbs: w.show.ifbs,
    ifbKeys: {},
    ifbTalking: {},
    controller: w.show.controller,
    allTalkGrant: w.show.all_talk,
    allTalk: null,
    reply: null,
    replyHeld: null,
    signals: {},
    signalRefused: null,
    signalSentAt: null,
    signalOut: null,
    killOut: null,
    kills: {},
    killedBy: null,
    tally: w.show.tally ? "no_signal" : null,
    reload: false,
  };
}

const view = (s: PanelState, ch: number) => s.channels.find((c) => c.channel.id === ch);

/** Whether a talk key on `ch` may be pressed now. */
export function canTalk(s: PanelState, ch: number): boolean {
  return s.link === "up" && s.mic === "ok" && view(s, ch)?.talk === true;
}

/** Whether a key that opens the mic (IFB, all-talk) may be pressed now. */
const canKey = (s: PanelState) => s.link === "up" && s.mic === "ok";

/** The channel id on strip `n` (1-based, show order), or null. */
export function stripChannel(s: PanelState, n: number): number | null {
  return s.channels[n - 1]?.channel.id ?? null;
}

/** Gate 1: the mic track is enabled only while a talk, IFB or all-talk key is down or latched, or a call key is down. */
export function txEnabled(s: PanelState): boolean {
  if (s.link !== "up" || s.mic !== "ok") return false;
  return (
    Object.keys(s.talk).length > 0 ||
    Object.keys(s.ifbKeys).length > 0 ||
    s.allTalk !== null ||
    s.calls.some((c) => c.state === "active" && c.key !== null)
  );
}

function withoutKey<T>(rec: Record<number, T>, k: number): Record<number, T> {
  const { [k]: _gone, ...rest } = rec;
  return rest;
}

function pressKey(cur: Talk | undefined, at: number): Talk | null {
  // Pressing a latched key unlatches it.
  if (cur?.mode === "latched") return null;
  return cur ?? { mode: "momentary", since: at };
}

function releaseKey(cur: Talk | undefined, at: number): Talk | null {
  if (!cur) return null;
  if (cur.mode === "latched") return cur;
  return at - cur.since < TAP_LATCH_MS ? { mode: "latched" } : null;
}

const setKey = (rec: Record<number, Talk>, k: number, t: Talk | null) => (t ? { ...rec, [k]: t } : withoutKey(rec, k));

/** Every key that opens the mic, off (Off, Esc, a mic kill). */
function allOff(s: PanelState): PanelState {
  return {
    ...s,
    talk: {},
    ifbKeys: {},
    allTalk: null,
    replyHeld: null,
    calls: s.calls.some((c) => c.key) ? s.calls.map((c) => (c.key ? { ...c, key: null } : c)) : s.calls,
  };
}

const anyKeyOn = (s: PanelState) =>
  Object.keys(s.talk).length > 0 || Object.keys(s.ifbKeys).length > 0 || s.allTalk !== null || s.replyHeld !== null || s.calls.some((c) => c.key);

function applyConfig(s: PanelState, show: ShowView): PanelState {
  const channels = show.channels;
  const ids = new Set(channels.map((c) => c.channel.id));
  const talk: PanelState["talk"] = {};
  for (const [k, t] of Object.entries(s.talk)) {
    const c = channels.find((v) => v.channel.id === Number(k));
    if (c?.talk) talk[Number(k)] = t;
  }
  const talking: PanelState["talking"] = {};
  for (const [k, v] of Object.entries(s.talking)) if (ids.has(Number(k))) talking[Number(k)] = v;
  const ifbIds = new Set(show.ifbs.map((i) => i.id));
  const ifbKeys: PanelState["ifbKeys"] = {};
  for (const [k, t] of Object.entries(s.ifbKeys)) if (ifbIds.has(Number(k))) ifbKeys[Number(k)] = t;
  const publishing = s.publishing !== null && show.feeds.some((f) => f.id === s.publishing && f.publish) ? s.publishing : null;
  return {
    ...s,
    showName: show.name,
    role: show.role,
    channels,
    talk,
    talking,
    listen: listenFrom(channels, s.listen),
    feeds: show.feeds,
    feedListen: feedListenFrom(show.feeds, s.feedListen),
    publishing,
    ifbs: show.ifbs,
    ifbKeys,
    controller: show.controller,
    allTalkGrant: show.all_talk,
    allTalk: show.all_talk ? s.allTalk : null,
    tally: show.tally ? (s.tally ?? "no_signal") : null,
  };
}

function server(s: PanelState, msg: ServerMsg, at: number): PanelState {
  switch (msg.type) {
    case "welcome":
      return s;
    case "config":
      return applyConfig(s, msg.show);
    case "roster":
      return { ...s, roster: msg.sessions };
    case "talking": {
      const talking: PanelState["talking"] = {};
      for (const [ch, sessions] of msg.channels) if (sessions.length > 0) talking[ch] = sessions;
      const ifbTalking: PanelState["ifbTalking"] = {};
      for (const [id, sessions] of msg.ifbs) if (sessions.length > 0) ifbTalking[id] = sessions;
      return { ...s, talking, ifbTalking };
    }
    case "call_incoming":
      if (s.calls.some((c) => c.call === msg.call)) return s;
      return { ...s, calls: [...s.calls, { call: msg.call, peer: msg.from, dir: "in", state: "ringing", since: at, key: null }] };
    case "call_update": {
      const st = msg.state;
      if (st.type === "ended") return { ...s, calls: s.calls.filter((c) => c.call !== msg.call), nodeEnded: [msg.call] };
      const known = s.calls.find((c) => c.call === msg.call);
      if (!known) {
        // The ringing answer to our own call_start.
        if (st.type !== "ringing" || s.pendingCallTo === null) return s;
        return {
          ...s,
          pendingCallTo: null,
          calls: [...s.calls, { call: msg.call, peer: s.pendingCallTo, dir: "out", state: "ringing", since: at, key: null }],
        };
      }
      if (st.type === "active" && known.state !== "active") {
        return { ...s, calls: s.calls.map((c) => (c.call === msg.call ? { ...c, state: "active", since: at } : c)) };
      }
      return s;
    }
    case "error":
      if (msg.code === "bad_version") return { ...s, reload: true };
      // Another session holds the feed: the publish did not happen.
      if (msg.code === "busy" && s.publishing !== null) return { ...s, feedBusy: s.publishing, publishing: null };
      // The only rate-limited message a panel sends is a call signal: it did not go.
      if (msg.code === "rate_limited" && s.signalOut !== null) return { ...s, signalRefused: s.signalOut.channel };
      // A refused call_start never rings.
      return s.pendingCallTo !== null && msg.code === "not_permitted" ? { ...s, pendingCallTo: null } : s;
    case "pong":
      return s;
    case "feed_state":
      return { ...s, feedLive: [...msg.live].sort((a, b) => a - b) };
    case "call_signal":
      return { ...s, signals: { ...s.signals, [msg.channel]: { from: msg.from, at } } };
    case "mic_killed":
      if (msg.session !== s.session) return { ...s, kills: { ...s.kills, [msg.session]: at } };
      // Every key off; the alert stays until the next press (the node re-sends it for a press
      // inside its 500 ms guard, which clears that key again).
      return { ...allOff(s), killedBy: msg.by };
    case "reply_target":
      return { ...s, reply: msg.target };
    case "tally":
      return { ...s, tally: msg.state };
  }
}

/** A call signal on `ch` acknowledged (the strip clicked, or talked on). */
function acked(s: PanelState, ch: number): PanelState {
  return s.signals[ch] ? { ...s, signals: withoutKey(s.signals, ch) } : s;
}

/** Any key press: the mic-killed alert has done its job. */
const touched = (s: PanelState): PanelState => (s.killedBy === null ? s : { ...s, killedBy: null });

export function panelReducer(prev: PanelState, e: PanelEvent): PanelState {
  const s = prev.nodeEnded.length ? { ...prev, nodeEnded: [] } : prev;
  if (e.type === "server") return server(s, e.msg, e.at);
  if (e.type === "connection_lost") {
    return {
      ...allOff(s),
      link: "lost",
      calls: [],
      talking: {},
      ifbTalking: {},
      feedLive: [],
      signals: {},
      pendingCallTo: null,
      // Never a tally colour from a dead link.
      tally: s.tally === null ? null : "no_signal",
    };
  }
  if (e.type === "mic") {
    if (e.ok) return { ...s, mic: "ok" };
    return { ...allOff(s), mic: "none" };
  }
  if (s.link !== "up") return s;
  switch (e.type) {
    case "press": {
      if (!canTalk(s, e.channel)) return s;
      const t = pressKey(s.talk[e.channel], e.at);
      // Remember an unlatch so the matching release is a no-op. Talking answers a call signal.
      return touched({ ...acked(s, e.channel), talk: setKey(s.talk, e.channel, t) });
    }
    case "release": {
      const t = releaseKey(s.talk[e.channel], e.at);
      if ((t ?? undefined) === s.talk[e.channel]) return s;
      return { ...s, talk: setKey(s.talk, e.channel, t) };
    }
    case "latch": {
      if (s.talk[e.channel]?.mode === "latched") return { ...s, talk: withoutKey(s.talk, e.channel) };
      if (!canTalk(s, e.channel)) return s;
      return touched({ ...acked(s, e.channel), talk: { ...s.talk, [e.channel]: { mode: "latched" } } });
    }
    case "release_momentary": {
      const talk: PanelState["talk"] = {};
      for (const [k, t] of Object.entries(s.talk)) if (t.mode === "latched") talk[Number(k)] = t;
      const ifbKeys: PanelState["ifbKeys"] = {};
      for (const [k, t] of Object.entries(s.ifbKeys)) if (t.mode === "latched") ifbKeys[Number(k)] = t;
      const calls = s.calls.map((c) => (c.key?.mode === "momentary" ? { ...c, key: null } : c));
      return { ...s, talk, ifbKeys, calls, allTalk: s.allTalk?.mode === "latched" ? s.allTalk : null, replyHeld: null };
    }
    case "release_all":
      return anyKeyOn(s) ? allOff(s) : s;
    case "listen": {
      const cur = s.listen[e.channel];
      if (!cur || cur.on === e.on) return s;
      return { ...s, listen: { ...s.listen, [e.channel]: { ...cur, on: e.on } } };
    }
    case "level": {
      const cur = s.listen[e.channel];
      if (!cur) return s;
      const level_db = clampLevel(e.level_db, cur.level_db);
      if (level_db === cur.level_db) return s;
      // Moving the level never switches listening on (controller ruling).
      return { ...s, listen: { ...s.listen, [e.channel]: { on: cur.on, level_db } } };
    }
    case "call_start":
      if (s.pendingCallTo !== null || s.calls.some((c) => c.peer === e.to) || e.to === s.session) return s;
      return { ...s, pendingCallTo: e.to };
    case "call_answer":
      // Active only once the node says so; the answer itself is sent by `outbound`.
      return s.calls.some((c) => c.call === e.call && c.dir === "in" && c.state === "ringing")
        ? { ...s, calls: s.calls.map((c): Call => (c.call === e.call ? { ...c, answering: true } : c)) }
        : s;
    case "call_end":
      return { ...s, calls: s.calls.filter((c) => c.call !== e.call) };
    case "call_press":
      if (s.mic !== "ok") return s;
      return touched({
        ...s,
        calls: s.calls.map((c) => (c.call === e.call && c.state === "active" ? { ...c, key: pressKey(c.key ?? undefined, e.at) } : c)),
      });
    case "call_release":
      return {
        ...s,
        calls: s.calls.map((c) => (c.call === e.call && c.key ? { ...c, key: releaseKey(c.key, e.at) } : c)),
      };

    case "feed_listen": {
      const cur = s.feedListen[e.feed];
      if (!cur || cur.on === e.on) return s;
      return { ...s, feedListen: { ...s.feedListen, [e.feed]: { ...cur, on: e.on } } };
    }
    case "feed_level": {
      const cur = s.feedListen[e.feed];
      if (!cur || !Number.isFinite(e.level_db)) return s;
      const level_db = clampLevel(e.level_db, cur.level_db);
      if (level_db === cur.level_db && cur.set) return s;
      return { ...s, feedListen: { ...s.feedListen, [e.feed]: { ...cur, level_db, set: true } } };
    }
    case "feed_pan": {
      const cur = s.feedListen[e.feed];
      if (!cur || !Number.isFinite(e.pan)) return s;
      const pan = clampPan(e.pan, cur.pan);
      if (pan === cur.pan && cur.set) return s;
      return { ...s, feedListen: { ...s.feedListen, [e.feed]: { ...cur, pan, set: true } } };
    }
    case "feed_publish": {
      if (!s.feeds.some((f) => f.id === e.feed && f.publish)) return s;
      if (e.on) return { ...s, publishing: e.feed, feedBusy: null };
      return s.publishing === e.feed ? { ...s, publishing: null } : s;
    }

    case "ifb_press": {
      if (!canKey(s) || !s.ifbs.some((i) => i.id === e.ifb)) return s;
      return touched({ ...s, ifbKeys: setKey(s.ifbKeys, e.ifb, pressKey(s.ifbKeys[e.ifb], e.at)) });
    }
    case "ifb_release":
      // Hold-only: a tap never latches an IFB into a talent's ear.
      return s.ifbKeys[e.ifb]?.mode === "momentary" ? { ...s, ifbKeys: withoutKey(s.ifbKeys, e.ifb) } : s;
    case "ifb_latch": {
      if (s.ifbKeys[e.ifb]?.mode === "latched") return { ...s, ifbKeys: withoutKey(s.ifbKeys, e.ifb) };
      if (!canKey(s) || !s.ifbs.some((i) => i.id === e.ifb)) return s;
      return touched({ ...s, ifbKeys: { ...s.ifbKeys, [e.ifb]: { mode: "latched" } } });
    }

    case "all_press": {
      if (s.allTalk?.mode === "latched") return { ...s, allTalk: null };
      if (!canKey(s) || !s.allTalkGrant || s.allTalk) return s;
      return touched({ ...s, allTalk: { mode: "momentary", since: e.at } });
    }
    case "all_release":
      // Guarded: a tap never latches all-talk.
      return s.allTalk?.mode === "momentary" ? { ...s, allTalk: null } : s;
    case "all_latch": {
      if (s.allTalk?.mode === "latched") return { ...s, allTalk: null };
      if (!canKey(s) || !s.allTalkGrant) return s;
      return touched({ ...s, allTalk: { mode: "latched" } });
    }

    case "reply_press": {
      const t = s.reply;
      if (s.replyHeld || !t) return s;
      if (t.type === "channel") {
        // A key already on stays as it is (a reply never unlatches it).
        if (!canTalk(s, t.channel) || s.talk[t.channel]) return s;
        return touched({ ...acked(s, t.channel), talk: { ...s.talk, [t.channel]: { mode: "momentary", since: e.at } }, replyHeld: { type: "channel", channel: t.channel } });
      }
      const c = s.calls.find((x) => x.call === t.call && x.state === "active");
      if (!c || c.key || s.mic !== "ok") return s;
      return touched({
        ...s,
        calls: s.calls.map((x) => (x.call === c.call ? { ...x, key: { mode: "momentary", since: e.at } } : x)),
        replyHeld: { type: "call", call: c.call },
      });
    }
    case "reply_release": {
      const h = s.replyHeld;
      if (!h) return s;
      if (h.type === "channel") {
        const cur = s.talk[h.channel];
        return { ...s, replyHeld: null, talk: cur ? setKey(s.talk, h.channel, releaseKey(cur, e.at)) : s.talk };
      }
      return { ...s, replyHeld: null, calls: s.calls.map((c) => (c.call === h.call && c.key ? { ...c, key: releaseKey(c.key, e.at) } : c)) };
    }

    case "call_signal": {
      if (view(s, e.channel)?.talk !== true) return s;
      if (s.signalSentAt !== null && e.at - s.signalSentAt < SIGNAL_EVERY_MS) return s;
      return { ...s, signalSentAt: e.at, signalRefused: null, signalOut: { channel: e.channel, seq: (s.signalOut?.seq ?? 0) + 1 } };
    }
    case "signal_ack":
      return acked(s, e.channel);
    case "mic_kill":
      if (!s.controller || e.session === s.session) return s;
      return { ...s, killOut: { session: e.session, seq: (s.killOut?.seq ?? 0) + 1 } };
    case "kill_dismiss":
      return touched(s);
  }
}

/** The call the call hotkey talks on: the first active call, or null. */
export function activeCall(s: PanelState): number | null {
  return s.calls.find((c) => c.state === "active")?.call ?? null;
}

/**
 * Who is ringing this member (`now` in the clock of `server` events' `at`): the caller's name while an
 * incoming call rings, is not yet answered here, and is younger than RING_TIMEOUT_MS. Otherwise null.
 */
export function ringingFrom(s: PanelState, now: number): string | null {
  const c = s.calls.find((x) => x.dir === "in" && x.state === "ringing" && !x.answering && now - x.since < RING_TIMEOUT_MS);
  if (!c) return null;
  return s.roster.find((r) => r.session === c.peer)?.name ?? "";
}

/** The session whose unacknowledged call signal is on channel `ch`, or null. */
export function callSignalFrom(s: PanelState, ch: number): number | null {
  return s.signals[ch]?.from ?? null;
}

/** Whether the call signal on `ch` is still in its 3 s flash (`now` in the `server` events' clock). */
export function callSignalFlashing(s: PanelState, ch: number, now: number): boolean {
  const sig = s.signals[ch];
  return sig !== undefined && now - sig.at < SIGNAL_FLASH_MS;
}

/** Sessions keying an IFB into this member's ear (IFBs it is the talent of), in order. */
export function ifbToMe(s: PanelState): number[] {
  const mine = new Set(s.ifbs.map((i) => i.id));
  const out: number[] = [];
  for (const [id, sessions] of Object.entries(s.ifbTalking)) {
    if (mine.has(Number(id))) continue;
    for (const x of sessions) if (x !== s.session && !out.includes(x)) out.push(x);
  }
  return out;
}

/** Sessions transmitting now (talking on a channel or keying an IFB), this one included. */
export function keyedSessions(s: PanelState): Set<number> {
  const out = new Set<number>();
  for (const v of Object.values(s.talking)) for (const x of v) out.add(x);
  for (const v of Object.values(s.ifbTalking)) for (const x of v) out.add(x);
  return out;
}

const keyOn = (t: Talk | null | undefined) => t !== null && t !== undefined;

/** Key messages that move one key from `a` to `b`. Latch before releasing: never off in between. */
function keyMoves(a: Talk | null | undefined, b: Talk | null | undefined): KeyAction[] {
  const out: KeyAction[] = [];
  const wasDown = a?.mode === "momentary";
  const wasLatched = a?.mode === "latched";
  const isDown = b?.mode === "momentary";
  const isLatched = b?.mode === "latched";
  if (isLatched && !wasLatched) out.push("latch");
  if (isDown && !wasDown) out.push("down");
  if (wasDown && !isDown) out.push("up");
  if (wasLatched && !isLatched) out.push("unlatch");
  return out;
}

const idsOf = (a: Record<number, unknown>, b: Record<number, unknown>) => [...new Set([...Object.keys(a), ...Object.keys(b)].map(Number))].sort((x, y) => x - y);

/** What to tell the node to move it from `prev` to `next`, in order. */
export function outbound(prev: PanelState, next: PanelState): ClientMsg[] {
  if (next.link !== "up" || prev.link !== "up") return [];
  const out: ClientMsg[] = [];

  // Talk keys. Channels the member lost are skipped: the node already dropped them.
  const nextIds = new Set(next.channels.filter((c) => c.talk).map((c) => c.channel.id));
  for (const ch of idsOf(prev.talk, next.talk)) {
    if (!nextIds.has(ch)) continue;
    for (const action of keyMoves(prev.talk[ch], next.talk[ch])) out.push({ type: "key", channel: ch, action });
  }
  // IFB keys, likewise.
  const ifbIds = new Set(next.ifbs.map((i) => i.id));
  for (const id of idsOf(prev.ifbKeys, next.ifbKeys)) {
    if (!ifbIds.has(id)) continue;
    for (const action of keyMoves(prev.ifbKeys[id], next.ifbKeys[id])) out.push({ type: "ifb_key", ifb: id, action });
  }
  if (next.allTalkGrant) for (const action of keyMoves(prev.allTalk, next.allTalk)) out.push({ type: "all_talk", action });

  // Listens.
  for (const [k, b] of Object.entries(next.listen)) {
    const a = prev.listen[Number(k)];
    if (!a || (a.on === b.on && a.level_db === b.level_db)) continue;
    out.push({ type: "listen", channel: Number(k), on: b.on, level_db: clampLevel(b.level_db, 0) });
  }
  // Feed listens: level and pan only once set here (left out = the assign's values).
  for (const [k, b] of Object.entries(next.feedListen)) {
    const a = prev.feedListen[Number(k)];
    if (!a || (a.on === b.on && a.level_db === b.level_db && a.pan === b.pan && a.set === b.set)) continue;
    const feed = Number(k);
    out.push(b.set ? { type: "feed_listen", feed, on: b.on, level_db: clampLevel(b.level_db, 0), pan: clampPan(b.pan, 0) } : { type: "feed_listen", feed, on: b.on });
  }
  // Publishing. Not echoed when the node refused it (Busy) or the grant went with a config change.
  if (prev.publishing !== next.publishing) {
    const a = prev.publishing;
    const refused = a !== null && next.feedBusy === a && prev.feedBusy !== a;
    if (a !== null && !refused && next.feeds.some((f) => f.id === a && f.publish)) out.push({ type: "feed_publish", feed: a, on: false });
    if (next.publishing !== null) out.push({ type: "feed_publish", feed: next.publishing, on: true });
  }

  // Calls.
  if (next.pendingCallTo !== null && prev.pendingCallTo === null) out.push({ type: "call_start", to: next.pendingCallTo });
  for (const a of prev.calls) {
    const b = next.calls.find((c) => c.call === a.call);
    if (!b) {
      // Ended here (hang up or decline), not by the node.
      if (!next.nodeEnded.includes(a.call)) out.push({ type: "call_end", call: a.call });
      continue;
    }
    if (b.answering && !a.answering) out.push({ type: "call_answer", call: a.call });
    if (keyOn(a.key) !== keyOn(b.key)) out.push({ type: "call_key", call: a.call, down: keyOn(b.key) });
  }

  if (next.signalOut && next.signalOut !== prev.signalOut) out.push({ type: "call_signal", channel: next.signalOut.channel });
  if (next.killOut && next.killOut !== prev.killOut) out.push({ type: "mic_kill", session: next.killOut.session });
  return out;
}
