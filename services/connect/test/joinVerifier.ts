// Test-only model of the Rust join-token verifier (crates/connect-auth/src/{lib,jws,jwks}.rs).
// sign.test.ts proves this model gives every fixture vector in tests/fixtures/join-tokens.json its
// exact expected result, then runs the Worker's minted tokens through it: so a token the Worker
// signs passes the same checks the nodes apply. It is never used by the Worker itself.

export type JoinError =
  | "Malformed"
  | "BadAlg"
  | "WrongType"
  | "UnknownKid"
  | "BadSignature"
  | "Expired"
  | "IatInFuture"
  | "BadIss"
  | "BadAud"
  | "BadClaims";

export type VerifyResult = { ok: true; claims: Record<string, unknown> } | { ok: false; error: JoinError };

const MAX_JWS_LEN = 8192;
const MAX_LIFETIME_S = 120;
const SKEW_S = 60;
const MAX_SAFE = Number.MAX_SAFE_INTEGER;
const SEGMENT = /^[A-Za-z0-9_-]+$/;

/** Strict canonical base64url (no padding, zero trailing bits), as `jws::b64url_decode`. */
export function b64urlDecodeStrict(v: string): Uint8Array<ArrayBuffer> | null {
  if (!/^[A-Za-z0-9_-]*$/.test(v) || v.length % 4 === 1) return null;
  let bin: string;
  try {
    bin = atob(v.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (v.length % 4)) % 4));
  } catch {
    return null;
  }
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  let re = "";
  for (const b of out) re += String.fromCharCode(b);
  return btoa(re).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "") === v ? out : null;
}

/**
 * Minimal strict JSON reader matching serde_json for what the verifier needs: duplicate object
 * members are an error, and each top-level number keeps its raw text (serde's `as_u64` accepts only
 * a plain non-negative integer literal, which JSON.parse cannot tell from `1.0` or `1e9`).
 */
type Parsed = { value: Record<string, unknown>; rawNumbers: Map<string, string> };

function parseStrictObject(text: string): Parsed | null {
  let i = 0;
  const rawNumbers = new Map<string, string>();
  const ws = () => {
    while (i < text.length && " \t\n\r".includes(text[i]!)) i++;
  };
  const fail = (): never => {
    throw new Error("json");
  };
  const str = (): string => {
    if (text[i] !== '"') fail();
    const start = i;
    i++;
    while (i < text.length && text[i] !== '"') {
      if (text[i] === "\\") i++;
      else if (text.charCodeAt(i) < 0x20) fail();
      i++;
    }
    if (text[i] !== '"') fail();
    i++;
    return JSON.parse(text.slice(start, i)) as string;
  };
  const value = (depth: number, topKey?: string): unknown => {
    if (depth > 64) fail();
    ws();
    const c = text[i];
    if (c === "{") {
      i++;
      const o: Record<string, unknown> = {};
      ws();
      if (text[i] === "}") {
        i++;
        return o;
      }
      for (;;) {
        ws();
        const k = str();
        if (Object.hasOwn(o, k)) fail();
        ws();
        if (text[i] !== ":") fail();
        i++;
        o[k] = value(depth + 1, depth === 0 ? k : undefined);
        ws();
        if (text[i] === ",") {
          i++;
          continue;
        }
        if (text[i] === "}") {
          i++;
          return o;
        }
        fail();
      }
    }
    if (c === "[") {
      i++;
      const a: unknown[] = [];
      ws();
      if (text[i] === "]") {
        i++;
        return a;
      }
      for (;;) {
        a.push(value(depth + 1));
        ws();
        if (text[i] === ",") {
          i++;
          continue;
        }
        if (text[i] === "]") {
          i++;
          return a;
        }
        fail();
      }
    }
    if (c === '"') return str();
    const m = /^(?:true|false|null|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)/.exec(text.slice(i));
    if (!m) fail();
    i += m![0].length;
    if (topKey !== undefined && m![0] !== "true" && m![0] !== "false" && m![0] !== "null") rawNumbers.set(topKey, m![0]);
    return JSON.parse(m![0]);
  };
  try {
    ws();
    if (text[i] !== "{") return null;
    const v = value(0) as Record<string, unknown>;
    ws();
    if (i !== text.length) return null;
    return { value: v, rawNumbers };
  } catch {
    return null;
  }
}

function decodeObject(segment: string): Parsed | null {
  const bytes = b64urlDecodeStrict(segment);
  if (!bytes) return null;
  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    return null;
  }
  return parseStrictObject(text);
}

type PublicJwk = { kty?: unknown; crv?: unknown; x?: unknown; y?: unknown; kid?: unknown; alg?: unknown; use?: unknown };

async function keyFor(jwks: { keys: PublicJwk[] }, kid: unknown): Promise<CryptoKey | null> {
  if (typeof kid !== "string") return null;
  const matches = jwks.keys.filter((k) => k.kid === kid);
  if (matches.length !== 1) return null;
  const k = matches[0]!;
  if (k.kty !== "EC" || k.crv !== "P-256") return null;
  if (k.alg !== undefined && k.alg !== "ES256") return null;
  if (k.use !== undefined && k.use !== "sig") return null;
  const coord = (v: unknown) => typeof v === "string" && v.length === 43 && b64urlDecodeStrict(v)?.byteLength === 32;
  if (!coord(k.x) || !coord(k.y)) return null;
  try {
    return await crypto.subtle.importKey(
      "jwk",
      { kty: "EC", crv: "P-256", x: k.x as string, y: k.y as string },
      { name: "ECDSA", namedCurve: "P-256" },
      false,
      ["verify"],
    );
  } catch {
    return null;
  }
}

/** Rust `char::is_whitespace` (Unicode White_Space): what `str::trim` removes. */
const RUST_WS = /^[\u0009-\u000d \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]|[\u0009-\u000d \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]$/u;
const RUST_CONTROL_OR_BIDI = /[\p{Cc}\u202a-\u202e\u2066-\u2069\u200e\u200f\u061c]/u;

function seconds(raw: string | undefined): number | null {
  if (raw === undefined || !/^(0|[1-9][0-9]*)$/.test(raw)) return null;
  const n = Number(raw);
  return n <= MAX_SAFE ? n : null;
}

function id(v: unknown, prefix: string): boolean {
  return typeof v === "string" && v.length <= 64 && v.startsWith(prefix) && /^[A-Za-z0-9_-]+$/.test(v.slice(prefix.length));
}

export function isVerifierName(v: unknown): boolean {
  if (typeof v !== "string") return false;
  const n = [...v].length;
  return n >= 1 && n <= 40 && !RUST_WS.test(v) && !RUST_CONTROL_OR_BIDI.test(v);
}

/** Verifies like `connect_auth::Verifier::verify` (without the replay set). */
export async function verifyJoinToken(token: string, jwks: { keys: PublicJwk[] }, iss: string, nowS: number): Promise<VerifyResult> {
  const bad = (error: JoinError): VerifyResult => ({ ok: false, error });
  if (token.length > MAX_JWS_LEN) return bad("Malformed");
  const parts = token.split(".");
  if (parts.length !== 3 || !parts.every((p) => SEGMENT.test(p))) return bad("Malformed");
  const [h, p, s] = parts as [string, string, string];
  const header = decodeObject(h);
  if (!header) return bad("Malformed");
  const hv = header.value;
  if (hv.alg !== "ES256") return bad("BadAlg");
  if (hv.typ !== "cj+jwt") return bad("WrongType");
  if (Object.keys(hv).some((k) => k !== "alg" && k !== "typ" && k !== "kid")) return bad("Malformed");
  const key = await keyFor(jwks, hv.kid);
  if (!key) return bad("UnknownKid");
  const sig = b64urlDecodeStrict(s);
  if (!sig || sig.byteLength !== 64) return bad("BadSignature");
  const okSig = await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, key, sig, new TextEncoder().encode(`${h}.${p}`));
  if (!okSig) return bad("BadSignature");
  const payload = decodeObject(p);
  if (!payload) return bad("Malformed");
  const c = payload.value;
  if (c.iss !== iss) return bad("BadIss");
  if (c.aud !== "connect-node") return bad("BadAud");
  const iat = typeof c.iat === "number" ? seconds(payload.rawNumbers.get("iat")) : null;
  const exp = typeof c.exp === "number" ? seconds(payload.rawNumbers.get("exp")) : null;
  if (iat === null || exp === null) return bad("BadClaims");
  if (exp <= iat || exp - iat > MAX_LIFETIME_S) return bad("BadClaims");
  if (exp + SKEW_S <= nowS) return bad("Expired");
  if (iat > nowS + SKEW_S) return bad("IatInFuture");
  if (!id(c.sub, "mb_") || !id(c.show, "s_") || !id(c.org, "o_") || !isVerifierName(c.name)) return bad("BadClaims");
  if (typeof c.jti !== "string" || c.jti.length !== 22 || b64urlDecodeStrict(c.jti)?.byteLength !== 16) return bad("BadClaims");
  return { ok: true, claims: c };
}
