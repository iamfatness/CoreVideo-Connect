// The phase 0 admin surface is gone (no ADMIN_KEY, no /api/admin/*), and the dev harness that
// replaces it for local seeding can never become a production surface.

import { env } from "cloudflare:test";
import { describe, expect, it, vi } from "vitest";
import { handleHarness, HARNESS_METHODS } from "../../../tests/dev-harness/src/index";
import { PlatformJwksCache } from "../src/jwks";
import { verifyAccessToken } from "../src/platform-verify";
import { ConnectAdmin } from "../src/rpc";
import { platformFromEnv } from "../src/web/platform";
import { parseJsonc } from "./jsonc";
import { b64url, call, caller, NODE, ops, orgId, personId, platformShow, SETTINGS, showId, testDeps, value } from "./helpers";

type WranglerConfig = Record<string, unknown> & {
  name?: string;
  routes?: unknown;
  route?: unknown;
  workers_dev?: boolean;
  preview_urls?: boolean;
  vars?: Record<string, string>;
  secrets?: { required?: string[] };
  services?: { binding: string; service: string; entrypoint?: string }[];
};

const connectConfig = () => parseJsonc(env.TEST_WRANGLER_JSONC) as WranglerConfig;
const harnessConfig = () => parseJsonc(env.TEST_HARNESS_WRANGLER_JSONC) as WranglerConfig;

describe("admin surface removed", () => {
  it("admin_routes_are_gone", async () => {
    const deps = testDeps();
    const show = "s_Qm9vdGhTaG93SWQx";
    const routes: [string, string][] = [
      ["PUT", `/api/admin/shows/${show}`],
      ["PUT", `/api/admin/shows/${show}/channels`],
      ["PUT", `/api/admin/shows/${show}/members/mb_aaaaaaaaaaaaaaaa`],
      ["DELETE", `/api/admin/shows/${show}/members/mb_aaaaaaaaaaaaaaaa`],
      ["POST", `/api/admin/shows/${show}/links`],
      ["POST", `/api/admin/shows/${show}/start`],
      ["DELETE", "/api/admin/links/gl_abcdefghijklmnop"],
      ["GET", "/api/admin/nodes"],
      ["POST", "/api/admin/nodes/aaaaaaaaaaaaaaaa/start"],
      ["POST", "/api/admin/nodes/aaaaaaaaaaaaaaaa/stop"],
      ["POST", "/api/admin/nodes/aaaaaaaaaaaaaaaa/keep_on"],
      ["POST", "/api/admin/nodes/aaaaaaaaaaaaaaaa/keep_off"],
      ["POST", "/api/admin/nodes/aaaaaaaaaaaaaaaa/forget"],
      ["PUT", "/api/admin/settings"],
      ["GET", "/api/admin"],
      ["POST", "/rpc/getShow"],
    ];
    // Whatever credential is presented: the phase 0 key, the node secret, nothing.
    for (const auth of [{ authorization: "Bearer test-admin-key-not-a-secret-0123456789ab" }, NODE, {}]) {
      for (const [method, path] of routes) {
        const res = await call(deps, path, { method, headers: { ...auth, "content-type": "application/json" }, body: method === "GET" || method === "DELETE" ? undefined : "{}" });
        expect(res.status, `${method} ${path}`).toBe(404);
        expect(await res.json()).toEqual({ error: "not_found" });
      }
    }
    // No ADMIN_KEY binding is read anywhere: the Env type has none.
    expect("ADMIN_KEY" in env).toBe(false);
  });

  it("admin_key_not_required", () => {
    const required = connectConfig().secrets?.required ?? [];
    expect(required).not.toContain("ADMIN_KEY");
    expect(required).toEqual(["CONNECT_SIGNING_JWK", "NODE_SECRET", "NODE_SECRET_KEY", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "CF_DNS_TOKEN"]);
    expect(env.TEST_WRANGLER_JSONC).not.toMatch(/ADMIN_KEY/);
  });

  it("tally_dev_url_empty_in_wrangler_jsonc", () => {
    const c = connectConfig();
    expect(c.vars?.TALLY_DEV_URL).toBe("");
    expect(c.services).toEqual([
      { binding: "TALLY", service: "corevideo-tally", entrypoint: "TallyInternal" },
      { binding: "PLATFORM_SSO", service: "corevideo-platform", entrypoint: "PlatformSso" },
    ]);
  });
});

describe("dev harness", () => {
  it("harness_config_never_deployable", () => {
    const h = harnessConfig();
    expect(h.name).toMatch(/-dev-harness$/);
    expect(h.routes).toBeUndefined();
    expect(h.route).toBeUndefined();
    expect(h.workers_dev).toBe(false);
    expect(h.preview_urls).toBe(false);
    // No custom domains, no triggers, no other bindings than the one entrypoint and the fake tally.
    for (const k of ["triggers", "d1_databases", "kv_namespaces", "r2_buckets", "account_id"]) expect(h[k], k).toBeUndefined();
    expect(h.services).toEqual([{ binding: "CONNECT", service: "corevideo-connect", entrypoint: "ConnectAdmin" }]);
    expect(h.durable_objects).toEqual({
      bindings: [
        { name: "FAKE_TALLY", class_name: "FakeTallyShow" },
        { name: "FAKE_PLATFORM", class_name: "FakePlatformState" },
      ],
    });
    // Connect's own config never binds or names the harness Worker (comments aside).
    expect(JSON.stringify(connectConfig())).not.toContain("dev-harness");
  });

  it("harness_serves_only_allowlisted_methods_on_loopback", async () => {
    const calls: [string, unknown[]][] = [];
    const fake = new Proxy({}, { get: (_t, m: string) => async (...args: unknown[]) => (calls.push([m, args]), { ok: true, value: m }) });
    const h = (url: string, init: RequestInit = {}) => handleHarness(new Request(url, init), { CONNECT: fake as never });
    const body = (b: unknown) => ({ method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(b) });
    const c = { person_id: "p_x" };

    let res = await h("http://127.0.0.1:9000/rpc/getShow", body({ caller: c, args: [1, 2] }));
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ ok: true, value: "getShow" });
    expect(calls).toEqual([["getShow", [c, 1, 2]]]);
    // The allowlist is exactly ConnectAdmin's methods.
    expect([...HARNESS_METHODS].sort()).toEqual(Object.getOwnPropertyNames(ConnectAdmin.prototype).filter((m) => m !== "constructor").sort());
    for (const m of ["fetch", "constructor", "toString", "__proto__", "dup", "connect"]) {
      expect((await h(`http://127.0.0.1:9000/rpc/${m}`, body({ caller: c, args: [] }))).status, m).toBe(404);
    }
    // Loopback only: any other host answers 404 before the body is read.
    for (const host of ["connect.corevideo.io", "corevideo-connect-dev-harness.workers.dev", "10.0.0.1", "example.com"]) {
      expect((await h(`https://${host}/rpc/getShow`, body({ caller: c, args: [] }))).status, host).toBe(404);
    }
    res = await h("http://localhost:9000/rpc/getShow", { method: "GET" });
    expect(res.status).toBe(405);
    expect((await h("http://localhost:9000/rpc/getShow", body({ caller: c, args: "x" }))).status).toBe(400);
    expect(calls).toHaveLength(1);
  });

  it("harness_fake_tally_follows_the_contract", async () => {
    const h = (path: string, init: RequestInit = {}, host = "127.0.0.1:8788") => env.TEST_HARNESS.fetch(`http://${host}${path}`, init);
    const show = `Fake_${crypto.randomUUID().slice(0, 8)}`;
    // Loopback only, like the rest of the harness.
    expect((await h(`/tally/${show}/watch-all`, { headers: { upgrade: "websocket" } }, "connect.corevideo.io")).status).toBe(404);
    // Show names as the tally service takes them; no trailing slash; methods; upgrade.
    expect((await h(`/tally/bad.name/watch-all`, { headers: { upgrade: "websocket" } })).status).toBe(404);
    expect((await h(`/tally/${show}/watch-all/`, { headers: { upgrade: "websocket" } })).status).toBe(404);
    expect((await h(`/tally/${show}/watch-all`)).status).toBe(426);
    expect((await h(`/tally/${show}/publish`)).status).toBe(405);
    // Publish: only messages inside the contract (lists only while live, ascending).
    const pub = (m: unknown) => h(`/tally/${show}/publish`, { method: "POST", body: JSON.stringify(m) });
    expect((await pub({ v: 1, status: "live", program: [7, 3], preview: [], known: [3, 7], ageMs: 0 })).status).toBe(400);
    expect((await pub({ v: 1, status: "no-core", program: [3], preview: [], known: [3], ageMs: 0 })).status).toBe(400);
    expect((await pub({ v: 1, status: "live", program: [3], preview: [], known: [3] })).status).toBe(400);
    const live = { v: 1, status: "live", program: [3], preview: [7], known: [3, 7, 12], ageMs: 0 };
    expect((await pub(live)).status).toBe(200);
    // A new socket gets the last message, its age moved on.
    const res = await h(`/tally/${show}/watch-all`, { headers: { upgrade: "websocket" } });
    expect(res.status).toBe(101);
    const ws = res.webSocket!;
    const first = await new Promise<string>((resolve) => {
      ws.addEventListener("message", (e) => resolve(e.data as string), { once: true });
      ws.accept();
    });
    const m = JSON.parse(first) as typeof live;
    expect({ ...m, ageMs: 0 }).toEqual(live);
    expect(m.ageMs).toBeGreaterThanOrEqual(0);
    ws.close();
  });
});

// ---- the fake Manage SSO (signed-in joins plan Task 5): dev only, never deployed ----

const HARNESS = "http://127.0.0.1:8788";
const DEV = { PLATFORM_DEV_URL: HARNESS } as Partial<Env>;
const harness = (path: string, init: RequestInit = {}, host = "127.0.0.1:8788") => env.TEST_HARNESS.fetch(`http://${host}${path}`, init);
const postJson = (path: string, body: unknown, host?: string) => harness(path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) }, host);
const rand43 = () => b64url(crypto.getRandomValues(new Uint8Array(32)));
async function s256(v: string) {
  return b64url(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(v)));
}
type RpcAnswer = { ok: boolean; value?: any; error?: string };

/** Seeds the fake with one person in two orgs (connect in both) and one org without connect. */
async function seedFake(connect_origin = env.PUBLIC_ORIGIN) {
  const person = personId();
  const [o1, o2, o3] = [orgId(), orgId(), orgId()];
  const show = showId();
  const r = await postJson("/platform/seed", {
    connect_origin,
    persons: [{ id: person, name: "Rae Crew" }],
    orgs: [
      { id: o1, name: "Harbour Org" },
      { id: o2, name: "Second Org" },
      { id: o3, name: "Pro Only Org" },
    ],
    memberships: [
      { person_id: person, org_id: o1, products: ["connect"], shows: null },
      { person_id: person, org_id: o2, products: ["pro", "connect"], shows: [show] },
      { person_id: person, org_id: o3, products: ["pro"], shows: null },
    ],
  });
  expect(r.status).toBe(200);
  expect((await postJson("/platform/as", { person_id: person })).status).toBe(200);
  return { person, o1, o2, o3, show };
}

function authorizeQuery(over: Record<string, string | null> = {}, challenge = "A".repeat(43)) {
  const q: Record<string, string | null> = {
    client_id: "connect",
    redirect_uri: `${env.PUBLIC_ORIGIN}/auth/callback`,
    state: rand43(),
    code_challenge: challenge,
    code_challenge_method: "S256",
    ...over,
  };
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(q)) if (v !== null) sp.set(k, v);
  return `/platform/authorize?${sp}`;
}

describe("dev fake platform", () => {
  it("wrangler_platform_dev_url_empty", () => {
    // Production config: the fake is never named, so a deployed Worker always uses the binding.
    expect(connectConfig().vars?.PLATFORM_DEV_URL).toBe("");
    expect(connectConfig().vars?.ALLOW_TEST_KEY).toBe("0");
    expect(JSON.stringify(connectConfig().vars)).not.toMatch(/127\.0\.0\.1|localhost/);
    // The harness owns the fake; Connect's config binds no fake platform.
    expect(JSON.stringify(connectConfig())).not.toMatch(/FakePlatform|FAKE_PLATFORM|platform-test/);
  });

  it("connect_src_never_imports_the_dev_harness", () => {
    // The fake platform and its key live only in tests/: nothing the Worker ships imports them.
    const files = JSON.parse(env.TEST_CONNECT_SRC) as Record<string, string>;
    expect(Object.keys(files).length).toBeGreaterThan(20);
    expect(Object.keys(files)).toContain("web/platform.ts");
    for (const [path, text] of Object.entries(files)) {
      const imports = [...text.matchAll(/(?:import|export)[^;]*?from\s+["']([^"']+)["']|import\(\s*["']([^"']+)["']\s*\)/g)].map((m) => m[1] ?? m[2]!);
      for (const i of imports) expect(i, `${path} imports ${i}`).not.toMatch(/dev-harness|fakePlatform|fakeTally|fixtures|tests\//);
      expect(text, path).not.toMatch(/platform-test-key|platform-test-1/);
    }
  });

  it("platform_dev_url_refused_without_test_key", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    // A real (non-test) signing key, so ALLOW_TEST_KEY "0" leaves the Worker otherwise working.
    const pair = (await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"])) as CryptoKeyPair;
    const realKey = { CONNECT_SIGNING_JWK: JSON.stringify({ ...(await crypto.subtle.exportKey("jwk", pair.privateKey)), kid: "platform-dev-real-key" }) } as Partial<Env>;
    const deps = testDeps();
    const routes: [string, string][] = [
      ["GET", "/auth/signin?provider=google"],
      ["GET", `/auth/callback?code=${rand43()}&state=${rand43()}`],
      ["POST", "/auth/signout"],
      ["GET", "/api/me"],
      ["POST", "/api/join"],
    ];
    for (const ALLOW_TEST_KEY of ["0", "", "true", "yes"]) {
      for (const [method, path] of routes) {
        const init = { method, headers: { origin: env.PUBLIC_ORIGIN, "content-type": "application/json" }, body: method === "POST" ? "{}" : undefined };
        const res = await call(deps, path, init, { ...realKey, ...DEV, ALLOW_TEST_KEY });
        expect(res.status, `${ALLOW_TEST_KEY} ${method} ${path}`).toBe(500);
        expect(await res.json()).toEqual({ error: "misconfigured" });
      }
    }
    // Not a loopback origin, or not an origin at all: refused even with the test key.
    for (const PLATFORM_DEV_URL of ["https://manage.corevideo.io", "http://10.0.0.1:8788", "ftp://127.0.0.1", "http://127.0.0.1:8788/x", "not a url"]) {
      const res = await call(deps, "/api/me", {}, { PLATFORM_DEV_URL, ALLOW_TEST_KEY: "1" });
      expect(res.status, PLATFORM_DEV_URL).toBe(500);
    }
    // The same Worker without PLATFORM_DEV_URL serves sign-in (to Manage).
    const res = await call(deps, "/auth/signin?provider=google", {}, { ...realKey, ALLOW_TEST_KEY: "0" });
    expect(res.status).toBe(302);
    expect(res.headers.get("location")).toMatch(/^https:\/\/manage\.corevideo\.io\/sso\/authorize\?/);
    // In dev mode the browser goes to the fake; otherwise to Manage.
    expect(platformFromEnv({ ...env, ...DEV } as Env).authorizeUrl).toBe(`${HARNESS}/platform/authorize`);
    expect(platformFromEnv(env).authorizeUrl).toBe("https://manage.corevideo.io/sso/authorize");
  });

  it("harness_platform_routes_loopback_only", async () => {
    await seedFake();
    for (const host of ["connect.corevideo.io", "corevideo-connect-dev-harness.workers.dev", "10.0.0.1", "manage.corevideo.io"]) {
      expect((await harness("/platform/jwks.json", {}, host)).status, host).toBe(404);
      expect((await harness(authorizeQuery(), {}, host)).status, host).toBe(404);
      for (const p of ["/platform/rpc/redeem", "/platform/rpc/access", "/platform/rpc/revoke", "/platform/seed", "/platform/as"]) {
        expect((await postJson(p, { client: "connect" }, host)).status, `${host} ${p}`).toBe(404);
      }
    }
    expect((await harness("/platform/jwks.json")).status).toBe(200);
    expect((await harness("/platform/jwks.json", {}, "localhost:8788")).status).toBe(200);
    expect((await postJson("/platform/nope", {})).status).toBe(404);
  });

  it("fake_authorize_rejects_other_redirect_uri", async () => {
    await seedFake();
    const bad: Record<string, string | null>[] = [
      { redirect_uri: "https://evil.example/auth/callback" },
      { redirect_uri: `${env.PUBLIC_ORIGIN}/auth/callback/` },
      { redirect_uri: `${env.PUBLIC_ORIGIN}/` },
      { redirect_uri: null },
      { client_id: "pro" },
      { client_id: null },
      { state: "short" },
      { code_challenge: "A".repeat(42) },
      { code_challenge_method: "plain" },
      { provider: "github" },
    ];
    for (const over of bad) {
      const res = await harness(authorizeQuery(over), { redirect: "manual" });
      expect(res.status, JSON.stringify(over)).toBe(400);
      expect(res.headers.get("location"), JSON.stringify(over)).toBeNull();
    }
    for (const provider of [null, "google", "microsoft"]) {
      const state = rand43();
      const res = await harness(authorizeQuery({ state, provider }), { redirect: "manual" });
      expect(res.status).toBe(303);
      const to = new URL(res.headers.get("location")!);
      expect(`${to.origin}${to.pathname}`).toBe(`${env.PUBLIC_ORIGIN}/auth/callback`);
      expect(to.searchParams.get("state")).toBe(state);
      expect(to.searchParams.get("code")).toMatch(/^[A-Za-z0-9_-]{43}$/);
    }
    // Nobody signed in: no code.
    await postJson("/platform/as", { person_id: null });
    expect((await harness(authorizeQuery(), { redirect: "manual" })).status).toBe(409);
  });

  it("fake_tokens_verify_with_vendored_verifier", async () => {
    const f = await seedFake();
    const verifier = rand43();
    const codeFor = async () => {
      const res = await harness(authorizeQuery({}, await s256(verifier)), { redirect: "manual" });
      return new URL(res.headers.get("location")!).searchParams.get("code")!;
    };
    const rpc = async (m: string, body: unknown) => (await (await postJson(`/platform/rpc/${m}`, body)).json()) as RpcAnswer;
    const redirect_uri = `${env.PUBLIC_ORIGIN}/auth/callback`;
    // Wrong verifier: refused, and the code is spent all the same.
    const code = await codeFor();
    expect(await rpc("redeem", { client: "connect", code, verifier: rand43(), redirect_uri })).toEqual({ ok: false, error: "invalid_grant" });
    expect(await rpc("redeem", { client: "connect", code, verifier, redirect_uri })).toEqual({ ok: false, error: "invalid_grant" });
    // Wrong redirect_uri: refused.
    expect(await rpc("redeem", { client: "connect", code: await codeFor(), verifier, redirect_uri: "https://evil.example/auth/callback" })).toEqual({ ok: false, error: "invalid_grant" });

    const code3 = await codeFor();
    const g = await rpc("redeem", { client: "connect", code: code3, verifier, redirect_uri });
    expect(g.ok).toBe(true);
    expect(g.value.person).toEqual({ id: f.person, name: "Rae Crew" });
    expect(g.value.grant).toMatch(/^[A-Za-z0-9_-]{43}$/);
    // One token per org whose membership includes connect; never the pro-only org.
    expect(g.value.orgs.map((o: { org_id: string }) => o.org_id).sort()).toEqual([f.o1, f.o2].sort());
    expect(await rpc("redeem", { client: "connect", code: code3, verifier, redirect_uri })).toEqual({ ok: false, error: "invalid_grant" });

    // Every token verifies with the vendored platform verifier on the fake's JWKS and issuer.
    const jwks = await (await harness("/platform/jwks.json")).json<{ keys: { kid: string }[] }>();
    expect(jwks.keys.map((k) => k.kid)).toEqual(["platform-test-1"]);
    expect(JSON.stringify(jwks)).not.toMatch(/"d"/);
    const nowS = Math.floor(Date.now() / 1000);
    for (const o of g.value.orgs as { org_id: string; token: string }[]) {
      const c = await verifyAccessToken(o.token, { jwks: jwks as never, issuer: `${HARNESS}/platform`, nowS });
      expect(c).toMatchObject({ sub: f.person, org: o.org_id, kind: "person", product: ["connect"] });
      expect(c.shows).toEqual(o.org_id === f.o2 ? [f.show] : "*");
      // Never under the production issuer.
      await expect(verifyAccessToken(o.token, { jwks: jwks as never, issuer: env.PLATFORM_ISSUER, nowS })).rejects.toThrow();
    }
    // access answers fresh tokens; revoke ends the grant.
    const a = await rpc("access", { client: "connect", grant: g.value.grant });
    expect(a.ok).toBe(true);
    expect(a.value.orgs).toHaveLength(2);
    expect(await rpc("access", { client: "pro", grant: g.value.grant })).toEqual({ ok: false, error: "invalid_request" });
    expect(await rpc("revoke", { client: "connect", grant: g.value.grant })).toEqual({ ok: true, value: null });
    expect(await rpc("access", { client: "connect", grant: g.value.grant })).toEqual({ ok: false, error: "invalid_grant" });
  });

  it("dev_sign_in_through_the_fake_lists_your_shows", async () => {
    // The whole dev path through Connect: /auth/signin -> fake authorize -> /auth/callback -> /api/me,
    // tokens verified on the fake's JWKS (loopback http, dev mode only).
    const now = Math.floor(Date.now() / 1000);
    const deps = testDeps({ clock: { now } });
    const toHarness = (r: Request) => env.TEST_HARNESS.fetch(r);
    deps.platform = platformFromEnv({ ...env, ...DEV } as Env, 5000, toHarness);
    const jwks = new PlatformJwksCache(`${HARNESS}/platform/jwks.json`, { loopbackHttp: true, fetch: (u, init) => toHarness(new Request(u, init)) });
    deps.platformJwks = () => jwks.get();
    const f = await seedFake();
    // The person is crew on one live show of o1.
    const show = showId();
    const crew = [{ person_id: f.person, name: "Rae Crew", crew_role: null }];
    await value(ops(deps).enableShow(caller(f.o1), platformShow(show, f.o1, { name: "Harbour Lights Live" }), crew, { ...SETTINGS, starts_at: now - 600, ends_at: now + 3600 }));

    const signin = await call(deps, "/auth/signin?provider=google", {}, DEV);
    expect(signin.status).toBe(302);
    const loc = new URL(signin.headers.get("location")!);
    expect(`${loc.origin}${loc.pathname}`).toBe(`${HARNESS}/platform/authorize`);
    const login = signin.headers.getSetCookie()[0]!.split(";")[0]!;
    const auth = await harness(`${loc.pathname}${loc.search}`, { redirect: "manual" });
    expect(auth.status).toBe(303);
    const back = new URL(auth.headers.get("location")!);
    const cb = await call(deps, `/auth/callback${back.search}`, { headers: { cookie: login } }, DEV);
    expect(cb.headers.get("location")).toBe("/");
    const session = cb.headers.getSetCookie().find((c) => c.startsWith("__Host-cc_session="))!.split(";")[0]!;
    const me = await call(deps, "/api/me", { headers: { cookie: session } }, DEV);
    expect(me.status).toBe(200);
    expect(await me.json()).toMatchObject({ person: { name: "Rae Crew" }, multi_org: false, shows: [{ id: show, name: "Harbour Lights Live", state: "live", joinable: true }] });
    // And the signed-in join opens on it (the fake's token verified the same way).
    const j = await call(deps, "/api/join", { method: "POST", headers: { cookie: session, origin: env.PUBLIC_ORIGIN, "content-type": "application/json" }, body: JSON.stringify({ show }) }, DEV);
    expect(j.status, await j.clone().text()).toBe(200);
    expect(await j.json()).toMatchObject({ node: env.STATIC_NODE_URL });
  });
});
