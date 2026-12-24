// One connection to a mixer node: the WSS control socket (protocol in crates/connect-server
// src/control.rs) and one WebRTC peer carrying Opus both ways. The node is ICE-lite with a public
// host candidate, so the offer goes out without waiting for gathering.

import type { ClientMsg } from "../protocol/ClientMsg";
import type { ErrorCode } from "../protocol/ErrorCode";
import type { ServerMsg } from "../protocol/ServerMsg";
import { mungeOffer } from "./sdp";

/** connect-proto PROTOCOL_VERSION. */
export const PROTOCOL_VERSION = 2;
/** The node's `Error` text when media never connected within its 20 s limit (connect-server
 *  `media::MEDIA_DID_NOT_CONNECT`; its test `media_did_not_connect_text_is_pinned` checks this line). */
export const MEDIA_DID_NOT_CONNECT = "media did not connect";
/** A welcome must arrive within this (the node answers within its own 10 s hello limit). */
const WELCOME_TIMEOUT_MS = 15_000;
/** Control-socket ping: keeps the node's 15 s idle limit satisfied and measures round trip. */
const PING_EVERY_MS = 2_000;

/** The node refused the join (`Error` before `Welcome`), or the socket failed before it. */
export class SessionError extends Error {
  constructor(
    readonly code: ErrorCode | "network" | "timeout",
    message: string,
  ) {
    super(message);
    this.name = "SessionError";
  }
}

/** Why a joined session ended. */
export type SessionEnd =
  | { kind: "error"; code: ErrorCode; message: string; media: boolean }
  | { kind: "closed" }
  | { kind: "media_failed" };

/** Mic capture constraints (spec: speech processing on, mono). */
export const MIC_CONSTRAINTS: MediaTrackConstraints = {
  echoCancellation: true,
  noiseSuppression: true,
  autoGainControl: true,
  channelCount: 1,
};

/** `wss://host` (or `https://host`, or `ws://localhost:port` in local dev) to the node's socket URL. */
/**
 * The peer connection's configuration: one bundled transport, and the node's TURN relay from the
 * join answer (a client whose network blocks UDP to the node falls back to it; direct paths are
 * still preferred).
 */
export function peerConfig(ice: RTCIceServer[]): RTCConfiguration {
  return { bundlePolicy: "max-bundle", rtcpMuxPolicy: "require", iceServers: ice };
}

export function socketUrl(node: string): string {
  const u = new URL(node);
  if (u.protocol === "https:") u.protocol = "wss:";
  if (u.protocol === "http:") u.protocol = "ws:";
  u.pathname = `${u.pathname.replace(/\/$/, "")}/ws`;
  return u.toString();
}

export class ConnectSession {
  /** Latest control round trip (ms), or null before the first pong. */
  rtt: number | null = null;
  private listeners: ((m: ServerMsg) => void)[] = [];
  private queued: ServerMsg[] = [];
  private endListeners: ((e: SessionEnd) => void)[] = [];
  private ended: SessionEnd | null = null;
  private lastError: Extract<ServerMsg, { type: "error" }> | null = null;
  private ping: ReturnType<typeof setInterval> | undefined;

  private constructor(
    /** The node's personal mix for this session (stereo). */
    readonly remoteAudio: MediaStream,
    private readonly ws: WebSocket,
    private readonly pc: RTCPeerConnection,
    readonly sender: RTCRtpSender,
    readonly welcome: Extract<ServerMsg, { type: "welcome" }>,
  ) {}

  /**
   * Joins `node` with a join token. `mic` null joins listen-only (no track is sent). Rejects with
   * `SessionError` when the node refuses (its `ErrorCode`), or the socket fails first.
   */
  static async join(node: string, token: string, mic: MediaStream | null, ice: RTCIceServer[] = []): Promise<ConnectSession> {
    const pc = new RTCPeerConnection(peerConfig(ice));
    const track = mic?.getAudioTracks()[0] ?? null;
    // Gate 1: no audio leaves until a key is pressed.
    if (track) track.enabled = false;
    const tr = pc.addTransceiver(track ?? "audio", { direction: "sendrecv", streams: [] });
    const remote = new MediaStream();
    pc.addEventListener("track", (e) => {
      if (!remote.getTracks().includes(e.track)) remote.addTrack(e.track);
    });
    let ws: WebSocket | null = null;
    try {
      const offer = await pc.createOffer();
      const sdp = mungeOffer(offer.sdp ?? "");
      await pc.setLocalDescription({ type: "offer", sdp });
      const socket = new WebSocket(socketUrl(node));
      ws = socket;
      const { welcome, early } = await handshake(socket, { type: "hello", v: PROTOCOL_VERSION, token, sdp_offer: sdp });
      await pc.setRemoteDescription({ type: "answer", sdp: welcome.sdp_answer });
      const s = new ConnectSession(remote, socket, pc, tr.sender, welcome);
      s.attach(early);
      return s;
    } catch (e) {
      ws?.close();
      pc.close();
      throw e instanceof SessionError ? e : new SessionError("network", e instanceof Error ? e.message : String(e));
    }
  }

  private attach(early: ServerMsg[]): void {
    // Every message is read as it arrives (the node drops a client that stops reading); messages
    // before the first listener (including those that came while the answer was applied) are
    // queued, never left on the socket or lost.
    const take = (m: ServerMsg) => {
      if (m.type === "pong") this.rtt = Math.max(0, performance.now() - m.t);
      if (m.type === "error") this.lastError = m;
      if (this.listeners.length === 0) this.queued.push(m);
      for (const l of this.listeners) l(m);
    };
    for (const m of early) take(m);
    this.ws.onmessage = (ev) => {
      const m = parse(ev.data);
      if (m) take(m);
    };
    const closed = () => {
      const e = this.lastError;
      this.finish(
        e && e.code !== "not_permitted"
          ? { kind: "error", code: e.code, message: e.message, media: e.message === MEDIA_DID_NOT_CONNECT }
          : { kind: "closed" },
      );
    };
    this.ws.onclose = closed;
    // Closed while the answer was being applied: end now (onEnd still reports it).
    if (this.ws.readyState === WebSocket.CLOSED) closed();
    this.pc.addEventListener("connectionstatechange", () => {
      if (this.pc.connectionState === "failed") {
        this.finish({ kind: "media_failed" });
        this.ws.close();
      }
    });
    this.ping = setInterval(() => this.send({ type: "ping", t: performance.now() }), PING_EVERY_MS);
    this.send({ type: "ping", t: performance.now() });
  }

  private finish(e: SessionEnd): void {
    if (this.ended) return;
    this.ended = e;
    clearInterval(this.ping);
    this.pc.close();
    for (const l of this.endListeners) l(e);
  }

  send(m: ClientMsg): void {
    if (this.ws.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(m));
  }

  onMessage(cb: (m: ServerMsg) => void): void {
    this.listeners.push(cb);
    const q = this.queued;
    this.queued = [];
    for (const m of q) cb(m);
  }

  /** Called once when the session ends (socket closed, node error, or media failed). */
  onEnd(cb: (e: SessionEnd) => void): void {
    if (this.ended) cb(this.ended);
    else this.endListeners.push(cb);
  }

  /** Puts a mic track on the sender (listen-only to talking) without renegotiating. */
  async setMic(track: MediaStreamTrack | null): Promise<void> {
    if (track) track.enabled = false;
    await this.sender.replaceTrack(track);
  }

  /** Gate 1: the only place the mic track is switched on or off. */
  setTransmit(on: boolean): void {
    const t = this.sender.track;
    if (t && t.enabled !== on) t.enabled = on;
  }

  close(): void {
    this.finish({ kind: "closed" });
    this.ws.onclose = null;
    this.ws.close();
  }
}

function parse(data: unknown): ServerMsg | null {
  try {
    return JSON.parse(String(data)) as ServerMsg;
  } catch {
    return null;
  }
}

type Handshake = { welcome: Extract<ServerMsg, { type: "welcome" }>; early: ServerMsg[] };

/** Hello, then the welcome. From the welcome on, messages are buffered into `early` until attached. */
function handshake(ws: WebSocket, hello: ClientMsg): Promise<Handshake> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(new SessionError("timeout", "no welcome"));
      ws.close();
    }, WELCOME_TIMEOUT_MS);
    const done = () => {
      clearTimeout(timer);
      ws.onopen = ws.onmessage = ws.onerror = ws.onclose = null;
    };
    ws.onopen = () => ws.send(JSON.stringify(hello));
    ws.onmessage = (ev) => {
      const m = parse(ev.data);
      if (!m) return;
      if (m.type === "welcome") {
        done();
        const early: ServerMsg[] = [];
        ws.onmessage = (e) => {
          const x = parse(e.data);
          if (x) early.push(x);
        };
        resolve({ welcome: m, early });
      } else if (m.type === "error") {
        done();
        reject(new SessionError(m.code, m.message));
        // Read the close frame through; the node lingers for it.
        ws.close();
      }
    };
    ws.onerror = ws.onclose = () => {
      done();
      reject(new SessionError("network", "control socket failed"));
    };
  });
}
