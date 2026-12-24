import { describe, expect, it, vi } from "vitest";
import { EAR_KEY, EAR_RAMP_S, EarRouter, earGains, readEar, saveEar, toEar, type EarContext, type EarDeps, type EarElement } from "./ear";

type Ramp = { to: number; at: number };
function fakes(opts: { running?: boolean; ctxSink?: boolean } = {}) {
  const log: string[] = [];
  const gains: { id: string; ramps: Ramp[]; channelCount: number; channelCountMode: string; channelInterpretation: string }[] = [];
  const listeners: (() => void)[] = [];
  let name = 0;
  const node = (kind: string) => {
    const id = `${kind}${name++}`;
    return {
      id,
      connect: (n: { id?: string }, _o?: number, input?: number) => {
        log.push(`${id}->${n?.id ?? "?"}${input === undefined ? "" : `:${input}`}`);
        return n;
      },
      disconnect: () => log.push(`${id} off`),
    };
  };
  const ctx = {
    state: (opts.running ?? true ? "running" : "suspended") as AudioContextState,
    currentTime: 5,
    destination: { id: "speakers" },
    resume: async () => {
      log.push("resume");
    },
    close: async () => {
      log.push("close");
    },
    addEventListener: (_: string, f: () => void) => listeners.push(f),
    createMediaStreamSource: () => node("src"),
    createChannelMerger: () => node("merge"),
    createMediaStreamDestination: () => ({ ...node("msd"), stream: { id: "msd-stream" } }),
    createGain: () => {
      const ramps: Ramp[] = [];
      const n = Object.assign(node("g"), {
        ramps,
        channelCount: 2,
        channelCountMode: "max",
        channelInterpretation: "discrete",
        gain: {
          value: 0,
          cancelScheduledValues: () => {},
          setValueAtTime: () => {},
          linearRampToValueAtTime: (to: number, at: number) => ramps.push({ to, at }),
        },
      });
      gains.push(n);
      return n;
    },
    ...((opts.ctxSink ?? true)
      ? {
          setSinkId: async (id: string) => {
            log.push(`ctx-sink:${id}`);
          },
        }
      : {}),
  };
  const out = {
    srcObject: null as MediaProvider | null,
    play: async () => {
      log.push("out-play");
    },
    pause: () => log.push("out-pause"),
    setSinkId: async (id: string) => {
      log.push(`out-sink:${id}`);
    },
  };
  const deps: EarDeps = { context: () => ctx as unknown as EarContext, output: () => out };
  const element: EarElement = { muted: false };
  const stream = { id: "remote", getAudioTracks: () => [{}], addEventListener: () => {}, removeEventListener: () => {} } as unknown as MediaStream;
  const wake = () => {
    for (const f of listeners) f();
  };
  return { deps, ctx, out, log, gains, element, stream, wake };
}

/** The last scheduled target of the left and right ear gains (gains[0] is the mono fold). */
const last = (g: { ramps: Ramp[] } | undefined) => g?.ramps.at(-1)?.to ?? 0;

describe("earGains", () => {
  it("both_plays_the_untouched_stereo_mix_and_keeps_the_fold_silent", () => {
    expect(earGains("both")).toEqual({ element: true, left: 0, right: 0 });
  });
  it("left_folds_to_mono_in_the_left_ear_only", () => {
    expect(earGains("left")).toEqual({ element: false, left: 1, right: 0 });
  });
  it("right_folds_to_mono_in_the_right_ear_only", () => {
    expect(earGains("right")).toEqual({ element: false, left: 0, right: 1 });
  });
});

describe("persisted ear", () => {
  const mem = () => {
    const m = new Map<string, string>();
    return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v), m };
  };
  it("defaults_to_both", () => {
    expect(readEar(mem())).toBe("both");
  });
  it("round_trips_each_choice", () => {
    const s = mem();
    for (const e of ["left", "right", "both"] as const) {
      saveEar(e, s);
      expect(s.m.get(EAR_KEY)).toBe(e);
      expect(readEar(s)).toBe(e);
    }
  });
  it("ignores_a_stored_value_it_does_not_know", () => {
    const s = mem();
    s.setItem(EAR_KEY, "centre");
    expect(readEar(s)).toBe("both");
  });
  it("never_throws_when_storage_is_blocked", () => {
    const blocked = {
      getItem: () => {
        throw new DOMException("denied", "SecurityError");
      },
      setItem: () => {
        throw new DOMException("denied", "SecurityError");
      },
    };
    expect(readEar(blocked)).toBe("both");
    expect(() => saveEar("left", blocked)).not.toThrow();
    expect(readEar(null)).toBe("both");
  });
});

describe("EarRouter", () => {
  it("both_builds_no_graph_and_leaves_the_element_playing", () => {
    const f = fakes();
    const r = new EarRouter(f.deps);
    r.attach(f.stream, f.element);
    r.setEar("both");
    expect(f.element.muted).toBe(false);
    expect(f.gains).toHaveLength(0);
    expect(r.gains).toEqual({ element: true, left: 0, right: 0 });
  });

  it("left_mutes_the_element_and_ramps_the_fold_into_the_left_ear", () => {
    const f = fakes();
    const r = new EarRouter(f.deps);
    r.attach(f.stream, f.element);
    r.setEar("left");
    expect(f.element.muted).toBe(true);
    const [fold, l, rr] = f.gains;
    // The fold is a one-channel speakers downmix: (L + R) / 2, a mono mix stays at unity.
    expect(fold).toMatchObject({ channelCount: 1, channelCountMode: "explicit", channelInterpretation: "speakers" });
    expect(last(l)).toBe(1);
    expect(last(rr)).toBe(0);
    // ~10 ms ramps from now: no click on a switch.
    expect(l!.ramps.at(-1)!.at).toBeCloseTo(5 + EAR_RAMP_S);
    // Left gain into merger input 0, right into input 1, merger to the speakers (context sink).
    expect(f.log).toContain(`${l!.id}->merge${f.log.join(" ").match(/merge(\d+)/)![1]}:0`);
    expect(f.log).toContain(`${rr!.id}->merge${f.log.join(" ").match(/merge(\d+)/)![1]}:1`);
    expect(f.log.some((x) => x.endsWith("->speakers"))).toBe(true);
    expect(r.gains).toEqual({ element: false, left: 1, right: 0 });
  });

  it("switching_left_to_right_to_both_ramps_without_rebuilding", () => {
    const f = fakes();
    const r = new EarRouter(f.deps);
    r.attach(f.stream, f.element);
    r.setEar("left");
    r.setEar("right");
    const [, l, rr] = f.gains;
    expect([last(l), last(rr)]).toEqual([0, 1]);
    r.setEar("both");
    expect([last(l), last(rr)]).toEqual([0, 0]);
    expect(f.element.muted).toBe(false);
    expect(f.gains).toHaveLength(3);
  });

  it("a_suspended_context_keeps_the_stereo_element_until_it_runs", () => {
    const f = fakes({ running: false });
    const r = new EarRouter(f.deps);
    r.attach(f.stream, f.element);
    r.setEar("right");
    // Never silence: until the browser lets audio run, the plain mix plays in both ears.
    expect(f.element.muted).toBe(false);
    expect(r.gains.element).toBe(true);
    f.ctx.state = "running";
    f.wake();
    expect(f.element.muted).toBe(true);
    expect(r.gains).toEqual({ element: false, left: 0, right: 1 });
  });

  it("routes_to_the_chosen_output_on_the_context_when_it_can", async () => {
    const f = fakes({ ctxSink: true });
    const r = new EarRouter(f.deps);
    r.attach(f.stream, f.element);
    r.setEar("left");
    await r.setSink("hp-1");
    expect(f.log).toContain("ctx-sink:hp-1");
    expect(f.log).not.toContain("out-sink:hp-1");
  });

  it("leaves_the_default_output_alone", async () => {
    const f = fakes({ ctxSink: true });
    const r = new EarRouter(f.deps);
    r.attach(f.stream, f.element);
    r.setEar("left");
    await r.setSink("");
    expect(f.log.some((x) => x.startsWith("ctx-sink:"))).toBe(false);
  });

  it("falls_back_to_an_audio_element_for_the_output_when_the_context_cannot_pick_one", async () => {
    const f = fakes({ ctxSink: false });
    const r = new EarRouter(f.deps);
    await r.setSink("hp-2");
    r.attach(f.stream, f.element);
    r.setEar("left");
    await Promise.resolve();
    expect(f.out.srcObject).toEqual({ id: "msd-stream" });
    expect(f.log).toContain("out-sink:hp-2");
    expect(f.log.some((x) => x.endsWith("->speakers"))).toBe(false);
  });

  it("waits_for_a_remote_track_added_later_by_script", () => {
    vi.useFakeTimers();
    try {
      const f = fakes();
      const tracks: object[] = [];
      const late = { id: "late", getAudioTracks: () => tracks } as unknown as MediaStream;
      const r = new EarRouter(f.deps);
      r.attach(late, f.element);
      r.setEar("left");
      // No source yet: the stereo element keeps playing.
      expect(r.gains.element).toBe(true);
      expect(f.element.muted).toBe(false);
      tracks.push({});
      vi.advanceTimersByTime(250);
      expect(r.debug).toEqual({ ctx: "running", source: true });
      expect(r.gains).toEqual({ element: false, left: 1, right: 0 });
      expect(f.element.muted).toBe(true);
      r.close();
    } finally {
      vi.useRealTimers();
    }
  });

  it("a_new_stream_replaces_the_source_and_close_releases_everything", () => {
    const f = fakes();
    const r = new EarRouter(f.deps);
    r.attach(f.stream, f.element);
    r.setEar("left");
    r.attach({ ...f.stream, id: "remote-2" } as unknown as MediaStream, f.element);
    expect(f.log.filter((x) => /^src\d+ off$/.test(x))).toHaveLength(1);
    r.close();
    expect(f.log).toContain("close");
    expect(f.element.muted).toBe(false);
  });
});

describe("toEar", () => {
  it("both_connects_straight_and_one_ear_goes_through_a_merger_input", () => {
    const f = fakes();
    const ctx = f.deps.context();
    const src = ctx.createGain();
    const dest = ctx.destination;
    toEar(ctx, src, dest, "both");
    toEar(ctx, src, dest, "left");
    toEar(ctx, src, dest, "right");
    const id = (src as unknown as { id: string }).id;
    expect(f.log).toContain(`${id}->speakers`);
    expect(f.log.some((x) => x.startsWith(`${id}->merge`) && x.endsWith(":0"))).toBe(true);
    expect(f.log.some((x) => x.startsWith(`${id}->merge`) && x.endsWith(":1"))).toBe(true);
  });
});
