// Keys: Connect's own published JWKS, and the platform JWKS used to verify person access tokens.

import { type Jwks } from "./platform-verify";
import { publicJwk, type SigningKey } from "./sign";
import { json } from "./http";
import { errorLabel } from "./web/errors";

/** GET /.well-known/jwks.json: the Connect signing key's public half. */
export function connectJwksResponse(key: SigningKey): Response {
  return json(200, { keys: [publicJwk(key)] }, { "cache-control": "public, max-age=300" });
}

/** Most platform JWKS bytes read. */
const MAX_JWKS_BYTES = 64 * 1024;
/** Most keys kept from a platform JWKS. */
const MAX_KEYS = 32;
/** How long a fetched platform JWKS is used before it is fetched again, ms. */
const TTL_MS = 5 * 60_000;
const FETCH_TIMEOUT_MS = 5_000;
/** Wait after a failed fetch before trying again, ms. */
const RETRY_MS = 30_000;
/** A set stored in D1 longer ago than this is never served (seconds). */
const STORED_MAX_AGE_S = 7 * 24 * 3600;

/**
 * Fetches and caches the platform JWKS (PLATFORM_JWKS_URL, https only; dev mode: the harness's fake on loopback). One cache per isolate: the
 * keys are public and identical for every request, so this is not request state. A failed refresh
 * keeps serving the last good set until it is an hour old. A failed fetch is not retried for 30 s.
 *
 * With `db` (production): every successful fetch upserts the set into D1 `platform_jwks`, and when
 * the isolate has no usable set and Manage cannot be reached, the stored set is used while it is at
 * most 7 days old (keys rotate with overlap and each token's own exp bounds its use; signed-in joins
 * plan Review Focus 1); its age is logged.
 * Only a set that passes the same checks is stored or served. With no set anywhere, joins answer 503.
 */
export class PlatformJwksCache {
  private cached: { jwks: Jwks; at: number } | null = null;
  /** After a failed fetch, no new fetch before this time (ms): bad tokens cannot drive a fetch storm. */
  private retryAt = 0;

  private readonly loopbackHttp: boolean;
  private readonly fetcher: (u: URL, init: RequestInit) => Promise<Response>;

  /**
   * `loopbackHttp`: also accept an http URL on a loopback host (dev mode only: the dev harness's fake
   * platform, src/web/platform.ts). `fetch` is for tests only.
   */
  constructor(
    private readonly url: string,
    o: { loopbackHttp?: boolean; fetch?: (u: URL, init: RequestInit) => Promise<Response> } = {},
  ) {
    this.loopbackHttp = o.loopbackHttp === true;
    this.fetcher = o.fetch ?? ((u, init) => fetch(u, init));
  }

  async get(db?: D1Database): Promise<Jwks> {
    const now = Date.now();
    if (this.cached && now - this.cached.at < TTL_MS) return this.cached.jwks;
    if (now < this.retryAt) {
      if (this.cached && now - this.cached.at < 60 * 60_000) return this.cached.jwks;
      return this.stored(db, new Error("platform JWKS fetch failed recently"));
    }
    // No shared in-flight promise: a Workers request must not await I/O started by another request.
    let jwks: Jwks;
    try {
      jwks = await this.fetchJwks();
    } catch (e) {
      this.retryAt = Date.now() + RETRY_MS;
      if (this.cached && now - this.cached.at < 60 * 60_000) return this.cached.jwks;
      return this.stored(db, e);
    }
    this.cached = { jwks, at: Date.now() };
    if (db) {
      try {
        await db
          .prepare("INSERT INTO platform_jwks (id, jwks, fetched_at) VALUES (1, ?1, ?2) ON CONFLICT (id) DO UPDATE SET jwks = excluded.jwks, fetched_at = excluded.fetched_at")
          .bind(JSON.stringify(jwks), Math.floor(Date.now() / 1000))
          .run();
      } catch (e) {
        console.error(JSON.stringify({ msg: "platform JWKS not persisted", error: errorLabel(e) }));
      }
    }
    return jwks;
  }

  /** The set last stored in D1 (checked again), or `cause` thrown when there is none or it is bad. */
  private async stored(db: D1Database | undefined, cause: unknown): Promise<Jwks> {
    if (!db) throw cause;
    let row: { jwks: string; fetched_at: number } | null;
    try {
      row = await db.prepare("SELECT jwks, fetched_at FROM platform_jwks WHERE id = 1").first<{ jwks: string; fetched_at: number }>();
    } catch {
      throw cause;
    }
    if (row === null) throw cause;
    const age = Math.floor(Date.now() / 1000) - row.fetched_at;
    if (!(age <= STORED_MAX_AGE_S)) {
      console.error(JSON.stringify({ msg: "stored platform JWKS too old; refused", age_s: age }));
      throw cause;
    }
    try {
      const jwks = parseJwks(row.jwks);
      console.error(JSON.stringify({ msg: "platform JWKS unreachable; using the set stored in D1", age_s: age }));
      return jwks;
    } catch {
      console.error(JSON.stringify({ msg: "stored platform JWKS refused" }));
      throw cause;
    }
  }

  private async fetchJwks(): Promise<Jwks> {
    const u = new URL(this.url);
    const loopback = this.loopbackHttp && u.protocol === "http:" && ["127.0.0.1", "localhost", "[::1]"].includes(u.hostname);
    if (u.protocol !== "https:" && !loopback) throw new Error("PLATFORM_JWKS_URL must be https");
    const res = await this.fetcher(u, { redirect: "manual", signal: AbortSignal.timeout(FETCH_TIMEOUT_MS), headers: { accept: "application/json" } });
    // Redirects are not followed ("manual"): a 3xx is a failure like any other non-200.
    if (res.status !== 200 || !res.body) {
      await res.body?.cancel();
      throw new Error(`platform JWKS HTTP ${res.status}`);
    }
    const reader = res.body.getReader();
    let text = "";
    let total = 0;
    const dec = new TextDecoder("utf-8", { fatal: true });
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > MAX_JWKS_BYTES) {
        await reader.cancel();
        throw new Error("platform JWKS too large");
      }
      text += dec.decode(value, { stream: true });
    }
    text += dec.decode();
    return parseJwks(text);
  }
}

/** A platform JWKS from its JSON text, or a throw: 1 to 32 key objects, none with a private part. */
function parseJwks(text: string): Jwks {
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    throw new Error("platform JWKS malformed");
  }
  if (!v || typeof v !== "object" || !Array.isArray((v as { keys?: unknown }).keys)) throw new Error("platform JWKS malformed");
  const keys = (v as { keys: unknown[] }).keys;
  if (keys.length === 0 || keys.length > MAX_KEYS) throw new Error("platform JWKS key count");
  // Entries are checked by the vendored verifier when looked up by kid; a private key here means
  // the platform published its signing key, so the whole set is refused.
  if (keys.some((k) => !k || typeof k !== "object" || Object.hasOwn(k, "d"))) throw new Error("platform JWKS malformed");
  return v as Jwks;
}
