// Comms ear (owner ruling 2026-12-24): Both, Left or Right, per device. Left and Right fold the whole
// Connect mix (channels, calls, IFB, feeds: one stereo stream from the node) to mono and play it in
// that ear only, the other ear silent, so a crew member can keep a Zoom meeting in both ears. Client
// only: the node and the protocol never know.
//
// Both is the plain path, untouched: the panel's <audio> element plays the remote stream as it is
// (no Web Audio, no added latency). Left and Right mute that element (it stays attached: Chrome only
// feeds a remote WebRTC track into Web Audio while a media element holds it) and play the fold:
//
//   remote stream -> MediaStreamSource -> fold (1-channel "speakers" downmix: (L + R) / 2)
//                 -> left gain -> merger input 0 -\
//                 -> right gain -> merger input 1 -> context destination (setSinkId on the context)
//                                                  or a MediaStreamDestination in an <audio> element
//                                                  (browsers whose AudioContext cannot pick an output)
//
// Every change ramps the ear gains over 10 ms (no click). Until the context runs (a browser holds
// audio until a gesture) or while the fold has no source, the element keeps playing the stereo mix:
// never silence.

export type Ear = "both" | "left" | "right";
export const EARS: readonly Ear[] = ["both", "left", "right"];
export const EAR_LABEL: Record<Ear, string> = { both: "Both", left: "Left", right: "Right" };
export const EAR_KEY = "connect.ear";
export const EAR_RAMP_S = 0.01;
const TRACK_POLL_MS = 100;

/** What plays: the plain element (Both), or the fold at these ear gains. */
export type EarGains = { element: boolean; left: number; right: number };

export function earGains(ear: Ear): EarGains {
  switch (ear) {
    case "left":
      return { element: false, left: 1, right: 0 };
    case "right":
      return { element: false, left: 0, right: 1 };
    default:
      return { element: true, left: 0, right: 0 };
  }
}

type Store = Pick<Storage, "getItem" | "setItem">;
const local = (): Store | null => {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
};

/** The ear stored on this device; Both when none, unknown, or storage is blocked. */
export function readEar(store: Store | null = local()): Ear {
  try {
    const v = store?.getItem(EAR_KEY);
    return v === "left" || v === "right" || v === "both" ? v : "both";
  } catch {
    return "both";
  }
}

export function saveEar(ear: Ear, store: Store | null = local()): void {
  try {
    store?.setItem(EAR_KEY, ear);
  } catch {
    /* per-device convenience only */
  }
}

/** The parts of an AudioContext the router uses (fakes in tests). */
export type EarContext = Pick<
  AudioContext,
  "state" | "currentTime" | "destination" | "resume" | "close" | "addEventListener" | "createMediaStreamSource" | "createChannelMerger" | "createMediaStreamDestination" | "createGain"
> & { setSinkId?: (id: string) => Promise<void>; sinkId?: string | object };
/** The fallback output element (browsers whose AudioContext has no setSinkId). */
export type EarOutput = { srcObject: MediaProvider | null; play: () => Promise<void>; pause: () => void; setSinkId?: (id: string) => Promise<void> };
/** The panel's own <audio> element (the Both path). */
export type EarElement = { muted: boolean };
export type EarDeps = { context: () => EarContext; output: () => EarOutput };

const browserDeps: EarDeps = {
  context: () => new AudioContext({ latencyHint: "interactive" }) as EarContext,
  output: () => {
    const a = new Audio() as HTMLAudioElement & EarOutput;
    a.autoplay = true;
    return a;
  },
};

/** Connects a mono `node` to `dest` in both ears, or into one ear only (the ring and call-signal tones). */
export function toEar(ctx: Pick<BaseAudioContext, "createChannelMerger">, node: AudioNode, dest: AudioNode, ear: Ear): void {
  if (ear === "both") {
    node.connect(dest);
    return;
  }
  const m = ctx.createChannelMerger(2);
  node.connect(m, 0, ear === "left" ? 0 : 1);
  m.connect(dest);
}

function ramp(g: GainNode, to: number, now: number): void {
  g.gain.cancelScheduledValues(now);
  g.gain.setValueAtTime(g.gain.value, now);
  g.gain.linearRampToValueAtTime(to, now + EAR_RAMP_S);
}

export class EarRouter {
  private ear: Ear = "both";
  private sink = "";
  private stream: MediaStream | null = null;
  private element: EarElement | null = null;
  private ctx: EarContext | null = null;
  private src: MediaStreamAudioSourceNode | null = null;
  private left: GainNode | null = null;
  private right: GainNode | null = null;
  private fold: GainNode | null = null;
  private out: EarOutput | null = null;
  private current: EarGains = earGains("both");
  private unwake: (() => void) | null = null;
  private waitTrack: (() => void) | null = null;

  constructor(private readonly deps: EarDeps = browserDeps) {}

  /** The fold's context state and whether it has its source (e2e diagnostics). */
  get debug(): { ctx: string | null; source: boolean } {
    return { ctx: this.ctx?.state ?? null, source: this.src !== null };
  }

  /** What is playing now (the e2e reads it through the test hooks). */
  get gains(): EarGains {
    return { ...this.current };
  }

  get choice(): Ear {
    return this.ear;
  }

  /** The remote mix and the panel's element that plays it (Both). */
  attach(stream: MediaStream | null, element: EarElement | null): void {
    if (element !== this.element && this.element) this.element.muted = false;
    this.element = element;
    if (stream !== this.stream) {
      this.dropSource();
      this.stream = stream;
      if (this.ctx) this.connectSource();
    }
    this.apply();
  }

  setEar(ear: Ear): void {
    this.ear = ear;
    if (ear !== "both") this.build();
    if (this.ctx && this.ctx.state !== "running") void this.ctx.resume().catch(() => {});
    this.apply();
  }

  /** The panel's output device ("" = default); the fold follows it. */
  async setSink(sinkId: string): Promise<void> {
    this.sink = sinkId;
    await this.routeSink();
  }

  close(): void {
    this.dropSource();
    this.unwake?.();
    this.unwake = null;
    this.out?.pause();
    if (this.ctx) void this.ctx.close().catch(() => {});
    this.ctx = this.left = this.right = this.fold = this.out = null;
    if (this.element) this.element.muted = false;
    this.element = this.stream = null;
    this.current = earGains("both");
  }

  private build(): void {
    if (this.ctx) return;
    const ctx = this.deps.context();
    this.ctx = ctx;
    ctx.addEventListener("statechange", () => this.apply());
    const fold = ctx.createGain();
    fold.channelCount = 1;
    fold.channelCountMode = "explicit";
    fold.channelInterpretation = "speakers";
    const left = ctx.createGain();
    const right = ctx.createGain();
    left.gain.value = 0;
    right.gain.value = 0;
    const merger = ctx.createChannelMerger(2);
    fold.connect(left);
    fold.connect(right);
    left.connect(merger, 0, 0);
    right.connect(merger, 0, 1);
    if (typeof ctx.setSinkId === "function") {
      merger.connect(ctx.destination);
    } else {
      const msd = ctx.createMediaStreamDestination();
      merger.connect(msd);
      this.out = this.deps.output();
      this.out.srcObject = msd.stream;
    }
    this.fold = fold;
    this.left = left;
    this.right = right;
    void this.routeSink();
    // A browser may hold the context until a gesture: resume on the first one.
    if (ctx.state !== "running" && typeof document !== "undefined") {
      const wake = () => void ctx.resume().catch(() => {});
      for (const ev of ["pointerdown", "keydown"]) document.addEventListener(ev, wake, { capture: true });
      this.unwake = () => {
        for (const ev of ["pointerdown", "keydown"]) document.removeEventListener(ev, wake, { capture: true });
      };
    }
    this.connectSource();
  }

  private async routeSink(): Promise<void> {
    const ctx = this.ctx;
    if (!ctx) return;
    try {
      if (typeof ctx.setSinkId === "function") {
        // Only a real change: re-opening the default output can leave the context suspended (CI).
        const now = typeof ctx.sinkId === "string" ? ctx.sinkId : "";
        if (now !== this.sink) await ctx.setSinkId(this.sink);
        if (ctx.state !== "running") await ctx.resume();
      }
      else if (this.out) {
        // The device first, then play: the fold never starts on the wrong output.
        if (this.out.setSinkId) await this.out.setSinkId(this.sink);
        await this.out.play();
      }
    } catch (e) {
      console.warn("comms ear: output not routed", e);
    }
  }

  private connectSource(): void {
    const ctx = this.ctx;
    const stream = this.stream;
    if (!ctx || !stream || !this.fold || this.src) return;
    if (stream.getAudioTracks().length === 0) {
      // The remote track arrives with the answer. The session adds it by script, which fires no
      // "addtrack" event, so look again shortly rather than fail.
      const id = setInterval(() => {
        if (stream.getAudioTracks().length === 0) return;
        this.waitTrack?.();
        this.connectSource();
        this.apply();
      }, TRACK_POLL_MS);
      this.waitTrack = () => {
        clearInterval(id);
        this.waitTrack = null;
      };
      return;
    }
    try {
      this.src = ctx.createMediaStreamSource(stream);
      this.src.connect(this.fold);
    } catch (e) {
      // The plain stereo element keeps playing.
      console.warn("comms ear: no source", e);
      this.src = null;
    }
  }

  private dropSource(): void {
    this.waitTrack?.();
    this.src?.disconnect();
    this.src = null;
  }

  private apply(): void {
    const want = earGains(this.ear);
    const live = this.ctx?.state === "running" && this.src !== null;
    const eff = want.element || !live ? earGains("both") : want;
    this.current = eff;
    if (this.element) this.element.muted = !eff.element;
    const now = this.ctx?.currentTime ?? 0;
    if (this.left) ramp(this.left, eff.left, now);
    if (this.right) ramp(this.right, eff.right, now);
  }
}
