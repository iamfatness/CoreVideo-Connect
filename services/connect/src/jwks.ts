// Keys: Connect's own published JWKS, and the platform JWKS used to verify person access tokens.

import { type Jwks } from "./platform-verify";
import { publicJwk, type SigningKey } from "./sign";
import { json } from "./http";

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

/**
 * Fetches and caches the platform JWKS (PLATFORM_JWKS_URL, https only). One cache per isolate: the
 * keys are public and identical for every request, so this is not request state. A failed refresh
 * keeps serving the last good set until it is an hour old; with no good set, joins answer 503. A
 * failed fetch is not retried for 30 s.
 */
export class PlatformJwksCache {
  private cached: { jwks: Jwks; at: number } | null = null;
  /** After a failed fetch, no new fetch before this time (ms): bad tokens cannot drive a fetch storm. */
  private retryAt = 0;

  constructor(private readonly url: string) {}

  async get(): Promise<Jwks> {
    const now = Date.now();
    if (this.cached && now - this.cached.at < TTL_MS) return this.cached.jwks;
    if (now < this.retryAt) {
      if (this.cached && now - this.cached.at < 60 * 60_000) return this.cached.jwks;
      throw new Error("platform JWKS fetch failed recently");
    }
    // No shared in-flight promise: a Workers request must not await I/O started by another request.
    try {
      const jwks = await this.fetchJwks();
      this.cached = { jwks, at: Date.now() };
      return jwks;
    } catch (e) {
      this.retryAt = Date.now() + RETRY_MS;
      if (this.cached && now - this.cached.at < 60 * 60_000) return this.cached.jwks;
      throw e;
    }
  }

  private async fetchJwks(): Promise<Jwks> {
    const u = new URL(this.url);
    if (u.protocol !== "https:") throw new Error("PLATFORM_JWKS_URL must be https");
    const res = await fetch(u, { redirect: "manual", signal: AbortSignal.timeout(FETCH_TIMEOUT_MS), headers: { accept: "application/json" } });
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
    const v = JSON.parse(text) as unknown;
    if (!v || typeof v !== "object" || !Array.isArray((v as { keys?: unknown }).keys)) throw new Error("platform JWKS malformed");
    const keys = (v as { keys: unknown[] }).keys;
    if (keys.length === 0 || keys.length > MAX_KEYS) throw new Error("platform JWKS key count");
    // Entries are checked by the vendored verifier when looked up by kid; a private key here means
    // the platform published its signing key, so the whole set is refused.
    if (keys.some((k) => !k || typeof k !== "object" || Object.hasOwn(k, "d"))) throw new Error("platform JWKS malformed");
    return v as Jwks;
  }
}
