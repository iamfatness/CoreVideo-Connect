import { describe, expect, it } from "vitest";
import { installAudioUnlock, Ringer, ringLabel, type RingContext, type RingDeps, type RingOutput } from "./ring";

function fakes(opts: { unlocks: boolean; playRefused?: boolean }) {
  const log: string[] = [];
  const node = () => ({
    connect: (n: { merger?: boolean } | undefined, _o?: number, input?: number) => {
      if (n?.merger) log.push(`merge:${input}`);
      return n;
    },
    frequency: { value: 0 },
    gain: { setValueAtTime: () => {}, linearRampToValueAtTime: () => {} },
    start: () => log.push("tone"),
    stop: () => {},
  });
  const ctx = {
    state: "suspended" as AudioContextState,
    currentTime: 0,
    resume: async () => {
      log.push("resume");
      if (opts.unlocks) ctx.state = "running";
    },
    createOscillator: node,
    createGain: node,
    createMediaStreamDestination: () => ({ stream: {} }),
    createChannelMerger: () => ({ merger: true, connect: (n: unknown) => n }),
    close: async () => {},
  };
  const out: RingOutput = {
    srcObject: null,
    play: async () => {
      log.push("play");
      if (opts.playRefused) throw new DOMException("no gesture", "NotAllowedError");
    },
    pause: () => log.push("pause"),
    setSinkId: async (id: string) => {
      log.push(`sink:${id}`);
    },
  };
  const deps: RingDeps = { context: () => ctx as unknown as RingContext, output: () => out };
  return { deps, ctx, log };
}

describe("Ringer", () => {
  it("ring_with_suspended_context_reports_not_audible_for_the_visual_fallback", async () => {
    const f = fakes({ unlocks: false });
    const r = new Ringer(f.deps);
    expect(await r.start("")).toBe(false);
    expect(r.ringing).toBe(true);
    // No tone is scheduled into a suspended context.
    expect(f.log).not.toContain("tone");
    r.stop();
  });

  it("ring_refused_playback_reports_not_audible", async () => {
    const f = fakes({ unlocks: true, playRefused: true });
    const r = new Ringer(f.deps);
    expect(await r.start("")).toBe(false);
    r.stop();
  });

  it("ring_sets_the_sink_before_play_and_moves_it_mid_ring", async () => {
    const f = fakes({ unlocks: true });
    f.ctx.state = "running";
    const r = new Ringer(f.deps);
    expect(await r.start("headset-1")).toBe(true);
    expect(f.log.indexOf("sink:headset-1")).toBeGreaterThanOrEqual(0);
    expect(f.log.indexOf("sink:headset-1")).toBeLessThan(f.log.indexOf("play"));
    expect(f.log).toContain("tone");
    await r.setSink("speakers-2");
    expect(f.log.at(-1)).toBe("sink:speakers-2");
    expect(r.sinkId).toBe("speakers-2");
    r.stop();
    expect(f.log.at(-1)).toBe("pause");
  });

  it("ring_follows_the_comms_ear", async () => {
    const f = fakes({ unlocks: true });
    f.ctx.state = "running";
    const r = new Ringer(f.deps);
    r.ear = "right";
    await r.start("");
    // Two tones per burst, each into the right ear (merger input 1) only.
    expect(f.log.filter((l) => l.startsWith("merge:"))).toEqual(["merge:1", "merge:1"]);
    r.stop();
    const both = fakes({ unlocks: true });
    both.ctx.state = "running";
    const r2 = new Ringer(both.deps);
    await r2.start("");
    expect(both.log.some((l) => l.startsWith("merge:"))).toBe(false);
    r2.stop();
  });

  it("first_gesture_unlocks_the_context", async () => {
    const f = fakes({ unlocks: true });
    const handlers = new Map<string, () => void>();
    const doc = {
      addEventListener: (t: string, h: () => void) => void handlers.set(t, h),
      removeEventListener: (t: string) => void handlers.delete(t),
    } as unknown as Document;
    installAudioUnlock(doc, f.deps);
    expect([...handlers.keys()].sort()).toEqual(["keydown", "pointerdown"]);
    handlers.get("pointerdown")!();
    expect(f.log).toContain("resume");
    expect(f.ctx.state).toBe("running");
    expect(handlers.size).toBe(0);
  });
});

describe("ringLabel", () => {
  it("ring_title_falls_back_to_call_without_a_name", () => {
    expect(ringLabel("Kim Hale")).toBe("Call · Kim Hale");
    expect(ringLabel("")).toBe("Call");
    expect(ringLabel("  ")).toBe("Call");
  });
});
