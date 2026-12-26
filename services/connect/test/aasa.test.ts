// GET /.well-known/apple-app-site-association (phase 2 plan Task 5, decision 12): universal links for
// guest links (/j#code) and the webcredentials association ASWebAuthenticationSession's https
// callback needs. Served by the Worker from APPLE_APP_ID; 404 while it is empty.
import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { parseJsonc } from "./jsonc";
import { call, testDeps } from "./helpers";

const PATH = "/.well-known/apple-app-site-association";
const APP_ID = "42394L3353.io.corevideo.connect";

describe("apple-app-site-association", () => {
  it("empty APPLE_APP_ID is 404", async () => {
    const res = await call(testDeps(), PATH, {}, { APPLE_APP_ID: "" });
    expect(res.status).toBe(404);
  });

  it("serves the association as JSON with no redirect", async () => {
    const res = await call(testDeps(), PATH, { redirect: "manual" }, { APPLE_APP_ID: APP_ID });
    expect(res.status).toBe(200);
    expect(res.headers.get("location")).toBeNull();
    expect(res.headers.get("content-type")).toBe("application/json");
    expect(await res.text()).toBe(
      JSON.stringify({
        applinks: { details: [{ appIDs: [APP_ID], components: [{ "/": "/j", "#": "?*" }] }] },
        webcredentials: { apps: [APP_ID] },
      }),
    );
    expect((await call(testDeps(), PATH, { method: "HEAD" }, { APPLE_APP_ID: APP_ID })).status).toBe(200);
    expect((await call(testDeps(), PATH, { method: "POST" }, { APPLE_APP_ID: APP_ID })).status).toBe(405);
  });

  it("a malformed APPLE_APP_ID is never served", async () => {
    for (const bad of ["io.corevideo.connect", "42394L3353.", "42394L3353.io.corevideo.connect\"", " 42394L3353.io.corevideo.connect"]) {
      expect((await call(testDeps(), PATH, {}, { APPLE_APP_ID: bad })).status, bad).toBe(404);
    }
  });

  it("wrangler_jsonc_app_id_is_the_owner_team", () => {
    const cfg = parseJsonc(env.TEST_WRANGLER_JSONC) as { vars: Record<string, string> };
    expect(cfg.vars.APPLE_APP_ID).toBe(APP_ID);
    expect(env.APPLE_APP_ID).toBe(APP_ID);
  });
});
