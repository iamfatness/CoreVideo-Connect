// The dev harness's fake Manage SSO (signed-in joins plan Task 5; local dev and Playwright only,
// NEVER deployed: the harness Worker has no address, and Connect honours PLATFORM_DEV_URL only with
// ALLOW_TEST_KEY = "1"). It stands in for cvp-platform-core's R67 `/sso/authorize` and the
// PlatformSso entrypoint (contract C9), with the same parameters and answers:
//
//   GET  /platform/authorize?client_id&redirect_uri&state&code_challenge&code_challenge_method=S256[&provider]
//        400 page for a client other than `connect`, a redirect_uri other than
//        `<connect origin>/auth/callback`, or any bad parameter; else, signed in as the person set by
//        /platform/as, 303 <redirect_uri>?code=<43 chars>&state=<state> (code: 60 s, single use)
//   POST /platform/rpc/redeem|access|revoke   bodies SsoRedeemArgs / SsoGrantArgs, answers SsoResult
//   GET  /platform/jwks.json                  the fixture key's public half (kid platform-test-1)
//   POST /platform/seed {persons, orgs, memberships, connect_origin?}   replaces everything (codes and grants too)
//   POST /platform/as {person_id}             who the next authorize signs in as (null: nobody, 409)
//
// Person tokens are C1 person tokens signed with tests/fixtures/platform-test-key.jwk.json: `iss`
// is `<this origin>/platform` (Connect in dev mode expects exactly that), product ["connect"], one
// per membership whose products include `connect` (at most 20), `shows` the membership's list or "*".
// State lives in one Durable Object (FAKE_PLATFORM), so codes and grants survive across requests.

import { DurableObject } from "cloudflare:workers";
import testKey from "../../fixtures/platform-test-key.jwk.json";

export type FakePerson = { id: string; name: string };
export type FakeOrg = { id: string; name: string };
export type FakeMembership = { person_id: string; org_id: string; products: string[]; shows: string[] | null };
export type FakeSeed = { persons: FakePerson[]; orgs: FakeOrg[]; memberships: FakeMembership[]; connect_origin?: string };

type OrgToken = { org_id: string; org_name: string; token: string; exp: number };
type Result<T> = { ok: true; value: T } | { ok: false; error: "invalid_grant" | "invalid_request" };
type Code = { person: string; redirect_uri: string; challenge: string; expires_at: number };
type Grant = { person: string; expires_at: number };

export const FAKE_PLATFORM_KID = "platform-test-1";
/** Where Connect runs under `wrangler dev` when the seed names no origin. */
export const DEFAULT_CONNECT_ORIGIN = "http://localhost:8787";
const CODE_TTL_S = 60;
const GRANT_S = 7 * 24 * 3600;
const TOKEN_S = 3600;
const MAX_ORGS = 20;
const SECRET_RE = /^[A-Za-z0-9_-]{43}$/;
const STATE_RE = /^[A-Za-z0-9_-]{20,128}$/;

const enc = new TextEncoder();
const nowS = () => Math.floor(Date.now() / 1000);

function b64url(bytes: Uint8Array | string): string {
  const b = typeof bytes === "string" ? enc.encode(bytes) : bytes;
  let s = "";
  for (const x of b) s += String.fromCharCode(x);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
const randomSecret = () => b64url(crypto.getRandomValues(new Uint8Array(32)));

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" } });
const page = (status: number, text: string) => new Response(text, { status, headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" } });

let signingKey: Promise<CryptoKey> | null = null;
function privateKey(): Promise<CryptoKey> {
  signingKey ??= crypto.subtle.importKey("jwk", { kty: "EC", crv: "P-256", x: testKey.x, y: testKey.y, d: testKey.d }, { name: "ECDSA", namedCurve: "P-256" }, false, ["sign"]);
  return signingKey;
}

/** The fixture key's public half, as Manage publishes its JWKS. */
export function fakePlatformJwks() {
  return { keys: [{ kty: "EC", crv: "P-256", x: testKey.x, y: testKey.y, kid: FAKE_PLATFORM_KID, alg: "ES256", use: "sig" }] };
}

async function personToken(issuer: string, person: string, m: FakeMembership, now: number): Promise<string> {
  const header = { alg: "ES256", typ: "at+jwt", kid: FAKE_PLATFORM_KID };
  const claims = {
    iss: issuer,
    sub: person,
    org: m.org_id,
    kind: "person",
    product: ["connect"],
    roles: ["crew"],
    shows: m.shows ?? "*",
    iat: now,
    exp: now + TOKEN_S,
    jti: randomSecret(),
  };
  const input = `${b64url(JSON.stringify(header))}.${b64url(JSON.stringify(claims))}`;
  const sig = new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, await privateKey(), enc.encode(input)));
  return `${input}.${b64url(sig)}`;
}

const isText = (v: unknown, max = 128): v is string => typeof v === "string" && v.length > 0 && v.length <= max;

function seedOf(v: unknown): FakeSeed | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  const persons = o.persons, orgs = o.orgs, memberships = o.memberships;
  if (!Array.isArray(persons) || !Array.isArray(orgs) || !Array.isArray(memberships)) return null;
  if (!persons.every((p) => isText(p?.id, 64) && String(p.id).startsWith("p_") && isText(p?.name))) return null;
  if (!orgs.every((g) => isText(g?.id, 64) && String(g.id).startsWith("o_") && isText(g?.name))) return null;
  const okShows = (s: unknown) => s === null || (Array.isArray(s) && s.every((x) => isText(x, 64)));
  if (!memberships.every((m) => isText(m?.person_id, 64) && isText(m?.org_id, 64) && Array.isArray(m?.products) && m.products.every((p: unknown) => isText(p, 32)) && okShows(m?.shows))) return null;
  let connect_origin: string | undefined;
  if (o.connect_origin !== undefined) {
    if (typeof o.connect_origin !== "string") return null;
    try {
      connect_origin = new URL(o.connect_origin).origin;
    } catch {
      return null;
    }
  }
  return { persons, orgs, memberships, ...(connect_origin ? { connect_origin } : {}) } as FakeSeed;
}

async function s256(verifier: string): Promise<string> {
  return b64url(new Uint8Array(await crypto.subtle.digest("SHA-256", enc.encode(verifier))));
}

/** One instance ("platform") holds the seed, the signed-in person, codes and grants. */
export class FakePlatformState extends DurableObject {
  private async seed(): Promise<FakeSeed> {
    return (await this.ctx.storage.get<FakeSeed>("seed")) ?? { persons: [], orgs: [], memberships: [] };
  }

  private async access(issuer: string, person: string): Promise<{ person: FakePerson; orgs: OrgToken[] } | null> {
    const s = await this.seed();
    const p = s.persons.find((x) => x.id === person);
    if (!p) return null;
    const now = nowS();
    const orgs: OrgToken[] = [];
    for (const m of s.memberships) {
      if (m.person_id !== person || !m.products.includes("connect") || orgs.length >= MAX_ORGS) continue;
      const org = s.orgs.find((g) => g.id === m.org_id);
      if (!org) continue;
      orgs.push({ org_id: org.id, org_name: org.name, token: await personToken(issuer, person, m, now), exp: now + TOKEN_S });
    }
    return { person: { id: p.id, name: p.name }, orgs };
  }

  async fetch(req: Request): Promise<Response> {
    const url = new URL(req.url);
    const issuer = `${url.origin}/platform`;
    const path = url.pathname;

    if (path === "/platform/jwks.json") return req.method === "GET" ? json(200, fakePlatformJwks()) : json(405, { error: "method_not_allowed" });

    if (path === "/platform/authorize") {
      if (req.method !== "GET") return json(405, { error: "method_not_allowed" });
      const sp = url.searchParams;
      const one = (n: string) => (sp.getAll(n).length === 1 ? sp.get(n)! : null);
      const s = await this.seed();
      const origin = s.connect_origin ?? DEFAULT_CONNECT_ORIGIN;
      // As R67: an unknown client or another redirect_uri gets a page, never a redirect.
      if (one("client_id") !== "connect") return page(400, "Unknown client.");
      const redirect_uri = one("redirect_uri");
      if (redirect_uri !== `${origin}/auth/callback`) return page(400, "Unknown redirect URI.");
      const state = one("state");
      const challenge = one("code_challenge");
      const provider = sp.getAll("provider");
      if (state === null || !STATE_RE.test(state) || challenge === null || !SECRET_RE.test(challenge) || one("code_challenge_method") !== "S256") return page(400, "Bad request.");
      if (provider.length > 1 || (provider.length === 1 && provider[0] !== "google" && provider[0] !== "microsoft")) return page(400, "Bad request.");
      const person = await this.ctx.storage.get<string | null>("as");
      if (!person || !s.persons.some((p) => p.id === person)) return page(409, "Nobody signed in: POST /platform/as {person_id} first.");
      const code = randomSecret();
      await this.ctx.storage.put<Code>(`code:${code}`, { person, redirect_uri, challenge, expires_at: nowS() + CODE_TTL_S });
      const to = new URL(redirect_uri);
      to.searchParams.set("code", code);
      to.searchParams.set("state", state);
      return new Response(null, { status: 303, headers: { location: to.toString(), "cache-control": "no-store", "referrer-policy": "no-referrer" } });
    }

    if (req.method !== "POST") return json(405, { error: "method_not_allowed" });
    let body: Record<string, unknown>;
    try {
      const b = await req.json();
      if (!b || typeof b !== "object" || Array.isArray(b)) return json(400, { error: "body" });
      body = b as Record<string, unknown>;
    } catch {
      return json(400, { error: "bad_json" });
    }

    if (path === "/platform/seed") {
      const s = seedOf(body);
      if (!s) return json(400, { error: "body" });
      await this.ctx.storage.deleteAll();
      await this.ctx.storage.put("seed", s);
      return json(200, { ok: true });
    }
    if (path === "/platform/as") {
      const p = body.person_id;
      if (p !== null && !isText(p, 64)) return json(400, { error: "body" });
      await this.ctx.storage.put("as", p);
      return json(200, { ok: true });
    }

    const rpc = /^\/platform\/rpc\/(redeem|access|revoke)$/.exec(path);
    if (!rpc) return json(404, { error: "not_found" });
    const bad: Result<never> = { ok: false, error: "invalid_request" };
    const gone: Result<never> = { ok: false, error: "invalid_grant" };
    if (body.client !== "connect") return json(200, bad);

    if (rpc[1] === "redeem") {
      const { code, verifier, redirect_uri } = body;
      if (typeof code !== "string" || !SECRET_RE.test(code) || typeof verifier !== "string" || !SECRET_RE.test(verifier) || typeof redirect_uri !== "string") return json(200, bad);
      const c = await this.ctx.storage.get<Code>(`code:${code}`);
      if (!c) return json(200, gone);
      await this.ctx.storage.delete(`code:${code}`); // single use, spent whatever follows
      if (c.expires_at <= nowS() || c.redirect_uri !== redirect_uri || (await s256(verifier)) !== c.challenge) return json(200, gone);
      const a = await this.access(issuer, c.person);
      if (!a) return json(200, gone);
      const grant = randomSecret();
      const expires_at = nowS() + GRANT_S;
      await this.ctx.storage.put<Grant>(`grant:${grant}`, { person: c.person, expires_at });
      return json(200, { ok: true, value: { ...a, grant, grant_expires_at: expires_at } });
    }

    const grant = body.grant;
    if (typeof grant !== "string" || !SECRET_RE.test(grant)) return json(200, bad);
    const g = await this.ctx.storage.get<Grant>(`grant:${grant}`);
    if (!g || g.expires_at <= nowS()) return json(200, gone);
    if (rpc[1] === "revoke") {
      await this.ctx.storage.delete(`grant:${grant}`);
      return json(200, { ok: true, value: null });
    }
    const a = await this.access(issuer, g.person);
    return json(200, a ? { ok: true, value: a } : gone);
  }
}

/** Every /platform/* request goes to the one instance. */
export function handleFakePlatform(req: Request, ns: DurableObjectNamespace<FakePlatformState>): Promise<Response> {
  return ns.get(ns.idFromName("platform")).fetch(req);
}
