import { describe, expect, it } from "vitest";
import type { RingContext, RingDeps, RingOutput } from "./ring";
import { Signaller } from "./signal";

function fakes(running: boolean) {
  const log: string[] = [];
  const node = () => ({
    connect: (n: { merger?: boolean } | undefined, _o?: number, input?: number) => {
      if (n?.merger) log.push(`merge:${input}`);
      return n;
    },
    frequency: { value: 0 },
    gain: { setValueAtTime: () => {}, linearRampToValueAtTime: () => {} },
    start: () => log.push("beep"),
    stop: () => {},
  });
  const ctx = {
    state: (running ? "running" : "suspended") as AudioContextState,
    currentTime: 0,
    resume: async () => {},
    createOscillator: node,
    createGain: node,
    createMediaStreamDestination: () => ({ stream: {} }),
    createChannelMerger: () => ({ merger: true, connect: (n: unknown) => n }),
    close: async () => {},
  };
  const out: RingOutput = {
    srcObject: null,
    play: async () => void log.push("play"),
    pause: () => log.push("pause"),
    setSinkId: async (id: string) => void log.push(`sink:${id}`),
  };
  const deps: RingDeps = { context: () => ctx as unknown as RingContext, output: () => out };
  return { deps, log };
}

describe("Signaller", () => {
  it("signal_tone_is_three_beeps_on_the_panel_output", async () => {
    const f = fakes(true);
    const s = new Signaller(f.deps);
    expect(await s.play("headset-1")).toBe(true);
    expect(f.log.filter((l) => l === "beep")).toHaveLength(3);
    // The device is set before anything plays.
    expect(f.log.indexOf("sink:headset-1")).toBeLessThan(f.log.indexOf("play"));
    // Same device again: not set twice.
    await s.play("headset-1");
    expect(f.log.filter((l) => l === "sink:headset-1")).toHaveLength(1);
  });

  it("signal_tone_with_suspended_audio_reports_not_audible", async () => {
    const f = fakes(false);
    expect(await new Signaller(f.deps).play("")).toBe(false);
    expect(f.log).not.toContain("beep");
  });

  it("signal_tone_follows_the_comms_ear", async () => {
    const f = fakes(true);
    expect(await new Signaller(f.deps).play("", "left")).toBe(true);
    expect(f.log.filter((l) => l.startsWith("merge:"))).toEqual(["merge:0", "merge:0", "merge:0"]);
    const both = fakes(true);
    await new Signaller(both.deps).play("");
    expect(both.log.some((l) => l.startsWith("merge:"))).toBe(false);
  });
});
