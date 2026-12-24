// The dev harness's fake CVP tally service (local dev, Playwright and the Worker's relay tests):
// one Durable Object per show name, serving the internal stream exactly as cvp-platform-core
// services/tally serves it through TallyInternal (lib/internal.mjs, contract #1544):
//
//   GET  /tally/<show>/watch-all   WebSocket; at most 16 per show (the 17th: 429, retry-after 30).
//                                  A message on connect and on every publish; "state" asks again.
//   POST /tally/<show>/publish     one internal message, as text; checked against the contract
//                                  schema (400 otherwise), stored, and sent verbatim to every socket.
//
// On connect (and on "state") the last message is sent again with its age moved on, and a show that
// is not off goes stale after 5 s without a publish (lists emptied), as the real service does.
// Before any publish the message is `no-show`. Show names follow the service: [A-Za-z0-9_-]{1,64},
// case-sensitive, no trailing slash.

import { DurableObject } from "cloudflare:workers";

export const TALLY_SHOW_NAME = /^[A-Za-z0-9_-]{1,64}$/;
export const MAX_INTERNAL_SOCKETS = 16;
const STALE_AFTER_MS = 5000;
const MAX_PUBLISH_BYTES = 16 * 1024;
const MAX_PIN = 99_999_999;
const MAX_PINS = 512;
const STATUSES = new Set(["live", "no-core", "no-meeting", "off", "stale", "no-show"]);
const KEYS = ["ageMs", "known", "preview", "program", "status", "v"];

export type TallyMessage = { v: 1; status: string; program: number[]; preview: number[]; known: number[]; ageMs: number };

const pinListOk = (v: unknown): v is number[] =>
  Array.isArray(v) && v.length <= MAX_PINS && v.every((n, i) => Number.isInteger(n) && n >= 0 && n <= MAX_PIN && (i === 0 || (v[i - 1] as number) < n));

/** The tally service's internal message schema (validateInternalMessage): null when valid. */
export function tallyMessageError(m: unknown): string | null {
  if (m === null || typeof m !== "object" || Array.isArray(m)) return "message must be an object";
  const o = m as Record<string, unknown>;
  const keys = Object.keys(o).sort();
  if (keys.length !== KEYS.length || keys.some((k, i) => k !== KEYS[i])) return `keys must be ${KEYS.join(", ")}`;
  if (o.v !== 1) return "v must be 1";
  if (typeof o.status !== "string" || !STATUSES.has(o.status)) return "unknown status";
  for (const name of ["program", "preview", "known"]) {
    const list = o[name];
    if (!pinListOk(list)) return `${name} must be ascending integers 0..${MAX_PIN}`;
    if (o.status !== "live" && list.length > 0) return `${name} must be empty unless live`;
  }
  if (!Number.isInteger(o.ageMs) || (o.ageMs as number) < 0) return "ageMs must be a non-negative integer";
  return null;
}

const json = (status: number, body: unknown, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store", ...headers } });

type Stored = { msg: TallyMessage; at: number };

export class FakeTallyShow extends DurableObject {
  private last: Stored | null | undefined = undefined;

  private async load(): Promise<Stored | null> {
    if (this.last === undefined) this.last = (await this.ctx.storage.get<Stored>("last")) ?? null;
    return this.last;
  }

  /** The message a new or asking socket gets now. */
  private async current(): Promise<TallyMessage> {
    const last = await this.load();
    if (!last) return { v: 1, status: "no-show", program: [], preview: [], known: [], ageMs: 0 };
    const ageMs = last.msg.ageMs + Math.max(0, Date.now() - last.at);
    const live = last.msg.status !== "off" && last.msg.status !== "no-show";
    if (live && ageMs > STALE_AFTER_MS) return { v: 1, status: "stale", program: [], preview: [], known: [], ageMs };
    return { ...last.msg, ageMs };
  }

  override async fetch(req: Request): Promise<Response> {
    const path = new URL(req.url).pathname;
    if (path === "/watch-all") {
      if (this.ctx.getWebSockets().length >= MAX_INTERNAL_SOCKETS) return json(429, { error: "too many internal sockets for this show" }, { "retry-after": "30" });
      const [client, server] = Object.values(new WebSocketPair()) as [WebSocket, WebSocket];
      this.ctx.acceptWebSocket(server);
      server.send(JSON.stringify(await this.current()));
      return new Response(null, { status: 101, webSocket: client });
    }
    if (path === "/publish") {
      const text = await req.text();
      const msg = JSON.parse(text) as TallyMessage;
      this.last = { msg, at: Date.now() };
      await this.ctx.storage.put("last", this.last);
      for (const ws of this.ctx.getWebSockets()) {
        try {
          ws.send(text);
        } catch {
          // A socket closing meanwhile.
        }
      }
      return json(200, { sockets: this.ctx.getWebSockets().length });
    }
    return json(404, { error: "not found" });
  }

  override async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    if (message === "state") ws.send(JSON.stringify(await this.current()));
  }

  override async webSocketClose(ws: WebSocket, code: number): Promise<void> {
    try {
      ws.close(code === 1005 ? 1000 : code, "closed");
    } catch {
      // Already closed.
    }
  }
}

/** /tally/<show>/(watch-all|publish) on the harness, for the show's fake tally object. */
export async function handleFakeTally(req: Request, ns: DurableObjectNamespace<FakeTallyShow>, show: string, action: string): Promise<Response> {
  if (!TALLY_SHOW_NAME.test(show)) return json(404, { error: "not found" });
  const stub = ns.get(ns.idFromName(show));
  if (action === "watch-all") {
    if (req.method !== "GET") return json(405, { error: "method not allowed" });
    if ((req.headers.get("upgrade") ?? "").toLowerCase() !== "websocket") return json(426, { error: "expected a WebSocket upgrade" });
    return stub.fetch(new Request("https://fake-tally/watch-all", req));
  }
  if (action === "publish") {
    if (req.method !== "POST") return json(405, { error: "method not allowed" });
    const text = await req.text();
    if (text.length > MAX_PUBLISH_BYTES) return json(413, { error: "too large" });
    let body: unknown;
    try {
      body = JSON.parse(text);
    } catch {
      return json(400, { error: "bad json" });
    }
    const error = tallyMessageError(body);
    if (error) return json(400, { error });
    return stub.fetch("https://fake-tally/publish", { method: "POST", body: text });
  }
  return json(404, { error: "not found" });
}
