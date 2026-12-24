// Call-signal tone: three short high beeps, once per received call signal, on the panel's output
// device (the ring's pattern: WebAudio into an <audio> element whose sink is set first). It is
// deliberately unlike the two-tone call ring, so an operator tells "someone flashed my channel"
// from "someone is calling me" by ear.

import { toEar, type Ear } from "../net/ear";
import type { RingContext, RingDeps, RingOutput } from "./ring";

const BEEPS = 3;
const BEEP_S = 0.07;
const GAP_S = 0.06;
const HZ = 1760;
const LEVEL = 0.16;

let shared: RingContext | null = null;
const browserDeps: RingDeps = {
  context: () => (shared ??= new AudioContext()),
  output: () => {
    const a = new Audio() as HTMLAudioElement & RingOutput;
    a.autoplay = true;
    return a;
  },
};

export class Signaller {
  private ctx: RingContext | null = null;
  private dest: MediaStreamAudioDestinationNode | null = null;
  private out: RingOutput | null = null;
  private sink: string | null = null;

  constructor(private readonly deps: RingDeps = browserDeps) {}

  /** Plays the tone once on `sinkId` ("" = default), in `ear` (the Comms ear). Resolves true when it
   *  was audible. */
  async play(sinkId: string, ear: Ear = "both"): Promise<boolean> {
    this.ctx ??= this.deps.context();
    this.dest ??= this.ctx.createMediaStreamDestination();
    if (!this.out) {
      this.out = this.deps.output();
      this.out.srcObject = this.dest.stream;
    }
    if (this.sink !== sinkId && this.out.setSinkId) {
      try {
        await this.out.setSinkId(sinkId);
      } catch {
        /* the default output stays */
      }
    }
    this.sink = sinkId;
    try {
      await this.ctx.resume();
    } catch {
      /* still suspended */
    }
    let played = true;
    try {
      await this.out.play();
    } catch {
      played = false;
    }
    const ctx = this.ctx;
    if (ctx.state !== "running") return false;
    const t0 = ctx.currentTime + 0.02;
    for (let i = 0; i < BEEPS; i++) {
      const osc = ctx.createOscillator();
      const g = ctx.createGain();
      osc.frequency.value = HZ;
      const s = t0 + i * (BEEP_S + GAP_S);
      // 8 ms ramps: no clicks.
      g.gain.setValueAtTime(0, s);
      g.gain.linearRampToValueAtTime(LEVEL, s + 0.008);
      g.gain.setValueAtTime(LEVEL, s + BEEP_S - 0.008);
      g.gain.linearRampToValueAtTime(0, s + BEEP_S);
      toEar(ctx, osc.connect(g), this.dest, ear);
      osc.start(s);
      osc.stop(s + BEEP_S + 0.01);
    }
    return played;
  }

  close(): void {
    this.out?.pause();
    this.ctx = null;
    this.dest = null;
    this.out = null;
  }
}
