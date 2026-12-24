import { describe, expect, it } from "vitest";
import type { ChannelView } from "../protocol/ChannelView";
import type { ClientMsg } from "../protocol/ClientMsg";
import type { ServerMsg } from "../protocol/ServerMsg";
import type { ShowView } from "../protocol/ShowView";
import type { FeedView } from "../protocol/FeedView";
import type { IfbView } from "../protocol/IfbView";
import {
  activeCall,
  callSignalFlashing,
  callSignalFrom,
  canTalk,
  ifbToMe,
  SIGNAL_FLASH_MS,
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

const welcome = (channels: ChannelView[], extra: Partial<ShowView> = {}): Extract<ServerMsg, { type: "welcome" }> => ({
  type: "welcome",
  session: 7,
  member: "mb_aaaaaaaaaaaaaaaa",
  sdp_answer: "v=0\r\n",
  show: view(channels, extra),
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

const feed = (id: number, listen: boolean, publish = false, level_db = 0, pan = 0): FeedView => ({ id, name: `Feed ${id}`, color: "#5bbd6a", listen, level_db, pan, publish });
const ifb = (id: number, talent: string): IfbView => ({ id, name: `IFB ${id}`, talent });
const PRO: Partial<ShowView> = {
  feeds: [feed(1, true, false, -6, 0), feed(2, true, true), feed(3, false, true)],
  ifbs: [ifb(1, "Eva Lind"), ifb(2, "Joe Park")],
  controller: true,
  all_talk: true,
  tally: true,
  role: "Producer",
};
const pro = (mic: "ok" | "none" = "ok") => initialPanel(welcome(SHOW, PRO), mic);
const srv = (msg: ServerMsg, at = 0): PanelEvent => ({ type: "server", msg, at });

describe("phase 1 keys, feeds and tally", () => {
  it("reducer_tx_enabled_with_all_talk_or_ifb_key", () => {
    let r = run(pro(), { type: "all_press", at: 0 });
    expect(txEnabled(r.s)).toBe(true);
    expect(r.sent).toEqual([{ type: "all_talk", action: "down" }]);
    // All-talk is guarded: a tap never latches it.
    r = run(r.s, { type: "all_release", at: 10 });
    expect(r.s.allTalk).toBeNull();
    expect(txEnabled(r.s)).toBe(false);
    expect(r.sent).toEqual([{ type: "all_talk", action: "up" }]);
    // Shift+A latches it on purpose.
    r = run(r.s, { type: "all_latch" });
    expect(txEnabled(r.s)).toBe(true);
    expect(r.sent).toEqual([{ type: "all_talk", action: "latch" }]);
    r = run(r.s, { type: "all_latch" });
    expect(txEnabled(r.s)).toBe(false);
    expect(r.sent).toEqual([{ type: "all_talk", action: "unlatch" }]);
    // An IFB key: held, released.
    r = run(r.s, { type: "ifb_press", ifb: 2, at: 0 });
    expect(txEnabled(r.s)).toBe(true);
    expect(r.sent).toEqual([{ type: "ifb_key", ifb: 2, action: "down" }]);
    r = run(r.s, { type: "ifb_release", ifb: 2, at: 1000 });
    expect(txEnabled(r.s)).toBe(false);
    expect(r.sent).toEqual([{ type: "ifb_key", ifb: 2, action: "up" }]);
    // Hold-only (ruling R40): a tap never latches an IFB; Shift latches on purpose.
    r = run(r.s, { type: "ifb_press", ifb: 2, at: 2000 }, { type: "ifb_release", ifb: 2, at: 2010 });
    expect(r.s.ifbKeys).toEqual({});
    expect(txEnabled(r.s)).toBe(false);
    expect(r.sent).toEqual([
      { type: "ifb_key", ifb: 2, action: "down" },
      { type: "ifb_key", ifb: 2, action: "up" },
    ]);
    r = run(r.s, { type: "ifb_latch", ifb: 2 }, { type: "ifb_release", ifb: 2, at: 3000 });
    expect(r.s.ifbKeys[2]).toEqual({ mode: "latched" });
    expect(run(r.s, { type: "ifb_latch", ifb: 2 }).s.ifbKeys).toEqual({});
    // Without the grants (or an IFB not in the view) nothing keys.
    const plain = run(live(), { type: "all_press", at: 0 }, { type: "ifb_press", ifb: 1, at: 0 });
    expect(txEnabled(plain.s)).toBe(false);
    expect(plain.sent).toEqual([]);
    expect(run(pro(), { type: "ifb_press", ifb: 9, at: 0 }).sent).toEqual([]);
    // Listen-only: no mic, no keys.
    expect(run(pro("none"), { type: "all_press", at: 0 }, { type: "ifb_press", ifb: 1, at: 0 }).sent).toEqual([]);
    // Esc drops them too.
    r = run(pro(), { type: "all_latch" }, { type: "ifb_latch", ifb: 1 }, { type: "release_all" });
    expect(txEnabled(r.s)).toBe(false);
    expect(r.sent.slice(2)).toEqual([
      { type: "ifb_key", ifb: 1, action: "unlatch" },
      { type: "all_talk", action: "unlatch" },
    ]);
  });

  it("reducer_mic_killed_releases_all_and_alerts", () => {
    let s = run(pro(), { type: "latch", channel: 1 }, { type: "ifb_press", ifb: 1, at: 0 }, { type: "all_latch" }).s;
    s = run(s, srv({ type: "roster", sessions: [{ session: 9, member: "mb_x", name: "Kim Hale" }] })).s;
    expect(txEnabled(s)).toBe(true);
    let r = run(s, srv({ type: "mic_killed", session: 7, by: 9 }, 500));
    expect(r.s.talk).toEqual({});
    expect(r.s.ifbKeys).toEqual({});
    expect(r.s.allTalk).toBeNull();
    expect(txEnabled(r.s)).toBe(false);
    expect(r.s.killedBy).toBe(9);
    // A kill of another session changes nothing of ours.
    const other = run(s, srv({ type: "mic_killed", session: 11, by: 9 }));
    expect(other.s.killedBy).toBeNull();
    expect(txEnabled(other.s)).toBe(true);
    // The next press clears the alert; the node's repeated MicKilled (a press inside its guard) clears
    // the key again and shows the alert again.
    r = run(r.s, { type: "latch", channel: 2 });
    expect(r.s.killedBy).toBeNull();
    expect(txEnabled(r.s)).toBe(true);
    r = run(r.s, srv({ type: "mic_killed", session: 7, by: 9 }));
    expect(r.s.talk).toEqual({});
    expect(r.s.killedBy).toBe(9);
    expect(txEnabled(r.s)).toBe(false);
    // Dismissed by hand.
    expect(run(r.s, { type: "kill_dismiss" }).s.killedBy).toBeNull();
    // Controller: Mic off on another session sends mic_kill; never on itself, never without the grant.
    expect(run(pro(), { type: "mic_kill", session: 9 }).sent).toEqual([{ type: "mic_kill", session: 9 }]);
    expect(run(pro(), { type: "mic_kill", session: 7 }).sent).toEqual([]);
    expect(run(live(), { type: "mic_kill", session: 9 }).sent).toEqual([]);
  });

  it("reducer_reply_press_binds_target_at_press", () => {
    let s = run(pro(), srv({ type: "reply_target", target: { type: "channel", channel: 2, from: 9 } })).s;
    expect(s.reply).toEqual({ type: "channel", channel: 2, from: 9 });
    let r = run(s, { type: "reply_press", at: 0 });
    expect(r.sent).toEqual([{ type: "key", channel: 2, action: "down" }]);
    expect(txEnabled(r.s)).toBe(true);
    r = run(r.s, { type: "reply_release", at: 1000 });
    expect(r.sent).toEqual([{ type: "key", channel: 2, action: "up" }]);
    // No target: nothing.
    expect(run(pro(), { type: "reply_press", at: 0 }).sent).toEqual([]);
    // A target on a channel this member may not talk on: nothing.
    s = run(pro(), srv({ type: "reply_target", target: { type: "channel", channel: 3, from: 9 } })).s;
    expect(run(s, { type: "reply_press", at: 0 }).sent).toEqual([]);
    // A target naming a session that has left still replies on its channel.
    s = run(pro(), srv({ type: "reply_target", target: { type: "channel", channel: 1, from: 404 } })).s;
    expect(run(s, { type: "reply_press", at: 0 }).sent).toEqual([{ type: "key", channel: 1, action: "down" }]);
    // A call target keys the call.
    s = run(pro(), srv({ type: "call_incoming", call: 4, from: 9 }), { type: "call_answer", call: 4 }, srv({ type: "call_update", call: 4, state: { type: "active" } })).s;
    s = run(s, srv({ type: "reply_target", target: { type: "call", call: 4, from: 9 } })).s;
    r = run(s, { type: "reply_press", at: 0 }, { type: "reply_release", at: 1000 });
    expect(r.sent).toEqual([
      { type: "call_key", call: 4, down: true },
      { type: "call_key", call: 4, down: false },
    ]);
    // Replying on a key already latched leaves it latched.
    s = run(pro(), { type: "latch", channel: 1 }, srv({ type: "reply_target", target: { type: "channel", channel: 1, from: 9 } })).s;
    r = run(s, { type: "reply_press", at: 0 }, { type: "reply_release", at: 1000 });
    expect(r.sent).toEqual([]);
    expect(r.s.talk[1]).toEqual({ mode: "latched" });
  });

  it("reducer_reply_release_releases_bound_target_after_target_change", () => {
    let s = run(pro(), srv({ type: "reply_target", target: { type: "channel", channel: 1, from: 9 } })).s;
    s = run(s, { type: "reply_press", at: 0 }).s;
    const r = run(s, srv({ type: "reply_target", target: { type: "channel", channel: 2, from: 11 } }), { type: "reply_release", at: 1000 });
    expect(r.sent).toEqual([{ type: "key", channel: 1, action: "up" }]);
    expect(r.s.talk).toEqual({});
    expect(r.s.replyHeld).toBeNull();
    expect(txEnabled(r.s)).toBe(false);
    // The target is cleared by the node mid-press: the bound key still goes up.
    s = run(pro(), srv({ type: "reply_target", target: { type: "channel", channel: 2, from: 9 } }), { type: "reply_press", at: 0 }).s;
    expect(run(s, srv({ type: "reply_target", target: null }), { type: "reply_release", at: 900 }).sent).toEqual([{ type: "key", channel: 2, action: "up" }]);
  });

  it("reducer_call_signal_holds_until_acknowledged", () => {
    const s = run(pro(), srv({ type: "call_signal", channel: 2, from: 9 }, 1000)).s;
    expect(callSignalFrom(s, 2)).toBe(9);
    expect(callSignalFrom(s, 1)).toBeNull();
    // Flashes 3 s, then holds a steady indication until acknowledged (ruling R41).
    expect(callSignalFlashing(s, 2, 1000 + SIGNAL_FLASH_MS - 1)).toBe(true);
    expect(callSignalFlashing(s, 2, 1000 + SIGNAL_FLASH_MS)).toBe(false);
    expect(callSignalFrom(s, 2)).toBe(9);
    // A second signal restarts the flash and names the new caller.
    const again = run(s, srv({ type: "call_signal", channel: 2, from: 11 }, 60_000)).s;
    expect(callSignalFrom(again, 2)).toBe(11);
    expect(callSignalFlashing(again, 2, 61_000)).toBe(true);
    // Acknowledged by a click on the strip, or by talking on it (key, latch or reply).
    expect(callSignalFrom(run(s, { type: "signal_ack", channel: 2 }).s, 2)).toBeNull();
    expect(callSignalFrom(run(s, { type: "press", channel: 2, at: 5000 }).s, 2)).toBeNull();
    expect(callSignalFrom(run(s, { type: "latch", channel: 2 }).s, 2)).toBeNull();
    const rep = run(s, srv({ type: "reply_target", target: { type: "channel", channel: 2, from: 9 } }), { type: "reply_press", at: 0 });
    expect(callSignalFrom(rep.s, 2)).toBeNull();
    // Talking on another strip leaves it.
    expect(callSignalFrom(run(s, { type: "press", channel: 1, at: 5000 }).s, 2)).toBe(9);
    // A lost link clears it.
    expect(callSignalFrom(run(s, { type: "connection_lost" }).s, 2)).toBeNull();
    // Sending: once per 3 s, only on a channel this member may talk on.
    let r = run(pro(), { type: "call_signal", channel: 1, at: 0 });
    expect(r.sent).toEqual([{ type: "call_signal", channel: 1 }]);
    r = run(r.s, { type: "call_signal", channel: 2, at: 2999 });
    expect(r.sent).toEqual([]);
    r = run(r.s, { type: "call_signal", channel: 2, at: 3000 });
    expect(r.sent).toEqual([{ type: "call_signal", channel: 2 }]);
    expect(run(pro(), { type: "call_signal", channel: 3, at: 0 }).sent).toEqual([]);
    // The node's RateLimited refusal marks that strip's signal as not sent.
    r = run(r.s, srv({ type: "error", code: "rate_limited", message: "call signal" }));
    expect(r.s.signalRefused).toBe(2);
    expect(r.s.link).toBe("up");
    expect(run(r.s, { type: "call_signal", channel: 1, at: 7000 }).s.signalRefused).toBeNull();
  });

  it("reducer_tally_no_signal_never_keeps_colour", () => {
    let s = pro();
    expect(s.tally).toBe("no_signal");
    s = run(s, srv({ type: "tally", state: "program" })).s;
    expect(s.tally).toBe("program");
    s = run(s, srv({ type: "tally", state: "no_signal" })).s;
    expect(s.tally).toBe("no_signal");
    s = run(s, srv({ type: "tally", state: "preview" })).s;
    expect(s.tally).toBe("preview");
    // A lost link never keeps the colour.
    expect(run(s, { type: "connection_lost" }).s.tally).toBe("no_signal");
    // Unbound: nothing, ever.
    expect(live().tally).toBeNull();
    expect(run(s, srv({ type: "tally", state: null })).s.tally).toBeNull();
    // Unbound by config while on air: the colour goes.
    expect(run(s, srv({ type: "config", show: view(SHOW, { ...PRO, tally: false }) })).s.tally).toBeNull();
  });

  it("reducer_feed_state_marks_feed_not_live", () => {
    let s = run(pro(), srv({ type: "feed_state", live: [1, 2] })).s;
    expect(s.feedLive).toEqual([1, 2]);
    s = run(s, srv({ type: "feed_state", live: [2] })).s;
    expect(s.feedLive).toEqual([2]);
    expect(run(s, { type: "connection_lost" }).s.feedLive).toEqual([]);
    // Publishing: on and off are sent; a busy refusal drops the intent and marks the feed.
    let r = run(pro(), { type: "feed_publish", feed: 2, on: true });
    expect(r.sent).toEqual([{ type: "feed_publish", feed: 2, on: true }]);
    expect(r.s.publishing).toBe(2);
    r = run(r.s, srv({ type: "error", code: "busy", message: "feed busy" }));
    expect(r.s.publishing).toBeNull();
    expect(r.s.feedBusy).toBe(2);
    expect(r.sent).toEqual([]);
    r = run(pro(), { type: "feed_publish", feed: 2, on: true }, { type: "feed_publish", feed: 3, on: true });
    expect(r.sent).toEqual([
      { type: "feed_publish", feed: 2, on: true },
      { type: "feed_publish", feed: 2, on: false },
      { type: "feed_publish", feed: 3, on: true },
    ]);
    // A feed this member may not publish: nothing.
    expect(run(pro(), { type: "feed_publish", feed: 1, on: true }).sent).toEqual([]);
    // Talent: an IFB keyed to me (not one I may key) ducks my feeds.
    s = run(pro(), srv({ type: "roster", sessions: [{ session: 9, member: "mb_x", name: "Kim Hale" }] })).s;
    s = run(s, srv({ type: "talking", channels: [], ifbs: [[5, [9]], [1, [11]]] })).s;
    expect(ifbToMe(s)).toEqual([9]);
  });

  it("reducer_bad_version_shows_reload", () => {
    const s = run(pro(), srv({ type: "error", code: "bad_version", message: "protocol 3" })).s;
    expect(s.reload).toBe(true);
    expect(run(pro(), srv({ type: "error", code: "not_permitted", message: "" })).s.reload).toBe(false);
  });

  it("outbound_feed_listen_pan_and_level_clamped", () => {
    // Listening follows the assign at join; toggling sends no level or pan until one was set.
    let r = run(pro(), { type: "feed_listen", feed: 1, on: false });
    expect(r.sent).toEqual([{ type: "feed_listen", feed: 1, on: false }]);
    r = run(r.s, { type: "feed_level", feed: 1, level_db: 40 }, { type: "feed_pan", feed: 1, pan: -7 }, { type: "feed_level", feed: 1, level_db: Number.NaN });
    expect(r.sent).toEqual([
      { type: "feed_listen", feed: 1, on: false, level_db: 6, pan: 0 },
      { type: "feed_listen", feed: 1, on: false, level_db: 6, pan: -1 },
    ]);
    for (const m of r.sent) if (m.type === "feed_listen") expect(Number.isFinite(m.level_db!) && Number.isFinite(m.pan!)).toBe(true);
    r = run(r.s, { type: "feed_pan", feed: 1, pan: 0.25 }, { type: "feed_level", feed: 1, level_db: -500 });
    expect(r.sent).toEqual([
      { type: "feed_listen", feed: 1, on: false, level_db: 6, pan: 0.25 },
      { type: "feed_listen", feed: 1, on: false, level_db: -60, pan: 0.25 },
    ]);
    // A feed without a listen grant sends nothing.
    expect(run(pro(), { type: "feed_listen", feed: 3, on: true }, { type: "feed_level", feed: 3, level_db: 0 }).sent).toEqual([]);
    // The assign's values are the starting point.
    expect(pro().feedListen[1]).toEqual({ on: true, level_db: -6, pan: 0, set: false });
  });
});
