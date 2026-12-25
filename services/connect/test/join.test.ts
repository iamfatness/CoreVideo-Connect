import { afterEach, describe, expect, it, vi } from "vitest";
import { PlatformJwksCache } from "../src/jwks";
import { env } from "cloudflare:test";
import { personJoin } from "../src/join";
import { findJoinTarget, myShowRows, prospectivePerson, reservation } from "../src/db";
import type { CrewEntry } from "../src/adminApi";
import type { AccessClaims } from "../src/platform-verify";
import {
  CONNECT_ISS,
  ctxFor,
  connectJwks,
  machineToken,
  orgId,
  personId,
  personToken,
  platformKey,
  post,
  ScriptedPlacer,
  seedShow,
  showId,
  signJws,
  testDeps,
  value,
  ops,
  T0,
  type TestDeps,
} from "./helpers";
import { verifyJoinToken } from "./joinVerifier";
import type { SsoOrgToken } from "../src/ssoApi";
import { SESSION_COOKIE } from "../src/web/session";
import { addShow, call, orgToken, placeLive, webSession } from "./helpers";

const bearer = (t: string) => ({ authorization: `Bearer ${t}` });

// Verified platform claims for a person: drives the join logic past verification directly (the
// HTTP path with a signed token is covered by signed_in_join_with_connect_product_200).
const claims = (o: { person: string; org: string; shows?: string[] | "*"; product?: string[] }): AccessClaims =>
  ({ iss: "https://manage.corevideo.io", sub: o.person, org: o.org, kind: "person", product: o.product ?? ["pro", "connect"], roles: ["crew"], shows: o.shows ?? "*", iat: T0, exp: T0 + 3600, jti: "jti" }) as AccessClaims;
const join = async (deps: TestDeps, c: AccessClaims, show: string) => personJoin(await ctxFor(deps), c, show);

describe("signed-in join", () => {
  it("signed_in_join_with_fixture_platform_token_ok", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const res = await join(deps, claims({ person: s.person, org: s.org, shows: [s.show] }), s.show);
    expect(res.status).toBe(200);
    const body = (await res.json()) as { node: string; token: string; ice: unknown[] };
    expect(body.node).toBe("wss://node.test");
    // The static node has no TURN relay (cloud nodes: test/turn.test.ts).
    expect(body.ice).toEqual([]);
    const r = await verifyJoinToken(body.token, (await connectJwks(deps)) as never, CONNECT_ISS, T0);
    expect(r).toMatchObject({ ok: true, claims: { sub: s.crew, show: s.show, org: s.org, name: "Director" } });
  });

  it("signed_in_join_with_connect_product_200", async () => {
    // A signed platform person token carrying `connect` verifies with the vendored verifier
    // (PERSON_PRODUCTS includes it since the platform's Connect change) and joins over HTTP.
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    for (const product of [["connect"], ["pro", "edge", "volt", "connect"]]) {
      const token = await personToken(k, { person: s.person, org: s.org, shows: [s.show], now: T0, product });
      const res = await post(deps, "/api/join", { show: s.show }, bearer(token));
      expect(res.status, JSON.stringify(product)).toBe(200);
      const body = (await res.json()) as { token: string };
      const r = await verifyJoinToken(body.token, (await connectJwks(deps)) as never, CONNECT_ISS, T0);
      expect(r).toMatchObject({ ok: true, claims: { sub: s.crew, show: s.show, org: s.org } });
    }
  });

  it("signed_in_join_with_shows_star_ok", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    expect((await join(deps, claims({ person: s.person, org: s.org, shows: "*" }), s.show)).status).toBe(200);
  });

  it("signed_in_join_requires_connect_product", async () => {
    // A verified person token without `connect` in its products: 403, whatever else is right.
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    for (const product of [["pro"], ["pro", "edge", "volt"]]) {
      const token = await personToken(k, { person: s.person, org: s.org, shows: [s.show], now: T0, product });
      const res = await post(deps, "/api/join", { show: s.show }, bearer(token));
      expect(res.status, JSON.stringify(product)).toBe(403);
      expect(await res.json()).toEqual({ error: "forbidden" });
    }
    // The same check past verification.
    expect((await join(deps, claims({ person: s.person, org: s.org, product: ["pro"] }), s.show)).status).toBe(403);
    expect((await join(deps, claims({ person: s.person, org: s.org, product: ["connect"] }), s.show)).status).toBe(200);
  });

  it("signed_in_join_bad_token_401", async () => {
    const k = await platformKey();
    const other = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const good = { person: s.person, org: s.org, shows: [s.show] };
    const cases: [string, Record<string, string>][] = [
      ["no header", {}],
      ["not bearer", { authorization: "Basic abc" }],
      ["garbage", bearer("abc.def.ghi")],
      ["other key", bearer(await personToken(other, { ...good, now: T0 }))],
      ["expired", bearer(await personToken(k, { ...good, now: T0 - 3600 - 60 }))],
      ["wrong issuer", bearer(await personToken(k, { ...good, now: T0, iss: "https://evil.example" }))],
      [
        "connect join token is not a platform token",
        bearer(await signJws(k.privateKey, { alg: "ES256", typ: "cj+jwt", kid: k.kid }, { iss: "https://manage.corevideo.io" })),
      ],
    ];
    for (const [what, headers] of cases) {
      const res = await post(deps, "/api/join", { show: s.show }, headers);
      expect(res.status, what).toBe(401);
    }
  });

  it("machine_token_rejected_for_join", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const token = await machineToken(k, { org: s.org, now: T0 });
    const res = await post(deps, "/api/join", { show: s.show }, bearer(token));
    expect(res.status).toBe(401);
  });

  it("signed_in_join_wrong_org_403", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    expect((await join(deps, claims({ person: s.person, org: orgId() }), s.show)).status).toBe(403);
  });

  it("signed_in_join_show_not_in_shows_403", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    expect((await join(deps, claims({ person: s.person, org: s.org, shows: [showId()] }), s.show)).status).toBe(403);
  });

  it("signed_in_join_not_member_403", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    expect((await join(deps, claims({ person: personId(), org: s.org, shows: [s.show] }), s.show)).status).toBe(403);
  });

  it("signed_in_join_unknown_show_403", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    expect((await join(deps, claims({ person: s.person, org: s.org }), showId())).status).toBe(403);
  });

  it("signed_in_join_bad_body_400", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const token = await personToken(k, { person: s.person, org: s.org, shows: "*", now: T0 });
    for (const body of [{}, { show: 5 }, { show: "s_short" }, { show: s.show, extra: true }]) {
      expect((await post(deps, "/api/join", body, bearer(token))).status, JSON.stringify(body)).toBe(400);
    }
  });

  it("guest_link_member_cannot_be_joined_by_person_id_match", async () => {
    // A guest_link member has person = null; no platform person maps to it.
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const lone = personId();
    expect((await join(deps, claims({ person: lone, org: s.org }), s.show)).status).toBe(403);
  });

  it("signed_in_join_placement_states", async () => {
    const k = await platformKey();
    const placer = new ScriptedPlacer([{ state: "starting", retry_after_s: 3 }, { state: "at_capacity" }]);
    const deps = testDeps({ platform: k.jwks, placer });
    const s = await seedShow(deps);
    const a = await join(deps, claims({ person: s.person, org: s.org }), s.show);
    expect(a.status).toBe(202);
    expect(await a.json()).toEqual({ status: "starting", retry_after_s: 3 });
    const b = await join(deps, claims({ person: s.person, org: s.org }), s.show);
    expect(b.status).toBe(503);
    expect(await b.json()).toEqual({ status: "at_capacity" });
  });

  it("profile_name_over_40_truncated_in_token", async () => {
    // A stored name the verifier would refuse is repaired (stripped, truncated), never refused.
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    await env.DB.prepare("UPDATE members SET name = ? WHERE show_id = ? AND id = ?")
      .bind(" \u202e" + "N".repeat(45), s.show, s.crew)
      .run();
    const res = await join(deps, claims({ person: s.person, org: s.org }), s.show);
    expect(res.status).toBe(200);
    const r = await verifyJoinToken(((await res.json()) as { token: string }).token, (await connectJwks(deps)) as never, CONNECT_ISS, T0);
    expect(r).toMatchObject({ ok: true, claims: { name: "N".repeat(40) } });
  });

  it("invisible_profile_name_falls_back_to_member", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    await env.DB.prepare("UPDATE members SET name = ? WHERE show_id = ? AND id = ?").bind("\u3164\u200d\ufe0f", s.show, s.crew).run();
    const res = await join(deps, claims({ person: s.person, org: s.org }), s.show);
    expect(res.status).toBe(200);
    const r = await verifyJoinToken(((await res.json()) as { token: string }).token, (await connectJwks(deps)) as never, CONNECT_ISS, T0);
    expect(r).toMatchObject({ ok: true, claims: { name: "Member" } });
  });

  it("node_secret_does_not_authorize_join", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    expect((await post(deps, "/api/join", { show: s.show }, { authorization: `Bearer ${env.NODE_SECRET}` })).status).toBe(401);
  });

  it("archived_show_join_refused_403", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    await value(ops(deps).syncCrew(s.admin, { ...s.ps, archived: true }, s.crewList));
    expect((await join(deps, claims({ person: s.person, org: s.org }), s.show)).status).toBe(403);
  });
});

describe("platform JWKS fetch", () => {
  afterEach(() => vi.restoreAllMocks());
  const URL_ = "https://manage.test/.well-known/jwks.json";

  it("fetches_caches_and_refuses_bad_sets", async () => {
    const k = await platformKey();
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify(k.jwks)));
    const cache = new PlatformJwksCache(URL_);
    expect(await cache.get()).toEqual(k.jwks);
    expect(await cache.get()).toEqual(k.jwks);
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    expect(fetchSpy.mock.calls[0]![1]).toMatchObject({ redirect: "manual" });

    for (const body of [JSON.stringify({ keys: [{ ...k.jwks.keys[0], d: "x" }] }), JSON.stringify({ keys: [] }), "[]", "x".repeat(70_000)]) {
      fetchSpy.mockImplementation(async () => new Response(body));
      await expect(new PlatformJwksCache(URL_).get()).rejects.toThrow();
    }
    fetchSpy.mockImplementation(async () => new Response("nope", { status: 500 }));
    await expect(new PlatformJwksCache(URL_).get()).rejects.toThrow();
    fetchSpy.mockImplementation(async () => new Response(null, { status: 302, headers: { location: "https://evil.example/jwks" } }));
    await expect(new PlatformJwksCache(URL_).get()).rejects.toThrow();
    // A failure is not retried at once.
    const failing = new PlatformJwksCache(URL_);
    fetchSpy.mockClear();
    fetchSpy.mockImplementation(async () => new Response("nope", { status: 500 }));
    await expect(failing.get()).rejects.toThrow();
    await expect(failing.get()).rejects.toThrow(/recently/);
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    await expect(new PlatformJwksCache("http://manage.test/jwks.json").get()).rejects.toThrow(/https/);
  });

  it("join_503_when_platform_keys_unavailable", async () => {
    const k = await platformKey();
    const deps = testDeps({
      platformJwks: async () => {
        throw new Error("down");
      },
    });
    const s = await seedShow(deps);
    const token = await personToken(k, { person: s.person, org: s.org, shows: "*", now: T0 });
    expect((await post(deps, "/api/join", { show: s.show }, bearer(token))).status).toBe(503);
  });
});

// ---- signed-in join from a Connect web session (plan Task 4) ----

const URL_JWKS = "https://manage.test/.well-known/jwks.json";
const joinWith = (deps: TestDeps, show: string, cookie: string | null, origin: string | null = env.PUBLIC_ORIGIN) => {
  const headers: Record<string, string> = {};
  if (cookie !== null) headers.cookie = cookie;
  if (origin !== null) headers.origin = origin;
  return post(deps, "/api/join", { show }, headers);
};

async function liveSetup(o: { tokenAt?: number } = {}) {
  const k = await platformKey();
  const placer = new ScriptedPlacer([{ state: "ready", node: "wss://node.test" }]);
  const deps = testDeps({ platform: k.jwks, placer });
  const s = await seedShow(deps);
  await placeLive(s.show);
  const tok = await orgToken(k, { person: s.person, org: s.org, now: o.tokenAt ?? T0 });
  return { k, deps, s, tok, placer };
}

describe("session join", () => {
  afterEach(() => vi.restoreAllMocks());

  it("session_join_ok", async () => {
    const { deps, s, tok } = await liveSetup();
    const { cookie } = await webSession(deps, s.person, [tok]);
    const res = await joinWith(deps, s.show, cookie);
    expect(res.status).toBe(200);
    const body = (await res.json()) as { node: string; token: string; ice: unknown[] };
    expect(Object.keys(body).sort()).toEqual(["ice", "node", "token"]);
    expect(body.node).toBe("wss://node.test");
    const r = await verifyJoinToken(body.token, (await connectJwks(deps)) as never, CONNECT_ISS, T0);
    expect(r).toMatchObject({ ok: true, claims: { sub: s.crew, show: s.show, org: s.org } });
    // Cached tokens with plenty of life: Manage is not asked.
    expect(deps.sso.calls).toEqual([]);
  });

  it("session_join_cross_origin_403", async () => {
    const { deps, s, tok, placer } = await liveSetup();
    const { cookie } = await webSession(deps, s.person, [tok]);
    for (const origin of ["https://evil.test", "null", null, "http://connect.corevideo.io"]) {
      const res = await joinWith(deps, s.show, cookie, origin);
      expect(res.status, String(origin)).toBe(403);
    }
    expect(placer.calls).toEqual([]);
  });

  it("session_join_no_session_401", async () => {
    const { deps, s, placer } = await liveSetup();
    for (const cookie of [null, `${SESSION_COOKIE}=${"A".repeat(43)}`]) {
      const res = await joinWith(deps, s.show, cookie);
      expect(res.status).toBe(401);
      expect(await res.json()).toEqual({ error: "signed_out" });
    }
    expect(placer.calls).toEqual([]);
  });

  it("session_join_uses_cached_token_when_platform_down", async () => {
    // 100 s left: under the 120 s the cache is trusted for, so Manage is asked; it is down; 100 >= 60.
    const { deps, s, tok } = await liveSetup({ tokenAt: T0 - 3500 });
    const { cookie } = await webSession(deps, s.person, [tok]);
    deps.sso.answers.access = new Error("platform down");
    vi.spyOn(console, "error").mockImplementation(() => {});
    const res = await joinWith(deps, s.show, cookie);
    expect(res.status).toBe(200);
    expect(deps.sso.calls.map((c) => c.method)).toEqual(["access"]);
  });

  it("session_join_503_when_cache_expired_and_platform_down", async () => {
    const { deps, s, tok, placer } = await liveSetup({ tokenAt: T0 - 3570 });
    const { cookie } = await webSession(deps, s.person, [tok]);
    deps.sso.answers.access = new Error("platform down");
    vi.spyOn(console, "error").mockImplementation(() => {});
    const res = await joinWith(deps, s.show, cookie);
    expect(res.status).toBe(503);
    expect(await res.json()).toEqual({ error: "platform_unavailable" });
    expect(placer.calls).toEqual([]);
  });

  it("session_join_refreshes_when_no_token_for_show_org", async () => {
    const { k, deps, s } = await liveSetup();
    const elsewhere = await orgToken(k, { person: s.person, org: orgId(), now: T0 });
    const { cookie } = await webSession(deps, s.person, [elsewhere]);
    const mine = await orgToken(k, { person: s.person, org: s.org, now: T0 });
    deps.sso.answers.access = { ok: true, value: { person: { id: s.person, name: "Ada" }, orgs: [elsewhere, mine] } };
    const res = await joinWith(deps, s.show, cookie);
    expect(res.status).toBe(200);
    expect(deps.sso.calls.map((c) => c.method)).toEqual(["access"]);
  });

  it("session_join_removed_member_403", async () => {
    const { deps, s, tok, placer } = await liveSetup();
    const { cookie } = await webSession(deps, s.person, [tok]);
    await value(ops(deps).syncCrew(s.admin, s.ps, []));
    const res = await joinWith(deps, s.show, cookie);
    expect(res.status).toBe(403);
    expect(placer.calls).toEqual([]);
  });

  it("session_join_after_grant_revoked_401", async () => {
    const { k, deps, s, placer } = await liveSetup();
    // No token for the show's org: Manage is asked, and the grant is gone.
    const elsewhere = await orgToken(k, { person: s.person, org: orgId(), now: T0 });
    const { cookie } = await webSession(deps, s.person, [elsewhere]);
    deps.sso.answers.access = { ok: false, error: "invalid_grant" };
    const res = await joinWith(deps, s.show, cookie);
    expect(res.status).toBe(401);
    expect(await res.json()).toEqual({ error: "signed_out" });
    expect(placer.calls).toEqual([]);
    expect((await joinWith(deps, s.show, cookie)).status).toBe(401);
  });

  it("session_join_forged_show_of_other_org_403", async () => {
    const { deps, s, tok, placer } = await liveSetup();
    const other = await seedShow(deps);
    await placeLive(other.show);
    const { cookie } = await webSession(deps, s.person, [tok]);
    accessOkFor(deps, s.person, [tok]);
    const res = await joinWith(deps, other.show, cookie);
    expect(res.status).toBe(403);
    expect(await res.json()).toEqual({ error: "forbidden" });
    expect(deps.sso.calls.map((c) => c.method)).toEqual(["access"]);
    expect(placer.calls).toEqual([]);
    // An unknown show answers the same.
    expect((await joinWith(deps, showId(), cookie)).status).toBe(403);
  });

  it("session_join_not_open_409", async () => {
    const k = await platformKey();
    const placer = new ScriptedPlacer([{ state: "ready", node: "wss://node.test" }]);
    const deps = testDeps({ platform: k.jwks, placer });
    const s = await seedShow(deps);
    const later = await addShow(deps, s, { starts_at: T0 + 3 * 3600, ends_at: T0 + 5 * 3600 });
    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0 });
    const { cookie } = await webSession(deps, s.person, [tok]);
    const res = await joinWith(deps, later, cookie);
    expect(res.status).toBe(409);
    expect(await res.json()).toEqual({ error: "not_open" });
    // Unscheduled, never started: not open either. Not a member: 403 (no oracle), not 409.
    expect((await joinWith(deps, s.show, cookie)).status).toBe(409);
    const notMine = await addShow(deps, s, { starts_at: T0 + 3 * 3600, ends_at: T0 + 5 * 3600, crew: [] });
    expect((await joinWith(deps, notMine, cookie)).status).toBe(403);
    expect(placer.calls).toEqual([]);
    // The bearer path is unchanged: a member's own token joins a show that is not open.
    const bearerRes = await post(deps, "/api/join", { show: later }, bearer(tok.token));
    expect(bearerRes.status).toBe(200);
  });

  it("session_join_open_ended_show_window", async () => {
    const k = await platformKey();
    const placer = new ScriptedPlacer([{ state: "ready", node: "wss://node.test" }]);
    const deps = testDeps({ platform: k.jwks, placer });
    const s = await seedShow(deps);
    const closed = await addShow(deps, s, { starts_at: T0 - 12 * 3600 });
    const open = await addShow(deps, s, { starts_at: T0 - 12 * 3600 + 1 });
    const placed = await addShow(deps, s, { starts_at: T0 - 12 * 3600 });
    await placeLive(placed);
    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0 });
    const { cookie } = await webSession(deps, s.person, [tok]);
    const closedRes = await joinWith(deps, closed, cookie);
    expect(closedRes.status).toBe(409);
    expect(await closedRes.json()).toEqual({ error: "not_open" });
    expect(placer.calls).toEqual([]);
    expect((await joinWith(deps, open, cookie)).status).toBe(200);
    expect((await joinWith(deps, placed, cookie)).status).toBe(200);
  });

  it("session_join_uses_and_verifies_a_token_in_the_60_to_119_s_window", async () => {
    const { deps, s, tok } = await liveSetup({ tokenAt: T0 - 3540 });
    const { cookie } = await webSession(deps, s.person, [tok]);
    deps.sso.answers.access = new Error("platform down");
    vi.spyOn(console, "error").mockImplementation(() => {});
    expect((await joinWith(deps, s.show, cookie)).status).toBe(200);
    // The same token with its signature broken is refused, not trusted from the cache.
    const forged = { ...tok, token: tok.token.slice(0, -4) + (tok.token.endsWith("AAAA") ? "BBBB" : "AAAA") };
    const second = await webSession(deps, s.person, [forged]);
    expect((await joinWith(deps, s.show, second.cookie)).status).toBe(403);
  });

  it("session_join_jwks_unavailable_is_platform_unavailable", async () => {
    const k = await platformKey();
    const deps = testDeps({
      platformJwks: async () => {
        throw new Error("down");
      },
    });
    const s = await seedShow(deps);
    await placeLive(s.show);
    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0 });
    const { cookie } = await webSession(deps, s.person, [tok]);
    const res = await joinWith(deps, s.show, cookie);
    expect(res.status).toBe(503);
    expect(await res.json()).toEqual({ error: "platform_unavailable" });
  });

  it("key_rotation_refuses_tokens_of_a_removed_kid", async () => {
    const oldKey = await platformKey("plat-old");
    const newKey = await platformKey("plat-new");
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify(oldKey.jwks)));
    let cache = new PlatformJwksCache(URL_JWKS);
    const deps = testDeps({ platformJwks: () => cache.get(env.DB) });
    const s = await seedShow(deps);
    await placeLive(s.show);
    const oldTok = await orgToken(oldKey, { person: s.person, org: s.org, now: T0 });
    const newTok = await orgToken(newKey, { person: s.person, org: s.org, now: T0 });
    vi.spyOn(console, "error").mockImplementation(() => {});
    expect((await joinWith(deps, s.show, (await webSession(deps, s.person, [oldTok])).cookie)).status).toBe(200);
    // Manage rotates: the new set has only the new kid. Once it is fetched, the old kid's token is refused.
    fetchSpy.mockImplementation(async () => new Response(JSON.stringify(newKey.jwks)));
    cache = new PlatformJwksCache(URL_JWKS);
    expect((await joinWith(deps, s.show, (await webSession(deps, s.person, [oldTok])).cookie)).status).toBe(403);
    expect((await joinWith(deps, s.show, (await webSession(deps, s.person, [newTok])).cookie)).status).toBe(200);
    expect(JSON.parse((await env.DB.prepare("SELECT jwks FROM platform_jwks WHERE id = 1").first<string>("jwks"))!)).toEqual(newKey.jwks);
  });

  it("stored_jwks_older_than_7_days_refused", async () => {
    const k = await platformKey();
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify(k.jwks)));
    await new PlatformJwksCache(URL_JWKS).get(env.DB);
    fetchSpy.mockImplementation(async () => {
      throw new Error("manage down");
    });
    const logs: string[] = [];
    vi.spyOn(console, "error").mockImplementation((...a: unknown[]) => void logs.push(a.map(String).join(" ")));
    const nowS = Math.floor(Date.now() / 1000);
    await env.DB.prepare("UPDATE platform_jwks SET fetched_at = ? WHERE id = 1").bind(nowS - 7 * 24 * 3600 + 30).run();
    expect(await new PlatformJwksCache(URL_JWKS).get(env.DB)).toEqual(k.jwks);
    expect(logs.join(" ")).toMatch(/"age_s":60\d{4}/);
    await env.DB.prepare("UPDATE platform_jwks SET fetched_at = ? WHERE id = 1").bind(nowS - 7 * 24 * 3600 - 1).run();
    await expect(new PlatformJwksCache(URL_JWKS).get(env.DB)).rejects.toThrow();
  });

  it("fresh_isolate_joins_on_cached_token_with_manage_down", async () => {
    const k = await platformKey();
    // A successful fetch on some earlier isolate stored the set in D1.
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify(k.jwks)));
    await new PlatformJwksCache(URL_JWKS).get(env.DB);
    // Now Manage is down: JWKS fetch and access both fail, on a fresh isolate (new cache).
    fetchSpy.mockImplementation(async () => {
      throw new Error("manage down");
    });
    vi.spyOn(console, "error").mockImplementation(() => {});
    const fresh = new PlatformJwksCache(URL_JWKS);
    const deps = testDeps({ platformJwks: () => fresh.get(env.DB) });
    const s = await seedShow(deps);
    await placeLive(s.show);
    const tok = await orgToken(k, { person: s.person, org: s.org, now: T0 - 3500 });
    const { cookie } = await webSession(deps, s.person, [tok]);
    deps.sso.answers.access = new Error("platform down");
    const res = await joinWith(deps, s.show, cookie);
    expect(res.status).toBe(200);
  });

  it("jwks_persisted_only_when_valid", async () => {
    const k = await platformKey();
    const stored = () => env.DB.prepare("SELECT jwks FROM platform_jwks WHERE id = 1").first<string>("jwks");
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify(k.jwks)));
    await new PlatformJwksCache(URL_JWKS).get(env.DB);
    expect(JSON.parse((await stored())!)).toEqual(k.jwks);
    for (const body of [JSON.stringify({ keys: [{ ...k.jwks.keys[0], d: "x" }] }), JSON.stringify({ keys: [] }), "[]", "{"]) {
      fetchSpy.mockImplementation(async () => new Response(body));
      // The bad set is refused; the stored good one is served instead.
      expect(await new PlatformJwksCache(URL_JWKS).get(env.DB)).toEqual(k.jwks);
      expect(JSON.parse((await stored())!)).toEqual(k.jwks);
    }
    // A corrupted row is never served.
    await env.DB.prepare("UPDATE platform_jwks SET jwks = ? WHERE id = 1").bind(JSON.stringify({ keys: [{ ...k.jwks.keys[0], d: "x" }] })).run();
    fetchSpy.mockImplementation(async () => new Response("nope", { status: 500 }));
    await expect(new PlatformJwksCache(URL_JWKS).get(env.DB)).rejects.toThrow();
  });

  it("session_end_changes_no_show_config", async () => {
    const { deps, s, tok } = await liveSetup();
    const snapshot = async () =>
      JSON.stringify([
        await env.DB.prepare("SELECT version FROM shows WHERE id = ?").bind(s.show).first(),
        (await env.DB.prepare("SELECT * FROM members WHERE show_id = ? ORDER BY id").bind(s.show).all()).results,
        (await env.DB.prepare("SELECT * FROM placements WHERE show_id = ?").bind(s.show).all()).results,
      ]);
    const { cookie } = await webSession(deps, s.person, [tok]);
    expect((await joinWith(deps, s.show, cookie)).status).toBe(200);
    const before = await snapshot();
    deps.sso.answers.revoke = { ok: true, value: null };
    const out = await call(deps, "/auth/signout", { method: "POST", headers: { cookie, origin: env.PUBLIC_ORIGIN } });
    expect(out.status).toBe(204);
    expect(await snapshot()).toBe(before);
    const second = await webSession(deps, s.person, [tok]);
    deps.sso.answers.access = { ok: false, error: "invalid_grant" };
    expect((await call(deps, "/api/me", { headers: { cookie: second.cookie } })).status).toBe(401);
    expect(await snapshot()).toBe(before);
  });
});

function accessOkFor(deps: TestDeps, person: string, orgs: SsoOrgToken[]) {
  deps.sso.answers.access = { ok: true, value: { person: { id: person, name: "Ada" }, orgs } };
}

describe("invited crew joins", () => {
  it("invited_row_is_never_joinable", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const cl: CrewEntry[] = [...s.crewList, { invite_id: "i_" + "A".repeat(16), name: "cy@example.com", email: "cy@example.com", crew_role: "a1" }];
    const v = await value(ops(deps).getShow(s.admin, s.ps, cl));
    const id = v.members.find((x) => x.kind === "invited")!.member;
    expect(await ops(deps).createLink(s.admin, s.ps, cl, { member: id, expires_at: deps.clock.now + 60, max_uses: 1 })).toEqual({ ok: false, status: 404, error: "not_found" });
    for (const p of [prospectivePerson(id), personId()]) {
      expect((await findJoinTarget(env.DB, s.show, p))!.member).toBeNull();
      expect(await myShowRows(env.DB, p, [s.org])).toEqual([]);
    }
    // Reservation: the one person plus guest slots; the invited row reserves nothing.
    expect(await reservation(env.DB, s.show)).toBe(1 + 5);
  });
});
