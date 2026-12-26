import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { turnSecret } from "../src/alloc/nodes";
import { personJoin } from "../src/join";
import type { AccessClaims } from "../src/platform-verify";
import { cloudNodeId, iceServers, turnCredential, TURN_TTL_S } from "../src/turn";
import {
  call,
  createLink,
  ctxFor,
  JSON_HDR,
  platformKey,
  post,
  ScriptedPlacer,
  seedShow,
  testDeps,
  T0,
} from "./helpers";

const NODE_ID = "abcdefghijklmnop";
const NODE_URL = `https://n-${NODE_ID}.${env.NODE_DOMAIN}`;
const HOST = `n-${NODE_ID}.${env.NODE_DOMAIN}`;

type Ice = { urls: string[]; username: string; credential: string };
const uses = async (id: string) =>
  (await env.DB.prepare("SELECT uses FROM guest_links WHERE id = ?").bind(id).first<{ uses: number }>())!.uses;

/** What coturn computes for a REST credential (use-auth-secret): base64(HMAC-SHA1(secret, username)). */
async function coturn(secret: string, username: string): Promise<string> {
  const enc = new TextEncoder();
  const k = await crypto.subtle.importKey("raw", enc.encode(secret), { name: "HMAC", hash: "SHA-1" }, false, ["sign"]);
  const mac = new Uint8Array(await crypto.subtle.sign("HMAC", k, enc.encode(username)));
  return btoa(String.fromCharCode(...mac));
}
const hex = (b64: string) => [...atob(b64)].map((c) => c.charCodeAt(0).toString(16).padStart(2, "0")).join("");

describe("turn credentials", () => {
  it("turn_credential_is_the_coturn_rest_scheme", async () => {
    const c = await turnCredential("shared-secret", "mb_abcdefghijklmnop", T0);
    expect(c.username).toBe(`${T0 + TURN_TTL_S}:mb_abcdefghijklmnop`);
    expect(c.credential).toBe(await coturn("shared-secret", c.username));
    // The reference itself against RFC 2202 test case 2 (HMAC-SHA1, key "Jefe").
    expect(hex(await coturn("Jefe", "what do ya want for nothing?"))).toBe("effcdf6ae5eb2fa2d27416d5f184df9c259a7c79");
  });

  it("turn_secret_is_per_node_and_not_the_node_secret", async () => {
    const a = await turnSecret(env.NODE_SECRET_KEY, NODE_ID);
    const b = await turnSecret(env.NODE_SECRET_KEY, "bbbbbbbbbbbbbbbb");
    expect(a).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(a).not.toBe(b);
    const { nodeSecret } = await import("../src/alloc/nodes");
    expect(a).not.toBe(await nodeSecret(env.NODE_SECRET_KEY, NODE_ID));
    await expect(turnSecret("short", NODE_ID)).rejects.toThrow();
    await expect(turnSecret(env.NODE_SECRET_KEY, "Not-A-Node")).rejects.toThrow();
  });

  it("only_cloud_node_names_get_turn", () => {
    const d = env.NODE_DOMAIN;
    expect(cloudNodeId(NODE_URL, d)).toBe(NODE_ID);
    expect(cloudNodeId(`https://N-${NODE_ID.toUpperCase()}.${d.toUpperCase()}`, d)).toBe(NODE_ID);
    for (const u of [
      "wss://node.test",
      "http://127.0.0.1:8080",
      `https://n-${NODE_ID}.evil.example`,
      `https://n-${NODE_ID}.${d}.evil.example`,
      `https://x.n-${NODE_ID}.${d}`,
      `https://n-short.${d}`,
      `https://n-${NODE_ID}0.${d}`,
      "not a url",
    ]) {
      expect(cloudNodeId(u, d), u).toBeNull();
    }
    expect(cloudNodeId(NODE_URL, "")).toBeNull();
  });

  it("ice_servers_name_the_node_coturn_on_udp_tcp_and_tls", async () => {
    // A node without the 443 front (no row here, or turns_443 = 0: an AMI before it) gets three URLs.
    const ice = await iceServers(env, NODE_URL, "mb_abcdefghijklmnop", T0);
    expect(ice).toHaveLength(1);
    expect(ice[0]!.urls).toEqual([`turn:${HOST}:3478?transport=udp`, `turn:${HOST}:3478?transport=tcp`, `turns:${HOST}:5349?transport=tcp`]);
    expect(ice[0]!.username).toBe(`${T0 + TURN_TTL_S}:mb_abcdefghijklmnop`);
    expect(ice[0]!.credential).toBe(await coturn(await turnSecret(env.NODE_SECRET_KEY, NODE_ID), ice[0]!.username));
    expect(await iceServers(env, "wss://node.test", "mb_abcdefghijklmnop", T0)).toEqual([]);
  });
});

/** A node row for NODE_ID, as bootstrap leaves it (turns_443 from the AMI's caps). */
async function cloudNode(turns443: 0 | 1): Promise<void> {
  await env.DB.prepare(
    `INSERT INTO nodes (id, region, name, state, capacity, turns_443, state_since, created_at)
     VALUES (?1, 'us-east-1', ?2, 'running', 100, ?3, ?4, ?4)
     ON CONFLICT (id) DO UPDATE SET turns_443 = excluded.turns_443`,
  )
    .bind(NODE_ID, HOST, turns443, T0)
    .run();
}

describe("turn over tls on 443", () => {
  it("ice_servers_add_turns_443_last_only_for_a_node_that_serves_it", async () => {
    const three = [`turn:${HOST}:3478?transport=udp`, `turn:${HOST}:3478?transport=tcp`, `turns:${HOST}:5349?transport=tcp`];
    await cloudNode(0);
    expect((await iceServers(env, NODE_URL, "mb_abcdefghijklmnop", T0))[0]!.urls).toEqual(three);
    await cloudNode(1);
    const ice = await iceServers(env, NODE_URL, "mb_abcdefghijklmnop", T0);
    expect(ice).toHaveLength(1);
    // The 443 front is the last resort: after UDP, TCP and TLS 5349, same credential.
    expect(ice[0]!.urls).toEqual([...three, `turns:${HOST}:443?transport=tcp`]);
    expect(ice[0]!.credential).toBe(await coturn(await turnSecret(env.NODE_SECRET_KEY, NODE_ID), ice[0]!.username));
  });

  it("ice_servers_fall_back_to_three_urls_before_migration_0008", async () => {
    // Worker deployed before its migration: the turns_443 read fails; the join still gets the
    // node's three URLs (never a 500), and the failure is logged loudly.
    const noColumn = {
      prepare: () => {
        throw new Error("D1_ERROR: no such column: turns_443: SQLITE_ERROR");
      },
    } as unknown as D1Database;
    const logged: string[] = [];
    const orig = console.error;
    console.error = (m: unknown) => void logged.push(String(m));
    try {
      const ice = await iceServers({ ...env, DB: noColumn }, NODE_URL, "mb_abcdefghijklmnop", T0);
      expect(ice[0]!.urls).toEqual([`turn:${HOST}:3478?transport=udp`, `turn:${HOST}:3478?transport=tcp`, `turns:${HOST}:5349?transport=tcp`]);
    } finally {
      console.error = orig;
    }
    expect(logged.join("\n")).toContain("turns_443");
  });

  it("guest_join_on_a_443_node_carries_four_urls", async () => {
    await cloudNode(1);
    const deps = testDeps({ placer: new ScriptedPlacer([{ state: "ready", node: NODE_URL }]) });
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const body = (await (await post(deps, "/api/guest", { code: link.code, name: "A" })).json()) as { ice: Ice[] };
    expect(body.ice[0]!.urls).toHaveLength(4);
    expect(body.ice[0]!.urls[3]).toBe(`turns:${HOST}:443?transport=tcp`);
  });
});

describe("join answers carry ice", () => {
  it("guest_join_static_node_ice_empty", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const body = (await (await post(deps, "/api/guest", { code: link.code, name: "A" })).json()) as { ice: Ice[] };
    expect(body.ice).toEqual([]);
  });

  it("guest_join_cloud_node_ice_works_only_with_that_nodes_secret", async () => {
    const deps = testDeps({ placer: new ScriptedPlacer([{ state: "ready", node: NODE_URL }]) });
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const res = await post(deps, "/api/guest", { code: link.code, name: "A" });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { node: string; token: string; ice: Ice[] };
    expect(Object.keys(body).sort()).toEqual(["ice", "node", "rejoin", "token"]);
    expect(body.node).toBe(NODE_URL);
    const [server] = body.ice;
    expect(server!.username).toBe(`${T0 + TURN_TTL_S}:${s.guest}`);
    const mine = await turnSecret(env.NODE_SECRET_KEY, NODE_ID);
    const other = await turnSecret(env.NODE_SECRET_KEY, "bbbbbbbbbbbbbbbb");
    expect(server!.credential).toBe(await coturn(mine, server!.username));
    expect(server!.credential).not.toBe(await coturn(other, server!.username));
  });

  it("guest_rejoin_carries_ice_for_the_same_member", async () => {
    const deps = testDeps({ placer: new ScriptedPlacer([{ state: "ready", node: NODE_URL }]) });
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const first = (await (await post(deps, "/api/guest", { code: link.code, name: "A" })).json()) as { rejoin: string };
    deps.clock.now += 600;
    const res = await post(deps, "/api/guest", { code: link.code, rejoin: first.rejoin });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { node: string; token: string; ice: Ice[] };
    expect(Object.keys(body).sort()).toEqual(["ice", "node", "token"]);
    expect(body.ice[0]!.username).toBe(`${deps.clock.now + TURN_TTL_S}:${s.guest}`);
    expect(body.ice[0]!.credential).toBe(await coturn(await turnSecret(env.NODE_SECRET_KEY, NODE_ID), body.ice[0]!.username));
    // The static node: an empty list, on rejoin too.
    const st = testDeps();
    const s2 = await seedShow(st);
    const l2 = await createLink(st, s2);
    const f2 = (await (await post(st, "/api/guest", { code: l2.code, name: "B" })).json()) as { rejoin: string };
    const r2 = (await (await post(st, "/api/guest", { code: l2.code, rejoin: f2.rejoin })).json()) as { ice: Ice[] };
    expect(r2.ice).toEqual([]);
  });

  it("guest_join_without_node_secret_key_500_and_use_not_counted", async () => {
    const deps = testDeps({ placer: new ScriptedPlacer([{ state: "ready", node: NODE_URL }]) });
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const res = await call(
      deps,
      "/api/guest",
      { method: "POST", headers: JSON_HDR, body: JSON.stringify({ code: link.code, name: "A" }) },
      { NODE_SECRET_KEY: "" },
    );
    expect(res.status).toBe(500);
    expect(await uses(link.id)).toBe(0);
  });

  it("signed_in_join_cloud_node_ice_for_the_crew_member", async () => {
    const k = await platformKey();
    const deps = testDeps({ platform: k.jwks, placer: new ScriptedPlacer([{ state: "ready", node: NODE_URL }]) });
    const s = await seedShow(deps);
    const claims = { iss: "https://manage.corevideo.io", sub: s.person, org: s.org, kind: "person", product: ["connect"], roles: [], shows: [s.show], iat: T0, exp: T0 + 3600, jti: "j" } as AccessClaims;
    const res = await personJoin(await ctxFor(deps), claims, s.show);
    expect(res.status).toBe(200);
    const body = (await res.json()) as { ice: Ice[] };
    expect(body.ice[0]!.username).toBe(`${T0 + TURN_TTL_S}:${s.crew}`);
    expect(body.ice[0]!.credential).toBe(await coturn(await turnSecret(env.NODE_SECRET_KEY, NODE_ID), body.ice[0]!.username));
  });

  it("starting_and_at_capacity_carry_no_ice", async () => {
    for (const p of [{ state: "starting", retry_after_s: 15 } as const, { state: "at_capacity" } as const]) {
      const deps = testDeps({ placer: new ScriptedPlacer([p]) });
      const s = await seedShow(deps);
      const link = await createLink(deps, s);
      const body = (await (await post(deps, "/api/guest", { code: link.code, name: "A" })).json()) as Record<string, unknown>;
      expect(body.ice).toBeUndefined();
      expect(await uses(link.id)).toBe(0);
    }
  });
});
