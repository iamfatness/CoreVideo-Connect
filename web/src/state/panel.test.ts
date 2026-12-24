import { describe, expect, it } from "vitest";
import type { ChannelView } from "../protocol/ChannelView";
import type { ClientMsg } from "../protocol/ClientMsg";
import type { ServerMsg } from "../protocol/ServerMsg";
import type { ShowView } from "../protocol/ShowView";
import {
  activeCall,
  canTalk,
  initialPanel,
  outbound,
  panelReducer,
  RING_TIMEOUT_MS,
  ringingFrom,
  stripChannel,
  TAP_LATCH_MS,
  txEnabled,
  type PanelEvent,
  type PanelState,
} from "./panel";

const ch = (id: number, talk: boolean, listen: boolean, level_db = 0): ChannelView => ({
  channel: { id, name: `Ch ${id}`, color: "#3366cc" },
  talk,
  listen,
  level_db,
  pan: 0,
});

const view = (channels: ChannelView[]): ShowView => ({
  name: "Harbour Lights Live",
  channels,
  feeds: [],
  ifbs: [],
  role: null,
  controller: false,
  all_talk: false,
  tally: false,
});

const welcome = (channels: ChannelView[]): Extract<ServerMsg, { type: "welcome" }> => ({
  type: "welcome",
  session: 7,
  member: "mb_aaaaaaaaaaaaaaaa",
  sdp_answer: "v=0\r\n",
  show: view(channels),
});

const SHOW = [ch(1, true, true), ch(2, true, true, -6), ch(3, false, true), ch(12, true, false)];

function run(s: PanelState, ...events: PanelEvent[]): { s: PanelState; sent: ClientMsg[] } {
  const sent: ClientMsg[] = [];
  for (const e of events) {
    const next = panelReducer(s, e);
    sent.push(...outbound(s, next));
    s = next;
  }
  return { s, sent };
}

const live = (mic: "ok" | "none" = "ok") => initialPanel(welcome(SHOW), mic);

describe("panelReducer", () => {
  it("reducer_track_enabled_only_while_keyed", () => {
    let s = live();
    expect(txEnabled(s)).toBe(false);
    s = run(s, { type: "press", channel: 1, at: 0 }).s;
    expect(txEnabled(s)).toBe(true);
    s = run(s, { type: "release", channel: 1, at: 1000 }).s;
    expect(txEnabled(s)).toBe(false);
    // A listen-only channel never keys.
    s = run(s, { type: "press", channel: 3, at: 2000 }).s;
    expect(txEnabled(s)).toBe(false);
    // Two keys: the track stays on until the last one goes up.
    s = run(s, { type: "press", channel: 1, at: 3000 }, { type: "press", channel: 2, at: 3000 }, { type: "release", channel: 1, at: 4000 }).s;
    expect(txEnabled(s)).toBe(true);
    s = run(s, { type: "release", channel: 2, at: 4000 }).s;
    expect(txEnabled(s)).toBe(false);
  });

  it("reducer_momentary_press_sends_down_then_up", () => {
    const { sent } = run(live(), { type: "press", channel: 1, at: 0 }, { type: "release", channel: 1, at: 500 });
    expect(sent).toEqual([
      { type: "key", channel: 1, action: "down" },
      { type: "key", channel: 1, action: "up" },
    ]);
  });

  it("reducer_latch_survives_key_up", () => {
    // Shift+key latches; releasing the key leaves it latched.
    let r = run(live(), { type: "latch", channel: 1 }, { type: "release", channel: 1, at: 50 });
    expect(r.s.talk[1]).toEqual({ mode: "latched" });
    expect(txEnabled(r.s)).toBe(true);
    expect(r.sent).toEqual([{ type: "key", channel: 1, action: "latch" }]);
    // A tap shorter than 260 ms latches too: latch is sent before up, so the key is never off between.
    r = run(live(), { type: "press", channel: 2, at: 1000 }, { type: "release", channel: 2, at: 1000 + TAP_LATCH_MS - 1 });
    expect(r.s.talk[2]).toEqual({ mode: "latched" });
    expect(txEnabled(r.s)).toBe(true);
    expect(r.sent).toEqual([
      { type: "key", channel: 2, action: "down" },
      { type: "key", channel: 2, action: "latch" },
      { type: "key", channel: 2, action: "up" },
    ]);
    // Window blur releases momentary keys only.
    r = run(r.s, { type: "press", channel: 1, at: 5000 }, { type: "release_momentary" });
    expect(r.s.talk[2]).toEqual({ mode: "latched" });
    expect(r.s.talk[1]).toBeUndefined();
    // Pressing a latched key unlatches it and its release does not latch it again.
    r = run(r.s, { type: "press", channel: 2, at: 6000 }, { type: "release", channel: 2, at: 6010 });
    expect(r.s.talk[2]).toBeUndefined();
    expect(txEnabled(r.s)).toBe(false);
    expect(r.sent.at(-1)).toEqual({ type: "key", channel: 2, action: "unlatch" });
    // Shift on a latched key unlatches.
    r = run(live(), { type: "latch", channel: 1 }, { type: "latch", channel: 1 });
    expect(r.s.talk[1]).toBeUndefined();
  });

  it("reducer_no_mic_disables_talk_keys_and_sets_listen_only", () => {
    let s = live("none");
    expect(s.mic).toBe("none");
    expect(canTalk(s, 1)).toBe(false);
    const r = run(s, { type: "press", channel: 1, at: 0 }, { type: "latch", channel: 2 });
    expect(r.s.talk).toEqual({});
    expect(r.sent).toEqual([]);
    expect(txEnabled(r.s)).toBe(false);
    // Listening still works.
    expect(run(s, { type: "listen", channel: 1, on: false }).sent).toEqual([{ type: "listen", channel: 1, on: false, level_db: 0 }]);
    // Losing the mic mid-show releases every key.
    s = run(live(), { type: "latch", channel: 1 }, { type: "press", channel: 2, at: 0 }).s;
    const lost = run(s, { type: "mic", ok: false });
    expect(lost.s.mic).toBe("none");
    expect(lost.s.talk).toEqual({});
    expect(lost.sent).toEqual(
      expect.arrayContaining([
        { type: "key", channel: 1, action: "unlatch" },
        { type: "key", channel: 2, action: "up" },
      ]),
    );
    expect(run(lost.s, { type: "mic", ok: true }).s.mic).toBe("ok");
  });

  it("reducer_config_message_removes_lost_channel_and_its_key", () => {
    let s = run(live(), { type: "latch", channel: 1 }, { type: "latch", channel: 2 }).s;
    s = run(s, { type: "server", at: 0, msg: { type: "talking", channels: [[1, [9]], [2, [7, 9]]], ifbs: [] } }).s;
    const r = run(s, {
      type: "server",
      at: 0,
      // Channel 1 gone; channel 2 now listen-only.
      msg: { type: "config", show: view([ch(2, false, true, -6), ch(3, false, true)]) },
    });
    expect(r.s.channels.map((c) => c.channel.id)).toEqual([2, 3]);
    expect(r.s.talk).toEqual({});
    expect(r.s.talking[1]).toBeUndefined();
    expect(r.s.listen[1]).toBeUndefined();
    expect(txEnabled(r.s)).toBe(false);
    // The server already dropped those keys; nothing is sent for channels the member lost.
    expect(r.sent).toEqual([]);
    // Strips follow show order.
    expect(stripChannel(r.s, 1)).toBe(2);
    expect(stripChannel(r.s, 2)).toBe(3);
    expect(stripChannel(r.s, 3)).toBeNull();
  });

  it("reducer_connection_lost_releases_all_keys", () => {
    let s = run(live(), { type: "latch", channel: 1 }, { type: "press", channel: 2, at: 0 }).s;
    s = run(s, { type: "server", at: 0, msg: { type: "call_incoming", call: 4, from: 9 } }, { type: "call_answer", call: 4 }).s;
    s = run(s, { type: "server", at: 0, msg: { type: "call_update", call: 4, state: { type: "active" } } }, { type: "call_press", call: 4, at: 0 }).s;
    expect(txEnabled(s)).toBe(true);
    const r = run(s, { type: "connection_lost" });
    expect(r.s.link).toBe("lost");
    expect(r.s.talk).toEqual({});
    expect(r.s.calls).toEqual([]);
    expect(r.s.talking).toEqual({});
    expect(txEnabled(r.s)).toBe(false);
    // Nothing is sent on a dead socket, and keys cannot be pressed while lost.
    expect(r.sent).toEqual([]);
    expect(run(r.s, { type: "press", channel: 1, at: 0 }).s.talk).toEqual({});
  });

  it("reducer_listen_level_is_finite_and_in_range", () => {
    const r = run(live(), { type: "level", channel: 2, level_db: 40 }, { type: "level", channel: 2, level_db: Number.NaN }, { type: "level", channel: 2, level_db: -500 });
    expect(r.sent).toEqual([
      { type: "listen", channel: 2, on: true, level_db: 6 },
      { type: "listen", channel: 2, on: true, level_db: -60 },
    ]);
    for (const m of r.sent) if (m.type === "listen") expect(Number.isFinite(m.level_db)).toBe(true);
    // Moving the level of a channel that is not being listened to keeps it off.
    const off = run(live(), { type: "listen", channel: 1, on: false }, { type: "level", channel: 1, level_db: -10 });
    expect(off.s.listen[1]).toEqual({ on: false, level_db: -10 });
    expect(off.sent.at(-1)).toEqual({ type: "listen", channel: 1, on: false, level_db: -10 });
    // A channel without listen permission sends nothing.
    expect(run(live(), { type: "listen", channel: 12, on: true }).sent).toEqual([]);
  });

  it("reducer_calls_ring_answer_key_and_end", () => {
    let r = run(live(), { type: "call_start", to: 9 }, { type: "server", at: 100, msg: { type: "call_update", call: 3, state: { type: "ringing" } } });
    expect(r.sent).toEqual([{ type: "call_start", to: 9 }]);
    expect(r.s.calls).toEqual([{ call: 3, peer: 9, dir: "out", state: "ringing", since: 100, key: null }]);
    r = run(r.s, { type: "server", at: 200, msg: { type: "call_update", call: 3, state: { type: "active" } } }, { type: "call_press", call: 3, at: 300 }, { type: "call_release", call: 3, at: 1000 });
    expect(r.sent).toEqual([
      { type: "call_key", call: 3, down: true },
      { type: "call_key", call: 3, down: false },
    ]);
    expect(txEnabled(r.s)).toBe(false);
    r = run(r.s, { type: "server", at: 0, msg: { type: "call_update", call: 3, state: { type: "ended", reason: "hung up" } } });
    expect(r.s.calls).toEqual([]);
    // Incoming: ringing until answered; decline ends it.
    r = run(live(), { type: "server", at: 5, msg: { type: "call_incoming", call: 8, from: 11 } }, { type: "call_end", call: 8 });
    expect(r.sent).toEqual([{ type: "call_end", call: 8 }]);
    expect(r.s.calls).toEqual([]);
  });
});

describe("comms fixes", () => {
  it("reducer_release_all_drops_every_talk_and_call_key", () => {
    let s = run(live(), { type: "latch", channel: 1 }, { type: "latch", channel: 2 }, { type: "press", channel: 12, at: 0 }).s;
    s = run(s, { type: "server", at: 0, msg: { type: "call_incoming", call: 4, from: 9 } }, { type: "call_answer", call: 4 }).s;
    s = run(s, { type: "server", at: 0, msg: { type: "call_update", call: 4, state: { type: "active" } } }, { type: "call_press", call: 4, at: 0 }, { type: "call_release", call: 4, at: 10 }).s;
    expect(s.calls[0]!.key).toEqual({ mode: "latched" });
    expect(txEnabled(s)).toBe(true);
    const r = run(s, { type: "release_all" });
    expect(r.s.talk).toEqual({});
    expect(r.s.calls[0]!.key).toBeNull();
    expect(r.s.calls[0]!.state).toBe("active");
    expect(txEnabled(r.s)).toBe(false);
    expect(r.sent).toEqual([
      { type: "key", channel: 1, action: "unlatch" },
      { type: "key", channel: 2, action: "unlatch" },
      { type: "key", channel: 12, action: "up" },
      { type: "call_key", call: 4, down: false },
    ]);
    // Nothing on: a no-op that sends nothing.
    expect(run(r.s, { type: "release_all" }).sent).toEqual([]);
  });

  it("active_call_is_the_first_active_call", () => {
    let s = live();
    expect(activeCall(s)).toBeNull();
    s = run(s, { type: "server", at: 0, msg: { type: "call_incoming", call: 4, from: 9 } }).s;
    expect(activeCall(s)).toBeNull();
    s = run(s, { type: "call_answer", call: 4 }, { type: "server", at: 0, msg: { type: "call_update", call: 4, state: { type: "active" } } }).s;
    expect(activeCall(s)).toBe(4);
  });

  it("ringing_from_incoming_calls_until_answered_or_timeout", () => {
    let s = run(live(), { type: "server", at: 1000, msg: { type: "roster", sessions: [{ session: 9, member: "mb_x", name: "Kim Hale" }] } }).s;
    expect(ringingFrom(s, 1000)).toBeNull();
    s = run(s, { type: "server", at: 1000, msg: { type: "call_incoming", call: 4, from: 9 } }).s;
    expect(ringingFrom(s, 1000)).toBe("Kim Hale");
    expect(ringingFrom(s, 1000 + RING_TIMEOUT_MS - 1)).toBe("Kim Hale");
    expect(ringingFrom(s, 1000 + RING_TIMEOUT_MS)).toBeNull();
    // Answering stops it at once (before the node confirms), and so does declining.
    expect(ringingFrom(run(s, { type: "call_answer", call: 4 }).s, 1500)).toBeNull();
    expect(ringingFrom(run(s, { type: "call_end", call: 4 }).s, 1500)).toBeNull();
    // Our own outgoing call never rings here.
    const out = run(live(), { type: "call_start", to: 9 }, { type: "server", at: 0, msg: { type: "call_update", call: 3, state: { type: "ringing" } } }).s;
    expect(ringingFrom(out, 0)).toBeNull();
  });
});
