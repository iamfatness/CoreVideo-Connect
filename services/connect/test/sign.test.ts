import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { normalizeGuestName, normalizeProfileName } from "../src/names";
import { loadSigningKey, mintJoinToken, TEST_KEY_X } from "../src/sign";
import { call, CONNECT_ISS, connectJwks, testDeps } from "./helpers";
import { b64urlDecodeStrict, verifyJoinToken } from "./joinVerifier";

type Vectors = {
  aud: string;
  iss: string;
  typ: string;
  max_lifetime_s: number;
  skew_s: number;
  jwks: { keys: { kid: string; x: string; y: string }[] };
  ok_claims: { sub: string; show: string; org: string; name: string; iat: number; exp: number; jti: string };
  vectors: { name: string; expect: string; now_s: number; token: string }[];
};
const V = JSON.parse(env.TEST_JOIN_VECTORS) as Vectors;
const FIXTURE_JWK = JSON.parse(env.CONNECT_SIGNING_JWK) as JsonWebKey & { kid: string };

const segments = (t: string) => t.split(".") as [string, string, string];
const decode = (s: string) => JSON.parse(new TextDecoder().decode(b64urlDecodeStrict(s)!)) as Record<string, unknown>;

describe("fixture vectors and the signer agree", () => {
  it("test_verifier_model_matches_every_fixture_vector", async () => {
    expect(V.vectors.length).toBe(85);
    const mismatches: string[] = [];
    for (const v of V.vectors) {
      const r = await verifyJoinToken(v.token, V.jwks, V.iss, v.now_s);
      const got = r.ok ? "ok" : r.error;
      if (got !== v.expect) mismatches.push(`${v.name}: expected ${v.expect}, got ${got}`);
    }
    expect(mismatches).toEqual([]);
  });

  it("fixture_constants_match_the_signer", async () => {
    const key = await loadSigningKey(env.CONNECT_SIGNING_JWK, "1");
    expect(V.iss).toBe(CONNECT_ISS);
    expect(V.aud).toBe("connect-node");
    expect(V.typ).toBe("cj+jwt");
    expect(V.max_lifetime_s).toBe(120);
    expect(TEST_KEY_X).toBe(V.jwks.keys[0]!.x);
    expect(key.kid).toBe(V.jwks.keys[0]!.kid);
  });

  it("minting_the_ok_claims_reproduces_the_valid_vector_header_and_payload_bytes", async () => {
    const key = await loadSigningKey(env.CONNECT_SIGNING_JWK, "1");
    const c = V.ok_claims;
    const token = await mintJoinToken(key, { sub: c.sub, show: c.show, org: c.org, name: c.name }, { now: c.iat, jti: c.jti });
    const valid = V.vectors.find((v) => v.name === "valid")!;
    const [h, p] = segments(token);
    const [vh, vp] = segments(valid.token);
    expect(h).toBe(vh);
    expect(p).toBe(vp);
    // Signatures are randomized (WebCrypto), so compare by verifying.
    expect(await verifyJoinToken(token, V.jwks, V.iss, valid.now_s)).toMatchObject({ ok: true });
  });

  it("minted_token_has_every_claim_shape_the_verifier_enforces", async () => {
    const key = await loadSigningKey(env.CONNECT_SIGNING_JWK, "1");
    const now = 1_900_000_000;
    const token = await mintJoinToken(
      key,
      { sub: "mb_abcdefghijklmnop", show: "s_Qm9vdGhTaG93SWQx", org: "o_T3JnSWRGaXh0dXJl", name: "Cam\u00e9ra 3" },
      { now },
    );
    const [h, p, s] = segments(token);
    expect(decode(h)).toEqual({ alg: "ES256", typ: "cj+jwt", kid: "connect-test-1" });
    expect(Object.keys(decode(h))).toEqual(["alg", "typ", "kid"]);
    const c = decode(p);
    expect(Object.keys(c)).toEqual(["iss", "aud", "sub", "show", "org", "name", "iat", "exp", "jti"]);
    expect(c.iss).toBe("https://connect.corevideo.io");
    expect(c.aud).toBe("connect-node");
    expect(c.iat).toBe(now);
    expect(c.exp).toBe(now + 120);
    expect(Number.isSafeInteger(c.iat) && Number.isSafeInteger(c.exp)).toBe(true);
    // Integer NumericDates in the raw JSON, no fraction or exponent.
    const raw = new TextDecoder().decode(b64urlDecodeStrict(p)!);
    expect(raw).toContain(`"iat":${now},`);
    expect(raw).toContain(`"exp":${now + 120},`);
    expect(typeof c.jti).toBe("string");
    expect(c.jti as string).toMatch(/^[A-Za-z0-9_-]{22}$/);
    expect(b64urlDecodeStrict(c.jti as string)!.byteLength).toBe(16);
    expect(b64urlDecodeStrict(s)!.byteLength).toBe(64); // IEEE P1363 r||s
    expect(await verifyJoinToken(token, V.jwks, V.iss, now + 10)).toMatchObject({ ok: true });
    // Life is exactly 120 s: expired once now >= exp + 60.
    expect(await verifyJoinToken(token, V.jwks, V.iss, now + 180)).toEqual({ ok: false, error: "Expired" });
  });

  it("jti_is_fresh_per_token", async () => {
    const key = await loadSigningKey(env.CONNECT_SIGNING_JWK, "1");
    const claims = { sub: "mb_abcdefghijklmnop", show: "s_Qm9vdGhTaG93SWQx", org: "o_T3JnSWRGaXh0dXJl", name: "A" };
    const jtis = new Set<unknown>();
    for (let i = 0; i < 20; i++) jtis.add(decode(segments(await mintJoinToken(key, claims, { now: 1 }))[1]).jti);
    expect(jtis.size).toBe(20);
  });

  it("signer_refuses_claims_the_verifier_would_refuse", async () => {
    const key = await loadSigningKey(env.CONNECT_SIGNING_JWK, "1");
    const good = { sub: "mb_abcdefghijklmnop", show: "s_Qm9vdGhTaG93SWQx", org: "o_T3JnSWRGaXh0dXJl", name: "A" };
    for (const bad of [
      { ...good, sub: "p_abcdefghijklmnop" },
      { ...good, show: "x_Qm9vdGhTaG93SWQx" },
      { ...good, org: "o_bad/chars" },
      { ...good, name: "" },
      { ...good, name: " padded" },
      { ...good, name: "a".repeat(41) },
      { ...good, name: "line\nbreak" },
      { ...good, name: "\u202eevil" },
    ]) {
      await expect(mintJoinToken(key, bad, { now: 1 })).rejects.toThrow();
    }
    await expect(mintJoinToken(key, good, { now: 1, jti: "short" })).rejects.toThrow();
  });

  it("jwks_publishes_only_the_public_key", async () => {
    const res = await call(testDeps(), "/.well-known/jwks.json");
    expect(res.status).toBe(200);
    const body = await res.json();
    expect(body).toEqual({
      keys: [{ kty: "EC", crv: "P-256", x: FIXTURE_JWK.x, y: FIXTURE_JWK.y, kid: "connect-test-1", alg: "ES256", use: "sig" }],
    });
    expect(JSON.stringify(body)).not.toContain(FIXTURE_JWK.d!);
  });
});

describe("test key guard", () => {
  const routes: [string, RequestInit][] = [
    ["/.well-known/jwks.json", {}],
    ["/api/guest", { method: "POST", body: "{}" }],
    ["/api/join", { method: "POST", body: "{}" }],
    ["/internal/shows/s_Qm9vdGhTaG93SWQx/version", {}],
    ["/api/admin/shows/s_Qm9vdGhTaG93SWQx", { method: "PUT", body: "{}" }],
    ["/nope", {}],
  ];

  it("test_key_refused_on_every_route_without_allow_test_key", async () => {
    for (const [path, init] of routes) {
      const res = await call(testDeps(), path, init, { ALLOW_TEST_KEY: undefined });
      expect(res.status, path).toBe(500);
      expect(await res.json()).toEqual({ error: "misconfigured" });
    }
  });

  it("allow_test_key_must_be_exactly_1", async () => {
    for (const v of ["0", "true", "yes", " 1", ""]) {
      const res = await call(testDeps(), "/.well-known/jwks.json", {}, { ALLOW_TEST_KEY: v });
      expect(res.status, v).toBe(500);
    }
  });

  it("negated_test_point_also_refused", async () => {
    // (x, p - y) is the point of private key n - d: anyone can sign with it too.
    const p = BigInt("0xffffffff00000001000000000000000000000000ffffffffffffffffffffffff");
    const y = BigInt("0x" + [...b64urlDecodeStrict(FIXTURE_JWK.y!)!].map((b) => b.toString(16).padStart(2, "0")).join(""));
    const ny = (p - y).toString(16).padStart(64, "0");
    const bytes = new Uint8Array(32);
    for (let i = 0; i < 32; i++) bytes[i] = parseInt(ny.slice(i * 2, i * 2 + 2), 16);
    let bin = "";
    for (const b of bytes) bin += String.fromCharCode(b);
    const negY = btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
    const jwk = JSON.stringify({ ...FIXTURE_JWK, y: negY, kid: "other" });
    const res = await call(testDeps(), "/.well-known/jwks.json", {}, { CONNECT_SIGNING_JWK: jwk, ALLOW_TEST_KEY: undefined });
    expect(res.status).toBe(500);
  });

  it("fresh_key_serves_without_allow_test_key", async () => {
    const pair = (await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign"])) as CryptoKeyPair;
    const jwk = (await crypto.subtle.exportKey("jwk", pair.privateKey)) as JsonWebKey;
    const signing = JSON.stringify({ kty: "EC", crv: "P-256", x: jwk.x, y: jwk.y, d: jwk.d, kid: "prod-2026-12" });
    const res = await call(testDeps(), "/.well-known/jwks.json", {}, { CONNECT_SIGNING_JWK: signing, ALLOW_TEST_KEY: undefined });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { keys: { kid: string; x: string }[] };
    expect(body.keys[0]!.kid).toBe("prod-2026-12");
    expect(body.keys[0]!.x).toBe(jwk.x);
  });

  it("test_key_d_behind_another_public_point_refused", async () => {
    // Whether import or the self-check catches the mismatch, the fixture d never signs behind a
    // published key that dodges the x comparison.
    const pair = (await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign"])) as CryptoKeyPair;
    const other = (await crypto.subtle.exportKey("jwk", pair.publicKey)) as JsonWebKey;
    const jwk = JSON.stringify({ ...FIXTURE_JWK, x: other.x, y: other.y, kid: "sneaky" });
    const res = await call(testDeps(), "/.well-known/jwks.json", {}, { CONNECT_SIGNING_JWK: jwk, ALLOW_TEST_KEY: undefined });
    expect(res.status).toBe(500);
    await expect(loadSigningKey(jwk, "1")).rejects.toThrow(/does not (import|match)/);
  });

  it("non_canonical_test_key_x_refused_by_the_strict_decoder", async () => {
    // The guard compares x as text. x's last character carries 4 data bits and 2 zero bits, so other
    // spellings decode to the same point; workerd imports them. Only the strict canonical decoder in
    // loadSigningKey (coord) stops such an x from dodging the text comparison.
    const x = FIXTURE_JWK.x!;
    const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    const alt = x.slice(0, -1) + alphabet[alphabet.indexOf(x.at(-1)!) + 1];
    expect(alt).not.toBe(x);
    const imported = await crypto.subtle
      .importKey("jwk", { kty: "EC", crv: "P-256", x: alt, y: FIXTURE_JWK.y, d: FIXTURE_JWK.d }, { name: "ECDSA", namedCurve: "P-256" }, false, ["sign"])
      .then(
        () => true,
        () => false,
      );
    expect(imported, "workerd accepts the non-canonical x; the strict decoder is load-bearing").toBe(true);
    for (const badX of [alt, x + "="]) {
      const jwk = JSON.stringify({ ...FIXTURE_JWK, x: badX, kid: "dodge" });
      const res = await call(testDeps(), "/.well-known/jwks.json", {}, { CONNECT_SIGNING_JWK: jwk, ALLOW_TEST_KEY: undefined });
      expect(res.status, badX).toBe(500);
      await expect(loadSigningKey(jwk, "1"), badX).rejects.toThrow(/not a private P-256 JWK/);
    }
  });

  it("bad_signing_jwk_is_misconfigured_everywhere", async () => {
    for (const bad of ["", "not json", JSON.stringify({ kty: "EC", crv: "P-256" }), JSON.stringify({ ...FIXTURE_JWK, kid: undefined })]) {
      const res = await call(testDeps(), "/.well-known/jwks.json", {}, { CONNECT_SIGNING_JWK: bad });
      expect(res.status).toBe(500);
    }
  });

  it("jwks_route_works_with_test_key_when_allowed", async () => {
    const keys = await connectJwks(testDeps());
    expect(keys.keys[0]!.kid).toBe("connect-test-1");
  });
});

describe("name normalization", () => {
  it("guest_names_are_trimmed_and_stripped", () => {
    expect(normalizeGuestName("  Camera 3  ")).toBe("Camera 3");
    expect(normalizeGuestName("Ca\u0000me\u0007ra")).toBe("Camera");
    expect(normalizeGuestName("\u202eevil\u202c")).toBe("evil");
    expect(normalizeGuestName("a\u2028b\u2029c")).toBe("abc");
    expect(normalizeGuestName("\ufeffName\u200b")).toBe("Name");
    expect(normalizeGuestName("x\u2066y\u2069\u200e\u200f\u061c")).toBe("xy");
    // ZWJ kept: emoji sequences survive.
    expect(normalizeGuestName("\u{1F469}\u200d\u{1F4BB}")).toBe("\u{1F469}\u200d\u{1F4BB}");
    // Stripping exposes edge whitespace, which is trimmed too.
    expect(normalizeGuestName("\u200b Bob \u200b")).toBe("Bob");
    expect(normalizeGuestName("Bob\u0085")).toBe("Bob");
  });

  it("guest_names_empty_over_40_or_ill_formed_rejected", () => {
    for (const bad of ["", "   ", "\u202e\u200b", "a".repeat(41), "\u{1F600}".repeat(41), "a\ud800b", "\udc00", 7, null, undefined, ["a"]]) {
      expect(normalizeGuestName(bad as unknown), String(bad)).toBeNull();
    }
    // 40 scalars, not 40 UTF-16 units.
    expect(normalizeGuestName("\u{1F600}".repeat(40))).toBe("\u{1F600}".repeat(40));
    expect(normalizeGuestName("\u00e9".repeat(40))).toBe("\u00e9".repeat(40));
  });

  it("invisible_only_names_rejected_or_fall_back", () => {
    // ZWJ, variation selectors, Hangul fillers, CGJ, combining marks, other default-ignorables and
    // spaces alone would show as a blank roster line.
    const blanks = ["\u200d", "\ufe0f", "\u{e0100}", "\u3164", "\u115f\u1160", "\uffa0", "\u034f", "\u0301", "\u20dd", "\u200d\u3164 \ufe0f", "\u3164\u3000\u3164", "\u180b", "\u2800"];
    for (const b of blanks) {
      expect(normalizeGuestName(b), JSON.stringify(b)).toBeNull();
      expect(normalizeProfileName(b), JSON.stringify(b)).toBe("");
    }
    // One visible scalar is enough, and the invisible ones around it are kept as typed.
    expect(normalizeGuestName("a\u200d")).toBe("a\u200d");
    expect(normalizeGuestName("e\u0301")).toBe("e\u0301");
    expect(normalizeGuestName("\u2764\ufe0f")).toBe("\u2764\ufe0f");
    expect(normalizeProfileName("\u3164Kim")).toBe("\u3164Kim");
  });

  it("profile_names_are_truncated_to_40_scalars", () => {
    expect(normalizeProfileName("a".repeat(60))).toBe("a".repeat(40));
    expect(normalizeProfileName("\u{1F600}".repeat(50))).toBe("\u{1F600}".repeat(40));
    // A cut that lands before a space is trimmed again.
    expect(normalizeProfileName("a".repeat(39) + " bcdef")).toBe("a".repeat(39));
    expect(normalizeProfileName("  \u202eJane\u0000 Doe ")).toBe("Jane Doe");
    // Lone surrogates become U+FFFD rather than failing.
    expect(normalizeProfileName("Ann\ud800")).toBe("Ann\ufffd");
    expect(normalizeProfileName("\u200b")).toBe("");
  });

  it("normalized_names_always_pass_the_verifier_name_rule", async () => {
    const key = await loadSigningKey(env.CONNECT_SIGNING_JWK, "1");
    const samples = ["  x ", "\u3000wide\u3000", "a\u00a0b", "\u{1F469}\u200d\u{1F4BB} crew", "z".repeat(80) + "\u202e", "\t tab\t"];
    for (const s of samples) {
      const name = normalizeProfileName(s);
      const token = await mintJoinToken(key, { sub: "mb_abcdefghijklmnop", show: "s_Qm9vdGhTaG93SWQx", org: "o_T3JnSWRGaXh0dXJl", name }, { now: 5 });
      expect(await verifyJoinToken(token, V.jwks, V.iss, 10), JSON.stringify(s)).toMatchObject({ ok: true });
    }
  });
});
