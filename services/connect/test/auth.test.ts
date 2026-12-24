// Connect's own web session (plan Task 3): /auth/signin -> Manage /sso/authorize (PKCE S256) ->
// /auth/callback redeems the one-time code over PlatformSso -> __Host-cc_session; /auth/signout
// revokes the grant and ends the session. Attack-shaped cases: login CSRF (state cookie), replay,
// session fixation, cross-site sign-out, secrets in bodies, logs or D1.
import { env } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import worker, { limiterFrom } from "../src/index";
import type { SsoGranted, SsoResult } from "../src/ssoApi";
import { PLATFORM_TIMEOUT_MS, platformFromEnv } from "../src/web/platform";
import { LOGIN_COOKIE, SESSION_COOKIE, loadWebSession } from "../src/web/session";
import { parseJsonc } from "./jsonc";
import { b64url, call, FakePlatform, personId, T0, testDeps, type TestDeps } from "./helpers";

const CALLBACK = "https://connect.corevideo.io/auth/callback";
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

/** The Set-Cookie line for `name` (exactly one), or null. */
function setCookie(res: Response, name: string): string | null {
  const all = res.headers.getSetCookie().filter((c) => c.startsWith(`${name}=`));
  expect(all.length, `Set-Cookie ${name}`).toBeLessThanOrEqual(1);
  return all[0] ?? null;
}
const cookieValue = (line: string) => line.slice(line.indexOf("=") + 1).split(";")[0]!;
function attrs(line: string): Map<string, string> {
  const m = new Map<string, string>();
  for (const part of line.split(";").slice(1)) {
    const [k, ...v] = part.trim().split("=");
    m.set(k!.toLowerCase(), v.join("="));
  }
  return m;
}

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

type Login = { state: string; location: URL; res: Response };

async function signIn(deps: TestDeps, query = "", cookie?: string): Promise<Login> {
  const res = await call(deps, `/auth/signin${query}`, cookie ? { headers: { cookie } } : {});
  expect(res.status).toBe(302);
  const line = setCookie(res, LOGIN_COOKIE)!;
  return { state: cookieValue(line), location: new URL(res.headers.get("location")!), res };
}

function callback(deps: TestDeps, o: { code: string; state: string; cookies?: Record<string, string> }) {
  const cookie = Object.entries(o.cookies ?? {})
    .map(([k, v]) => `${k}=${v}`)
    .join("; ");
  return call(deps, `/auth/callback?${new URLSearchParams({ code: o.code, state: o.state })}`, cookie ? { headers: { cookie } } : {});
}

/** Sign-in through both routes with the fake answering `g`; returns the session cookie value. */
async function signedIn(deps: TestDeps, g: SsoGranted, existing?: string): Promise<{ session: string; code: string; res: Response }> {
  const l = await signIn(deps);
  deps.sso.answers.redeem = ok(g);
  const code = rand43();
  const cookies: Record<string, string> = { [LOGIN_COOKIE]: l.state };
  if (existing) cookies[SESSION_COOKIE] = existing;
  const res = await callback(deps, { code, state: l.state, cookies });
  expect(res.status).toBe(303);
  expect(res.headers.get("location")).toBe("/");
  return { session: cookieValue(setCookie(res, SESSION_COOKIE)!), code, res };
}

const reqWith = (session: string) => new Request("https://connect.test/", { headers: { cookie: `${SESSION_COOKIE}=${session}` } });
const sessionRows = async (person: string) =>
  (await env.DB.prepare("SELECT id_hash, sealed, created_at, last_seen_at, expires_at FROM web_sessions WHERE person = ?").bind(person).all()).results as {
    id_hash: string;
    sealed: string;
    created_at: number;
    last_seen_at: number;
    expires_at: number;
  }[];
const redeems = (deps: TestDeps) => deps.sso.calls.filter((c) => c.method === "redeem");

function signOut(deps: TestDeps, session: string | null, origin: string | null = env.PUBLIC_ORIGIN) {
  const headers: Record<string, string> = {};
  if (origin !== null) headers.origin = origin;
  if (session !== null) headers.cookie = `${SESSION_COOKIE}=${session}`;
  return call(deps, "/auth/signout", { method: "POST", headers });
}

afterEach(() => vi.restoreAllMocks());

describe("sign-in", () => {
  it("signin_redirects_to_manage_with_pkce", async () => {
    const deps = testDeps();
    const l = await signIn(deps, "?provider=google");
    expect(l.location.origin + l.location.pathname).toBe(AUTHORIZE);
    const q = l.location.searchParams;
    expect(q.get("client_id")).toBe("connect");
    expect(q.get("redirect_uri")).toBe(CALLBACK);
    expect(q.get("code_challenge_method")).toBe("S256");
    expect(q.get("code_challenge")).toMatch(B64URL_43);
    expect(q.get("provider")).toBe("google");
    expect(q.getAll("state")).toEqual([l.state]);
    expect(l.state).toMatch(/^[A-Za-z0-9_-]{20,128}$/);
    expect([...q.keys()].sort()).toEqual(["client_id", "code_challenge", "code_challenge_method", "provider", "redirect_uri", "state"]);

    const a = attrs(setCookie(l.res, LOGIN_COOKIE)!);
    expect(a.has("httponly")).toBe(true);
    expect(a.has("secure")).toBe(true);
    expect(a.get("samesite")).toBe("Lax");
    expect(a.get("path")).toBe("/");
    expect(a.get("max-age")).toBe("600");
    expect(a.has("domain")).toBe(false);

    // One login row, keyed by the state's hash, expiring in 10 minutes; the verifier never in plain text.
    const row = await env.DB.prepare("SELECT verifier, expires_at FROM web_logins WHERE state_hash = ?")
      .bind(await sha256Hex(l.state))
      .first<{ verifier: string; expires_at: number }>();
    expect(row!.expires_at).toBe(T0 + 600);

    // The challenge is S256 of the verifier Manage is later handed.
    deps.sso.answers.redeem = ok(granted(personId(), T0));
    const res = await callback(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    expect(res.headers.get("location")).toBe("/");
    const seen = redeems(deps)[0]!.args.verifier;
    expect(seen).toMatch(/^[A-Za-z0-9_-]{43,128}$/);
    expect(await s256(seen)).toBe(q.get("code_challenge"));
    expect(row!.verifier).not.toContain(seen);

    // microsoft passes; anything else (or a repeat) is dropped, never forwarded.
    expect((await signIn(deps, "?provider=microsoft")).location.searchParams.get("provider")).toBe("microsoft");
    for (const bad of ["?provider=x", "?provider=Google", "?provider=google&provider=google", "?provider=google%0d%0a"]) {
      const b = await signIn(deps, bad);
      expect(b.location.searchParams.has("provider"), bad).toBe(false);
    }
    // Each sign-in starts a fresh state.
    expect((await signIn(deps)).state).not.toBe(l.state);
  });

  it("callback_happy_path", async () => {
    const deps = testDeps();
    const person = personId();
    const g = granted(person, T0);
    const l = await signIn(deps);
    deps.sso.answers.redeem = ok(g);
    const code = rand43();
    const res = await callback(deps, { code, state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    expect(res.status).toBe(303);
    expect(res.headers.get("location")).toBe("/");
    const line = setCookie(res, SESSION_COOKIE)!;
    const id = cookieValue(line);
    expect(id).toMatch(B64URL_43);
    const a = attrs(line);
    expect(a.has("httponly")).toBe(true);
    expect(a.has("secure")).toBe(true);
    expect(a.get("samesite")).toBe("Lax");
    expect(a.get("path")).toBe("/");
    expect(a.has("domain")).toBe(false);
    expect(Number(a.get("max-age"))).toBe(7 * 24 * 3600);
    // The login cookie is cleared.
    expect(attrs(setCookie(res, LOGIN_COOKIE)!).get("max-age")).toBe("0");

    const rows = await sessionRows(person);
    expect(rows).toHaveLength(1);
    expect(rows[0]!.id_hash).not.toBe(id);
    expect(rows[0]!.id_hash).toBe(await sha256Hex(id));
    expect(rows[0]!.sealed).not.toContain(g.grant);
    expect(rows[0]!.sealed).not.toContain(g.orgs[0]!.token);
    expect(rows[0]!).toMatchObject({ created_at: T0, last_seen_at: T0, expires_at: T0 + 7 * 24 * 3600 });

    // Manage got exactly the fixed redirect URI, this client, the code and the verifier.
    const r = redeems(deps);
    expect(r).toHaveLength(1);
    expect(r[0]!.args).toEqual({ client: "connect", code, verifier: r[0]!.args.verifier, redirect_uri: CALLBACK });
    expect(await s256(r[0]!.args.verifier)).toBe(l.location.searchParams.get("code_challenge"));
    // The login row is gone.
    expect(await env.DB.prepare("SELECT 1 FROM web_logins WHERE state_hash = ?").bind(await sha256Hex(l.state)).first()).toBeNull();

    // The session loads, with the grant and tokens unsealed.
    const s = await loadWebSession(reqWith(id), env.DB, T0);
    expect(s).toMatchObject({ id, person, expiresAt: T0 + 7 * 24 * 3600, payload: { grant: g.grant, grant_expires_at: g.grant_expires_at, person_name: "Ada Director", orgs: g.orgs } });
  });

  it("session_expiry_is_bounded_by_the_grant", async () => {
    const deps = testDeps();
    const person = personId();
    const { session } = await signedIn(deps, granted(person, T0, { grant_expires_at: T0 + 3600 }));
    expect((await sessionRows(person))[0]!.expires_at).toBe(T0 + 3600);
    expect(await loadWebSession(reqWith(session), env.DB, T0 + 3600)).toBeNull();
  });

  it("callback_state_mismatch_never_redeems", async () => {
    const deps = testDeps();
    deps.sso.answers.redeem = ok(granted(personId(), T0));
    const l = await signIn(deps);
    const other = await signIn(deps);
    const cases: { code: string; state: string; cookies?: Record<string, string> }[] = [
      // Login CSRF: the attacker's state in the URL, the victim's cookie.
      { code: rand43(), state: other.state, cookies: { [LOGIN_COOKIE]: l.state } },
      // No login cookie at all.
      { code: rand43(), state: l.state },
      // Cookie and query agree but no login row exists for them.
      { code: rand43(), state: rand43(), cookies: { [LOGIN_COOKIE]: "x".repeat(43) } },
      // Bad shapes.
      { code: "short", state: l.state, cookies: { [LOGIN_COOKIE]: l.state } },
      { code: rand43(), state: "short", cookies: { [LOGIN_COOKIE]: "short" } },
    ];
    for (const c of cases) {
      const res = await callback(deps, c);
      expect(res.status).toBe(303);
      expect(res.headers.get("location")).toBe("/signin/failed");
      expect(setCookie(res, SESSION_COOKIE)).toBeNull();
      // Every failure clears the login cookie (a forged callback also cancels the pending sign-in).
      expect(attrs(setCookie(res, LOGIN_COOKIE)!).get("max-age")).toBe("0");
    }
    // Duplicate login cookies (one planted beside ours) and a lowercase look-alike name are refused.
    for (const cookie of [`${LOGIN_COOKIE}=${l.state}; ${LOGIN_COOKIE}=${l.state}`, `${LOGIN_COOKIE}=${rand43()}; ${LOGIN_COOKIE}=${l.state}`, `__host-cc_login=${l.state}`]) {
      const res = await call(deps, `/auth/callback?code=${rand43()}&state=${l.state}`, { headers: { cookie } });
      expect(res.headers.get("location"), cookie).toBe("/signin/failed");
    }
    // Missing and repeated parameters.
    for (const q of [`?state=${l.state}`, `?code=${rand43()}`, `?code=${rand43()}&code=${rand43()}&state=${l.state}`, `?code=${rand43()}&state=${l.state}&state=${l.state}`]) {
      const res = await call(deps, `/auth/callback${q}`, { headers: { cookie: `${LOGIN_COOKIE}=${l.state}` } });
      expect(res.headers.get("location"), q).toBe("/signin/failed");
    }
    expect(deps.sso.calls).toEqual([]);
    // The victim's pending login is still usable afterwards.
    const res = await callback(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    expect(res.headers.get("location")).toBe("/");
  });

  it("callback_login_row_single_use", async () => {
    const deps = testDeps();
    const l = await signIn(deps);
    deps.sso.answers.redeem = ok(granted(personId(), T0));
    const c = { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } };
    expect((await callback(deps, c)).headers.get("location")).toBe("/");
    // The same login cookie and URL again, without the session the first one made.
    const again = await callback(deps, c);
    expect(again.headers.get("location")).toBe("/signin/failed");
    expect(setCookie(again, SESSION_COOKIE)).toBeNull();
    expect(redeems(deps)).toHaveLength(1);
  });

  it("login_row_expires_after_10_minutes", async () => {
    const deps = testDeps();
    const l = await signIn(deps);
    deps.sso.answers.redeem = ok(granted(personId(), T0 + 600));
    deps.clock.now = T0 + 600;
    const res = await callback(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    expect(res.headers.get("location")).toBe("/signin/failed");
    expect(deps.sso.calls).toEqual([]);
  });

  it("callback_replay_with_live_session_lands_home", async () => {
    const deps = testDeps();
    const person = personId();
    const l = await signIn(deps);
    deps.sso.answers.redeem = ok(granted(person, T0));
    const code = rand43();
    const first = await callback(deps, { code, state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    const session = cookieValue(setCookie(first, SESSION_COOKIE)!);
    // Back button (login cookie already cleared) and a second tab still holding it.
    const variants: Record<string, string>[] = [{ [SESSION_COOKIE]: session }, { [SESSION_COOKIE]: session, [LOGIN_COOKIE]: l.state }];
    for (const cookies of variants) {
      const res = await callback(deps, { code, state: l.state, cookies });
      expect(res.status).toBe(303);
      expect(res.headers.get("location")).toBe("/");
      // The live session is kept as it is: never replaced, never ended.
      expect(setCookie(res, SESSION_COOKIE)).toBeNull();
    }
    expect(redeems(deps)).toHaveLength(1);
    expect(await loadWebSession(reqWith(session), env.DB, T0)).not.toBeNull();
    expect(await sessionRows(person)).toHaveLength(1);
  });

  it("callback_redeem_invalid_grant_fails", async () => {
    const deps = testDeps();
    for (const error of ["invalid_grant", "invalid_request"] as const) {
      const l = await signIn(deps);
      deps.sso.answers.redeem = { ok: false, error };
      const res = await callback(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
      expect(res.headers.get("location")).toBe("/signin/failed");
      expect(setCookie(res, SESSION_COOKIE)).toBeNull();
    }
  });

  it("callback_refuses_a_malformed_platform_answer", async () => {
    const deps = testDeps();
    const person = personId();
    const g = granted(person, T0);
    for (const bad of [
      { ...g, grant: "" },
      { ...g, grant_expires_at: T0 },
      { ...g, grant_expires_at: "soon" },
      { ...g, person: { id: 5, name: "x" } },
      { ...g, orgs: "none" },
      { ...g, orgs: [{ org_id: "o", org_name: "n", token: 7, exp: 1 }] },
    ]) {
      const l = await signIn(deps);
      deps.sso.answers.redeem = { ok: true, value: bad as unknown as SsoGranted };
      const res = await callback(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
      expect(res.headers.get("location"), JSON.stringify(bad)).toBe("/signin/failed");
    }
    expect(await sessionRows(person)).toHaveLength(0);
  });

  it("callback_platform_throws_fails", async () => {
    const deps = testDeps();
    const person = personId();
    const l = await signIn(deps);
    deps.sso.answers.redeem = new Error("platform down");
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const res = await callback(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    expect(res.status).toBe(303);
    expect(res.headers.get("location")).toBe("/signin/failed");
    expect(setCookie(res, SESSION_COOKIE)).toBeNull();
    expect(errors).toHaveBeenCalled();
    expect(await sessionRows(person)).toHaveLength(0);
  });

  it("callback_platform_hangs_times_out", async () => {
    // A binding that never answers (the production timeout is PLATFORM_TIMEOUT_MS, 5 s).
    expect(PLATFORM_TIMEOUT_MS).toBe(5000);
    const hung = { ...env, PLATFORM_SSO: { ssoRedeem: () => new Promise(() => {}) } } as unknown as Env;
    const deps = { ...testDeps(), platform: platformFromEnv(hung, 50) } as TestDeps;
    const l = await signIn(deps);
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const res = await callback(deps, { code: rand43(), state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    expect(res.headers.get("location")).toBe("/signin/failed");
    expect(JSON.stringify(errors.mock.calls)).toContain("timed out");
    // No binding at all: unavailable, never a crash.
    const none = { ...testDeps(), platform: platformFromEnv({ ...env, PLATFORM_SSO: undefined } as unknown as Env) } as TestDeps;
    const l2 = await signIn(none);
    const res2 = await callback(none, { code: rand43(), state: l2.state, cookies: { [LOGIN_COOKIE]: l2.state } });
    expect(res2.headers.get("location")).toBe("/signin/failed");
  });

  it("callback_replaces_previous_session", async () => {
    const deps = testDeps();
    const person = personId();
    const g1 = granted(person, T0);
    const first = await signedIn(deps, g1);
    deps.sso.answers.revoke = { ok: true, value: null };
    deps.clock.now = T0 + 60;
    const second = await signedIn(deps, granted(person, T0 + 60), first.session);
    // A fresh id: never the one the browser came with (no fixation).
    expect(second.session).not.toBe(first.session);
    const rows = await sessionRows(person);
    expect(rows).toHaveLength(1);
    expect(rows[0]!.id_hash).toBe(await sha256Hex(second.session));
    expect(await loadWebSession(reqWith(first.session), env.DB, T0 + 60)).toBeNull();
    // The old grant is revoked too (best effort).
    expect(deps.sso.calls.filter((c) => c.method === "revoke").map((c) => c.args)).toEqual([{ client: "connect", grant: g1.grant }]);
  });

  it("callback_for_other_person_makes_old_session_unreadable", async () => {
    const deps = testDeps();
    const a = personId();
    const b = personId();
    const first = await signedIn(deps, granted(a, T0));
    deps.sso.answers.revoke = new Error("platform down");
    vi.spyOn(console, "error").mockImplementation(() => {});
    const second = await signedIn(deps, granted(b, T0), first.session);
    expect(await sessionRows(a)).toHaveLength(0);
    expect(await sessionRows(b)).toHaveLength(1);
    expect(await loadWebSession(reqWith(first.session), env.DB, T0)).toBeNull();
    expect((await loadWebSession(reqWith(second.session), env.DB, T0))!.person).toBe(b);
  });

  it("callback_headers_no_store_no_referrer", async () => {
    const deps = testDeps();
    const l = await signIn(deps);
    const good = await signedIn(deps, granted(personId(), T0));
    const failed = await callback(deps, { code: rand43(), state: rand43() });
    deps.sso.answers.revoke = { ok: true, value: null };
    const out = await signOut(deps, good.session);
    const bad = await signOut(deps, good.session, "https://evil.test");
    const other = await call(deps, "/auth/nothing");
    for (const res of [l.res, good.res, failed, out, bad, other]) {
      expect(res.headers.get("cache-control")).toBe("no-store");
      expect(res.headers.get("referrer-policy")).toBe("no-referrer");
    }
  });

  it("callback_session_write_fails_revokes_new_grant", async () => {
    const deps = testDeps();
    const person = personId();
    const g = granted(person, T0);
    const l = await signIn(deps);
    deps.sso.answers.redeem = ok(g);
    deps.sso.answers.revoke = { ok: true, value: null };
    // D1 refuses the session insert after the code was redeemed.
    const db = new Proxy(env.DB, {
      get(t, k) {
        if (k === "prepare")
          return (sql: string) => {
            if (sql.startsWith("INSERT INTO web_sessions")) throw new Error("D1_ERROR: disk full");
            return t.prepare(sql);
          };
        const v = Reflect.get(t, k);
        return typeof v === "function" ? v.bind(t) : v;
      },
    });
    vi.spyOn(console, "error").mockImplementation(() => {});
    const res = await call(deps, `/auth/callback?code=${rand43()}&state=${l.state}`, { headers: { cookie: `${LOGIN_COOKIE}=${l.state}` } }, { DB: db });
    expect(res.status).toBe(303);
    expect(res.headers.get("location")).toBe("/signin/failed");
    expect(setCookie(res, SESSION_COOKIE)).toBeNull();
    await Promise.all(deps.pending);
    expect(deps.sso.calls.filter((c) => c.method === "revoke").map((c) => c.args)).toEqual([{ client: "connect", grant: g.grant }]);
    expect(await sessionRows(person)).toHaveLength(0);
  });

  it("platform_error_text_never_logged", async () => {
    const deps = testDeps();
    const logs: string[] = [];
    vi.spyOn(console, "error").mockImplementation((...a: unknown[]) => void logs.push(a.map(String).join(" ")));
    const l = await signIn(deps);
    const code = rand43();
    deps.sso.answers.redeem = new TypeError(`leaked ${code}`);
    const res = await callback(deps, { code, state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    expect(res.headers.get("location")).toBe("/signin/failed");
    expect(logs.join(" ")).not.toContain("leaked");
    expect(logs.join(" ")).toContain("TypeError");
    // An error whose name is itself free text is logged as plain "Error".
    const l2 = await signIn(deps);
    const weird = new Error("x");
    weird.name = `Leak ${code}`;
    deps.sso.answers.redeem = weird;
    logs.length = 0;
    await callback(deps, { code: rand43(), state: l2.state, cookies: { [LOGIN_COOKIE]: l2.state } });
    expect(logs.join(" ")).not.toContain(code);
    expect(logs.join(" ")).toContain('"error":"Error"');
  });

  it("replaced_grant_revoke_does_not_block_redirect", async () => {
    const deps = testDeps();
    const person = personId();
    const first = await signedIn(deps, granted(person, T0));
    // Manage never answers the revoke: the callback still answers at once, the revoke runs in waitUntil.
    deps.sso.answers.revoke = () => new Promise(() => {});
    const before = deps.pending.length;
    const second = await signedIn(deps, granted(person, T0), first.session);
    expect(second.session).not.toBe(first.session);
    expect(deps.pending.length).toBe(before + 1);
    expect(deps.sso.calls.filter((c) => c.method === "revoke")).toHaveLength(1);
    expect(await sessionRows(person)).toHaveLength(1);
  });

  it("auth_methods_are_checked", async () => {
    const deps = testDeps();
    expect((await call(deps, "/auth/signin", { method: "POST" })).status).toBe(405);
    expect((await call(deps, "/auth/callback", { method: "POST" })).status).toBe(405);
    expect((await call(deps, "/auth/signout")).status).toBe(405);
    expect((await call(deps, "/auth/other")).status).toBe(404);
    expect(deps.sso.calls).toEqual([]);
  });
});

describe("sign-out", () => {
  it("signout_revokes_and_clears", async () => {
    const deps = testDeps();
    const person = personId();
    const g = granted(person, T0);
    const { session } = await signedIn(deps, g);
    deps.sso.answers.revoke = { ok: true, value: null };
    const res = await signOut(deps, session);
    expect(res.status).toBe(204);
    const a = attrs(setCookie(res, SESSION_COOKIE)!);
    expect(a.get("max-age")).toBe("0");
    expect(a.get("path")).toBe("/");
    expect(a.has("secure")).toBe(true);
    expect(await sessionRows(person)).toHaveLength(0);
    expect(deps.sso.calls.filter((c) => c.method === "revoke").map((c) => c.args)).toEqual([{ client: "connect", grant: g.grant }]);
    // Signed out already: still 204, nothing revoked.
    const again = await signOut(deps, session);
    expect(again.status).toBe(204);
    expect(deps.sso.calls.filter((c) => c.method === "revoke")).toHaveLength(1);
  });

  it("signout_cross_origin_403", async () => {
    const deps = testDeps();
    const person = personId();
    const { session } = await signedIn(deps, granted(person, T0));
    deps.sso.answers.revoke = { ok: true, value: null };
    for (const origin of ["https://evil.test", "null", "https://connect.corevideo.io.evil.test", "http://connect.corevideo.io", null]) {
      const res = await signOut(deps, session, origin);
      expect(res.status, String(origin)).toBe(403);
      expect(setCookie(res, SESSION_COOKIE)).toBeNull();
    }
    expect(await sessionRows(person)).toHaveLength(1);
    expect(deps.sso.calls.filter((c) => c.method === "revoke")).toEqual([]);
  });

  it("signout_platform_down_still_ends_session", async () => {
    const deps = testDeps();
    for (const answer of [new Error("platform down"), { ok: false as const, error: "invalid_grant" as const }]) {
      const person = personId();
      const { session } = await signedIn(deps, granted(person, T0));
      deps.sso.answers.revoke = answer;
      const errors = vi.spyOn(console, "error").mockImplementation(() => {});
      const res = await signOut(deps, session);
      expect(res.status).toBe(204);
      expect(attrs(setCookie(res, SESSION_COOKIE)!).get("max-age")).toBe("0");
      expect(await sessionRows(person)).toHaveLength(0);
      if (answer instanceof Error) expect(errors).toHaveBeenCalled();
    }
  });
});

describe("session", () => {
  it("session_idle_12h_and_absolute_7d", async () => {
    const deps = testDeps();
    // Idle: untouched for 12 h.
    const p1 = personId();
    const a = await signedIn(deps, granted(p1, T0));
    expect(await loadWebSession(reqWith(a.session), env.DB, T0 + 12 * 3600 - 1)).not.toBeNull();
    const p1b = personId();
    const a2 = await signedIn(deps, granted(p1b, T0));
    expect(await loadWebSession(reqWith(a2.session), env.DB, T0 + 12 * 3600)).toBeNull();
    expect(await sessionRows(p1b)).toHaveLength(0);

    // Touched at most every 5 minutes.
    expect((await sessionRows(p1))[0]!.last_seen_at).toBe(T0 + 12 * 3600 - 1);
    await loadWebSession(reqWith(a.session), env.DB, T0 + 12 * 3600 + 299 - 1);
    expect((await sessionRows(p1))[0]!.last_seen_at).toBe(T0 + 12 * 3600 - 1);

    // Absolute: in use every 6 h, gone at 7 days.
    const p2 = personId();
    const b = await signedIn(deps, granted(p2, T0));
    let t = T0;
    while (t + 6 * 3600 < T0 + 7 * 24 * 3600) {
      t += 6 * 3600;
      expect(await loadWebSession(reqWith(b.session), env.DB, t), `at ${t - T0}`).not.toBeNull();
    }
    expect(await loadWebSession(reqWith(b.session), env.DB, T0 + 7 * 24 * 3600)).toBeNull();
    expect(await sessionRows(p2)).toHaveLength(0);
  });

  it("session_unsealable_row_is_deleted", async () => {
    const deps = testDeps();
    const person = personId();
    const { session } = await signedIn(deps, granted(person, T0));
    await env.DB.prepare("UPDATE web_sessions SET sealed = ? WHERE person = ?").bind(rand43(), person).run();
    expect(await loadWebSession(reqWith(session), env.DB, T0)).toBeNull();
    expect(await sessionRows(person)).toHaveLength(0);
  });

  it("relabelled_row_fails_to_unseal", async () => {
    const deps = testDeps();
    // The blob is bound to its row (id hash, person, expiry): moving it to another person or
    // stretching its expiry in D1 makes it unreadable, and the row is ended.
    for (const relabel of ["UPDATE web_sessions SET person = ?1 WHERE person = ?2", "UPDATE web_sessions SET expires_at = expires_at + 86400 WHERE person = ?2 OR person = ?1"]) {
      const person = personId();
      const { session } = await signedIn(deps, granted(person, T0, { grant_expires_at: T0 + 86400 }));
      const other = personId();
      await env.DB.prepare(relabel).bind(other, person).run();
      expect(await loadWebSession(reqWith(session), env.DB, T0), relabel).toBeNull();
      expect(await sessionRows(person)).toHaveLength(0);
      expect(await sessionRows(other)).toHaveLength(0);
    }
  });

  it("session_cookie_bad_shape_ignored", async () => {
    const deps = testDeps();
    const person = personId();
    const { session } = await signedIn(deps, granted(person, T0));
    for (const v of ["", "short", session + "A", session.slice(1), `${session.slice(0, 42)}=`, "' OR 1=1 --", `${session.slice(0, 42)}%`]) {
      const req = new Request("https://connect.test/", { headers: { cookie: `${SESSION_COOKIE}=${v}` } });
      expect(await loadWebSession(req, env.DB, T0), v).toBeNull();
    }
    // Two session cookies: refused rather than guessing which one is meant.
    const two = new Request("https://connect.test/", { headers: { cookie: `${SESSION_COOKIE}=${session}; ${SESSION_COOKIE}=${rand43()}` } });
    expect(await loadWebSession(two, env.DB, T0)).toBeNull();
    // A lowercase look-alike of the prefixed name, and ours beside a planted duplicate.
    expect(await loadWebSession(new Request("https://connect.test/", { headers: { cookie: `__host-cc_session=${session}` } }), env.DB, T0)).toBeNull();
    expect(await loadWebSession(new Request("https://connect.test/", { headers: { cookie: `${SESSION_COOKIE}=${session}; ${SESSION_COOKIE}=${session}` } }), env.DB, T0)).toBeNull();
    // No cookie header; another cookie named like it.
    expect(await loadWebSession(new Request("https://connect.test/"), env.DB, T0)).toBeNull();
    const lookalike = new Request("https://connect.test/", { headers: { cookie: `x${SESSION_COOKIE}=${session}` } });
    expect(await loadWebSession(lookalike, env.DB, T0)).toBeNull();
    // The real one still loads; a bad shape never deleted it.
    expect(await loadWebSession(reqWith(session), env.DB, T0)).not.toBeNull();
  });

  it("auth_routes_rate_limited_per_ip", async () => {
    const keys: string[] = [];
    const deps = testDeps({
      limit: async (k) => {
        keys.push(k);
        return false;
      },
    });
    const h = { "cf-connecting-ip": "203.0.113.9" };
    const logins = async () => env.DB.prepare("SELECT COUNT(*) AS n FROM web_logins").first<number>("n");
    const before = await logins();
    const reqs: [string, RequestInit][] = [
      ["/auth/signin", { headers: h }],
      [`/auth/callback?code=${rand43()}&state=${rand43()}`, { headers: h }],
      ["/auth/signout", { method: "POST", headers: { ...h, origin: env.PUBLIC_ORIGIN } }],
    ];
    for (const [path, init] of reqs) {
      const res = await call(deps, path, init);
      expect(res.status, path).toBe(429);
      expect(res.headers.get("retry-after")).toBe("60");
      expect(res.headers.get("cache-control")).toBe("no-store");
      expect(res.headers.get("referrer-policy")).toBe("no-referrer");
    }
    expect(keys).toEqual(["auth:203.0.113.9", "auth:203.0.113.9", "auth:203.0.113.9"]);
    expect(deps.sso.calls).toEqual([]);
    expect(await logins()).toBe(before);
  });
});

/** Every row of every application table, as JSON text. */
async function dumpD1(): Promise<string> {
  const tables = (await env.DB.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").all<{ name: string }>()).results
    .map((r) => r.name)
    .filter((n) => !n.startsWith("_cf_") && !n.startsWith("sqlite_") && !n.startsWith("d1_"));
  expect(tables).toContain("web_sessions");
  expect(tables).toContain("web_logins");
  let out = "";
  for (const t of tables) out += JSON.stringify((await env.DB.prepare(`SELECT * FROM "${t}"`).all()).results);
  return out;
}

describe("auth limit", () => {
  it("auth_limit_binding_refuses_signin_on_the_auth_key", async () => {
    const seen: { binding: string; key: string }[] = [];
    const rl = (binding: string, success: boolean) => ({
      limit: async ({ key }: { key: string }) => {
        seen.push({ binding, key });
        return { success };
      },
    });
    const fakeEnv = { ...env, JOIN_LIMIT: rl("JOIN_LIMIT", true), AUTH_LIMIT: rl("AUTH_LIMIT", false) } as unknown as Env;
    const limit = limiterFrom(fakeEnv);
    expect(await limit("join:198.51.100.1")).toBe(true);
    expect(await limit("auth:198.51.100.1")).toBe(false);
    expect(seen).toEqual([
      { binding: "JOIN_LIMIT", key: "join:198.51.100.1" },
      { binding: "AUTH_LIMIT", key: "auth:198.51.100.1" },
    ]);

    // Through the router: sign-in is refused on AUTH_LIMIT and writes no login row.
    const deps = testDeps({ limit });
    const count = () => env.DB.prepare("SELECT COUNT(*) AS n FROM web_logins").first<number>("n");
    const before = await count();
    const res = await call(deps, "/auth/signin", { headers: { "cf-connecting-ip": "198.51.100.1" } });
    expect(res.status).toBe(429);
    expect(await count()).toBe(before);
    expect(seen.at(-1)).toEqual({ binding: "AUTH_LIMIT", key: "auth:198.51.100.1" });

    const cfg = parseJsonc(env.TEST_WRANGLER_JSONC) as { ratelimits: { name: string; namespace_id: string; simple: { limit: number; period: number } }[] };
    const auth = cfg.ratelimits.find((r) => r.name === "AUTH_LIMIT")!;
    expect(auth.simple).toEqual({ limit: 300, period: 60 });
    expect(auth.namespace_id).not.toBe(cfg.ratelimits.find((r) => r.name === "JOIN_LIMIT")!.namespace_id);
  });
});

describe("no secrets", () => {
  it("no_secret_in_bodies_logs_or_raw_d1", async () => {
    const logs: string[] = [];
    for (const m of ["log", "info", "warn", "error", "debug"] as const) {
      vi.spyOn(console, m).mockImplementation((...a: unknown[]) => void logs.push(a.map((x) => (typeof x === "string" ? x : JSON.stringify(x) ?? String(x))).join(" ")));
    }
    const deps = testDeps();
    const person = personId();
    const g = granted(person, T0, {
      orgs: [
        { org_id: "o_AAAAAAAAAAAAAAAA", org_name: "Booth Org", token: `eyJ.${rand43()}.sig`, exp: T0 + 3600 },
        { org_id: "o_BBBBBBBBBBBBBBBB", org_name: "Other Org", token: `eyJ.${rand43()}.sig`, exp: T0 + 3600 },
      ],
    });
    const bodies: string[] = [];
    const keep = async (r: Response) => {
      bodies.push(await r.clone().text());
      for (const [k, v] of r.headers) if (k !== "set-cookie" && k !== "location") bodies.push(`${k}: ${v}`);
      const loc = r.headers.get("location");
      if (loc && !loc.startsWith(AUTHORIZE)) bodies.push(loc);
      return r;
    };

    const l = await signIn(deps);
    await keep(l.res);
    deps.sso.answers.redeem = ok(g);
    const code = rand43();
    const res = await keep(await callback(deps, { code, state: l.state, cookies: { [LOGIN_COOKIE]: l.state } }));
    const session = cookieValue(setCookie(res, SESSION_COOKIE)!);
    // A failed callback that logs (the platform throws) with another code.
    const l2 = await signIn(deps);
    deps.sso.answers.redeem = new Error("platform down");
    const code2 = rand43();
    await keep(await callback(deps, { code: code2, state: l2.state, cookies: { [LOGIN_COOKIE]: l2.state } }));
    await keep(await call(deps, "/api/me", { headers: { cookie: `${SESSION_COOKIE}=${session}` } }));

    const verifiers = redeems(deps).map((c) => c.args.verifier);
    const secrets = [g.grant, ...g.orgs.map((o) => o.token), code, code2, ...verifiers, session, l.state, l2.state];
    const d1AfterSignIn = await dumpD1();

    deps.sso.answers.revoke = new Error("platform down");
    await keep(await signOut(deps, session));
    const d1AfterSignOut = await dumpD1();

    expect(logs.length).toBeGreaterThan(0);
    for (const s of secrets) {
      for (const [where, text] of [
        ["bodies", bodies.join("\n")],
        ["logs", logs.join("\n")],
        ["d1 after sign-in", d1AfterSignIn],
        ["d1 after sign-out", d1AfterSignOut],
      ] as const) {
        expect(text.includes(s), `${where} carries a secret`).toBe(false);
      }
    }
  });
});

describe("cron and bindings", () => {
  it("cron_deletes_expired_web_logins_and_web_sessions", async () => {
    // The cron runs on the wall clock, so these rows are placed around the real now.
    const now = Math.floor(Date.now() / 1000);
    const person = personId();
    const ins = (table: string, k: string, expires: number, lastSeen = now) =>
      table === "web_logins"
        ? env.DB.prepare("INSERT INTO web_logins (state_hash, verifier, expires_at) VALUES (?, 'v', ?)").bind(k, expires).run()
        : env.DB.prepare("INSERT INTO web_sessions (id_hash, person, sealed, created_at, last_seen_at, expires_at, refreshed_at) VALUES (?, ?, 's', ?, ?, ?, 0)")
            .bind(k, person, now - 3600, lastSeen, expires)
            .run();
    const k = () => rand43();
    const keys = { loginOld: k(), loginLive: k(), sessOld: k(), sessIdle: k(), sessLive: k() };
    await ins("web_logins", keys.loginOld, now - 1);
    await ins("web_logins", keys.loginLive, now + 600);
    await ins("web_sessions", keys.sessOld, now - 1);
    await ins("web_sessions", keys.sessIdle, now + 3600, now - 12 * 3600 - 1);
    await ins("web_sessions", keys.sessLive, now + 3600);

    const waits: Promise<unknown>[] = [];
    await worker.scheduled!({ scheduledTime: Date.now(), cron: "* * * * *", noRetry() {} } as ScheduledController, env, {
      waitUntil: (p: Promise<unknown>) => void waits.push(p),
      passThroughOnException() {},
      props: {},
    } as unknown as ExecutionContext);
    await Promise.all(waits);

    const has = async (table: string, col: string, v: string) => (await env.DB.prepare(`SELECT 1 FROM ${table} WHERE ${col} = ?`).bind(v).first()) !== null;
    expect(await has("web_logins", "state_hash", keys.loginOld)).toBe(false);
    expect(await has("web_logins", "state_hash", keys.loginLive)).toBe(true);
    expect(await has("web_sessions", "id_hash", keys.sessOld)).toBe(false);
    expect(await has("web_sessions", "id_hash", keys.sessIdle)).toBe(false);
    expect(await has("web_sessions", "id_hash", keys.sessLive)).toBe(true);
  });

  it("binding_path_through_stub_worker", async () => {
    type Stub = { testSet(a: unknown): Promise<void>; testCalls(): Promise<{ method: string; args: Record<string, unknown> }[]> };
    const stub = env.PLATFORM_SSO as unknown as Stub;
    const platform = platformFromEnv(env);
    expect(platform.authorizeUrl).toBe(AUTHORIZE);
    const deps = { ...testDeps(), platform } as TestDeps;
    const person = personId();
    const g = granted(person, T0);
    await stub.testSet({ redeem: ok(g) });
    const l = await signIn(deps);
    const code = rand43();
    const res = await callback(deps, { code, state: l.state, cookies: { [LOGIN_COOKIE]: l.state } });
    expect(res.headers.get("location")).toBe("/");
    const s = await loadWebSession(reqWith(cookieValue(setCookie(res, SESSION_COOKIE)!)), env.DB, T0);
    expect(s!.payload.grant).toBe(g.grant);
    const calls = await stub.testCalls();
    expect(calls).toHaveLength(1);
    expect(calls[0]!.method).toBe("redeem");
    expect(calls[0]!.args).toMatchObject({ client: "connect", code, redirect_uri: CALLBACK });
    expect(await s256(calls[0]!.args.verifier as string)).toBe(l.location.searchParams.get("code_challenge"));

    // A throw across the binding is the platform unavailable.
    vi.spyOn(console, "error").mockImplementation(() => {});
    await stub.testSet({ redeem: { throw: "down" } });
    const l2 = await signIn(deps);
    const failed = await callback(deps, { code: rand43(), state: l2.state, cookies: { [LOGIN_COOKIE]: l2.state } });
    expect(failed.headers.get("location")).toBe("/signin/failed");
  });

  it("wrangler_binds_platform_sso_and_auth_worker_first", () => {
    const cfg = parseJsonc(env.TEST_WRANGLER_JSONC) as {
      services: { binding: string; service: string; entrypoint?: string }[];
      assets: { run_worker_first: string[] };
      observability: { redact_query_string: boolean };
    };
    expect(cfg.services).toContainEqual({ binding: "PLATFORM_SSO", service: "corevideo-platform", entrypoint: "PlatformSso" });
    expect(cfg.services.filter((s) => s.service === "corevideo-platform")).toHaveLength(1);
    expect(cfg.assets.run_worker_first).toContain("/auth/*");
    expect(cfg.observability.redact_query_string).toBe(true);
    // The callback URI Connect sends is the one registered in Manage.
    expect(`${env.PUBLIC_ORIGIN}/auth/callback`).toBe(CALLBACK);
  });

  it("fake_platform_is_the_default_test_platform", () => {
    expect(testDeps().platform).toBeInstanceOf(FakePlatform);
  });
});
