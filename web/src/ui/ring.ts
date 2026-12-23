// Incoming-call ring: a short two-tone burst every 2 s, made with WebAudio and played through an
// <audio> element so it goes to the same output device as the mix (setSinkId).

const PERIOD_S = 2;
const TONES: ReadonlyArray<readonly [hz: number, at: number]> = [
  [1046.5, 0],
  [1318.5, 0.18],
];
const TONE_S = 0.14;
const LEVEL = 0.18;

export class Ringer {
  private ctx: AudioContext | null = null;
  private dest: MediaStreamAudioDestinationNode | null = null;
  private readonly el: HTMLAudioElement & { setSinkId?: (id: string) => Promise<void> };
  private timer: ReturnType<typeof setInterval> | undefined;
  private on = false;

  constructor() {
    this.el = new Audio();
    this.el.autoplay = true;
  }

  get ringing(): boolean {
    return this.on;
  }

  /** Starts ringing on output `sinkId` ("" = system default); a no-op while already ringing. */
  start(sinkId: string): void {
    if (this.on) return;
    this.on = true;
    this.ctx ??= new AudioContext();
    void this.ctx.resume().catch(() => {});
    this.dest ??= this.ctx.createMediaStreamDestination();
    this.el.srcObject = this.dest.stream;
    if (this.el.setSinkId) void this.el.setSinkId(sinkId).catch(() => {});
    void this.el.play().catch(() => {});
    this.burst();
    this.timer = setInterval(() => this.burst(), PERIOD_S * 1000);
  }

  stop(): void {
    if (!this.on) return;
    this.on = false;
    clearInterval(this.timer);
    this.el.pause();
  }

  close(): void {
    this.stop();
    void this.ctx?.close().catch(() => {});
    this.ctx = null;
    this.dest = null;
  }

  private burst(): void {
    const ctx = this.ctx;
    const dest = this.dest;
    if (!ctx || !dest) return;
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
      osc.connect(g).connect(dest);
      osc.start(s);
      osc.stop(s + TONE_S + 0.01);
    }
  }
}
