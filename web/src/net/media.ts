// Mic capture, device lists and level meters.
import { MIC_CONSTRAINTS } from "./session";

export type MicResult = { ok: true; stream: MediaStream } | { ok: false; why: "denied" | "absent" };

/** The mic (speech processing on, mono), or why there is none. Never throws. */
export async function getMic(deviceId?: string): Promise<MicResult> {
  if (!navigator.mediaDevices?.getUserMedia) return { ok: false, why: "absent" };
  try {
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: { ...MIC_CONSTRAINTS, ...(deviceId ? { deviceId: { exact: deviceId } } : {}) },
      video: false,
    });
    if (stream.getAudioTracks().length === 0) return { ok: false, why: "absent" };
    return { ok: true, stream };
  } catch (e) {
    const name = e instanceof DOMException ? e.name : "";
    return { ok: false, why: name === "NotFoundError" || name === "OverconstrainedError" ? "absent" : "denied" };
  }
}

/** Program audio capture for a feed: no speech processing (echo cancellation, noise suppression and
 *  AGC off: they would pump music and room tone), so it is sent as it is. */
export const FEED_CONSTRAINTS: MediaTrackConstraints = {
  echoCancellation: false,
  noiseSuppression: false,
  autoGainControl: false,
};

/** The feed input `deviceId` ("" = the default input), or why there is none. Never throws. */
export async function getFeedInput(deviceId: string): Promise<MicResult> {
  if (!navigator.mediaDevices?.getUserMedia) return { ok: false, why: "absent" };
  try {
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: { ...FEED_CONSTRAINTS, ...(deviceId ? { deviceId: { exact: deviceId } } : {}) },
      video: false,
    });
    if (stream.getAudioTracks().length === 0) return { ok: false, why: "absent" };
    return { ok: true, stream };
  } catch (e) {
    const name = e instanceof DOMException ? e.name : "";
    return { ok: false, why: name === "NotFoundError" || name === "OverconstrainedError" ? "absent" : "denied" };
  }
}

export function stopStream(s: MediaStream | null): void {
  for (const t of s?.getTracks() ?? []) t.stop();
}

export type Devices = { inputs: MediaDeviceInfo[]; outputs: MediaDeviceInfo[] };

export async function listDevices(): Promise<Devices> {
  const all = (await navigator.mediaDevices?.enumerateDevices?.().catch(() => [])) ?? [];
  return {
    inputs: all.filter((d) => d.kind === "audioinput" && d.deviceId !== ""),
    outputs: all.filter((d) => d.kind === "audiooutput" && d.deviceId !== ""),
  };
}

/** Whether audio output can be routed to a chosen device here. */
export const canPickOutput = (): boolean => typeof HTMLMediaElement !== "undefined" && "setSinkId" in HTMLMediaElement.prototype;

let shared: AudioContext | null = null;
function context(): AudioContext {
  if (!shared) {
    const ctx = new AudioContext();
    shared = ctx;
    // Browsers may hold a context suspended until the first gesture: resume on it.
    const wake = () => void ctx.resume().catch(() => {});
    for (const ev of ["pointerdown", "keydown"]) document.addEventListener(ev, wake, { once: true, capture: true });
  }
  if (shared.state === "suspended") void shared.resume().catch(() => {});
  return shared;
}

/**
 * Drives `--mic` (0..1) on `el` from the level of `stream` about every 90 ms. Returns a stop
 * function.
 */
export function meter(stream: MediaStream, el: HTMLElement): () => void {
  const ctx = context();
  // A clone: the sent track is disabled between keys (Gate 1), the meter still shows the mic.
  const own = stream.clone();
  for (const t of own.getAudioTracks()) t.enabled = true;
  const src = ctx.createMediaStreamSource(own);
  const an = ctx.createAnalyser();
  an.fftSize = 1024;
  src.connect(an);
  const buf = new Float32Array(an.fftSize);
  const id = setInterval(() => {
    an.getFloatTimeDomainData(buf);
    let peak = 0;
    for (const v of buf) peak = Math.max(peak, Math.abs(v));
    // -60..0 dBFS to 0..1.
    const db = peak > 0 ? 20 * Math.log10(peak) : -100;
    el.style.setProperty("--mic", Math.max(0, Math.min(1, (db + 60) / 60)).toFixed(3));
  }, 90);
  return () => {
    clearInterval(id);
    src.disconnect();
    stopStream(own);
    el.style.setProperty("--mic", "0");
  };
}
