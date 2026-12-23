import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import {
  ADMIN,
  call,
  CONNECT_ISS,
  connectJwks,
  createLink,
  post,
  ScriptedPlacer,
  seedShow,
  testDeps,
} from "./helpers";
import { StaticPlacer } from "../src/placer";
import { verifyJoinToken } from "./joinVerifier";

const uses = async (id: string) =>
  (await env.DB.prepare("SELECT uses FROM guest_links WHERE id = ?").bind(id).first<{ uses: number }>())!.uses;

describe("guest join", () => {
  it("guest_join_returns_token_verifiable_with_jwks", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    expect(link.code).toMatch(/^[a-z2-7]{26}$/);
    expect(link.url).toBe(`https://connect.corevideo.io/j#${link.code}`);

    const res = await post(deps, "/api/guest", { code: link.code, name: "  Camera 3 " });
    expect(res.status).toBe(200);
    expect(res.headers.get("cache-control")).toBe("no-store");
    const body = (await res.json()) as { node: string; token: string; ice: unknown[] };
    expect(body.node).toBe("wss://node.test");
    expect(body.ice).toEqual([]);

    const jwks = await connectJwks(deps);
    const r = await verifyJoinToken(body.token, jwks as never, CONNECT_ISS, deps.clock.now + 1);
    expect(r).toMatchObject({ ok: true });
    if (!r.ok) return;
    expect(r.claims).toMatchObject({ sub: s.guest, show: s.show, org: s.org, name: "Camera 3", iat: deps.clock.now, exp: deps.clock.now + 120 });
    expect(await uses(link.id)).toBe(1);
  });

  it("guest_code_is_case_insensitive_but_shape_checked", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    expect((await post(deps, "/api/guest", { code: link.code.toUpperCase(), name: "A" })).status).toBe(200);
    for (const bad of [link.code.slice(1), link.code + "a", link.code.slice(0, 25) + "1", "%00", "x".repeat(300)]) {
      expect((await post(deps, "/api/guest", { code: bad, name: "A" })).status, bad).toBe(404);
    }
  });

  it("guest_link_unknown_404", async () => {
    const deps = testDeps();
    const res = await post(deps, "/api/guest", { code: "a".repeat(26), name: "A" });
    expect(res.status).toBe(404);
  });

  it("guest_link_expired_404", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s, { expires_at: deps.clock.now + 60 });
    deps.clock.now += 60;
    const res = await post(deps, "/api/guest", { code: link.code, name: "A" });
    expect(res.status).toBe(404);
    expect(await uses(link.id)).toBe(0);
  });

  it("guest_link_revoked_404", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const del = await call(deps, `/api/admin/links/${link.id}`, { method: "DELETE", headers: ADMIN });
    expect(del.status).toBe(200);
    expect((await post(deps, "/api/guest", { code: link.code, name: "A" })).status).toBe(404);
  });

  it("guest_link_of_deleted_member_404", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const del = await call(deps, `/api/admin/shows/${s.show}/members/${s.guest}`, { method: "DELETE", headers: ADMIN });
    expect(del.status).toBe(200);
    expect((await post(deps, "/api/guest", { code: link.code, name: "A" })).status).toBe(404);
  });

  it("guest_link_max_uses_is_atomic", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s, { max_uses: 5 });
    const results = await Promise.all(Array.from({ length: 20 }, () => post(deps, "/api/guest", { code: link.code, name: "Guest" })));
    const statuses = results.map((r) => r.status);
    expect(statuses.filter((c) => c === 200)).toHaveLength(5);
    expect(statuses.filter((c) => c === 409)).toHaveLength(15);
    expect(await uses(link.id)).toBe(5);
  });

  it("guest_name_empty_or_over_40_rejected", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    for (const name of ["", "   ", "\u202e\u200b", "a".repeat(41), 42, null]) {
      const res = await post(deps, "/api/guest", { code: link.code, name });
      expect(res.status, JSON.stringify(name)).toBe(400);
    }
    for (const body of ["not json", "[]", JSON.stringify({ code: link.code, name: "a", extra: 1 }), JSON.stringify({ name: "a" }), JSON.stringify({ code: 5, name: "a" })]) {
      const res = await call(deps, "/api/guest", { method: "POST", headers: { "content-type": "application/json" }, body });
      expect(res.status, body).toBe(400);
    }
    expect((await post(deps, "/api/guest", { code: link.code, name: "a".repeat(40) })).status).toBe(200);
    expect(await uses(link.id)).toBe(1);
  });

  it("guest_name_is_normalized_before_signing", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const res = await post(deps, "/api/guest", { code: link.code, name: "\u200b \u202eBob\u0000 " });
    expect(res.status).toBe(200);
    const { token } = (await res.json()) as { token: string };
    const r = await verifyJoinToken(token, (await connectJwks(deps)) as never, CONNECT_ISS, deps.clock.now);
    expect(r).toMatchObject({ ok: true, claims: { name: "Bob" } });
  });

  it("join_202_while_starting_does_not_consume_guest_use", async () => {
    const placer = new ScriptedPlacer([
      { state: "starting", retry_after_s: 7 },
      { state: "ready", node: "wss://n2.test" },
    ]);
    const deps = testDeps({ placer });
    const s = await seedShow(deps);
    const link = await createLink(deps, s, { max_uses: 1 });

    const first = await post(deps, "/api/guest", { code: link.code, name: "A" });
    expect(first.status).toBe(202);
    expect(await first.json()).toEqual({ status: "starting", retry_after_s: 7 });
    expect(await uses(link.id)).toBe(0);

    const second = await post(deps, "/api/guest", { code: link.code, name: "A" });
    expect(second.status).toBe(200);
    expect(((await second.json()) as { node: string }).node).toBe("wss://n2.test");
    expect(await uses(link.id)).toBe(1);
    // Reservation = person members + guest_slots (default 5).
    expect(placer.calls[0]).toEqual({ show: s.show, reservation: 1 + 5 });
  });

  it("join_503_at_capacity", async () => {
    const deps = testDeps({ placer: new ScriptedPlacer([{ state: "at_capacity" }]) });
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const res = await post(deps, "/api/guest", { code: link.code, name: "A" });
    expect(res.status).toBe(503);
    expect(await res.json()).toEqual({ status: "at_capacity" });
    expect(await uses(link.id)).toBe(0);
  });

  it("used_up_link_409_even_while_starting", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s, { max_uses: 1 });
    expect((await post(deps, "/api/guest", { code: link.code, name: "A" })).status).toBe(200);
    expect((await post(deps, "/api/guest", { code: link.code, name: "A" })).status).toBe(409);
  });

  it("misconfigured_placer_500_and_no_use_counted", async () => {
    for (const placer of [new StaticPlacer(""), new StaticPlacer("http://node.example"), new ScriptedPlacer([{ state: "ready", node: "javascript:alert(1)" }]), new ScriptedPlacer([{ state: "starting", retry_after_s: 0 }])]) {
      const deps = testDeps({ placer });
      const s = await seedShow(deps);
      const link = await createLink(deps, s);
      const res = await post(deps, "/api/guest", { code: link.code, name: "A" });
      expect(res.status).toBe(500);
      expect(await res.json()).toEqual({ error: "misconfigured" });
      expect(await uses(link.id)).toBe(0);
    }
  });

  it("guest_body_limits", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const big = await call(deps, "/api/guest", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ code: link.code, name: "a".repeat(5000) }) });
    expect(big.status).toBe(413);
    const plain = await call(deps, "/api/guest", { method: "POST", headers: { "content-type": "text/plain" }, body: JSON.stringify({ code: link.code, name: "A" }) });
    expect(plain.status).toBe(415);
    expect(await uses(link.id)).toBe(0);
  });

  it("guest_join_needs_post", async () => {
    const deps = testDeps();
    expect((await call(deps, "/api/guest")).status).toBe(405);
  });

  it("guest_code_never_in_a_url", async () => {
    // Request URLs are logged, so the code must never be in a path or query: the route is static, a
    // code in the path is not a route, and link URLs carry the code only in the fragment.
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const u = new URL(link.url);
    expect(u.origin).toBe("https://connect.corevideo.io");
    expect(u.pathname).toBe("/j");
    expect(u.search).toBe("");
    expect(u.hash).toBe(`#${link.code}`);
    expect(u.pathname + u.search).not.toContain(link.code);
    // The old path form is gone: nothing answers, and nothing is consumed.
    for (const path of [`/api/guest/${link.code}`, `/api/guest?code=${link.code}`, `/j/${link.code}`]) {
      const res = await call(deps, path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ name: "A" }) });
      expect([400, 404], path).toContain(res.status);
    }
    expect(await uses(link.id)).toBe(0);
    // The body form works, from a URL that holds no code.
    const ok = await post(deps, "/api/guest", { code: link.code, name: "A" });
    expect(ok.status).toBe(200);
    expect(await uses(link.id)).toBe(1);
  });
});
