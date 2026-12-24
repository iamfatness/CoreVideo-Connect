// e2e builds only (`vite build --mode e2e`, imported from main.tsx behind a constant that is false in
// production). Replaces the mic with a WebAudio chirp probe, and a feed input (a capture asked for
// with echo cancellation off, `getFeedInput`) with the same probe or a steady 1 kHz tone
// (`window.__connectTestFeed`; the mic mode never applies to it), (crates/chirp make_probe: 40 ms
// sweeps, alternating up and down, every 2 s from 0.5 s, on a -45 dBFS noise bed) and records the
// remote mix to PCM for `chirp detect`. Playwright drives it through `window.__connectTest`.
//
// Times: both the probe's emissions and the recording are placed on the wall clock
// (performance.timeOrigin + performance.now()) through AudioContext.getOutputTimestamp(), so talker
// and listener pages share one clock. Both contexts map through the same kind of output, so the
// output-device offset cancels: what is measured is network + node + browser buffers (WebRTC
// encoder, jitter buffer, WebAudio), not device I/O.

import type { ConnectSession } from "./net/session";

const RATE = 48_000;
const BURST_MS = 40;
const RAMP_MS = 8;
const F0 = 500;
const F1 = 3500;
const BURST_DBFS = -12;
const BED_DBFS = -45;
const PERIOD_S = 2;
const FIRST_S = 0.5;
const SEED = 0x5eed;

type MicMode = "chirp" | "deny" | "absent";
type FeedMode = "chirp" | "tone";
/** The feed tone: 1 kHz at -20 dBFS (the IFB duck spec measures its level at the talent). */
const TONE_HZ = 1000;
const TONE_DBFS = -20;

declare global {
  interface Window {
    __connectTestMic?: MicMode;
    __connectTestFeed?: FeedMode;
    /** Strip the node's candidates from every answer, so media never connects (the node's 20 s limit). */
    __connectTestNoMedia?: boolean;
    __connectTest?: TestApi;
  }
}

type TestApi = {
  /** True once a session has joined (and the recorder runs). */
  joined: () => boolean;
  /** Wall-clock ms of every probe onset emitted so far. */
  emits: () => number[];
  /** Drops what was recorded so far. */
  reset: () => void;
  /** Closes the current session's control socket, as a dropped connection would. */
  drop: () => void;
  /** Sessions joined so far in this page. */
  sessions: () => number;
  /** The remote mix (left channel) since the last reset, 16-bit PCM base64, with its start time. */
  recording: () => { rate: number; startWall: number; pcm16: string; frames: number };
  /** The panel's Comms ear routing now, or null before the panel. */
  ear: () => { ear: string; gains: { element: boolean; left: number; right: number }; elementMuted: boolean; ctx: string | null; source: boolean } | null;
};

const lin = (db: number) => 10 ** (db / 20);

function burst(up: boolean): Float32Array {
  const n = Math.floor((BURST_MS * RATE) / 1000);
  const ramp = Math.min(Math.floor((RAMP_MS * RATE) / 1000), Math.floor(n / 2));
  const amp = lin(BURST_DBFS);
  const dur = n / RATE;
  const [f0, f1] = up ? [F0, F1] : [F1, F0];
  const sweep = (f1 - f0) / dur;
  const out = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    const t = i / RATE;
    const phase = 2 * Math.PI * (f0 * t + 0.5 * sweep * t * t);
    let w = 1;
    if (i < ramp) w = 0.5 * (1 - Math.cos((Math.PI * i) / ramp));
    else if (i >= n - ramp) w = 0.5 * (1 - Math.cos((Math.PI * (n - 1 - i)) / ramp));
    out[i] = amp * w * Math.sin(phase);
  }
  return out;
}

/** Two periods (up burst, then down burst), looped. */
function probeBuffer(ctx: AudioContext): AudioBuffer {
  const frames = 2 * PERIOD_S * RATE;
  const buf = ctx.createBuffer(1, frames, RATE);
  const d = buf.getChannelData(0);
  let x = SEED >>> 0;
  const bed = lin(BED_DBFS);
  for (let i = 0; i < frames; i++) {
    x ^= x << 13;
    x >>>= 0;
    x ^= x >>> 17;
    x ^= x << 5;
    x >>>= 0;
    d[i] = ((x / 4294967296) * 2 - 1) * bed;
  }
  for (const [k, up] of [
    [0, true],
    [1, false],
  ] as const) {
    const b = burst(up);
    const start = Math.round((FIRST_S + k * PERIOD_S) * RATE);
    for (let i = 0; i < b.length; i++) d[start + i]! += b[i]!;
  }
  return buf;
}

let ctx: AudioContext | null = null;
let probeStart = 0;
const ctxOf = () => {
  if (!ctx) {
    ctx = new AudioContext({ sampleRate: RATE, latencyHint: "interactive" });
    const src = ctx.createBufferSource();
    src.buffer = probeBuffer(ctx);
    src.loop = true;
    probeStart = ctx.currentTime + 0.2;
    src.start(probeStart);
    probeSource = src;
  }
  void ctx.resume();
  return ctx;
};
let probeSource: AudioBufferSourceNode | null = null;

/** Context time (s) to wall-clock ms. */
function wall(c: AudioContext, t: number): number {
  const ts = c.getOutputTimestamp();
  if (ts.performanceTime && ts.contextTime !== undefined && ts.performanceTime > 0) {
    return performance.timeOrigin + ts.performanceTime + (t - ts.contextTime) * 1000;
  }
  return performance.timeOrigin + performance.now() + (t - c.currentTime) * 1000;
}

const realGum = navigator.mediaDevices?.getUserMedia?.bind(navigator.mediaDevices);
if (navigator.mediaDevices) {
  navigator.mediaDevices.getUserMedia = async (c?: MediaStreamConstraints) => {
    if (!c?.audio) return realGum!(c);
    if (typeof c.audio === "object" && c.audio.echoCancellation === false) {
      // A feed input: program audio, the probe or a tone.
      const a = ctxOf();
      const dest = a.createMediaStreamDestination();
      dest.channelCount = 1;
      if ((window.__connectTestFeed ?? "chirp") === "tone") {
        const osc = a.createOscillator();
        osc.frequency.value = TONE_HZ;
        const g = a.createGain();
        g.gain.value = lin(TONE_DBFS);
        osc.connect(g).connect(dest);
        osc.start();
      } else {
        probeSource!.connect(dest);
      }
      return dest.stream;
    }
    const mode: MicMode = window.__connectTestMic ?? "chirp";
    if (mode === "deny") throw new DOMException("Permission denied", "NotAllowedError");
    if (mode === "absent") throw new DOMException("Requested device not found", "NotFoundError");
    const a = ctxOf();
    const dest = a.createMediaStreamDestination();
    dest.channelCount = 1;
    probeSource!.connect(dest);
    return dest.stream;
  };
}

const REC_WORKLET = `
class Rec extends AudioWorkletProcessor {
  constructor() { super(); this.buf = new Float32Array(4800); this.n = 0; this.start = -1; }
  process(inputs) {
    const ch = inputs[0] && inputs[0][0];
    const len = ch ? ch.length : 128;
    if (this.start < 0) this.start = currentFrame;
    for (let i = 0; i < len; i++) {
      this.buf[this.n++] = ch ? ch[i] : 0;
      if (this.n === this.buf.length) {
        this.port.postMessage({ frame: this.start, data: this.buf });
        this.buf = new Float32Array(4800); this.n = 0; this.start = currentFrame + i + 1;
      }
    }
    return true;
  }
}
registerProcessor("connect-rec", Rec);
`;

let joined = false;
let current: ConnectSession | null = null;
let sessionCount = 0;

if (typeof RTCPeerConnection !== "undefined") {
  const setRemote = RTCPeerConnection.prototype.setRemoteDescription as (this: RTCPeerConnection, d: RTCSessionDescriptionInit) => Promise<void>;
  RTCPeerConnection.prototype.setRemoteDescription = function (this: RTCPeerConnection, d: RTCSessionDescriptionInit) {
    if (window.__connectTestNoMedia && d?.sdp) {
      d = { ...d, sdp: d.sdp.split(/\r?\n/).filter((l) => !l.startsWith("a=candidate")).join("\r\n") };
    }
    return setRemote.call(this, d);
  } as typeof RTCPeerConnection.prototype.setRemoteDescription;
}

let chunks: { frame: number; data: Float32Array }[] = [];

let module: Promise<void> | null = null;
let recorder: { src: MediaStreamAudioSourceNode; node: AudioWorkletNode } | null = null;

/** Records `s`'s remote mix, replacing the previous session's recorder (one worklet module per page). */
async function record(s: ConnectSession) {
  const a = ctxOf();
  module ??= a.audioWorklet.addModule(URL.createObjectURL(new Blob([REC_WORKLET], { type: "text/javascript" })));
  await module;
  if (recorder) {
    recorder.node.port.onmessage = null;
    recorder.src.disconnect();
    recorder.node.disconnect();
  }
  const src = a.createMediaStreamSource(s.remoteAudio);
  const node = new AudioWorkletNode(a, "connect-rec", { numberOfInputs: 1, numberOfOutputs: 1, channelCount: 2, channelCountMode: "explicit" });
  node.port.onmessage = (e: MessageEvent<{ frame: number; data: Float32Array }>) => chunks.push(e.data);
  const mute = a.createGain();
  mute.gain.value = 0;
  src.connect(node).connect(mute).connect(a.destination);
  recorder = { src, node };
  chunks = [];
  joined = true;
}

let readEar: (() => { ear: string; gains: { element: boolean; left: number; right: number }; elementMuted: boolean; ctx: string | null; source: boolean }) | null = null;

window.__connectHooks = {
  ear: (read) => {
    readEar = read;
  },
  session: (s) => {
    chunks = [];
    current = s;
    sessionCount++;
    void record(s);
  },
};

window.__connectTest = {
  joined: () => joined,
  emits: () => {
    if (!ctx) return [];
    const out: number[] = [];
    for (let k = 0; ; k++) {
      const t = probeStart + FIRST_S + k * PERIOD_S;
      if (t > ctx.currentTime) break;
      out.push(wall(ctx, t));
    }
    return out;
  },
  reset: () => {
    chunks = [];
  },
  drop: () => {
    (current as unknown as { ws: WebSocket } | null)?.ws.close();
  },
  sessions: () => sessionCount,
  ear: () => readEar?.() ?? null,
  recording: () => {
    const frames = chunks.reduce((n, c) => n + c.data.length, 0);
    const pcm = new Int16Array(frames);
    let o = 0;
    for (const c of chunks) {
      for (const v of c.data) pcm[o++] = Math.round(Math.max(-1, Math.min(1, v)) * 32767);
    }
    const bytes = new Uint8Array(pcm.buffer);
    let bin = "";
    for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
    const first = chunks[0];
    return { rate: RATE, startWall: first && ctx ? wall(ctx, first.frame / RATE) : 0, pcm16: btoa(bin), frames };
  },
};
