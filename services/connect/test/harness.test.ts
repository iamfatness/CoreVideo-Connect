// The phase 0 admin surface is gone (no ADMIN_KEY, no /api/admin/*), and the dev harness that
// replaces it for local seeding can never become a production surface.

import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { handleHarness, HARNESS_METHODS } from "../../../tests/dev-harness/src/index";
import { ConnectAdmin } from "../src/rpc";
import { parseJsonc } from "./jsonc";
import { call, NODE, testDeps } from "./helpers";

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
    expect(h.durable_objects).toEqual({ bindings: [{ name: "FAKE_TALLY", class_name: "FakeTallyShow" }] });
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
