// Guest join through the Connect Worker (services/connect src/guest.ts): POST /api/guest {code, name}
// -> 200 {node, token} | 202 {status: "starting", retry_after_s} | 503 {status: "at_capacity"} |
// 404 | 409 | 429 (retry-after). The code comes from the link's fragment and travels only in the body.

import { SessionError } from "./session";

/** A node that is still starting is retried for this long, then the join gives up. */
export const GIVE_UP_MS = 180_000;
/** Used when a 429 carries no usable retry-after. */
const DEFAULT_RETRY_AFTER_S = 60;

export type Placement = { node: string; token: string };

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
  | "network";

export class JoinFailure extends Error {
  constructor(readonly reason: JoinFailureReason) {
    super(reason);
    this.name = "JoinFailure";
  }
}

export type PlaceDeps = {
  fetch: (url: string, init: RequestInit) => Promise<Response>;
  sleep: (ms: number) => Promise<void>;
  now: () => number;
  onStatus: (s: JoinStatus) => void;
};

export const browserPlaceDeps = (onStatus: (s: JoinStatus) => void): PlaceDeps => ({
  fetch: (url, init) => fetch(url, init),
  sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
  now: () => Date.now(),
  onStatus,
});

const positive = (v: unknown, fallback: number): number => (typeof v === "number" && Number.isFinite(v) && v > 0 ? v : fallback);

/** Asks the Worker for a node and a join token, waiting out a starting node and rate limits. */
export async function placeGuest(code: string, name: string, d: PlaceDeps): Promise<Placement> {
  const start = d.now();
  let startingSince: number | null = null;
  d.onStatus({ kind: "requesting" });
  for (;;) {
    let res: Response;
    try {
      res = await d.fetch("/api/guest", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ code, name }),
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
        return { node: b.node, token: b.token };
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
 * Places, then joins the node. A node that answers `Draining` (Review Focus 6) sends the client back
 * to the Worker once, which places the show on another node; any other refusal is final.
 */
export async function connectGuest<S>(place: () => Promise<Placement>, join: (node: string, token: string) => Promise<S>): Promise<S> {
  const first = await place();
  try {
    return await join(first.node, first.token);
  } catch (e) {
    if (!(e instanceof SessionError) || e.code !== "draining") throw e;
  }
  const again = await place();
  return join(again.node, again.token);
}
