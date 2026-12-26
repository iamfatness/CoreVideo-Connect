// Native app sign-in (phase 2 plan Task 5, decision 10): /auth/signin?app=1&app_challenge&app_state
// runs the same Manage round trip as the web; the callback answers a 60 s single-use app code on
// /app/signed-in instead of a cookie, and the app swaps it with its PKCE verifier at
// POST /api/app/token for a Connect app session (`Authorization: ConnectApp <id>`). Attack-shaped
// cases: code interception without the verifier, replay, an expired code, a web session on the same
// browser (never read, ended or revoked by an app sign-in), credentials crossing between the cookie
// and the header, and secrets in logs.
import { env } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SsoGranted, SsoResult } from "../src/ssoApi";
import type { Me } from "../src/web/me";
import { LOGIN_COOKIE, SESSION_COOKIE } from "../src/web/session";
import {
  b64url,
  call,
  orgToken,
  personId,
  placeLive,
  platformKey,
  post,
  ScriptedPlacer,
  seedShow,
  T0,
  testDeps,
  webSession,
  type TestDeps,
} from "./helpers";

const AUTHORIZE = "https://manage.corevideo.io/sso/authorize";
const B64URL_43 = /^[A-Za-z0-9_-]{43}$/;
const rand43 = () => b64url(crypto.getRandomValues(new Uint8Array(32)));

async function sha256Hex(s: string): Promise<string> {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s)));
  return [...d].map((b) => b.toString(16).padStart(2, "0")).join("");
}
async function s256(verifier: string): Promise<string> {
  return b64url(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier)));
}

function setCookie(res: Response, name: string): string | null {
  const all = res.headers.getSetCookie().filter((c) => c.startsWith(`${name}=`));
  expect(all.length, `Set-Cookie ${name}`).toBeLessThanOrEqual(1);
  return all[0] ?? null;
}
const cookieValue = (line: string) => line.slice(line.indexOf("=") + 1).split(";")[0]!;

function granted(person: string, now: number, over: Partial<SsoGranted> = {}): SsoGranted {
  return {
    person: { id: person, name: "Ada Director" },
    orgs: [{ org_id: "o_AAAAAAAAAAAAAAAA", org_name: "Booth Org", token: `eyJ.${rand43()}.sig`, exp: now + 3600 }],
    grant: rand43(),
    grant_expires_at: now + 7 * 24 * 3600,
    ...over,
  };
}
const ok = (g: SsoGranted): SsoResult<SsoGranted> => ({ ok: true, value: g });
const revokes = (deps: TestDeps) => deps.sso.calls.flatMap((c) => (c.method === "revoke" ? [c.args.grant] : []));

type AppLogin = { verifier: string; challenge: string; appState: string; state: string; res: Response };

async function appSignIn(deps: TestDeps, o: { verifier?: string; appState?: string } = {}): Promise<AppLogin> {
  const verifier = o.verifier ?? rand43();
  const challenge = await s256(verifier);
  const appState = o.appState ?? rand43();
  const res = await call(deps, `/auth/signin?${new URLSearchParams({ app: "1", app_challenge: challenge, app_state: appState })}`);
  expect(res.status).toBe(302);
  return { verifier, challenge, appState, state: cookieValue(setCookie(res, LOGIN_COOKIE)!), res };
}

function callbackReq(deps: TestDeps, o: { code?: string; state: string; cookies?: Record<string, string>; extra?: Record<string, string> }) {
  const cookie = Object.entries(o.cookies ?? {})
    .map(([k, v]) => `${k}=${v}`)
    .join("; ");
  const q = new URLSearchParams({ ...(o.code === undefined ? {} : { code: o.code }), state: o.state, ...(o.extra ?? {}) });
  return call(deps, `/auth/callback?${q}`, cookie ? { headers: { cookie } } : {});
}

/** The app code from a callback answer (asserting the shape of the redirect). */
function appCodeOf(res: Response, appState: string): string {
  expect(res.status).toBe(303);
  const loc = new URL(res.headers.get("location")!, "https://connect.test");
  expect(loc.pathname).toBe("/app/signed-in");
  expect([...loc.searchParams.keys()].sort()).toEqual(["code", "state"]);
  expect(loc.searchParams.get("state")).toBe(appState);
  const code = loc.searchParams.get("code")!;
  expect(code).toMatch(B64URL_43);
  return code;
}

const token = (deps: TestDeps, body: unknown) => post(deps, "/api/app/token", body);

/** App sign-in through every route; returns the app session and what it took. */
async function appSession(deps: TestDeps, g: SsoGranted): Promise<{ session: string; code: string; login: AppLogin }> {
  const login = await appSignIn(deps);
  deps.sso.answers.redeem = ok(g);
  const res = await callbackReq(deps, { code: rand43(), state: login.state, cookies: { [LOGIN_COOKIE]: login.state } });
  const code = appCodeOf(res, login.appState);
  const t = await token(deps, { code, verifier: login.verifier });
  expect(t.status).toBe(200);
  const body = (await t.json()) as { session: string };
  return { session: body.session, code, login };
}

const appAuth = (session: string) => ({ authorization: `ConnectApp ${session}` });
const sessionRow = async (idHashOf: string) =>
  env.DB.prepare("SELECT id_hash, person, sealed, created_at, last_seen_at, expires_at, refreshed_at, kind FROM web_sessions WHERE id_hash = ?")
    .bind(await sha256Hex(idHashOf))
    .first<Record<string, unknown>>();

afterEach(() => vi.restoreAllMocks());

describe("app sign-in", () => {
  it("app signin stores challenge and state", async () => {
    const deps = testDeps();
    const l = await appSignIn(deps);
    const loc = new URL(l.res.headers.get("location")!);
    expect(loc.origin + loc.pathname).toBe(AUTHORIZE);
    expect(loc.searchParams.get("client_id")).toBe("connect");
    expect(loc.searchParams.get("redirect_uri")).toBe("https://connect.corevideo.io/auth/callback");
    // The app's challenge and state never go to Manage: Connect runs its own PKCE with Manage.
    expect(loc.searchParams.get("code_challenge")).not.toBe(l.challenge);
    expect(loc.searchParams.get("state")).toBe(l.state);
    expect(l.res.headers.get("location")).not.toContain(l.appState);
    expect([...loc.searchParams.keys()].sort()).toEqual(["client_id", "code_challenge", "code_challenge_method", "redirect_uri", "state"]);
    const row = await env.DB.prepare("SELECT app FROM web_logins WHERE state_hash = ?").bind(await sha256Hex(l.state)).first<{ app: string }>();
    expect(JSON.parse(row!.app)).toEqual({ challenge: l.challenge, state: l.appState });

    // Provider passes through as on the web.
    const p = await call(deps, `/auth/signin?${new URLSearchParams({ app: "1", app_challenge: l.challenge, app_state: l.appState, provider: "microsoft" })}`);
    expect(new URL(p.headers.get("location")!).searchParams.get("provider")).toBe("microsoft");

    const good = rand43();
    const bad = ["A".repeat(42), "A".repeat(44), "A".repeat(42) + "+", "A".repeat(42) + "=", "A".repeat(42) + "/", ""];
    const before = (await env.DB.prepare("SELECT count(*) AS n FROM web_logins").first<{ n: number }>())!.n;
    for (const b of bad) {
      for (const q of [
        { app: "1", app_challenge: b, app_state: good },
        { app: "1", app_challenge: good, app_state: b },
      ]) {
        const res = await call(deps, `/auth/signin?${new URLSearchParams(q)}`);
        expect(res.status, JSON.stringify(q)).toBe(400);
        expect(res.headers.getSetCookie()).toEqual([]);
      }
    }
    // Half an app sign-in, a repeated parameter, or app params without app=1: refused, not a web sign-in.
    for (const q of [
      `app=1&app_challenge=${good}`,
      `app=1&app_state=${good}`,
      `app=1&app_challenge=${good}&app_challenge=${good}&app_state=${good}`,
      `app_challenge=${good}&app_state=${good}`,
      `app=2&app_challenge=${good}&app_state=${good}`,
    ]) {
      expect((await call(deps, `/auth/signin?${q}`)).status, q).toBe(400);
    }
    expect((await env.DB.prepare("SELECT count(*) AS n FROM web_logins").first<{ n: number }>())!.n).toBe(before);
  });

  it("app signin without app_challenge/app_state is the plain web flow", async () => {
    const deps = testDeps();
    for (const q of ["", "?app=1", "?provider=google", "?app=1&provider=google"]) {
      const res = await call(deps, `/auth/signin${q}`);
      expect(res.status).toBe(302);
      const state = cookieValue(setCookie(res, LOGIN_COOKIE)!);
      const loc = new URL(res.headers.get("location")!);
      const keys = ["client_id", "code_challenge", "code_challenge_method", "redirect_uri", "state", ...(q.includes("provider") ? ["provider"] : [])].sort();
      expect([...loc.searchParams.keys()].sort()).toEqual(keys);
      const row = await env.DB.prepare("SELECT app, expires_at FROM web_logins WHERE state_hash = ?").bind(await sha256Hex(state)).first<{ app: string | null; expires_at: number }>();
      expect(row).toEqual({ app: null, expires_at: T0 + 600 });
      // The callback lands on / with the session cookie, as today.
      deps.sso.answers.redeem = ok(granted(personId(), T0));
      const cb = await callbackReq(deps, { code: rand43(), state, cookies: { [LOGIN_COOKIE]: state } });
      expect(cb.status).toBe(303);
      expect(cb.headers.get("location")).toBe("/");
      expect(setCookie(cb, SESSION_COOKIE)).not.toBeNull();
    }
  });

  it("app callback answers an app code, sets no session cookie", async () => {
    const deps = testDeps();
    const person = personId();
    const g = granted(person, T0);
    const l = await appSignIn(deps);
    deps.sso.answers.redeem = ok(g);
    const res = await callbackReq(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    const code = appCodeOf(res, l.appState);
    expect(setCookie(res, SESSION_COOKIE)).toBeNull();
    expect(setCookie(res, LOGIN_COOKIE)).toMatch(/Max-Age=0/);
    expect(res.headers.get("cache-control")).toBe("no-store");
    expect(res.headers.get("referrer-policy")).toBe("no-referrer");
    const codes = (await env.DB.prepare("SELECT code_hash, challenge, sealed, expires_at FROM app_codes").all<{ code_hash: string; challenge: string; sealed: string; expires_at: number }>())
      .results;
    expect(codes).toHaveLength(1);
    expect(codes[0]!).toMatchObject({ code_hash: await sha256Hex(code), challenge: l.challenge, expires_at: T0 + 60 });
    expect(codes[0]!.sealed).not.toContain(g.grant);
    expect(codes[0]!.sealed).not.toContain(g.orgs[0]!.token);
    expect((await env.DB.prepare("SELECT count(*) AS n FROM web_sessions WHERE person = ?").bind(person).first<{ n: number }>())!.n).toBe(0);
    // The login row is spent.
    expect(await env.DB.prepare("SELECT 1 FROM web_logins WHERE state_hash = ?").bind(await sha256Hex(l.state)).first()).toBeNull();
  });

  it("app callback leaves an existing web session untouched", async () => {
    const deps = testDeps();
    const browser = personId();
    const { cookie, grant } = await webSession(deps, browser, []);
    const id = cookie.split("=")[1]!;
    const before = await sessionRow(id);
    // Past the 5 minute touch window: any load of the web session would write last_seen_at.
    deps.clock.now = T0 + 3600;
    deps.sso.answers.revoke = { ok: true, value: null };
    const l = await appSignIn(deps);
    deps.sso.answers.redeem = ok(granted(personId(), deps.clock.now));
    const res = await callbackReq(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state, [SESSION_COOKIE]: id } });
    appCodeOf(res, l.appState);
    expect(setCookie(res, SESSION_COOKIE)).toBeNull();
    // And on a failed app callback (Manage refuses).
    const l2 = await appSignIn(deps);
    deps.sso.answers.redeem = { ok: false, error: "invalid_grant" };
    vi.spyOn(console, "error").mockImplementation(() => {});
    const res2 = await callbackReq(deps, { code: rand43(), state: l2.state, cookies: { [LOGIN_COOKIE]: l2.state, [SESSION_COOKIE]: id } });
    expect(res2.headers.get("location")).toBe(`/app/signed-in?error=failed&state=${l2.appState}`);
    expect(setCookie(res2, SESSION_COOKIE)).toBeNull();
    await Promise.all(deps.pending);
    expect(await sessionRow(id)).toEqual(before);
    expect(revokes(deps)).not.toContain(grant);
  });

  it("app callback failure redirects with error and state", async () => {
    const deps = testDeps();
    vi.spyOn(console, "error").mockImplementation(() => {});
    const failedFor = (s: string) => `/app/signed-in?error=failed&state=${s}`;
    const codesBefore = (await env.DB.prepare("SELECT count(*) AS n FROM app_codes").first<{ n: number }>())!.n;

    // Manage refuses, Manage is down, Manage answers garbage.
    for (const answer of [{ ok: false, error: "invalid_grant" } as const, new Error("platform down"), { ok: true, value: { nope: 1 } } as never]) {
      const l = await appSignIn(deps);
      deps.sso.answers.redeem = answer;
      const res = await callbackReq(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
      expect(res.status).toBe(303);
      expect(res.headers.get("location")).toBe(failedFor(l.appState));
      expect(setCookie(res, LOGIN_COOKIE)).toMatch(/Max-Age=0/);
      expect(setCookie(res, SESSION_COOKIE)).toBeNull();
    }
    // Manage sends the browser back without a code (sign-in cancelled at Manage): the app hears of it.
    const l = await appSignIn(deps);
    const res = await callbackReq(deps, { state: l.state, cookies: { [LOGIN_COOKIE]: l.state }, extra: { error: "access_denied" } });
    expect(res.headers.get("location")).toBe(failedFor(l.appState));
    expect(await env.DB.prepare("SELECT 1 FROM web_logins WHERE state_hash = ?").bind(await sha256Hex(l.state)).first()).toBeNull();
    // An expired app login.
    const l3 = await appSignIn(deps);
    deps.clock.now += 601;
    deps.sso.answers.redeem = ok(granted(personId(), deps.clock.now));
    const late = await callbackReq(deps, { code: rand43(), state: l3.state, cookies: { [LOGIN_COOKIE]: l3.state } });
    expect(late.headers.get("location")).toBe(failedFor(l3.appState));
    // A state that does not match the login cookie never reaches the login row (web failure, unchanged).
    deps.clock.now = T0;
    const l4 = await appSignIn(deps);
    const forged = await callbackReq(deps, { code: rand43(), state: l4.state, cookies: { [LOGIN_COOKIE]: rand43() } });
    expect(forged.headers.get("location")).toBe("/signin/failed");
    expect(await env.DB.prepare("SELECT 1 FROM web_logins WHERE state_hash = ?").bind(await sha256Hex(l4.state)).first()).not.toBeNull();
    // No app code was issued by any failure.
    expect((await env.DB.prepare("SELECT count(*) AS n FROM app_codes").first<{ n: number }>())!.n).toBe(codesBefore);
  });

  it("a malformed app login row fails closed", async () => {
    const deps = testDeps();
    vi.spyOn(console, "error").mockImplementation(() => {});
    for (const bad of ['{"bad":1}', "not json", "null", '{"challenge":"x","state":"y"}']) {
      for (const withCode of [true, false]) {
        const l = await appSignIn(deps);
        await env.DB.prepare("UPDATE web_logins SET app = ? WHERE state_hash = ?").bind(bad, await sha256Hex(l.state)).run();
        deps.sso.answers.redeem = ok(granted(personId(), T0));
        const res = await callbackReq(deps, { ...(withCode ? { code: rand43() } : {}), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
        expect(res.status).toBe(303);
        expect(res.headers.get("location"), bad).toBe("/signin/failed");
        expect(setCookie(res, SESSION_COOKIE)).toBeNull();
      }
    }
    // Never a web sign-in: Manage was never asked to redeem.
    expect(deps.sso.calls.filter((c) => c.method === "redeem")).toEqual([]);
  });

  it("app callback revokes the grant when the code cannot be stored", async () => {
    const deps = testDeps();
    vi.spyOn(console, "error").mockImplementation(() => {});
    const g = granted(personId(), T0);
    const l = await appSignIn(deps);
    deps.sso.answers.redeem = ok(g);
    deps.sso.answers.revoke = { ok: true, value: null };
    await env.DB.exec("ALTER TABLE app_codes RENAME TO app_codes_away");
    try {
      const res = await callbackReq(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
      expect(res.headers.get("location")).toBe(`/app/signed-in?error=failed&state=${l.appState}`);
    } finally {
      await env.DB.exec("ALTER TABLE app_codes_away RENAME TO app_codes");
    }
    await Promise.all(deps.pending);
    expect(revokes(deps)).toEqual([g.grant]);
  });
});

describe("app token", () => {
  it("token exchange needs the verifier", async () => {
    const deps = testDeps();
    const person = personId();
    const g = granted(person, T0);
    deps.sso.answers.revoke = { ok: true, value: null };
    const l = await appSignIn(deps);
    deps.sso.answers.redeem = ok(g);
    const code = appCodeOf(await callbackReq(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } }), l.appState);

    // An intercepted code without the verifier: refused, the code spent, the grant revoked.
    const wrong = await token(deps, { code, verifier: rand43() });
    expect(wrong.status).toBe(400);
    expect(await wrong.json()).toEqual({ error: "invalid_grant" });
    expect(wrong.headers.get("cache-control")).toBe("no-store");
    expect(wrong.headers.get("referrer-policy")).toBe("no-referrer");
    expect((await token(deps, { code, verifier: l.verifier })).status).toBe(400);
    await Promise.all(deps.pending);
    expect(revokes(deps)).toEqual([g.grant]);
    expect((await env.DB.prepare("SELECT count(*) AS n FROM web_sessions WHERE person = ?").bind(person).first<{ n: number }>())!.n).toBe(0);

    // The right verifier on a fresh code: one app session.
    const g2 = granted(person, T0);
    const { session } = await appSession(deps, g2);
    expect(session).toMatch(B64URL_43);
    const rows = (await env.DB.prepare("SELECT id_hash, kind, expires_at, last_seen_at FROM web_sessions WHERE person = ?").bind(person).all()).results;
    expect(rows).toEqual([{ id_hash: await sha256Hex(session), kind: "app", expires_at: T0 + 7 * 24 * 3600, last_seen_at: T0 }]);
    // The answer: session, person, expiry; never the grant or a token.
    const l3 = await appSignIn(deps);
    deps.sso.answers.redeem = ok(g2);
    const code3 = appCodeOf(await callbackReq(deps, { code: rand43(), state: l3.state, cookies: { [LOGIN_COOKIE]: l3.state } }), l3.appState);
    const res = await token(deps, { code: code3, verifier: l3.verifier });
    const body = (await res.json()) as Record<string, unknown>;
    expect(Object.keys(body).sort()).toEqual(["expires_at", "person", "session"]);
    expect(body.person).toEqual({ id: person, name: "Ada Director" });
    expect(body.expires_at).toBe(T0 + 7 * 24 * 3600);
    expect(JSON.stringify(body)).not.toContain(g2.grant);
    expect(JSON.stringify(body)).not.toContain(g2.orgs[0]!.token);
    expect(res.headers.getSetCookie()).toEqual([]);
  });

  it("app code expires after 60 s", async () => {
    const deps = testDeps();
    deps.sso.answers.revoke = { ok: true, value: null };
    const mint = async () => {
      const l = await appSignIn(deps);
      deps.sso.answers.redeem = ok(granted(personId(), deps.clock.now));
      return { l, code: appCodeOf(await callbackReq(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } }), l.appState) };
    };
    const a = await mint();
    deps.clock.now += 60;
    // The revoke (refused here, so it logs its reason) names the expiry, not a bad verifier.
    const logs: string[] = [];
    vi.spyOn(console, "error").mockImplementation((...x: unknown[]) => void logs.push(x.map(String).join(" ")));
    deps.sso.answers.revoke = { ok: false, error: "invalid_grant" };
    expect((await token(deps, { code: a.code, verifier: a.l.verifier })).status).toBe(400);
    await Promise.all(deps.pending);
    expect(logs.join("\n")).toContain('"why":"app code expired"');
    deps.sso.answers.revoke = { ok: true, value: null };
    deps.clock.now = T0;
    const b = await mint();
    deps.clock.now += 59;
    expect((await token(deps, { code: b.code, verifier: b.l.verifier })).status).toBe(200);
    // The minute sweep removes expired codes.
    deps.clock.now = T0;
    await mint();
    const { sweepWebAuth } = await import("../src/web/session");
    await sweepWebAuth(env.DB, T0 + 60);
    expect((await env.DB.prepare("SELECT count(*) AS n FROM app_codes WHERE expires_at <= ?").bind(T0 + 60).first<{ n: number }>())!.n).toBe(0);
  });

  it("app code is single use", async () => {
    const deps = testDeps();
    const l = await appSignIn(deps);
    deps.sso.answers.redeem = ok(granted(personId(), T0));
    const code = appCodeOf(await callbackReq(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } }), l.appState);
    const [x, y] = await Promise.all([token(deps, { code, verifier: l.verifier }), token(deps, { code, verifier: l.verifier })]);
    expect([x.status, y.status].sort()).toEqual([200, 400]);
    expect((await token(deps, { code, verifier: l.verifier })).status).toBe(400);
  });

  it("token refuses malformed requests", async () => {
    const deps = testDeps();
    for (const body of [{}, { code: rand43() }, { verifier: rand43() }, { code: "x", verifier: rand43() }, { code: rand43(), verifier: "x".repeat(44) }, { code: rand43(), verifier: rand43(), extra: 1 }, []]) {
      const res = await token(deps, body);
      expect(res.status, JSON.stringify(body)).toBe(400);
      expect(await res.json()).toEqual({ error: "invalid_grant" });
    }
    // An unknown code.
    expect((await token(deps, { code: rand43(), verifier: rand43() })).status).toBe(400);
    expect((await call(deps, "/api/app/token")).status).toBe(405);
    expect((await call(deps, "/api/app/token", { method: "POST", body: "{}" })).status).toBe(415);
    expect(deps.sso.calls).toEqual([]);
  });

  it("app routes use the auth rate limit", async () => {
    const seen: string[] = [];
    const deps = testDeps({ limit: async (k) => (seen.push(k), false) });
    const ip = { "cf-connecting-ip": "198.51.100.7" };
    expect((await post(deps, "/api/app/token", { code: rand43(), verifier: rand43() }, ip)).status).toBe(429);
    expect((await call(deps, "/api/app/signout", { method: "POST", headers: ip })).status).toBe(429);
    expect(seen).toEqual(["auth:198.51.100.7", "auth:198.51.100.7"]);
  });
});

describe("ConnectApp sessions", () => {
  async function live() {
    const k = await platformKey();
    const placer = new ScriptedPlacer([{ state: "ready", node: "wss://node.test" }]);
    const deps = testDeps({ platform: k.jwks, placer });
    const s = await seedShow(deps);
    await placeLive(s.show);
    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0, org_name: "Booth Org" });
    const g = granted(s.person, T0, { orgs: [tok] });
    return { k, deps, s, tok, g, placer };
  }
  const join = (deps: TestDeps, show: string, headers: Record<string, string>) => post(deps, "/api/join", { show }, headers);

  it("ConnectApp joins without Origin", async () => {
    const { deps, s, g, placer } = await live();
    const { session } = await appSession(deps, g);
    const res = await join(deps, s.show, appAuth(session));
    expect(res.status).toBe(200);
    expect(Object.keys((await res.json()) as object).sort()).toEqual(["ice", "node", "token"]);
    // Any Origin, even a foreign one: the header is not a browser-ambient credential.
    expect((await join(deps, s.show, { ...appAuth(session), origin: "https://evil.test" })).status).toBe(200);
    expect(placer.calls.length).toBeGreaterThan(0);
  });

  it("a web cookie never authorizes as ConnectApp", async () => {
    const { deps, s, tok, placer } = await live();
    const { cookie } = await webSession(deps, s.person, [tok]);
    const id = cookie.split("=")[1]!;
    const res = await join(deps, s.show, appAuth(id));
    expect(res.status).toBe(401);
    expect(await res.json()).toEqual({ error: "signed_out" });
    expect(res.headers.getSetCookie()).toEqual([]);
    expect((await call(deps, "/api/me", { headers: appAuth(id) })).status).toBe(401);
    expect((await call(deps, "/api/app/signout", { method: "POST", headers: appAuth(id) })).status).toBe(204);
    // The web session is still there (the app sign-out never ends a web session).
    expect(await sessionRow(id)).not.toBeNull();
    // A ConnectApp header beats a valid cookie: the cookie is never the fallback.
    expect((await join(deps, s.show, { ...appAuth(rand43()), cookie, origin: env.PUBLIC_ORIGIN })).status).toBe(401);
    expect(placer.calls).toEqual([]);
  });

  it("a ConnectApp id in the cookie is refused", async () => {
    const { deps, s, g, placer } = await live();
    const { session } = await appSession(deps, g);
    const cookie = `${SESSION_COOKIE}=${session}`;
    const res = await join(deps, s.show, { cookie, origin: env.PUBLIC_ORIGIN });
    expect(res.status).toBe(401);
    expect(await res.json()).toEqual({ error: "signed_out" });
    expect((await call(deps, "/api/me", { headers: { cookie } })).status).toBe(401);
    expect(placer.calls).toEqual([]);
    // The app session is still good (a cookie probe does not end it).
    expect((await join(deps, s.show, appAuth(session))).status).toBe(200);
  });

  it("unknown Authorization scheme is 401", async () => {
    const { deps, s, g, placer } = await live();
    const { session } = await appSession(deps, g);
    for (const authorization of [`Basic ${session}`, `connectapp ${session}`, `ConnectApp  ${session}`, `ConnectApp ${session}x`, `ConnectApp ${session.slice(1)}`, "ConnectApp", `ConnectApp ${session},x`]) {
      expect((await join(deps, s.show, { authorization })).status, authorization).toBe(401);
      expect((await call(deps, "/api/me", { headers: { authorization } })).status, authorization).toBe(401);
    }
    // A platform bearer token is not a session for /api/me.
    expect((await call(deps, "/api/me", { headers: { authorization: `Bearer ${session}` } })).status).toBe(401);
    expect(placer.calls).toEqual([]);
  });

  it("ConnectApp /api/me updates last_seen_at", async () => {
    const { deps, s, tok, g } = await live();
    deps.sso.answers.access = { ok: true, value: { person: { id: s.person, name: "Ada Director" }, orgs: [tok] } };
    const { session } = await appSession(deps, g);
    const seen = async () => (await sessionRow(session))!.last_seen_at;
    // Within 5 minutes a load does not write (a join on cached tokens: no token refresh either).
    deps.clock.now = T0 + 299;
    expect((await post(deps, "/api/join", { show: s.show }, appAuth(session))).status).toBe(200);
    expect(await seen()).toBe(T0);
    deps.clock.now = T0 + 301;
    expect((await call(deps, "/api/me", { headers: appAuth(session) })).status).toBe(200);
    expect(await seen()).toBe(T0 + 301);
    // 12 h idle ends an app session like a web one.
    deps.clock.now = T0 + 301 + 12 * 3600;
    const res = await call(deps, "/api/me", { headers: appAuth(session) });
    expect(res.status).toBe(401);
    expect(await res.json()).toEqual({ error: "signed_out" });
    expect(res.headers.getSetCookie()).toEqual([]);
    expect(await sessionRow(session)).toBeNull();
  });

  it("me with ConnectApp lists the same shows as the cookie path", async () => {
    const { deps, s, tok, g } = await live();
    deps.sso.answers.access = { ok: true, value: { person: { id: s.person, name: "Ada Director" }, orgs: [tok] } };
    const { session } = await appSession(deps, g);
    const { cookie } = await webSession(deps, s.person, [tok]);
    const viaApp = await call(deps, "/api/me", { headers: appAuth(session) });
    const viaCookie = await call(deps, "/api/me", { headers: { cookie } });
    expect(viaApp.status).toBe(200);
    const a = (await viaApp.json()) as Me;
    expect(a).toEqual(await viaCookie.json());
    expect(a.shows.map((x) => x.id)).toContain(s.show);
    // Manage forgets the grant: the app session ends, 401 without touching cookies.
    deps.sso.answers.access = { ok: false, error: "invalid_grant" };
    deps.clock.now += 61;
    const gone = await call(deps, "/api/me", { headers: appAuth(session) });
    expect(gone.status).toBe(401);
    expect(gone.headers.getSetCookie()).toEqual([]);
    expect(await sessionRow(session)).toBeNull();
  });

  it("app signout revokes the grant and deletes the row; 204 when unknown", async () => {
    const { deps, s, g } = await live();
    deps.sso.answers.revoke = { ok: true, value: null };
    const { session } = await appSession(deps, g);
    const res = await call(deps, "/api/app/signout", { method: "POST", headers: appAuth(session) });
    expect(res.status).toBe(204);
    expect(res.headers.get("cache-control")).toBe("no-store");
    expect(res.headers.getSetCookie()).toEqual([]);
    expect(revokes(deps)).toEqual([g.grant]);
    expect(await sessionRow(session)).toBeNull();
    expect((await join(deps, s.show, appAuth(session))).status).toBe(401);
    // Unknown, malformed or absent: 204, nothing revoked. Manage down: still 204.
    for (const headers of [appAuth(session), appAuth(rand43()), { authorization: "ConnectApp x" }, {}]) {
      expect((await call(deps, "/api/app/signout", { method: "POST", headers })).status).toBe(204);
    }
    expect(revokes(deps)).toEqual([g.grant]);
    vi.spyOn(console, "error").mockImplementation(() => {});
    const second = await appSession(deps, granted(s.person, T0));
    deps.sso.answers.revoke = new Error("platform down");
    expect((await call(deps, "/api/app/signout", { method: "POST", headers: appAuth(second.session) })).status).toBe(204);
    expect(await sessionRow(second.session)).toBeNull();
    expect((await call(deps, "/api/app/signout")).status).toBe(405);
  });
});

describe("signed-in page", () => {
  it("/app/signed-in is a static no-store page that never echoes the query", async () => {
    const deps = testDeps();
    const code = rand43();
    const state = rand43();
    for (const q of [`?code=${code}&state=${state}`, `?error=failed&state=${state}`, "", `?code=%3Cscript%3E${code}`]) {
      const res = await call(deps, `/app/signed-in${q}`);
      expect(res.status, q).toBe(200);
      expect(res.headers.get("content-type")).toBe("text/html; charset=utf-8");
      expect(res.headers.get("cache-control")).toBe("no-store");
      expect(res.headers.get("referrer-policy")).toBe("no-referrer");
      expect(res.headers.get("content-security-policy")).toContain("default-src 'none'");
      const html = await res.text();
      expect(html).toContain("<title>Connect</title>");
      expect(html.toLowerCase()).not.toContain("<script");
      expect(html).not.toContain(code);
      expect(html).not.toContain(state);
    }
    expect((await call(deps, "/app/signed-in", { method: "HEAD" })).status).toBe(200);
    expect((await call(deps, "/app/signed-in", { method: "POST" })).status).toBe(405);
    expect((await call(deps, "/app/other")).status).toBe(404);
  });

  it("wrangler runs the Worker first for /app/*", () => {
    const cfg = JSON.parse(env.TEST_WRANGLER_JSONC.replace(/^\s*\/\/.*$/gm, "")) as { assets: { run_worker_first: string[] } };
    expect(cfg.assets.run_worker_first).toEqual(expect.arrayContaining(["/api/*", "/auth/*", "/app/*", "/.well-known/*"]));
  });
});

describe("no secrets", () => {
  it("no code, verifier or session in any log line", async () => {
    const logs: string[] = [];
    for (const m of ["log", "info", "warn", "error", "debug"] as const) {
      vi.spyOn(console, m).mockImplementation((...a: unknown[]) => void logs.push(a.map((x) => (typeof x === "string" ? x : JSON.stringify(x) ?? String(x))).join(" ")));
    }
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0 });
    const g = granted(s.person, T0, { orgs: [tok] });
    const secrets: string[] = [g.grant, tok.token];

    // Happy path, then me, a join, sign-out.
    const ok1 = await appSession(deps, g);
    secrets.push(ok1.session, ok1.code, ok1.login.verifier, ok1.login.challenge, ok1.login.state);
    deps.sso.answers.access = new Error("platform down");
    deps.clock.now += 61;
    await call(deps, "/api/me", { headers: appAuth(ok1.session) });
    await post(deps, "/api/join", { show: s.show }, appAuth(ok1.session));
    // A wrong verifier (logs the revoke failure), a failed callback, an unknown token.
    deps.sso.answers.revoke = new Error("platform down");
    const l = await appSignIn(deps);
    deps.sso.answers.redeem = ok(granted(s.person, deps.clock.now));
    const mgrCode = rand43();
    const code = appCodeOf(await callbackReq(deps, { code: mgrCode, state: l.state, cookies: { [LOGIN_COOKIE]: l.state } }), l.appState);
    const wrongVerifier = rand43();
    await token(deps, { code, verifier: wrongVerifier });
    const l2 = await appSignIn(deps);
    deps.sso.answers.redeem = new Error("platform down");
    const mgrCode2 = rand43();
    await callbackReq(deps, { code: mgrCode2, state: l2.state, cookies: { [LOGIN_COOKIE]: l2.state } });
    await call(deps, "/api/app/signout", { method: "POST", headers: appAuth(ok1.session) });
    await Promise.all(deps.pending);
    secrets.push(l.verifier, l.state, mgrCode, code, wrongVerifier, l2.verifier, l2.state, mgrCode2, ...deps.sso.calls.filter((c) => c.method === "redeem").map((c) => c.args.verifier));

    expect(logs.length).toBeGreaterThan(0);
    const all = logs.join("\n");
    for (const x of secrets) expect(all, "a secret in a log line").not.toContain(x);
  });
});
