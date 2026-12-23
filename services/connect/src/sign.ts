// Connect join tokens (plan "Shared interfaces"): compact JWS, ES256 over P-256 with WebCrypto.
// Header exactly {alg:"ES256", typ:"cj+jwt", kid}; claims iss, aud, sub, show, org, name, iat,
// exp = iat + 120, jti (16 random bytes, base64url). The node verifier (crates/connect-auth) refuses
// anything else, so mintJoinToken re-checks every claim shape before signing: a bad claim is a bug
// here (500), never a token a node has to catch.

import { b64urlDecode, b64urlEncode } from "./platform-verify";
import { isTokenName } from "./names";

export const JOIN_ISS = "https://connect.corevideo.io";
export const JOIN_AUD = "connect-node";
export const JOIN_TYP = "cj+jwt";
export const JOIN_LIFETIME_S = 120;

/**
 * `x` of the committed test key (tests/fixtures/connect-test-key.jwk.json, kid connect-test-1),
 * whose private half is public. Matched on `x` alone, as connect-auth does: the negated point
 * (x, p - y) has private key n - d, which anyone can compute from the committed d.
 */
export const TEST_KEY_X = "ua5yCrP6PglOVRFHaZHG_tmk_kfWfv-bhWS3EgzYOo0";

export type SigningKey = { kid: string; x: string; y: string; privateKey: CryptoKey };

export type JoinClaims = { sub: string; show: string; org: string; name: string };

/** Thrown when the signing key cannot be used; the Worker then refuses every route. */
export class SigningKeyError extends Error {}

const enc = new TextEncoder();
const ES256 = { name: "ECDSA", hash: "SHA-256" } as const;
const KID = /^[A-Za-z0-9._-]{1,64}$/;
// Strict canonical base64url coordinate (43 characters, zero trailing bits). Load-bearing for the
// test-key guard below, which compares x as text: workerd imports non-canonical spellings of the same
// x (a different last character, or padding), so without this check such a spelling would carry the
// test key past the comparison. Pinned by sign.test.ts non_canonical_test_key_x_refused_by_the_strict_decoder.
const coord = (v: unknown): v is string => typeof v === "string" && v.length === 43 && b64urlDecode(v)?.byteLength === 32;

/**
 * Parses CONNECT_SIGNING_JWK (a private P-256 JWK with a kid) and imports it for signing. Refuses
 * the committed test key unless `allowTestKey` is exactly "1".
 */
export async function loadSigningKey(jwkText: string | undefined, allowTestKey: string | undefined): Promise<SigningKey> {
  let j: unknown;
  try {
    j = JSON.parse(jwkText ?? "");
  } catch {
    throw new SigningKeyError("CONNECT_SIGNING_JWK is not JSON");
  }
  if (!j || typeof j !== "object" || Array.isArray(j)) throw new SigningKeyError("CONNECT_SIGNING_JWK is not an object");
  const o = j as Record<string, unknown>;
  if (o.kty !== "EC" || o.crv !== "P-256" || !coord(o.x) || !coord(o.y) || !coord(o.d)) {
    throw new SigningKeyError("CONNECT_SIGNING_JWK is not a private P-256 JWK");
  }
  if (typeof o.kid !== "string" || !KID.test(o.kid)) throw new SigningKeyError("CONNECT_SIGNING_JWK has no usable kid");
  if ((o.alg !== undefined && o.alg !== "ES256") || (o.use !== undefined && o.use !== "sig")) {
    throw new SigningKeyError("CONNECT_SIGNING_JWK alg/use is not ES256/sig");
  }
  if (o.x === TEST_KEY_X && allowTestKey !== "1") {
    throw new SigningKeyError("CONNECT_SIGNING_JWK is the committed test key and ALLOW_TEST_KEY is not set");
  }
  let privateKey: CryptoKey;
  try {
    privateKey = await crypto.subtle.importKey(
      "jwk",
      { kty: "EC", crv: "P-256", x: o.x, y: o.y, d: o.d },
      { name: "ECDSA", namedCurve: "P-256" },
      false,
      ["sign"],
    );
  } catch {
    throw new SigningKeyError("CONNECT_SIGNING_JWK does not import");
  }
  // WebCrypto implementations need not check that d belongs to (x, y). Prove it does: otherwise the JWKS would publish
  // a key that verifies nothing, or the test key's d could sign behind a different x.
  const pub = await crypto.subtle.importKey("jwk", { kty: "EC", crv: "P-256", x: o.x, y: o.y }, { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
  const probe = enc.encode("corevideo-connect signing key self-check");
  const sig = await crypto.subtle.sign(ES256, privateKey, probe);
  if (!(await crypto.subtle.verify(ES256, pub, sig, probe))) throw new SigningKeyError("CONNECT_SIGNING_JWK d does not match x, y");
  return { kid: o.kid, x: o.x, y: o.y, privateKey };
}

/** The public JWKS entry for a signing key (never `d`). */
export function publicJwk(k: SigningKey) {
  return { kty: "EC", crv: "P-256", x: k.x, y: k.y, kid: k.kid, alg: "ES256", use: "sig" } as const;
}

/** Platform ids: `<prefix>_` + 16 base64url characters. */
export const SHOW_ID = /^s_[A-Za-z0-9_-]{16}$/;
export const ORG_ID = /^o_[A-Za-z0-9_-]{16}$/;
/** Member ids: `mb_` + 16 lower-case base32 characters. */
export const MEMBER_ID = /^mb_[a-z2-7]{16}$/;

/**
 * Signs a join token for `claims` at `now` (Unix seconds). `jti` is 16 fresh random bytes unless a
 * test passes one. Throws if any claim is out of the verifier's shape.
 */
export async function mintJoinToken(key: SigningKey, claims: JoinClaims, o: { now: number; jti?: string }): Promise<string> {
  const { sub, show, org, name } = claims;
  if (!MEMBER_ID.test(sub) || !SHOW_ID.test(show) || !ORG_ID.test(org) || !isTokenName(name)) {
    throw new Error("join token claims out of shape");
  }
  if (!Number.isSafeInteger(o.now) || o.now < 0 || !Number.isSafeInteger(o.now + JOIN_LIFETIME_S)) throw new Error("bad clock");
  const jti = o.jti ?? b64urlEncode(crypto.getRandomValues(new Uint8Array(16)));
  if (jti.length !== 22 || b64urlDecode(jti)?.byteLength !== 16) throw new Error("bad jti");
  // Member order matches connect-auth's fixture builder, so the fixture `valid` vector's header and
  // payload are reproduced byte for byte (sign.test.ts).
  const header = JSON.stringify({ alg: "ES256", typ: JOIN_TYP, kid: key.kid });
  const payload = JSON.stringify({ iss: JOIN_ISS, aud: JOIN_AUD, sub, show, org, name, iat: o.now, exp: o.now + JOIN_LIFETIME_S, jti });
  const input = `${b64urlEncode(enc.encode(header))}.${b64urlEncode(enc.encode(payload))}`;
  // WebCrypto ECDSA signatures are IEEE P1363 (r || s, 64 bytes for P-256), as JWS requires.
  const sig = new Uint8Array(await crypto.subtle.sign(ES256, key.privateKey, enc.encode(input)));
  if (sig.byteLength !== 64) throw new Error("unexpected ECDSA signature length");
  return `${input}.${b64urlEncode(sig)}`;
}
