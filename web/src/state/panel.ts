// Panel state: a pure reducer over server messages and operator input. What the node is told is
// derived from the difference between two states (`outbound`), and whether the mic track carries
// audio from the state alone (`txEnabled`), so a key can never be on in one place and off in another.

import type { ChannelView } from "../protocol/ChannelView";
import type { ClientMsg } from "../protocol/ClientMsg";
import type { RosterEntry } from "../protocol/RosterEntry";
import type { ServerMsg } from "../protocol/ServerMsg";

/** A press shorter than this latches instead of releasing (owner ruling). */
export const TAP_LATCH_MS = 260;
/** Listen level range the node accepts (connect-proto MIN_LEVEL_DB..=MAX_LEVEL_DB). */
export const MIN_LEVEL_DB = -60;
export const MAX_LEVEL_DB = 6;
/** An incoming call rings (tone, tab title) for at most this long. */
export const RING_TIMEOUT_MS = 30_000;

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

export type PanelState = {
  link: "up" | "lost";
  mic: "ok" | "none";
  session: number;
  member: string;
  showName: string;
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
  | { type: "connection_lost" };

type Welcome = Extract<ServerMsg, { type: "welcome" }>;

export function clampLevel(db: number, fallback: number): number {
  if (!Number.isFinite(db)) return fallback;
  return Math.min(MAX_LEVEL_DB, Math.max(MIN_LEVEL_DB, db));
}

function listenFrom(channels: ChannelView[], prev: PanelState["listen"] = {}): PanelState["listen"] {
  const out: PanelState["listen"] = {};
  for (const c of channels) {
    if (!c.listen) continue;
    out[c.channel.id] = prev[c.channel.id] ?? { on: true, level_db: clampLevel(c.level_db, 0) };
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
    channels: w.show.channels,
    listen: listenFrom(w.show.channels),
    talk: {},
    roster: [],
    talking: {},
    calls: [],
    pendingCallTo: null,
    nodeEnded: [],
  };
}

const view = (s: PanelState, ch: number) => s.channels.find((c) => c.channel.id === ch);

/** Whether a talk key on `ch` may be pressed now. */
export function canTalk(s: PanelState, ch: number): boolean {
  return s.link === "up" && s.mic === "ok" && view(s, ch)?.talk === true;
}

/** The channel id on strip `n` (1-based, show order), or null. */
export function stripChannel(s: PanelState, n: number): number | null {
  return s.channels[n - 1]?.channel.id ?? null;
}

/** Gate 1: the mic track is enabled only while a talk key is down or latched, or a call key is down. */
export function txEnabled(s: PanelState): boolean {
  if (s.link !== "up" || s.mic !== "ok") return false;
  return Object.keys(s.talk).length > 0 || s.calls.some((c) => c.state === "active" && c.key !== null);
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

function server(s: PanelState, msg: ServerMsg, at: number): PanelState {
  switch (msg.type) {
    case "welcome":
      return s;
    case "config": {
      const channels = msg.show.channels;
      const ids = new Set(channels.map((c) => c.channel.id));
      const talk: PanelState["talk"] = {};
      for (const [k, t] of Object.entries(s.talk)) {
        const c = channels.find((v) => v.channel.id === Number(k));
        if (c?.talk) talk[Number(k)] = t;
      }
      const talking: PanelState["talking"] = {};
      for (const [k, v] of Object.entries(s.talking)) if (ids.has(Number(k))) talking[Number(k)] = v;
      return { ...s, showName: msg.show.name, channels, talk, talking, listen: listenFrom(channels, s.listen) };
    }
    case "roster":
      return { ...s, roster: msg.sessions };
    case "talking": {
      const talking: PanelState["talking"] = {};
      for (const [ch, sessions] of msg.channels) if (sessions.length > 0) talking[ch] = sessions;
      return { ...s, talking };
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
      // A refused call_start never rings.
      return s.pendingCallTo !== null && msg.code === "not_permitted" ? { ...s, pendingCallTo: null } : s;
    case "pong":
      return s;
    // Protocol v2 feeds, IFB, pro keys and tally: shown by the panel in phase 1 Task 7.
    case "feed_state":
    case "call_signal":
    case "mic_killed":
    case "reply_target":
    case "tally":
      return s;
  }
}

export function panelReducer(prev: PanelState, e: PanelEvent): PanelState {
  const s = prev.nodeEnded.length ? { ...prev, nodeEnded: [] } : prev;
  if (e.type === "server") return server(s, e.msg, e.at);
  if (e.type === "connection_lost") {
    return { ...s, link: "lost", talk: {}, calls: [], talking: {}, pendingCallTo: null };
  }
  if (e.type === "mic") {
    if (e.ok) return { ...s, mic: "ok" };
    return { ...s, mic: "none", talk: {}, calls: s.calls.map((c) => ({ ...c, key: null })) };
  }
  if (s.link !== "up") return s;
  switch (e.type) {
    case "press": {
      if (!canTalk(s, e.channel)) return s;
      const t = pressKey(s.talk[e.channel], e.at);
      // Remember an unlatch so the matching release is a no-op.
      return { ...s, talk: t ? { ...s.talk, [e.channel]: t } : withoutKey(s.talk, e.channel) };
    }
    case "release": {
      const t = releaseKey(s.talk[e.channel], e.at);
      if ((t ?? undefined) === s.talk[e.channel]) return s;
      return { ...s, talk: t ? { ...s.talk, [e.channel]: t } : withoutKey(s.talk, e.channel) };
    }
    case "latch": {
      if (s.talk[e.channel]?.mode === "latched") return { ...s, talk: withoutKey(s.talk, e.channel) };
      if (!canTalk(s, e.channel)) return s;
      return { ...s, talk: { ...s.talk, [e.channel]: { mode: "latched" } } };
    }
    case "release_momentary": {
      const talk: PanelState["talk"] = {};
      for (const [k, t] of Object.entries(s.talk)) if (t.mode === "latched") talk[Number(k)] = t;
      const calls = s.calls.map((c) => (c.key?.mode === "momentary" ? { ...c, key: null } : c));
      return { ...s, talk, calls };
    }
    case "release_all": {
      if (Object.keys(s.talk).length === 0 && !s.calls.some((c) => c.key)) return s;
      return { ...s, talk: {}, calls: s.calls.map((c) => (c.key ? { ...c, key: null } : c)) };
    }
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
      return {
        ...s,
        calls: s.calls.map((c) => (c.call === e.call && c.state === "active" ? { ...c, key: pressKey(c.key ?? undefined, e.at) } : c)),
      };
    case "call_release":
      return {
        ...s,
        calls: s.calls.map((c) => (c.call === e.call && c.key ? { ...c, key: releaseKey(c.key, e.at) } : c)),
      };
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

const keyOn = (t: Talk | null | undefined) => t !== null && t !== undefined;

/** What to tell the node to move it from `prev` to `next`, in order. */
export function outbound(prev: PanelState, next: PanelState): ClientMsg[] {
  if (next.link !== "up" || prev.link !== "up") return [];
  const out: ClientMsg[] = [];
  const nextIds = new Set(next.channels.filter((c) => c.talk).map((c) => c.channel.id));

  // Talk keys. Channels the member lost are skipped: the node already dropped them.
  const chs = new Set([...Object.keys(prev.talk), ...Object.keys(next.talk)].map(Number));
  for (const ch of [...chs].sort((a, b) => a - b)) {
    if (!nextIds.has(ch)) continue;
    const a = prev.talk[ch];
    const b = next.talk[ch];
    const wasDown = a?.mode === "momentary";
    const wasLatched = a?.mode === "latched";
    const isDown = b?.mode === "momentary";
    const isLatched = b?.mode === "latched";
    // Latch before releasing, so the key is never off in between.
    if (isLatched && !wasLatched) out.push({ type: "key", channel: ch, action: "latch" });
    if (isDown && !wasDown) out.push({ type: "key", channel: ch, action: "down" });
    if (wasDown && !isDown) out.push({ type: "key", channel: ch, action: "up" });
    if (wasLatched && !isLatched) out.push({ type: "key", channel: ch, action: "unlatch" });
  }

  // Listens.
  for (const [k, b] of Object.entries(next.listen)) {
    const a = prev.listen[Number(k)];
    if (!a || (a.on === b.on && a.level_db === b.level_db)) continue;
    out.push({ type: "listen", channel: Number(k), on: b.on, level_db: clampLevel(b.level_db, 0) });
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
  return out;
}
