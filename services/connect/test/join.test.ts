import { afterEach, describe, expect, it, vi } from "vitest";
import { PlatformJwksCache } from "../src/jwks";
import { env } from "cloudflare:test";
import { personJoin } from "../src/join";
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
