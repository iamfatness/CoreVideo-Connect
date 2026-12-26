// Mixer nodes and the Worker (plan "Shared interfaces", Node <-> Worker):
//   POST /internal/nodes/bootstrap {code}       -> {node_id, secret, turn_secret}   (code single use, 10 min, hash only)
//   POST /internal/nodes/:id/report             Bearer <node secret>, every 10 s
//   GET  /internal/shows/:id/config|version     Bearer <node secret>, only shows placed on that node
//   Worker -> node: POST https://n-<id>.<domain>/internal/drain | /internal/undrain, Bearer <node secret>
//
// A node secret is HMAC-SHA256(NODE_SECRET_KEY, node id): the Worker can present it to the node
// (drain) without storing it, and D1 holds only its SHA-256.

import { codeHash, GUEST_CODE } from "../ids";
import { bearer, fail, HttpError, isObjectWith, json, MIN_SECRET_LEN, readJson, requireSecret } from "../http";
import { SHOW_ID } from "../sign";
import type { Ctx } from "../index";

/** A node id: 16 lower-case base32 characters (80 random bits); its DNS label is `n-<id>`. */
export const NODE_ID = /^[a-z2-7]{16}$/;
/** Bootstrap code life, seconds. */
export const BOOTSTRAP_TTL_S = 600;

const enc = new TextEncoder();

function b64url(bytes: ArrayBuffer): string {
  let s = "";
  for (const b of new Uint8Array(bytes)) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/** Thrown when NODE_SECRET_KEY is missing or short: no node secret can be issued or checked. */
export class NodeKeyError extends Error {}

/** The node's bearer secret (43 base64url characters). */
export async function nodeSecret(key: string | undefined, nodeId: string): Promise<string> {
  if (typeof key !== "string" || key.length < MIN_SECRET_LEN) throw new NodeKeyError("NODE_SECRET_KEY missing or shorter than 32 characters");
  if (!NODE_ID.test(nodeId)) throw new Error("not a node id");
  const k = await crypto.subtle.importKey("raw", enc.encode(key), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return b64url(await crypto.subtle.sign("HMAC", k, enc.encode(`corevideo-connect node secret v1:${nodeId}`)));
}

/**
 * The node's coturn shared secret (43 base64url characters; src/turn.ts mints TURN credentials
 * with it). Derived like the node secret, under its own label, so neither reveals the other.
 */
export async function turnSecret(key: string | undefined, nodeId: string): Promise<string> {
  if (typeof key !== "string" || key.length < MIN_SECRET_LEN) throw new NodeKeyError("NODE_SECRET_KEY missing or shorter than 32 characters");
  if (!NODE_ID.test(nodeId)) throw new Error("not a node id");
  const k = await crypto.subtle.importKey("raw", enc.encode(key), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return b64url(await crypto.subtle.sign("HMAC", k, enc.encode(`corevideo-connect turn secret v1:${nodeId}`)));
}

/** SHA-256 of a secret, lower-case hex (what D1 stores). */
export const secretHash = codeHash;

async function hashBytes(s: string): Promise<ArrayBuffer> {
  return crypto.subtle.digest("SHA-256", enc.encode(s));
}

function hexBytes(h: string): ArrayBuffer {
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i++) out[i] = parseInt(h.slice(i * 2, i * 2 + 2), 16) || 0;
  return out.buffer;
}

const DUMMY_HASH = "0".repeat(64);

export type NodeRef = { id: string; name: string };
export type DrainAnswer = { drained: true } | { drained: false; sessions: number | null };

/** Worker -> node calls. */
export interface NodeClient {
  /** `{drained: true}` only when the node said exactly that (it then refuses new joins). */
  drain(n: NodeRef): Promise<DrainAnswer>;
  /** True when the node confirmed (200). */
  undrain(n: NodeRef): Promise<boolean>;
}

const NODE_CALL_TIMEOUT_MS = 5000;

export class HttpNodeClient implements NodeClient {
  constructor(
    private readonly f: typeof fetch,
    private readonly secretFor: (nodeId: string) => Promise<string>,
  ) {}

  private async post(n: NodeRef, path: string): Promise<Response> {
    return this.f(`https://${n.name}${path}`, {
      method: "POST",
      headers: { authorization: `Bearer ${await this.secretFor(n.id)}`, "content-type": "application/json" },
      body: "{}",
      redirect: "manual",
      signal: AbortSignal.timeout(NODE_CALL_TIMEOUT_MS),
    });
  }

  async drain(n: NodeRef): Promise<DrainAnswer> {
    let res: Response;
    try {
      res = await this.post(n, "/internal/drain");
    } catch {
      return { drained: false, sessions: null };
    }
    let body: unknown = null;
    try {
      const text = await res.text();
      if (text.length <= 4096) body = JSON.parse(text);
    } catch {
      body = null;
    }
    // Exactly 200 {drained: true}; anything else (409, 5xx, redirects, other bodies) is not drained.
    if (res.status === 200 && isObjectWith(body, ["drained"]) && body.drained === true) return { drained: true };
    const sessions = isObjectWith(body, ["sessions"]) && Number.isInteger(body.sessions) ? (body.sessions as number) : null;
    return { drained: false, sessions };
  }

  async undrain(n: NodeRef): Promise<boolean> {
    try {
      const res = await this.post(n, "/internal/undrain");
      await res.body?.cancel();
      return res.status === 200;
    } catch {
      return false;
    }
  }
}

// ---- node authentication ----

export type AuthedNode = { id: string; region: string; state: string };

/** The non-terminated node whose secret is presented, or null. */
async function nodeBySecret(db: D1Database, presented: string): Promise<AuthedNode | null> {
  return db
    .prepare("SELECT id, region, state FROM nodes WHERE secret_hash = ?1 AND state != 'terminated'")
    .bind(await secretHash(presented))
    .first<AuthedNode>();
}

/** Bearer secret of node `id` (constant-time against its stored hash), else 401. */
export async function requireNode(req: Request, c: Ctx, id: string): Promise<AuthedNode> {
  const presented = bearer(req);
  const row = NODE_ID.test(id)
    ? await c.env.DB.prepare("SELECT id, region, state, secret_hash FROM nodes WHERE id = ?1").bind(id).first<AuthedNode & { secret_hash: string | null }>()
    : null;
  const stored = row?.secret_hash ?? DUMMY_HASH;
  const ok = crypto.subtle.timingSafeEqual(await hashBytes(presented ?? ""), hexBytes(stored));
  if (!ok || presented === null || !row || row.secret_hash === null || row.state === "terminated") throw new HttpError(401, "unauthorized");
  return { id: row.id, region: row.region, state: row.state };
}

/**
 * Authorizes a node read of show `show`: a node secret may read only a show live on that node
 * (403 otherwise). The static NODE_SECRET (Task 8) reads any show, and only while STATIC_NODE_URL
 * is set (local dev and e2e); in capacity mode it is refused.
 */
export async function requireShowReader(req: Request, c: Ctx, show: string): Promise<void> {
  const presented = bearer(req);
  if (presented !== null) {
    const node = await nodeBySecret(c.env.DB, presented);
    if (node) {
      if (!SHOW_ID.test(show)) throw new HttpError(403, "forbidden");
      const live = await c.env.DB.prepare("SELECT 1 AS ok FROM placements WHERE show_id = ?1 AND node_id = ?2 AND ended_at IS NULL")
        .bind(show, node.id)
        .first();
      if (!live) throw new HttpError(403, "forbidden");
      return;
    }
  }
  if (c.env.STATIC_NODE_URL) {
    await requireSecret(req, c.env.NODE_SECRET, "NODE_SECRET");
    return;
  }
  throw new HttpError(401, "unauthorized");
}

// ---- bootstrap ----

/** Capabilities a node image may declare at bootstrap that this Worker acts on. */
export const NODE_CAPS = { turns443: "turns_443" } as const;
const CAP = /^[a-z0-9_]{1,32}$/;
const MAX_CAPS = 16;

/**
 * POST /internal/nodes/bootstrap {code, caps?} -> {node_id, secret, turn_secret}. `caps` lists what
 * the node's image serves beyond the base (infra/node/boot.sh): `turns_443` = TURN over TLS on its
 * 443 front. Unknown names are ignored (a newer image on this Worker); a malformed list is 400
 * before the code is claimed, so the node can retry without it.
 */
export async function bootstrapNode(req: Request, c: Ctx): Promise<Response> {
  const body = await readJson(req, 1024);
  if (!isObjectWith(body, ["code", "caps"]) || typeof body.code !== "string") throw new HttpError(400, "body");
  const caps = body.caps ?? [];
  if (!Array.isArray(caps) || caps.length > MAX_CAPS || !caps.every((x) => typeof x === "string" && CAP.test(x))) throw new HttpError(400, "body");
  const turns443 = caps.includes(NODE_CAPS.turns443) ? 1 : 0;
  const code = body.code.toLowerCase();
  if (!GUEST_CODE.test(code)) return fail(401, "invalid_code");
  const now = c.deps.now();
  // Refuse before claiming when no secret can be issued, so a misconfigured Worker does not burn
  // the node's only code.
  const key = c.env.NODE_SECRET_KEY;
  if (typeof key !== "string" || key.length < MIN_SECRET_LEN) throw new NodeKeyError("NODE_SECRET_KEY missing or shorter than 32 characters");
  // Single use: one conditional UPDATE claims the code; a second exchange finds it used.
  const claimed = await c.env.DB.prepare(
    `UPDATE node_bootstrap SET used = 1
     WHERE code_hash = ?1 AND used = 0 AND expires_at > ?2
       AND EXISTS (SELECT 1 FROM nodes n WHERE n.id = node_bootstrap.node_id AND n.state != 'terminated' AND n.secret_hash IS NULL)
     RETURNING node_id`,
  )
    .bind(await codeHash(code), now)
    .first<{ node_id: string }>();
  if (!claimed) return fail(401, "invalid_code");
  const secret = await nodeSecret(c.env.NODE_SECRET_KEY, claimed.node_id);
  const set = await c.env.DB.prepare("UPDATE nodes SET secret_hash = ?2, turns_443 = ?3 WHERE id = ?1 AND secret_hash IS NULL AND state != 'terminated'")
    .bind(claimed.node_id, await secretHash(secret), turns443)
    .run();
  if (set.meta.changes !== 1) return fail(401, "invalid_code");
  return json(200, { node_id: claimed.node_id, secret, turn_secret: await turnSecret(key, claimed.node_id) });
}

// ---- reports ----

export type NodeReport = { sessions: Record<string, number>; overruns_per_min: number; cpu: number };

const MAX_SHOWS_PER_REPORT = 1000;
const MAX_SESSIONS = 100_000;

export function parseReport(v: unknown): NodeReport {
  if (!isObjectWith(v, ["sessions", "overruns_per_min", "cpu"])) throw new HttpError(400, "body");
  const { sessions, overruns_per_min, cpu } = v;
  if (!sessions || typeof sessions !== "object" || Array.isArray(sessions)) throw new HttpError(400, "body");
  const entries = Object.entries(sessions as Record<string, unknown>);
  if (entries.length > MAX_SHOWS_PER_REPORT) throw new HttpError(400, "body");
  const out: Record<string, number> = {};
  for (const [show, n] of entries) {
    if (!SHOW_ID.test(show) || !Number.isInteger(n) || (n as number) < 0 || (n as number) > MAX_SESSIONS) throw new HttpError(400, "body");
    if ((n as number) > 0) out[show] = n as number;
  }
  const num = (x: unknown) => typeof x === "number" && Number.isFinite(x) && x >= 0 && x <= 1e9;
  if (!num(overruns_per_min) || !num(cpu)) throw new HttpError(400, "body");
  return { sessions: out, overruns_per_min: overruns_per_min as number, cpu: cpu as number };
}

/** POST /internal/nodes/:id/report. */
export async function nodeReport(req: Request, id: string, c: Ctx): Promise<Response> {
  const node = await requireNode(req, c, id);
  const rep = parseReport(await readJson(req, 64 * 1024));
  const ok = await c.deps.allocator(node.region).report(node.id, rep, c.deps.now());
  return ok ? json(200, { ok: true }) : fail(401, "unauthorized");
}
