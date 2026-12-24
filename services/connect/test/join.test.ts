import { afterEach, describe, expect, it, vi } from "vitest";
import { PlatformJwksCache } from "../src/jwks";
import {
  ADMIN,
  CONNECT_ISS,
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
  T0,
} from "./helpers";
import { verifyJoinToken } from "./joinVerifier";

const bearer = (t: string) => ({ authorization: `Bearer ${t}` });

describe("signed-in join", () => {
  it("signed_in_join_with_fixture_platform_token_ok", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const token = await personToken(k, { person: s.person, org: s.org, shows: [s.show], now: T0 });
    const res = await post(deps, "/api/join", { show: s.show }, bearer(token));
    expect(res.status).toBe(200);
    const body = (await res.json()) as { node: string; token: string; ice: unknown[] };
    expect(body.node).toBe("wss://node.test");
    // The static node has no TURN relay (cloud nodes: test/turn.test.ts).
    expect(body.ice).toEqual([]);
    const r = await verifyJoinToken(body.token, (await connectJwks(deps)) as never, CONNECT_ISS, T0);
    expect(r).toMatchObject({ ok: true, claims: { sub: s.crew, show: s.show, org: s.org, name: "Director" } });
  });

  it("signed_in_join_with_shows_star_ok", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const token = await personToken(k, { person: s.person, org: s.org, shows: "*", now: T0 });
    expect((await post(deps, "/api/join", { show: s.show }, bearer(token))).status).toBe(200);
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
    const token = await personToken(k, { person: s.person, org: orgId(), shows: "*", now: T0 });
    expect((await post(deps, "/api/join", { show: s.show }, bearer(token))).status).toBe(403);
  });

  it("signed_in_join_show_not_in_shows_403", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const token = await personToken(k, { person: s.person, org: s.org, shows: [showId()], now: T0 });
    expect((await post(deps, "/api/join", { show: s.show }, bearer(token))).status).toBe(403);
  });

  it("signed_in_join_not_member_403", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const token = await personToken(k, { person: personId(), org: s.org, shows: [s.show], now: T0 });
    expect((await post(deps, "/api/join", { show: s.show }, bearer(token))).status).toBe(403);
  });

  it("signed_in_join_unknown_show_403", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const token = await personToken(k, { person: s.person, org: s.org, shows: "*", now: T0 });
    expect((await post(deps, "/api/join", { show: showId() }, bearer(token))).status).toBe(403);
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
    const token = await personToken(k, { person: lone, org: s.org, shows: "*", now: T0 });
    expect((await post(deps, "/api/join", { show: s.show }, bearer(token))).status).toBe(403);
  });

  it("signed_in_join_placement_states", async () => {
    const k = await platformKey();
    const placer = new ScriptedPlacer([{ state: "starting", retry_after_s: 3 }, { state: "at_capacity" }]);
    const deps = testDeps({ platform: k.jwks, placer });
    const s = await seedShow(deps);
    const token = await personToken(k, { person: s.person, org: s.org, shows: "*", now: T0 });
    const a = await post(deps, "/api/join", { show: s.show }, bearer(token));
    expect(a.status).toBe(202);
    expect(await a.json()).toEqual({ status: "starting", retry_after_s: 3 });
    const b = await post(deps, "/api/join", { show: s.show }, bearer(token));
    expect(b.status).toBe(503);
    expect(await b.json()).toEqual({ status: "at_capacity" });
  });

  it("profile_name_over_40_truncated_in_token", async () => {
    // Member names written through admin are capped at 40; a longer stored name (a future platform
    // profile sync) is truncated, never refused, when signing.
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const { env } = await import("cloudflare:test");
    await env.DB.prepare("UPDATE members SET name = ? WHERE show_id = ? AND id = ?")
      .bind(" \u202e" + "N".repeat(45), s.show, s.crew)
      .run();
    const token = await personToken(k, { person: s.person, org: s.org, shows: "*", now: T0 });
    const res = await post(deps, "/api/join", { show: s.show }, bearer(token));
    expect(res.status).toBe(200);
    const r = await verifyJoinToken(((await res.json()) as { token: string }).token, (await connectJwks(deps)) as never, CONNECT_ISS, T0);
    expect(r).toMatchObject({ ok: true, claims: { name: "N".repeat(40) } });
  });

  it("invisible_profile_name_falls_back_to_member", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    const { env } = await import("cloudflare:test");
    await env.DB.prepare("UPDATE members SET name = ? WHERE show_id = ? AND id = ?").bind("\u3164\u200d\ufe0f", s.show, s.crew).run();
    const token = await personToken(k, { person: s.person, org: s.org, shows: "*", now: T0 });
    const res = await post(deps, "/api/join", { show: s.show }, bearer(token));
    expect(res.status).toBe(200);
    const r = await verifyJoinToken(((await res.json()) as { token: string }).token, (await connectJwks(deps)) as never, CONNECT_ISS, T0);
    expect(r).toMatchObject({ ok: true, claims: { name: "Member" } });
  });

  it("unused_admin_headers_do_not_authorize_join", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks });
    const s = await seedShow(deps);
    expect((await post(deps, "/api/join", { show: s.show }, ADMIN)).status).toBe(401);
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
