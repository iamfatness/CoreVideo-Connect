// Incoming-call ring: a short two-tone burst every 2 s, made with WebAudio and played through an
// <audio> element so it goes to the same output device as the mix (setSinkId).
//
// Browsers keep an AudioContext suspended until the page has had a user gesture. After a reload or
// an automatic rejoin there may have been none, so the context is unlocked on the first pointerdown
// or keydown anywhere on the page (`installAudioUnlock`; the Join click counts). `start` reports
// whether the ring is audible; when it is not, the panel falls back to a visible pulse. The ring
// follows the Comms ear (`ear`): in one ear only when the panel's mix is.

const PERIOD_S = 2;
import { toEar, type Ear } from "../net/ear";

const TONES: ReadonlyArray<readonly [hz: number, at: number]> = [
  [1046.5, 0],
  [1318.5, 0.18],
];
const TONE_S = 0.14;
const LEVEL = 0.18;

/** The parts of an AudioContext the ringer uses (fakes in tests). */
export type RingContext = Pick<AudioContext, "state" | "currentTime" | "resume" | "createOscillator" | "createGain" | "createMediaStreamDestination" | "createChannelMerger" | "close">;
/** The parts of an <audio> element the ringer uses. */
export type RingOutput = {
  srcObject: MediaProvider | null;
  play: () => Promise<void>;
  pause: () => void;
  setSinkId?: (id: string) => Promise<void>;
};

export type RingDeps = { context: () => RingContext; output: () => RingOutput };

/** The tab-title label while ringing: "Call · <name>", or just "Call" when the caller is unknown. */
export function ringLabel(caller: string): string {
  const name = caller.trim();
  return name ? `Call · ${name}` : "Call";
}

let shared: RingContext | null = null;
const browserDeps: RingDeps = {
  context: () => (shared ??= new AudioContext()),
  output: () => {
    const a = new Audio() as HTMLAudioElement & RingOutput;
    a.autoplay = true;
    return a;
  },
};

let unlockInstalled = false;
/** Creates and resumes the ring's AudioContext on the page's first gesture (once). */
export function installAudioUnlock(doc: Pick<Document, "addEventListener" | "removeEventListener"> = document, deps: RingDeps = browserDeps): void {
  if (unlockInstalled) return;
  unlockInstalled = true;
  const unlock = () => {
    void deps.context().resume().catch(() => {});
    doc.removeEventListener("pointerdown", unlock, true);
    doc.removeEventListener("keydown", unlock, true);
  };
  doc.addEventListener("pointerdown", unlock, true);
  doc.addEventListener("keydown", unlock, true);
}

export class Ringer {
  private ctx: RingContext | null = null;
  private dest: MediaStreamAudioDestinationNode | null = null;
  private out: RingOutput | null = null;
  private timer: ReturnType<typeof setInterval> | undefined;
  private on = false;
  private played = false;
  private sink = "";
  /** The Comms ear the tone plays in (read at each burst). */
  ear: Ear = "both";

  constructor(private readonly deps: RingDeps = browserDeps) {}

  get ringing(): boolean {
    return this.on;
  }

  /**
   * Starts ringing on output `sinkId` ("" = system default); resolves true when the tone is audible,
   * false when the browser still holds audio suspended (no gesture yet) or playback was refused.
   */
  async start(sinkId: string): Promise<boolean> {
    if (!this.on) {
      this.on = true;
      this.ctx ??= this.deps.context();
      this.dest ??= this.ctx.createMediaStreamDestination();
      this.out ??= this.deps.output();
      this.out.srcObject = this.dest.stream;
      // The device first, then play: the tone must never start on the wrong output.
      await this.setSink(sinkId);
    }
    const ctx = this.ctx!;
    try {
      await ctx.resume();
    } catch {
      /* still suspended */
    }
    this.played = true;
    try {
      await this.out!.play();
    } catch {
      this.played = false;
    }
    if (this.on && this.timer === undefined) {
      this.burst();
      // A suspended context skips bursts; once a gesture unlocks it the next burst is heard.
      this.timer = setInterval(() => this.burst(), PERIOD_S * 1000);
    }
    return this.audible;
  }

  /** Ringing and actually audible (context running, playback allowed). */
  get audible(): boolean {
    return this.on && this.played && this.ctx?.state === "running";
  }

  /** Moves the ring to another output (also mid-ring). */
  async setSink(sinkId: string): Promise<void> {
    this.sink = sinkId;
    const out = this.out;
    if (out?.setSinkId) {
      try {
        await out.setSinkId(sinkId);
      } catch {
        /* the default output stays */
      }
    }
  }

  get sinkId(): string {
    return this.sink;
  }

  stop(): void {
    if (!this.on) return;
    this.on = false;
    clearInterval(this.timer);
    this.timer = undefined;
    this.out?.pause();
  }

  close(): void {
    this.stop();
    this.ctx = null;
    this.dest = null;
  }

  private burst(): void {
    const ctx = this.ctx;
    const dest = this.dest;
    if (!ctx || !dest || ctx.state !== "running") return;
    const t0 = ctx.currentTime + 0.02;
    for (const [hz, at] of TONES) {
      const osc = ctx.createOscillator();
      const g = ctx.createGain();
      osc.frequency.value = hz;
      const s = t0 + at;
      // 10 ms ramps: no clicks.
      g.gain.setValueAtTime(0, s);
      g.gain.linearRampToValueAtTime(LEVEL, s + 0.01);
      g.gain.setValueAtTime(LEVEL, s + TONE_S - 0.01);
      g.gain.linearRampToValueAtTime(0, s + TONE_S);
      toEar(ctx, osc.connect(g), dest, this.ear);
      osc.start(s);
      osc.stop(s + TONE_S + 0.01);
    }
  }
}
