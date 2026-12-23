// Small HTTP helpers: JSON responses, bounded JSON bodies, bearer credentials, constant-time compare.

const NO_STORE = { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" };

export function json(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), { status, headers: { ...NO_STORE, ...headers } });
}

/** `{error: code}`. Codes are stable identifiers, never messages built from input. */
export function fail(status: number, error: string): Response {
  return json(status, { error });
}

/** Thrown by handlers to answer with `fail(status, code)`. */
export class HttpError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
  ) {
    super(code);
  }
}

/** Largest JSON body read, bytes (128 channels or one member with 128 assigns fit well under). */
export const MAX_BODY_BYTES = 64 * 1024;

/**
 * Reads a JSON request body of at most `max` bytes (`413` beyond). The content type must be
 * `application/json` (`415`); the body must be valid UTF-8 JSON (`400`).
 */
export async function readJson(req: Request, max = MAX_BODY_BYTES): Promise<unknown> {
  const type = req.headers.get("content-type") ?? "";
  if (!/^application\/json\s*(;|$)/i.test(type)) throw new HttpError(415, "content_type");
  const declared = req.headers.get("content-length");
  if (declared !== null && !(Number(declared) <= max)) throw new HttpError(413, "too_large");
  if (!req.body) throw new HttpError(400, "bad_json");
  const reader = req.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > max) {
      await reader.cancel();
      throw new HttpError(413, "too_large");
    }
    chunks.push(value);
  }
  const bytes = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) {
    bytes.set(c, at);
    at += c.byteLength;
  }
  try {
    return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    throw new HttpError(400, "bad_json");
  }
}

/** The credential of `Authorization: Bearer <token>` (exactly one space, visible ASCII), or null. */
export function bearer(req: Request): string | null {
  const h = req.headers.get("authorization");
  if (h === null) return null;
  const m = /^Bearer ([\x21-\x7e]+)$/.exec(h);
  return m ? m[1]! : null;
}

const enc = new TextEncoder();

/**
 * Constant-time secret check: both sides are hashed to SHA-256 first, so the comparison is always
 * between two 32-byte values and leaks neither content nor length.
 */
export async function secretEquals(presented: string, expected: string): Promise<boolean> {
  const [a, b] = await Promise.all([
    crypto.subtle.digest("SHA-256", enc.encode(presented)),
    crypto.subtle.digest("SHA-256", enc.encode(expected)),
  ]);
  return crypto.subtle.timingSafeEqual(a, b);
}

/** Shortest NODE_SECRET / ADMIN_KEY accepted; anything shorter disables the routes it guards. */
export const MIN_SECRET_LEN = 32;

/**
 * Checks `Authorization: Bearer <secret>` against a configured secret. A missing or short
 * configured secret is a misconfiguration (500, logged), never an open door.
 */
export async function requireSecret(req: Request, configured: string | undefined, what: string): Promise<void> {
  if (typeof configured !== "string" || configured.length < MIN_SECRET_LEN) {
    console.error(JSON.stringify({ msg: "secret missing or shorter than 32 characters; routes refused", secret: what }));
    throw new HttpError(500, "misconfigured");
  }
  const presented = bearer(req);
  // Compare even when absent, so a missing header costs the same as a wrong one.
  const ok = await secretEquals(presented ?? "", configured);
  if (!ok || presented === null) throw new HttpError(401, "unauthorized");
}

/** Strict object check: a plain object whose keys are all in `allowed`. */
export function isObjectWith(v: unknown, allowed: readonly string[]): v is Record<string, unknown> {
  return !!v && typeof v === "object" && !Array.isArray(v) && Object.keys(v).every((k) => allowed.includes(k));
}
