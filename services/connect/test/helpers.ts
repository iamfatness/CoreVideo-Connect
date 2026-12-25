import { env } from "cloudflare:test";
import type { Caller, ConnectAdminApi, CrewMember, MemberSettings, PlatformShow, RpcResult, ShowSettings } from "../src/adminApi";
import { handle, type Ctx, type Deps } from "../src/index";
import { adminOps } from "../src/showAdmin";
import { loadSigningKey } from "../src/sign";
import { StaticPlacer, type Placement, type Placer } from "../src/placer";
import type { Jwks } from "../src/platform-verify";
import type { SsoAccess, SsoGrantArgs, SsoGranted, SsoOrgToken, SsoRedeemArgs, SsoResult } from "../src/ssoApi";
import { createWebSession } from "../src/web/session";
import type { PlatformSso } from "../src/web/platform";

export const ORIGIN = "https://connect.test";
export const NODE = { authorization: `Bearer ${env.NODE_SECRET}` };
export const JSON_HDR = { "content-type": "application/json" };

/** Base test clock (Unix seconds); tests move it with `clock.now = ...`. */
export const T0 = 1_900_000_000;

export type TestDeps = Deps & { clock: { now: number }; sso: FakePlatform; pending: Promise<unknown>[] };

/** What a FakePlatform method answers: a result, an Error (thrown: platform unavailable), or a function of the args. */
export type FakeAnswer<A, T> = SsoResult<T> | Error | ((a: A) => SsoResult<T> | Promise<SsoResult<T>>);

/**
 * Manage's PlatformSso as the test sets it: records every call (method and args, in order) and
 * answers from `answers`. A method with no answer throws (the platform is unavailable).
 */
export class FakePlatform implements PlatformSso {
  readonly authorizeUrl = `${env.PLATFORM_ISSUER}/sso/authorize`;
  calls: ({ method: "redeem"; args: SsoRedeemArgs } | { method: "access" | "revoke"; args: SsoGrantArgs })[] = [];
  answers: {
    redeem?: FakeAnswer<SsoRedeemArgs, SsoGranted>;
    access?: FakeAnswer<SsoGrantArgs, SsoAccess>;
    revoke?: FakeAnswer<SsoGrantArgs, null>;
  } = {};

  private async answer<A, T>(a: A, x: FakeAnswer<A, T> | undefined): Promise<SsoResult<T>> {
    if (x === undefined) throw new Error("FakePlatform: no answer set");
    if (x instanceof Error) throw x;
    return typeof x === "function" ? x(a) : x;
  }
  redeem(a: SsoRedeemArgs) {
    this.calls.push({ method: "redeem", args: a });
    return this.answer(a, this.answers.redeem);
  }
  access(a: SsoGrantArgs) {
    this.calls.push({ method: "access", args: a });
    return this.answer(a, this.answers.access);
  }
  revoke(a: SsoGrantArgs) {
    this.calls.push({ method: "revoke", args: a });
    return this.answer(a, this.answers.revoke);
  }
}

/**
 * Deps with a settable clock, the static placer, a platform JWKS the test controls (`platform`), a
 * FakePlatform for Manage SSO (`sso`), no rate limit, and no allocator unless one is given.
 */
export function testDeps(over: Omit<Partial<Deps>, "platform"> & { platform?: Jwks; sso?: FakePlatform; clock?: { now: number } } = {}): TestDeps {
  const clock = over.clock ?? { now: T0 };
  const sso = over.sso ?? new FakePlatform();
  const pending: Promise<unknown>[] = [];
  return {
    pending,
    waitUntil: over.waitUntil ?? ((p) => void pending.push(p)),
    platform: sso,
    sso,
    placer: over.placer ?? new StaticPlacer(env.STATIC_NODE_URL),
    platformJwks: over.platformJwks ?? (async () => over.platform ?? { keys: [] }),
    now: over.now ?? (() => clock.now),
    allocator:
      over.allocator ??
      (() => {
        throw new Error("this test has no allocator");
      }),
    limit: over.limit ?? (async () => true),
    tallyDevFetch: over.tallyDevFetch ?? ((r) => fetch(r)),
    clock,
  };
}

/** One request through the Worker's router, with injected deps and an optional env override. */
export function call(deps: Deps, path: string, init: RequestInit = {}, envOver: Partial<Env> = {}): Promise<Response> {
  return handle(new Request(ORIGIN + path, init), { ...env, ...envOver } as Env, deps);
}

export function put(deps: Deps, path: string, body: unknown, headers: Record<string, string> = {}): Promise<Response> {
  return call(deps, path, { method: "PUT", headers: { ...headers, ...JSON_HDR }, body: JSON.stringify(body) });
}

export function post(deps: Deps, path: string, body: unknown, headers: Record<string, string> = {}): Promise<Response> {
  return call(deps, path, { method: "POST", headers: { ...headers, ...JSON_HDR }, body: JSON.stringify(body) });
}

const B32 = "abcdefghijklmnopqrstuvwxyz234567";
const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
function rand(alphabet: string, n: number): string {
  // Rejection sampling: discard bytes past the last whole multiple of the alphabet length, so
  // every character is equally likely (a plain `b % length` favours the low ones).
  const limit = Math.floor(256 / alphabet.length) * alphabet.length;
  let out = "";
  while (out.length < n) {
    for (const b of crypto.getRandomValues(new Uint8Array(n * 2))) {
      if (b < limit && out.length < n) out += alphabet[b % alphabet.length];
    }
  }
  return out;
}
export const showId = () => "s_" + rand(B64, 16);
export const orgId = () => "o_" + rand(B64, 16);
export const memberId = () => "mb_" + rand(B32, 16);
export const personId = () => "p_" + rand(B64, 16);

export type Seeded = {
  show: string;
  org: string;
  guest: string;
  crew: string;
  person: string;
  /** An org admin of `org`. */
  admin: Caller;
  /** The platform show as Manage passes it. */
  ps: PlatformShow;
  /** The show's crew as Manage passes it. */
  crewList: CrewMember[];
};

/** The ConnectAdmin operations with the test's deps (the entrypoint itself: rpc.test.ts). */
export function ops(deps: Deps): ConnectAdminApi {
  return adminOps({ env, deps });
}

export function caller(org: string, over: Partial<Caller> = {}): Caller {
  return { person_id: personId(), org_id: org, org_role: "admin", platform_roles: [], acting: false, ...over };
}

export function platformShow(id: string, org: string, over: Partial<PlatformShow> = {}): PlatformShow {
  return { id, org_id: org, name: "Booth show", slug: "booth-show", archived: false, ...over };
}

export const SETTINGS: ShowSettings = { region: "us-east-1", guest_slots: 5, starts_at: null, ends_at: null, ifb_duck_db: -12 };

/** The value of an ok result; throws with the error otherwise. */
export async function value<T>(p: Promise<RpcResult<T>>): Promise<T> {
  const r = await p;
  if (!r.ok) throw new Error(`rpc failed ${r.status} ${r.error}`);
  return r.value;
}

const tl = (channel: number, level_db = 0, pan = 0) => ({ channel, talk: true, listen: true, level_db, pan });

export const NO_OVERRIDES: MemberSettings["overrides"] = { assigns: [], feeds: [], ifbs: [], controller: null, all_talk: null };

/**
 * A show with two channels, one person member (no role, talk+listen on 1) and one guest-link member
 * (no role, talk+listen on 2 at -6 dB, pan 0.5), all through the ConnectAdmin operations.
 */
export async function seedShow(deps: Deps): Promise<Seeded> {
  const org = orgId();
  const show = showId();
  const person = personId();
  const admin = caller(org);
  const ps = platformShow(show, org);
  const crewList: CrewMember[] = [{ person_id: person, name: "Director", crew_role: null }];
  const a = ops(deps);
  let v = await value(a.enableShow(admin, ps, crewList, SETTINGS));
  const crew = v.members.find((m) => m.person === person)!.member;
  await value(
    a.putChannels(admin, ps, crewList, [
      { id: 1, name: "Production", color: "#ff0000" },
      { id: 2, name: "Camera", color: "#00ff00" },
    ]),
  );
  await value(a.putMember(admin, ps, crewList, { member: crew, role: null, overrides: { ...NO_OVERRIDES, assigns: [tl(1)] }, tally_pin: null }));
  v = await value(a.addGuest(admin, ps, crewList, { name: "Guest", role: null }));
  const guest = v.members.find((m) => m.kind === "guest_link")!.member;
  await value(a.putMember(admin, ps, crewList, { member: guest, role: null, overrides: { ...NO_OVERRIDES, assigns: [tl(2, -6, 0.5)] }, tally_pin: null }));
  return { show, org, guest, crew, person, admin, ps, crewList };
}

export async function createLink(deps: TestDeps, s: Seeded, over: { expires_at?: number; max_uses?: number } = {}) {
  const l = await value(
    ops(deps).createLink(s.admin, s.ps, s.crewList, { member: s.guest, expires_at: over.expires_at ?? deps.clock.now + 3600, max_uses: over.max_uses ?? 5 }),
  );
  return { ...l, code: new URL(l.url).hash.slice(1) };
}

/** The handler context (env, deps, loaded signing key) for calling join code directly. */
export async function ctxFor(deps: Deps): Promise<Ctx> {
  return { env, deps, key: await loadSigningKey(env.CONNECT_SIGNING_JWK, "1") };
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
export function personToken(k: PlatformKey, o: { person: string; org: string; shows: string[] | "*"; now: number; iss?: string; product?: string[] }) {
  return signJws(
    k.privateKey,
    { alg: "ES256", typ: "at+jwt", kid: k.kid },
    {
      iss: o.iss ?? "https://manage.corevideo.io",
      sub: o.person,
      org: o.org,
      kind: "person",
      product: o.product ?? ["pro"],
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

// ---- Connect web sessions (signed-in joins plan Tasks 3-4) ----

/** A platform person token as Manage's SSO hands it (product `connect`). */
export async function orgToken(
  k: PlatformKey,
  o: { person: string; org: string; now: number; shows?: string[] | "*"; product?: string[]; org_name?: string },
): Promise<SsoOrgToken> {
  const token = await personToken(k, { person: o.person, org: o.org, shows: o.shows ?? "*", now: o.now, product: o.product ?? ["connect"] });
  return { org_id: o.org, org_name: o.org_name ?? `Org ${o.org.slice(2, 6)}`, token, exp: o.now + 3600 };
}

/**
 * A Connect web session for `person` holding `orgs` (created as the callback does); returns its
 * Cookie header and grant. Its tokens were last refreshed `refreshedAgo` seconds ago (default 60:
 * old enough that /api/me asks Manage again).
 */
export async function webSession(
  deps: TestDeps,
  person: string,
  orgs: SsoOrgToken[],
  name = "Ada Director",
  refreshedAgo = 60,
): Promise<{ cookie: string; grant: string }> {
  const grant = b64url(crypto.getRandomValues(new Uint8Array(32)));
  const now = deps.clock.now;
  const { cookie } = await createWebSession(env.DB, { person: { id: person, name }, orgs, grant, grant_expires_at: now + 7 * 24 * 3600 }, now);
  const id = cookie.split(";")[0]!.split("=")[1]!;
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(id)));
  const idHash = [...d].map((b) => b.toString(16).padStart(2, "0")).join("");
  await env.DB.prepare("UPDATE web_sessions SET refreshed_at = ? WHERE id_hash = ?").bind(now - refreshedAgo, idHash).run();
  return { cookie: cookie.split(";")[0]!, grant };
}

/** Another show of `s.org` with `s.person` in its crew (and nobody else), with the given name and schedule. */
export async function addShow(
  deps: Deps,
  s: Pick<Seeded, "org" | "person" | "admin">,
  over: { name?: string; starts_at?: number | null; ends_at?: number | null; crew?: CrewMember[] } = {},
): Promise<string> {
  const id = showId();
  const crew = over.crew ?? [{ person_id: s.person, name: "Director", crew_role: null }];
  await value(ops(deps).enableShow(s.admin, platformShow(id, s.org, { name: over.name ?? "Booth show" }), crew, { ...SETTINGS, starts_at: over.starts_at ?? null, ends_at: over.ends_at ?? null }));
  return id;
}

/** A live placement of `show` on a fresh running node (D1 only; the static placer still answers joins). */
export async function placeLive(show: string): Promise<void> {
  const node = rand(B32, 16);
  await env.DB.prepare(
    "INSERT INTO nodes (id, region, name, state, capacity, state_since, created_at, public_ip) VALUES (?1, 'us-east-1', ?1, 'running', 100, 0, 0, '192.0.2.1')",
  )
    .bind(node)
    .run();
  await env.DB.prepare("INSERT INTO placements (show_id, node_id, reserved, placed_at) VALUES (?1, ?2, 5, 0)").bind(show, node).run();
}
