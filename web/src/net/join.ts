// Guest join through the Connect Worker (services/connect src/guest.ts): POST /api/guest {code, name}
// -> 200 {node, token, ice} | 202 {status: "starting", retry_after_s} | 503 {status: "at_capacity"} |
// 404 | 409 | 429 (retry-after). The code comes from the link's fragment and travels only in the body.
// A 200 also carries `rejoin` (bound to this link, member and name, 12 h), kept per tab in
// sessionStorage under the code; every later placement for that code posts {code, rejoin}, which
// never spends a use (reconnects, a draining node, a reload). `ice` (RTCIceServer[]) is the node's
// TURN relay with short-lived credentials (services/connect src/turn.ts), given to the
// RTCPeerConnection; the static node of local dev answers [].

import { SessionError } from "./session";

/** A node that is still starting is retried for this long, then the join gives up. */
export const GIVE_UP_MS = 180_000;
/** Used when a 429 carries no usable retry-after. */
const DEFAULT_RETRY_AFTER_S = 60;

export type Placement = { node: string; token: string; ice: RTCIceServer[] };

/**
 * The join answer's `ice`, kept only as far as it is well formed: entries with turn:/turns:/stun:
 * URLs and string credentials. Anything else (absent, malformed) is dropped, which only costs the
 * relay fallback, never the join.
 */
export function parseIce(v: unknown): RTCIceServer[] {
  if (!Array.isArray(v)) return [];
  const out: RTCIceServer[] = [];
  for (const e of v) {
    if (!e || typeof e !== "object") continue;
    const { urls, username, credential } = e as Record<string, unknown>;
    const list = typeof urls === "string" ? [urls] : Array.isArray(urls) ? urls : [];
    const good = list.filter((u): u is string => typeof u === "string" && /^(turns?|stun):[^\s]+$/.test(u));
    if (good.length === 0) continue;
    if ((username !== undefined && typeof username !== "string") || (credential !== undefined && typeof credential !== "string")) continue;
    out.push({ urls: good, ...(username !== undefined ? { username } : {}), ...(credential !== undefined ? { credential } : {}) });
  }
  return out;
}

export type JoinStatus =
  | { kind: "requesting" }
  | { kind: "starting"; since: number }
  | { kind: "rate_limited"; until: number };

export type JoinFailureReason =
  | "not_started"
  | "at_capacity"
  | "link_invalid"
  | "link_used_up"
  | "name_refused"
  | "server_error"
  | "network"
  /** Signed-in join: the session is gone (401). */
  | "signed_out"
  /** Signed-in join: not (or no longer) on the show's crew (403). */
  | "not_on_show";

export class JoinFailure extends Error {
  constructor(readonly reason: JoinFailureReason) {
    super(reason);
    this.name = "JoinFailure";
  }
}

/** Where a tab keeps its rejoin credential, per guest code. */
export type RejoinStore = {
  get: (code: string) => string | null;
  set: (code: string, rejoin: string) => void;
  clear: (code: string) => void;
};

export function memoryRejoinStore(): RejoinStore {
  const m = new Map<string, string>();
  return { get: (c) => m.get(c) ?? null, set: (c, v) => void m.set(c, v), clear: (c) => void m.delete(c) };
}

/** sessionStorage (this tab only); falls back to memory where storage is blocked. */
export function sessionRejoinStore(): RejoinStore {
  const mem = memoryRejoinStore();
  const key = (c: string) => `connect.rejoin.${c}`;
  return {
    get: (c) => {
      try {
        return sessionStorage.getItem(key(c)) ?? mem.get(c);
      } catch {
        return mem.get(c);
      }
    },
    set: (c, v) => {
      mem.set(c, v);
      try {
        sessionStorage.setItem(key(c), v);
      } catch {
        /* memory copy kept */
      }
    },
    clear: (c) => {
      mem.clear(c);
      try {
        sessionStorage.removeItem(key(c));
      } catch {
        /* nothing stored */
      }
    },
  };
}

export type PlaceDeps = {
  fetch: (url: string, init: RequestInit) => Promise<Response>;
  sleep: (ms: number) => Promise<void>;
  now: () => number;
  onStatus: (s: JoinStatus) => void;
  rejoin: RejoinStore;
};

const tabRejoins = typeof sessionStorage === "undefined" ? memoryRejoinStore() : sessionRejoinStore();

export const browserPlaceDeps = (onStatus: (s: JoinStatus) => void): PlaceDeps => ({
  fetch: (url, init) => fetch(url, init),
  sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
  now: () => Date.now(),
  onStatus,
  rejoin: tabRejoins,
});

const positive = (v: unknown, fallback: number): number => (typeof v === "number" && Number.isFinite(v) && v > 0 ? v : fallback);

/**
 * Asks the Worker for a node and a join token, waiting out a starting node and rate limits. With a
 * stored rejoin credential for `code` it rejoins (no use spent); if the Worker refuses it, a `fresh`
 * join (the person pressed Join) falls back to the name, a re-placement fails as `link_invalid`.
 */
export async function placeGuest(code: string, name: string, d: PlaceDeps, opts: { fresh?: boolean } = {}): Promise<Placement> {
  const fresh = opts.fresh ?? true;
  const start = d.now();
  let startingSince: number | null = null;
  let rejoin = d.rejoin.get(code);
  d.onStatus({ kind: "requesting" });
  for (;;) {
    let res: Response;
    try {
      res = await d.fetch("/api/guest", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(rejoin ? { code, rejoin } : { code, name }),
      });
    } catch {
      throw new JoinFailure("network");
    }
    const body: unknown = await res.json().catch(() => null);
    const b = (body ?? {}) as Record<string, unknown>;
    let waitMs: number;
    switch (res.status) {
      case 200:
        if (typeof b.node !== "string" || typeof b.token !== "string") throw new JoinFailure("server_error");
        if (typeof b.rejoin === "string" && b.rejoin !== "") d.rejoin.set(code, b.rejoin);
        return { node: b.node, token: b.token, ice: parseIce(b.ice) };
      case 202:
        startingSince ??= d.now();
        d.onStatus({ kind: "starting", since: startingSince });
        waitMs = positive(b.retry_after_s, 15) * 1000;
        if (d.now() + waitMs - start > GIVE_UP_MS) throw new JoinFailure("not_started");
        break;
      case 503:
        throw new JoinFailure("at_capacity");
      case 429:
        waitMs = positive(Number(res.headers.get("retry-after")), DEFAULT_RETRY_AFTER_S) * 1000;
        if (d.now() + waitMs - start > GIVE_UP_MS) throw new JoinFailure("server_error");
        d.onStatus({ kind: "rate_limited", until: d.now() + waitMs });
        break;
      case 404:
        if (rejoin) {
          d.rejoin.clear(code);
          if (fresh) {
            rejoin = null;
            continue;
          }
        }
        throw new JoinFailure("link_invalid");
      case 409:
        throw new JoinFailure("link_used_up");
      case 400:
        throw new JoinFailure(b.error === "name" ? "name_refused" : "link_invalid");
      default:
        throw new JoinFailure("server_error");
    }
    await d.sleep(waitMs);
  }
}

/**
 * Signed-in placement (services/connect src/join.ts, session path): POST /api/join {show} with the
 * session cookie, no Authorization header. 202 / 503 at capacity / 429 as placeGuest; 401
 * signed_out; 403 not_on_show; 409 not_open (outside the join window) as not started; any other 503
 * (platform_unavailable) a server error the person can retry. Every reconnect calls this again: a
 * reconnect is a new join.
 */
export async function placeSignedIn(show: string, d: PlaceDeps): Promise<Placement> {
  const start = d.now();
  let startingSince: number | null = null;
  d.onStatus({ kind: "requesting" });
  for (;;) {
    let res: Response;
    try {
      res = await d.fetch("/api/join", {
        method: "POST",
        credentials: "same-origin",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ show }),
      });
    } catch {
      throw new JoinFailure("network");
    }
    const body: unknown = await res.json().catch(() => null);
    const b = (body ?? {}) as Record<string, unknown>;
    let waitMs: number;
    switch (res.status) {
      case 200:
        if (typeof b.node !== "string" || typeof b.token !== "string") throw new JoinFailure("server_error");
        return { node: b.node, token: b.token, ice: parseIce(b.ice) };
      case 202:
        startingSince ??= d.now();
        d.onStatus({ kind: "starting", since: startingSince });
        waitMs = positive(b.retry_after_s, 15) * 1000;
        if (d.now() + waitMs - start > GIVE_UP_MS) throw new JoinFailure("not_started");
        break;
      case 503:
        throw new JoinFailure(b.status === "at_capacity" ? "at_capacity" : "server_error");
      case 429:
        waitMs = positive(Number(res.headers.get("retry-after")), DEFAULT_RETRY_AFTER_S) * 1000;
        if (d.now() + waitMs - start > GIVE_UP_MS) throw new JoinFailure("server_error");
        d.onStatus({ kind: "rate_limited", until: d.now() + waitMs });
        break;
      case 401:
        throw new JoinFailure("signed_out");
      case 403:
        throw new JoinFailure("not_on_show");
      case 409:
        throw new JoinFailure("not_started");
      default:
        throw new JoinFailure("server_error");
    }
    await d.sleep(waitMs);
  }
}

/**
 * Places, then joins the node. A node that answers `Draining` (Review Focus 6) sends the client back
 * to the Worker once, which places the show on another node; any other refusal is final.
 */
export async function connectGuest<S>(
  place: () => Promise<Placement>,
  join: (node: string, token: string, ice: RTCIceServer[]) => Promise<S>,
): Promise<S> {
  const first = await place();
  try {
    return await join(first.node, first.token, first.ice);
  } catch (e) {
    if (!(e instanceof SessionError) || e.code !== "draining") throw e;
  }
  const again = await place();
  return join(again.node, again.token, again.ice);
}
