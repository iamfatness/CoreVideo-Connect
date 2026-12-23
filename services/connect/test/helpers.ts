import { env } from "cloudflare:test";
import { handle, type Deps } from "../src/index";
import { StaticPlacer, type Placement, type Placer } from "../src/placer";
import type { Jwks } from "../src/platform-verify";

export const ORIGIN = "https://connect.test";
export const ADMIN = { authorization: `Bearer ${env.ADMIN_KEY}` };
export const NODE = { authorization: `Bearer ${env.NODE_SECRET}` };
export const JSON_HDR = { "content-type": "application/json" };

/** Base test clock (Unix seconds); tests move it with `clock.now = ...`. */
export const T0 = 1_900_000_000;

export type TestDeps = Deps & { clock: { now: number } };

/**
 * Deps with a settable clock, the static placer, a platform JWKS the test controls, no rate limit,
 * and no allocator unless one is given.
 */
export function testDeps(over: Partial<Deps> & { platform?: Jwks; clock?: { now: number } } = {}): TestDeps {
  const clock = over.clock ?? { now: T0 };
  return {
    placer: over.placer ?? new StaticPlacer(env.STATIC_NODE_URL),
    platformJwks: over.platformJwks ?? (async () => over.platform ?? { keys: [] }),
    now: over.now ?? (() => clock.now),
    allocator:
      over.allocator ??
      (() => {
        throw new Error("this test has no allocator");
      }),
    limit: over.limit ?? (async () => true),
    clock,
  };
}

/** One request through the Worker's router, with injected deps and an optional env override. */
export function call(deps: Deps, path: string, init: RequestInit = {}, envOver: Partial<Env> = {}): Promise<Response> {
  return handle(new Request(ORIGIN + path, init), { ...env, ...envOver } as Env, deps);
}

export function put(deps: Deps, path: string, body: unknown, headers: Record<string, string> = ADMIN): Promise<Response> {
  return call(deps, path, { method: "PUT", headers: { ...headers, ...JSON_HDR }, body: JSON.stringify(body) });
}

export function post(deps: Deps, path: string, body: unknown, headers: Record<string, string> = {}): Promise<Response> {
  return call(deps, path, { method: "POST", headers: { ...headers, ...JSON_HDR }, body: JSON.stringify(body) });
}

const B32 = "abcdefghijklmnopqrstuvwxyz234567";
const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
function rand(alphabet: string, n: number): string {
  const bytes = crypto.getRandomValues(new Uint8Array(n));
  return [...bytes].map((b) => alphabet[b % alphabet.length]).join("");
}
export const showId = () => "s_" + rand(B64, 16);
export const orgId = () => "o_" + rand(B64, 16);
export const memberId = () => "mb_" + rand(B32, 16);
export const personId = () => "p_" + rand(B64, 16);

export type Seeded = { show: string; org: string; guest: string; crew: string; person: string };

/** A show with two channels, one person member and one guest-link member. */
export async function seedShow(deps: Deps): Promise<Seeded> {
  const s: Seeded = { show: showId(), org: orgId(), guest: memberId(), crew: memberId(), person: personId() };
  const ok = async (r: Promise<Response>) => {
    const res = await r;
    if (res.status !== 200) throw new Error(`seed failed ${res.status}: ${await res.text()}`);
  };
  await ok(put(deps, `/api/admin/shows/${s.show}`, { org: s.org, name: "Booth show" }));
  await ok(
    put(deps, `/api/admin/shows/${s.show}/channels`, [
      { id: 1, name: "Production", color: "#ff0000" },
      { id: 2, name: "Camera", color: "#00ff00" },
    ]),
  );
  await ok(
    put(deps, `/api/admin/shows/${s.show}/members/${s.crew}`, {
      kind: "person",
      person: s.person,
      name: "Director",
      assigns: [{ channel: 1, talk: true, listen: true, level_db: 0, pan: 0 }],
    }),
  );
  await ok(
    put(deps, `/api/admin/shows/${s.show}/members/${s.guest}`, {
      kind: "guest_link",
      person: null,
      name: "Guest",
      assigns: [{ channel: 2, talk: true, listen: true, level_db: -6, pan: 0.5 }],
    }),
  );
  return s;
}

export async function createLink(deps: TestDeps, s: Seeded, over: { expires_at?: number; max_uses?: number } = {}) {
  const res = await post(
    deps,
    `/api/admin/shows/${s.show}/links`,
    { member: s.guest, expires_at: over.expires_at ?? deps.clock.now + 3600, max_uses: over.max_uses ?? 5 },
    ADMIN,
  );
  if (res.status !== 200) throw new Error(`link failed ${res.status}: ${await res.text()}`);
  return (await res.json()) as { id: string; code: string; url: string };
}

/** A placer that answers from a script, then repeats its last answer. */
export class ScriptedPlacer implements Placer {
  calls: { show: string; reservation: number }[] = [];
  constructor(private readonly answers: Placement[]) {}
  async place(show: string, reservation: number): Promise<Placement> {
    this.calls.push({ show, reservation });
    return this.answers.length > 1 ? this.answers.shift()! : this.answers[0]!;
  }
}

// ---- platform access tokens (signed by a key the test generates) ----

const enc = new TextEncoder();
export function b64url(bytes: Uint8Array | ArrayBuffer | string): string {
  const b = typeof bytes === "string" ? enc.encode(bytes) : bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let s = "";
  for (const x of b) s += String.fromCharCode(x);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export type PlatformKey = { privateKey: CryptoKey; jwks: Jwks; kid: string };

export async function platformKey(kid = "plat-test"): Promise<PlatformKey> {
  const pair = (await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const pub = (await crypto.subtle.exportKey("jwk", pair.publicKey)) as JsonWebKey;
  return {
    privateKey: pair.privateKey,
    kid,
    jwks: { keys: [{ kty: "EC", crv: "P-256", x: pub.x!, y: pub.y!, kid, alg: "ES256", use: "sig" }] },
  };
}

export async function signJws(key: CryptoKey, header: object, payload: object): Promise<string> {
  const input = `${b64url(JSON.stringify(header))}.${b64url(JSON.stringify(payload))}`;
  const sig = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, key, enc.encode(input));
  return `${input}.${b64url(sig)}`;
}

/** A platform person access token (contract C1) for `person` in `org`. */
export function personToken(k: PlatformKey, o: { person: string; org: string; shows: string[] | "*"; now: number; iss?: string }) {
  return signJws(
    k.privateKey,
    { alg: "ES256", typ: "at+jwt", kid: k.kid },
    {
      iss: o.iss ?? "https://manage.corevideo.io",
      sub: o.person,
      org: o.org,
      kind: "person",
      product: ["pro"],
      roles: ["crew"],
      shows: o.shows,
      iat: o.now,
      exp: o.now + 3600,
      jti: b64url(crypto.getRandomValues(new Uint8Array(16))),
    },
  );
}

/** A platform machine access token (valid per C1, but never a person). */
export function machineToken(k: PlatformKey, o: { org: string; now: number }) {
  return signJws(
    k.privateKey,
    { alg: "ES256", typ: "at+jwt", kid: k.kid },
    {
      iss: "https://manage.corevideo.io",
      sub: "m_" + "A".repeat(16),
      org: o.org,
      kind: "machine",
      product: "pro",
      roles: [],
      shows: "*",
      cnf: { jkt: b64url(new Uint8Array(32)) },
      iat: o.now,
      exp: o.now + 3600,
      jti: b64url(crypto.getRandomValues(new Uint8Array(16))),
    },
  );
}

export async function connectJwks(deps: Deps) {
  const res = await call(deps, "/.well-known/jwks.json");
  return (await res.json()) as { keys: { kid: string; x: string; y: string }[] };
}

export const CONNECT_ISS = "https://connect.corevideo.io";
