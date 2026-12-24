// GET /api/me ("Your shows", signed-in joins plan Task 4): the Connect shows the session's person
// could join, from the person tokens Manage hands out, filtered exactly as personJoin would, with
// owner ruling 1 (Join for live shows and from 2 h before a scheduled start).
import { env } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Me } from "../src/web/me";
import { joinable, type ShowRow } from "../src/web/me";
import { SESSION_COOKIE, loadWebSession } from "../src/web/session";
import {
  addShow,
  call,
  caller,
  orgId,
  orgToken,
  personId,
  placeLive,
  platformKey,
  seedShow,
  T0,
  testDeps,
  webSession,
  type PlatformKey,
  type TestDeps,
} from "./helpers";

afterEach(() => vi.restoreAllMocks());

const me = (deps: TestDeps, cookie?: string) => call(deps, "/api/me", cookie ? { headers: { cookie } } : {});
const accessOk = (deps: TestDeps, person: string, orgs: Awaited<ReturnType<typeof orgToken>>[]) => {
  deps.sso.answers.access = { ok: true, value: { person: { id: person, name: "Ada Director" }, orgs } };
};

async function setup() {
  const k = await platformKey();
  const deps = testDeps({ platform: k.jwks });
  const s = await seedShow(deps);
  return { k, deps, s };
}

describe("me", () => {
  it("me_signed_out_401", async () => {
    const deps = testDeps();
    for (const cookie of [undefined, `${SESSION_COOKIE}=${"A".repeat(43)}`, `${SESSION_COOKIE}=bad`]) {
      const res = await me(deps, cookie);
      expect(res.status).toBe(401);
      expect(await res.json()).toEqual({ error: "signed_out" });
      expect(res.headers.get("cache-control")).toBe("no-store");
    }
    expect(deps.sso.calls).toEqual([]);
    expect((await call(deps, "/api/me", { method: "POST" })).status).toBe(405);
  });

  it("me_orders_live_then_scheduled_then_rest", async () => {
    const { k, deps, s } = await setup();
    const zed = await addShow(deps, s, { name: "Zed placed" });
    await placeLive(zed);
    const alpha = await addShow(deps, s, { name: "Alpha in window", starts_at: T0 - 60, ends_at: T0 + 3600 });
    const tomorrow = await addShow(deps, s, { name: "Tomorrow", starts_at: T0 + 86400, ends_at: T0 + 90000 });
    const idle = await addShow(deps, s, { name: "Aaa unscheduled" });
    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0, org_name: "Booth Org" });
    accessOk(deps, s.person, [tok]);
    const { cookie } = await webSession(deps, s.person, [tok]);
    const res = await me(deps, cookie);
    expect(res.status).toBe(200);
    const body = (await res.json()) as Me;
    expect(body.person).toEqual({ name: "Ada Director" });
    expect(body.multi_org).toBe(false);
    expect(body.shows).toEqual([
      { id: alpha, name: "Alpha in window", org_name: "Booth Org", state: "live", starts_at: null, joinable: true },
      { id: zed, name: "Zed placed", org_name: "Booth Org", state: "live", starts_at: null, joinable: true },
      { id: tomorrow, name: "Tomorrow", org_name: "Booth Org", state: "scheduled", starts_at: T0 + 86400, joinable: false },
      { id: idle, name: "Aaa unscheduled", org_name: "Booth Org", state: "idle", starts_at: null, joinable: false },
      { id: s.show, name: "Booth show", org_name: "Booth Org", state: "idle", starts_at: null, joinable: false },
    ]);
    // Nothing secret in the answer.
    expect(JSON.stringify(body)).not.toContain(tok.token);
  });

  it("joinable_follows_owner_ruling", () => {
    const row = (o: Partial<ShowRow>): ShowRow => ({ id: "s_x", org: "o_x", name: "x", starts_at: null, ends_at: null, live: 0, ...o });
    const now = T0;
    expect(joinable(row({ live: 1 }), now)).toBe(true);
    expect(joinable(row({ live: 1, starts_at: now + 86400, ends_at: now + 90000 }), now)).toBe(true);
    expect(joinable(row({ starts_at: now + 7201, ends_at: now + 9000 }), now)).toBe(false);
    expect(joinable(row({ starts_at: now + 7200, ends_at: now + 9000 }), now)).toBe(true);
    expect(joinable(row({ starts_at: now - 10, ends_at: now + 10 }), now)).toBe(true);
    expect(joinable(row({}), now)).toBe(false);
    expect(joinable(row({ live: 1 }), now)).toBe(true);
    expect(joinable(row({ starts_at: now - 7200, ends_at: now }), now)).toBe(false);
    expect(joinable(row({ starts_at: now - 7200, ends_at: now - 1 }), now)).toBe(false);
    expect(joinable(row({ starts_at: now - 7200, ends_at: now - 1, live: 1 }), now)).toBe(true);
  });

  it("me_only_shows_join_would_accept", async () => {
    const { k, deps, s } = await setup();
    const shown = await addShow(deps, s, { name: "Listed" });
    const archived = await addShow(deps, s, { name: "Archived" });
    await env.DB.prepare("UPDATE shows SET archived = 1 WHERE id = ?").bind(archived).run();
    const gone = await addShow(deps, s, { name: "Gone" });
    await env.DB.prepare("UPDATE members SET gone_at = ? WHERE show_id = ? AND person = ?").bind(T0, gone, s.person).run();
    // A show of the org where the person is not crew (its only member is a guest link).
    await addShow(deps, s, { name: "Guest only", crew: [] });
    // Another org: crew there, but the session has no token for it.
    const otherOrg = orgId();
    await addShow(deps, { org: otherOrg, person: s.person, admin: caller(otherOrg) }, { name: "Other org" });
    // A third org whose token lacks the connect product.
    const proOrg = orgId();
    await addShow(deps, { org: proOrg, person: s.person, admin: caller(proOrg) }, { name: "Pro only" });

    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0, shows: [shown, archived, gone] });
    const pro = await orgToken(k, { person: s.person, org: proOrg, now: T0, product: ["pro"] });
    accessOk(deps, s.person, [tok, pro]);
    const { cookie } = await webSession(deps, s.person, [tok, pro]);
    const body = (await (await me(deps, cookie)).json()) as Me;
    // s.show is outside the token's shows; the rest are refused for their own reasons.
    expect(body.shows.map((x) => x.name)).toEqual(["Listed"]);
    expect(body.multi_org).toBe(false);
  });

  it("me_multi_org_names_orgs", async () => {
    const { k, deps, s } = await setup();
    const org2 = orgId();
    const second = await addShow(deps, { org: org2, person: s.person, admin: caller(org2) }, { name: "Second org show" });
    const t1 = await orgToken(k, { person: s.person, org: s.org, now: T0, org_name: "First Org" });
    const t2 = await orgToken(k, { person: s.person, org: org2, now: T0, org_name: "Second Org" });
    accessOk(deps, s.person, [t1, t2]);
    const { cookie } = await webSession(deps, s.person, [t1, t2]);
    const body = (await (await me(deps, cookie)).json()) as Me;
    expect(body.multi_org).toBe(true);
    expect(body.shows.map((x) => [x.id, x.org_name])).toEqual([
      [s.show, "First Org"],
      [second, "Second Org"],
    ]);
  });

  it("me_refreshes_every_call_and_saves", async () => {
    const { k, deps, s } = await setup();
    const org2 = orgId();
    const later = await addShow(deps, { org: org2, person: s.person, admin: caller(org2) }, { name: "Added later" });
    const t1 = await orgToken(k, { person: s.person, org: s.org, now: T0 });
    const { cookie } = await webSession(deps, s.person, [t1]);
    accessOk(deps, s.person, [t1]);
    expect(((await (await me(deps, cookie)).json()) as Me).shows.map((x) => x.id)).toEqual([s.show]);
    // Added to another org after sign-in: the next call sees it.
    const t2 = await orgToken(k, { person: s.person, org: org2, now: T0 });
    accessOk(deps, s.person, [t1, t2]);
    expect(((await (await me(deps, cookie)).json()) as Me).shows.map((x) => x.id).sort()).toEqual([s.show, later].sort());
    const access = deps.sso.calls.filter((c) => c.method === "access");
    expect(access).toHaveLength(2);
    expect(access[0]!.args.client).toBe("connect");
    // The new tokens are saved in the sealed session.
    const ws = await loadWebSession(new Request("https://connect.test/", { headers: { cookie } }), env.DB, T0);
    expect(ws!.payload.orgs.map((o) => o.org_id)).toEqual([s.org, org2]);
  });

  it("me_platform_down_uses_cache_then_503", async () => {
    const { k, deps, s } = await setup();
    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0 });
    const { cookie } = await webSession(deps, s.person, [tok]);
    deps.sso.answers.access = new Error("platform down");
    vi.spyOn(console, "error").mockImplementation(() => {});
    const res = await me(deps, cookie);
    expect(res.status).toBe(200);
    expect(((await res.json()) as Me).shows.map((x) => x.id)).toEqual([s.show]);
    // The cached token has under 60 s left.
    deps.clock.now = T0 + 3600 - 59;
    const late = await me(deps, cookie);
    expect(late.status).toBe(503);
    expect(await late.json()).toEqual({ error: "platform_unavailable" });
    // The session is kept: Manage being down never signs anyone out.
    expect(await loadWebSession(new Request("https://connect.test/", { headers: { cookie } }), env.DB, deps.clock.now)).not.toBeNull();
  });

  it("me_invalid_grant_ends_session_401", async () => {
    const { k, deps, s } = await setup();
    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0 });
    const { cookie, grant } = await webSession(deps, s.person, [tok]);
    deps.sso.answers.access = { ok: false, error: "invalid_grant" };
    const res = await me(deps, cookie);
    expect(res.status).toBe(401);
    expect(await res.json()).toEqual({ error: "signed_out" });
    expect(res.headers.getSetCookie().some((c) => c.startsWith(`${SESSION_COOKIE}=;`) && /Max-Age=0/.test(c))).toBe(true);
    expect(deps.sso.calls.filter((c) => c.method === "access").map((c) => c.args)).toEqual([{ client: "connect", grant }]);
    expect(await env.DB.prepare("SELECT COUNT(*) AS n FROM web_sessions WHERE person = ?").bind(s.person).first("n")).toBe(0);
    expect((await me(deps, cookie)).status).toBe(401);
  });

  it("me_drops_token_for_other_person", async () => {
    const { k, deps, s } = await setup();
    const logs: string[] = [];
    vi.spyOn(console, "error").mockImplementation((...a: unknown[]) => void logs.push(a.map(String).join(" ")));
    const someoneElse = personId();
    // A token for another person (and one whose org differs from the org it is filed under).
    const theirs = await orgToken(k, { person: someoneElse, org: s.org, now: T0 });
    const misfiled = { ...(await orgToken(k, { person: s.person, org: orgId(), now: T0 })), org_id: s.org };
    for (const t of [theirs, misfiled]) {
      accessOk(deps, s.person, [t]);
      const { cookie } = await webSession(deps, s.person, [t]);
      const body = (await (await me(deps, cookie)).json()) as Me;
      expect(body.shows).toEqual([]);
    }
    expect(logs.join(" ")).toContain("platform token dropped");
    expect(logs.join(" ")).not.toContain(theirs.token);
  });

  it("me_answers_from_a_token_that_does_not_verify_nothing", async () => {
    const { deps, s } = await setup();
    const other: PlatformKey = await platformKey("other");
    vi.spyOn(console, "error").mockImplementation(() => {});
    const tok = await orgToken(other, { person: s.person, org: s.org, now: T0 });
    accessOk(deps, s.person, [tok]);
    const { cookie } = await webSession(deps, s.person, [tok]);
    expect(((await (await me(deps, cookie)).json()) as Me).shows).toEqual([]);
  });

  it("me_rate_limited_on_join_limit", async () => {
    const keys: string[] = [];
    const deps = testDeps({
      limit: async (key) => {
        keys.push(key);
        return false;
      },
    });
    const res = await call(deps, "/api/me", { headers: { "cf-connecting-ip": "203.0.113.7" } });
    expect(res.status).toBe(429);
    expect(keys).toEqual(["me:203.0.113.7"]);
  });
});
