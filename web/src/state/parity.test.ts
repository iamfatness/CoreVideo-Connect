/// <reference types="node" />
// Writes (REGENERATE=1) or checks tests/fixtures/panel-parity.json: twelve scripts driven through this
// reducer, with the messages sent, Gate 1 and the whole state after every event. connect-core's
// `tests/panel.rs` replays the same events through the Rust port and must match every step, so the
// native apps behave exactly as this panel. Change panel.ts and connect-core/src/panel together, then
// `REGENERATE=1 npm test -w web -- parity`.
//
// Deterministic: fixed `at` times, keys sorted. The state is written with snake_case keys (the Rust
// field names); a NaN `level_db` or `pan` in an event is written as null (JSON has no NaN; Rust reads
// null back as NaN for those two fields only, so every `at` in a script must be finite).

import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";
import type { ChannelView } from "../protocol/ChannelView";
import type { FeedView } from "../protocol/FeedView";
import type { IfbView } from "../protocol/IfbView";
import type { ServerMsg } from "../protocol/ServerMsg";
import type { ShowView } from "../protocol/ShowView";
import { initialPanel, outbound, panelReducer, txEnabled, type PanelEvent, type PanelState } from "./panel";

const FIXTURE = fileURLToPath(new URL("../../../tests/fixtures/panel-parity.json", import.meta.url));

type Welcome = Extract<ServerMsg, { type: "welcome" }>;

const ch = (id: number, talk: boolean, listen: boolean, level_db = 0): ChannelView => ({
  channel: { id, name: `Ch ${id}`, color: "#3366cc" },
  talk,
  listen,
  level_db,
  pan: 0,
});
const feed = (id: number, listen: boolean, publish = false, level_db = 0, pan = 0): FeedView => ({ id, name: `Feed ${id}`, color: "#5bbd6a", listen, level_db, pan, publish });
const ifb = (id: number, talent: string): IfbView => ({ id, name: `IFB ${id}`, talent });

const SHOW = [ch(1, true, true), ch(2, true, true, -6), ch(3, false, true), ch(12, true, false)];
const view = (channels: ChannelView[], extra: Partial<ShowView> = {}): ShowView => ({
  name: "Harbour Lights Live",
  channels,
  feeds: [],
  ifbs: [],
  role: null,
  controller: false,
  all_talk: false,
  tally: false,
  ...extra,
});
const PRO: Partial<ShowView> = {
  feeds: [feed(1, true, false, -6, 0), feed(2, true, true), feed(3, false, true)],
  ifbs: [ifb(1, "Eva Lind"), ifb(2, "Joe Park")],
  controller: true,
  all_talk: true,
  tally: true,
  role: "Producer",
};
const welcome = (show: ShowView): Welcome => ({ type: "welcome", session: 7, member: "mb_aaaaaaaaaaaaaaaa", sdp_answer: "v=0\r\n", show });
const srv = (msg: ServerMsg, at: number): PanelEvent => ({ type: "server", msg, at });
const ROSTER = srv(
  {
    type: "roster",
    sessions: [
      { session: 7, member: "mb_aaaaaaaaaaaaaaaa", name: "Me" },
      { session: 9, member: "mb_bbbbbbbbbbbbbbbb", name: "Kim Hale" },
      { session: 11, member: "mb_cccccccccccccccc", name: "Ola Berg" },
    ],
  },
  0,
);

type Script = { name: string; show: ShowView; mic: "ok" | "none"; events: PanelEvent[] };

const SCRIPTS: Script[] = [
  {
    name: "talk_latch_tap_momentary",
    show: view(SHOW),
    mic: "ok",
    events: [
      { type: "latch", channel: 1 },
      { type: "release", channel: 1, at: 50 },
      { type: "press", channel: 2, at: 1000 },
      { type: "release", channel: 2, at: 1259 },
      { type: "press", channel: 12, at: 2000 },
      { type: "release", channel: 12, at: 2260 },
      { type: "press", channel: 3, at: 3000 },
      { type: "press", channel: 12, at: 4000 },
      { type: "release_momentary" },
      { type: "press", channel: 2, at: 5000 },
      { type: "release", channel: 2, at: 5010 },
      { type: "latch", channel: 1 },
      { type: "press", channel: 99, at: 6000 },
      { type: "release", channel: 99, at: 6500 },
    ],
  },
  {
    name: "listen_and_level_clamps",
    show: view(SHOW),
    mic: "none",
    events: [
      { type: "level", channel: 2, level_db: 40 },
      { type: "level", channel: 2, level_db: Number.NaN },
      { type: "level", channel: 2, level_db: -500 },
      { type: "listen", channel: 1, on: false },
      { type: "level", channel: 1, level_db: -10 },
      { type: "listen", channel: 1, on: false },
      { type: "listen", channel: 1, on: true },
      { type: "listen", channel: 12, on: true },
      { type: "level", channel: 12, level_db: -3 },
      { type: "level", channel: 77, level_db: -3 },
      { type: "press", channel: 1, at: 100 },
      { type: "mic", ok: true },
      { type: "press", channel: 1, at: 200 },
    ],
  },
  {
    name: "calls_start_answer_end",
    show: view(SHOW),
    mic: "ok",
    events: [
      ROSTER,
      { type: "call_start", to: 7 },
      { type: "call_start", to: 9 },
      { type: "call_start", to: 11 },
      srv({ type: "call_update", call: 3, state: { type: "ringing" } }, 100),
      srv({ type: "call_update", call: 3, state: { type: "active" } }, 200),
      { type: "call_press", call: 3, at: 300 },
      { type: "call_release", call: 3, at: 1000 },
      { type: "call_press", call: 3, at: 1100 },
      { type: "call_release", call: 3, at: 1150 },
      { type: "call_end", call: 3 },
      srv({ type: "call_incoming", call: 8, from: 11 }, 2000),
      srv({ type: "call_incoming", call: 8, from: 11 }, 2001),
      { type: "call_press", call: 8, at: 2100 },
      { type: "call_answer", call: 8 },
      srv({ type: "call_update", call: 8, state: { type: "active" } }, 2200),
      { type: "call_press", call: 8, at: 2300 },
      srv({ type: "call_update", call: 8, state: { type: "ended", reason: "hung up" } }, 2400),
      srv({ type: "call_incoming", call: 10, from: 9 }, 3000),
      { type: "call_end", call: 10 },
      { type: "call_start", to: 9 },
      srv({ type: "error", code: "not_permitted", message: "" }, 3100),
      srv({ type: "call_update", call: 12, state: { type: "ringing" } }, 3200),
      { type: "call_answer", call: 404 },
      { type: "call_end", call: 404 },
    ],
  },
  {
    name: "ifb_press_latch",
    show: view(SHOW, PRO),
    mic: "ok",
    events: [
      { type: "ifb_press", ifb: 2, at: 0 },
      { type: "ifb_release", ifb: 2, at: 1000 },
      { type: "ifb_press", ifb: 2, at: 2000 },
      { type: "ifb_release", ifb: 2, at: 2010 },
      { type: "ifb_latch", ifb: 2 },
      { type: "ifb_release", ifb: 2, at: 3000 },
      { type: "ifb_press", ifb: 1, at: 3100 },
      { type: "ifb_latch", ifb: 2 },
      { type: "ifb_press", ifb: 9, at: 4000 },
      { type: "ifb_latch", ifb: 9 },
      srv({ type: "talking", channels: [], ifbs: [[1, [7]], [5, [9]], [6, [11, 9]], [2, []]] }, 4100),
      srv({ type: "config", show: view(SHOW, { ...PRO, ifbs: [ifb(2, "Joe Park")] }) }, 4200),
      { type: "ifb_release", ifb: 1, at: 4300 },
    ],
  },
  {
    name: "all_talk_with_and_without_grant",
    show: view(SHOW, PRO),
    mic: "ok",
    events: [
      { type: "all_press", at: 0 },
      { type: "all_press", at: 5 },
      { type: "all_release", at: 10 },
      { type: "all_latch" },
      { type: "all_release", at: 20 },
      { type: "all_press", at: 30 },
      { type: "all_latch" },
      srv({ type: "config", show: view(SHOW, { ...PRO, all_talk: false }) }, 100),
      { type: "all_press", at: 200 },
      { type: "all_latch" },
      srv({ type: "config", show: view(SHOW, PRO) }, 300),
      { type: "all_press", at: 400 },
      { type: "release_all" },
    ],
  },
  {
    name: "reply_bound_then_target_change",
    show: view(SHOW, PRO),
    mic: "ok",
    events: [
      { type: "reply_press", at: 0 },
      srv({ type: "reply_target", target: { type: "channel", channel: 1, from: 9 } }, 10),
      { type: "reply_press", at: 20 },
      { type: "reply_press", at: 25 },
      srv({ type: "reply_target", target: { type: "channel", channel: 2, from: 11 } }, 30),
      { type: "reply_release", at: 1000 },
      { type: "reply_press", at: 1100 },
      srv({ type: "reply_target", target: null }, 1150),
      { type: "reply_release", at: 1200 },
      srv({ type: "reply_target", target: { type: "channel", channel: 3, from: 9 } }, 1300),
      { type: "reply_press", at: 1400 },
      { type: "latch", channel: 1 },
      srv({ type: "reply_target", target: { type: "channel", channel: 1, from: 9 } }, 1500),
      { type: "reply_press", at: 1600 },
      { type: "reply_release", at: 1700 },
      srv({ type: "call_incoming", call: 4, from: 9 }, 2000),
      { type: "call_answer", call: 4 },
      srv({ type: "call_update", call: 4, state: { type: "active" } }, 2100),
      srv({ type: "reply_target", target: { type: "call", call: 4, from: 9 } }, 2200),
      { type: "reply_press", at: 2300 },
      { type: "reply_release", at: 2400 },
      { type: "reply_press", at: 2500 },
      { type: "release_momentary" },
    ],
  },
  {
    name: "call_signal_rate_limit",
    show: view(SHOW, PRO),
    mic: "ok",
    events: [
      { type: "call_signal", channel: 1, at: 0 },
      { type: "call_signal", channel: 2, at: 2999 },
      { type: "call_signal", channel: 2, at: 3000 },
      { type: "call_signal", channel: 3, at: 7000 },
      srv({ type: "error", code: "rate_limited", message: "call signal" }, 3100),
      { type: "call_signal", channel: 1, at: 7000 },
      srv({ type: "call_signal", channel: 2, from: 9 }, 8000),
      srv({ type: "call_signal", channel: 1, from: 11 }, 8100),
      { type: "press", channel: 1, at: 8200 },
      srv({ type: "call_signal", channel: 2, from: 11 }, 9000),
      { type: "signal_ack", channel: 2 },
      { type: "signal_ack", channel: 2 },
      srv({ type: "call_signal", channel: 12, from: 9 }, 9500),
      { type: "latch", channel: 12 },
    ],
  },
  {
    name: "mic_kill_then_next_press",
    show: view(SHOW, PRO),
    mic: "ok",
    events: [
      ROSTER,
      { type: "latch", channel: 1 },
      { type: "ifb_press", ifb: 1, at: 0 },
      { type: "all_latch" },
      srv({ type: "mic_killed", session: 7, by: 9 }, 500),
      srv({ type: "mic_killed", session: 11, by: 9 }, 600),
      { type: "latch", channel: 2 },
      srv({ type: "mic_killed", session: 7, by: 9 }, 700),
      { type: "kill_dismiss" },
      { type: "mic_kill", session: 9 },
      { type: "mic_kill", session: 7 },
      { type: "mic_kill", session: 11 },
      srv({ type: "config", show: view(SHOW, { ...PRO, controller: false }) }, 800),
      { type: "mic_kill", session: 9 },
    ],
  },
  {
    name: "feed_listen_set_once",
    show: view(SHOW, PRO),
    mic: "ok",
    events: [
      { type: "feed_listen", feed: 1, on: false },
      { type: "feed_level", feed: 1, level_db: 40 },
      { type: "feed_pan", feed: 1, pan: -7 },
      { type: "feed_level", feed: 1, level_db: Number.NaN },
      { type: "feed_pan", feed: 1, pan: 0.25 },
      { type: "feed_level", feed: 1, level_db: -500 },
      { type: "feed_level", feed: 2, level_db: 0 },
      { type: "feed_listen", feed: 3, on: true },
      { type: "feed_level", feed: 3, level_db: 0 },
      srv({ type: "config", show: view(SHOW, { ...PRO, feeds: [feed(1, true, false, -12, 0.5), feed(2, true, true, -3, -0.5), feed(3, false, true)] }) }, 100),
      srv({ type: "feed_state", live: [2, 1] }, 200),
      { type: "feed_publish", feed: 2, on: true },
      srv({ type: "error", code: "busy", message: "feed busy" }, 300),
      { type: "feed_publish", feed: 2, on: true },
      { type: "feed_publish", feed: 3, on: true },
      { type: "feed_publish", feed: 1, on: true },
      { type: "feed_publish", feed: 2, on: false },
      { type: "feed_publish", feed: 3, on: false },
      { type: "feed_publish", feed: 3, on: true },
      srv({ type: "config", show: view(SHOW, { ...PRO, feeds: [feed(1, true, false, -6, 0)] }) }, 400),
    ],
  },
  {
    name: "tally_program_then_no_signal",
    show: view(SHOW, PRO),
    mic: "ok",
    events: [
      srv({ type: "tally", state: "program" }, 0),
      srv({ type: "tally", state: "no_signal" }, 10),
      srv({ type: "tally", state: "preview" }, 20),
      srv({ type: "config", show: view(SHOW, { ...PRO, tally: false }) }, 30),
      srv({ type: "config", show: view(SHOW, PRO) }, 40),
      srv({ type: "tally", state: "clear" }, 50),
      srv({ type: "error", code: "bad_version", message: "protocol 3" }, 60),
      srv({ type: "tally", state: "program" }, 70),
      { type: "connection_lost" },
      { type: "press", channel: 1, at: 80 },
      srv({ type: "tally", state: null }, 90),
    ],
  },
  {
    name: "config_revokes_talk_while_latched",
    show: view(SHOW),
    mic: "ok",
    events: [
      ROSTER,
      { type: "latch", channel: 1 },
      { type: "latch", channel: 2 },
      { type: "press", channel: 12, at: 0 },
      srv({ type: "talking", channels: [[1, [9]], [2, [7, 9]], [3, []]], ifbs: [] }, 10),
      srv({ type: "config", show: view([ch(2, false, true, -6), ch(3, false, true), ch(12, true, false), ch(5, true, true, 3)]) }, 20),
      { type: "release", channel: 12, at: 1000 },
      { type: "latch", channel: 2 },
      { type: "latch", channel: 5 },
      srv({ type: "config", show: view([ch(5, true, true, -40)], { name: "Renamed", role: "A2" }) }, 30),
      srv({ type: "pong", t: 1, server_t: 2 }, 40),
    ],
  },
  {
    name: "release_all",
    show: view(SHOW, PRO),
    mic: "ok",
    events: [
      { type: "release_all" },
      { type: "latch", channel: 1 },
      { type: "latch", channel: 2 },
      { type: "press", channel: 12, at: 0 },
      srv({ type: "call_incoming", call: 4, from: 9 }, 0),
      { type: "call_answer", call: 4 },
      srv({ type: "call_update", call: 4, state: { type: "active" } }, 0),
      { type: "call_press", call: 4, at: 0 },
      { type: "call_release", call: 4, at: 10 },
      { type: "ifb_latch", ifb: 1 },
      { type: "all_latch" },
      { type: "release_all" },
      { type: "release_all" },
      { type: "press", channel: 1, at: 100 },
      { type: "mic", ok: false },
      { type: "mic", ok: true },
      { type: "connection_lost" },
      { type: "mic", ok: false },
    ],
  },
];

/** camelCase keys to snake_case (the Rust field names); integer keys and snake_case keys unchanged. */
function snake(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(snake);
  if (v !== null && typeof v === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) out[k.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`)] = snake(x);
    return out;
  }
  return v;
}

/** Keys sorted, NaN as null: one stable text for one value. */
function stable(v: unknown): string {
  if (typeof v === "number") return Number.isFinite(v) ? JSON.stringify(v) : "null";
  if (Array.isArray(v)) return `[${v.map(stable).join(",")}]`;
  if (v !== null && typeof v === "object") {
    const keys = Object.keys(v)
      .filter((k) => (v as Record<string, unknown>)[k] !== undefined)
      .sort();
    return `{${keys.map((k) => `${JSON.stringify(k)}:${stable((v as Record<string, unknown>)[k])}`).join(",")}}`;
  }
  return JSON.stringify(v);
}

const stateOf = (s: PanelState) => snake(s);

function generate(): string {
  const lines: string[] = ['{"scripts":['];
  SCRIPTS.forEach((sc, i) => {
    const w = welcome(sc.show);
    let s = initialPanel(w, sc.mic);
    const head = { name: sc.name, mic: sc.mic, welcome: { session: w.session, member: w.member, show: w.show }, initial: { tx: txEnabled(s), state: stateOf(s) } };
    lines.push(`${stable(head).slice(0, -1)},"steps":[`);
    sc.events.forEach((e, j) => {
      const next = panelReducer(s, e);
      const step = { event: e, outbound: outbound(s, next), tx: txEnabled(next), state: stateOf(next) };
      s = next;
      lines.push(stable(step) + (j < sc.events.length - 1 ? "," : ""));
    });
    lines.push(`]}${i < SCRIPTS.length - 1 ? "," : ""}`);
  });
  lines.push("]}");
  return lines.join("\n") + "\n";
}

it("parity_fixture_is_current", () => {
  const text = generate();
  // Every step's text parses back (one JSON document).
  expect(() => JSON.parse(text)).not.toThrow();
  if (process.env.REGENERATE === "1") {
    writeFileSync(FIXTURE, text);
    return;
  }
  const committed = readFileSync(FIXTURE, "utf8").replace(/\r\n/g, "\n");
  expect(committed, "tests/fixtures/panel-parity.json is stale: REGENERATE=1 npm test -w web -- parity").toBe(text);
});
