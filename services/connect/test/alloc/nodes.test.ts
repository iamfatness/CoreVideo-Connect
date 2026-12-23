import { env } from "cloudflare:test";
import { beforeEach, describe, expect, it } from "vitest";
import type { AllocatorApi } from "../../src/alloc/allocator";
import { runCron } from "../../src/alloc/cron";
import { CapacityPlacer } from "../../src/alloc/placer";
import { turnSecret } from "../../src/alloc/nodes";
import { defaultDeps, limiterFrom } from "../../src/index";
import { ADMIN, call, createLink, JSON_HDR, seedShow, testDeps, type TestDeps } from "../helpers";
import { allNodes, boot, harness, livePlacement, nodeRow, nodeUrl, REGION, report, resetCapacity, seedNode, seedShowRow, type Harness } from "./harness";

beforeEach(() => resetCapacity());

/** Capacity mode: no static node, so only per-node secrets open /internal. */
const CAP = { STATIC_NODE_URL: "" } as Partial<Env>;

function capDeps(h: Harness): TestDeps {
  const allocator = (r: string): AllocatorApi => (r === h.region ? h.core : harness(r, h).core);
  return testDeps({ clock: h.clock, allocator, placer: new CapacityPlacer(env.DB, allocator, () => h.clock.now) });
}

const req = (deps: TestDeps, method: string, path: string, body?: unknown, headers: Record<string, string> = {}) =>
  call(deps, path, { method, headers: { ...headers, ...(body === undefined ? {} : JSON_HDR) }, body: body === undefined ? undefined : JSON.stringify(body) }, CAP);

const bearer = (t: string) => ({ authorization: `Bearer ${t}` });

/** Launches a node through placement and returns the bootstrap code the instance was given. */
async function launched(h: Harness, size = 5): Promise<{ node: string; code: string; show: string }> {
  const show = await seedShowRow();
  await h.core.place(show, size, h.clock.now);
  const node = (await livePlacement(show))!.node_id;
  const inst = [...h.cloud.instances.values()].find((i) => i.nodeId === node)!;
  return { node, code: inst.userData, show };
}

describe("nodes", () => {
  it("bootstrap_code_single_use_and_expires_10_min", async () => {
    const h = harness();
    const deps = capDeps(h);
    const a = await launched(h);
    const res = await req(deps, "POST", "/internal/nodes/bootstrap", { code: a.code });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { node_id: string; secret: string; turn_secret: string };
    expect(body.node_id).toBe(a.node);
    expect(body.secret.length).toBeGreaterThanOrEqual(43);
    // The node's coturn shared secret comes with it (and is not the node secret).
    expect(body.turn_secret).toBe(await turnSecret(env.NODE_SECRET_KEY, a.node));
    expect(body.turn_secret).not.toBe(body.secret);
    // Single use.
    expect((await req(deps, "POST", "/internal/nodes/bootstrap", { code: a.code })).status).toBe(401);
    // A Worker without NODE_SECRET_KEY refuses (500) without burning the code.
    const k = await launched(h, 90);
    const noKey = await call(deps, "/internal/nodes/bootstrap", { method: "POST", headers: JSON_HDR, body: JSON.stringify({ code: k.code }) }, { ...CAP, NODE_SECRET_KEY: "" });
    expect(noKey.status).toBe(500);
    expect((await req(deps, "POST", "/internal/nodes/bootstrap", { code: k.code })).status).toBe(200);
    // Expires after 10 minutes.
    const b = await launched(h, 80); // too big to share the first node: a second launch
    expect(b.node).not.toBe(a.node);
    h.clock.now += 600;
    expect((await req(deps, "POST", "/internal/nodes/bootstrap", { code: b.code })).status).toBe(401);
    // Garbage, wrong shape, URL-borne codes.
    for (const bad of [{ code: "x" }, { code: 5 }, {}, { code: a.code, extra: 1 }]) {
      expect([400, 401]).toContain((await req(deps, "POST", "/internal/nodes/bootstrap", bad)).status);
    }
    // The secret works for reports, and a node's report makes it running.
    const rep = await req(deps, "POST", `/internal/nodes/${a.node}/report`, { sessions: {}, overruns_per_min: 0, cpu: 0.2 }, bearer(body.secret));
    expect(rep.status).toBe(200);
    expect((await nodeRow(a.node)).state).toBe("running");
  });

  it("node_secret_reads_only_its_own_shows", async () => {
    const h = harness();
    const deps = capDeps(h);
    const mine = await seedShow(deps);
    const other = await seedShow(deps);
    const n = await seedNode(h);
    const m = await seedNode(h);
    expect((await h.core.place(mine.show, 5, h.clock.now)).state).toBe("ready");
    // Whichever node got it, the other node's secret must not read it.
    const owner = (await livePlacement(mine.show))!.node_id === n.id ? n : m;
    const stranger = owner === n ? m : n;
    for (const what of ["config", "version"]) {
      expect((await req(deps, "GET", `/internal/shows/${mine.show}/${what}`, undefined, bearer(owner.secret))).status).toBe(200);
      expect((await req(deps, "GET", `/internal/shows/${mine.show}/${what}`, undefined, bearer(stranger.secret))).status).toBe(403);
      expect((await req(deps, "GET", `/internal/shows/${other.show}/${what}`, undefined, bearer(owner.secret))).status).toBe(403);
      // The static node secret means nothing in capacity mode.
      expect((await req(deps, "GET", `/internal/shows/${mine.show}/${what}`, undefined, bearer(env.NODE_SECRET))).status).toBe(401);
      expect((await req(deps, "GET", `/internal/shows/${mine.show}/${what}`, undefined, bearer(owner.secret + "x"))).status).toBe(401);
      expect((await req(deps, "GET", `/internal/shows/${mine.show}/${what}`)).status).toBe(401);
    }
    // Reports: only the node's own secret, for its own id.
    const body = { sessions: {}, overruns_per_min: 0, cpu: 0 };
    expect((await req(deps, "POST", `/internal/nodes/${owner.id}/report`, body, bearer(stranger.secret))).status).toBe(401);
    expect((await req(deps, "POST", `/internal/nodes/${owner.id}/report`, body, ADMIN)).status).toBe(401);
    expect((await req(deps, "POST", `/internal/nodes/${owner.id}/report`, body, bearer(owner.secret))).status).toBe(200);
    for (const bad of [{ sessions: { x: -1 }, overruns_per_min: 0, cpu: 0 }, { sessions: [], overruns_per_min: 0, cpu: 0 }, { sessions: {} }, { ...body, extra: 1 }]) {
      expect((await req(deps, "POST", `/internal/nodes/${owner.id}/report`, bad, bearer(owner.secret))).status).toBe(400);
    }
    // Reporting sessions for another node's show (or a show never placed on it) does not hand it over.
    expect((await req(deps, "POST", `/internal/nodes/${stranger.id}/report`, { sessions: { [mine.show]: 3, [other.show]: 3 }, overruns_per_min: 0, cpu: 0 }, bearer(stranger.secret))).status).toBe(200);
    expect((await req(deps, "GET", `/internal/shows/${mine.show}/config`, undefined, bearer(stranger.secret))).status).toBe(403);
    expect((await req(deps, "GET", `/internal/shows/${other.show}/config`, undefined, bearer(stranger.secret))).status).toBe(403);
    expect(await livePlacement(other.show)).toBeNull();
    // A terminated node's secret is dead.
    await env.DB.prepare("UPDATE nodes SET state = 'terminated' WHERE id = ?1").bind(owner.id).run();
    expect((await req(deps, "GET", `/internal/shows/${mine.show}/version`, undefined, bearer(owner.secret))).status).toBe(401);
    expect((await req(deps, "POST", `/internal/nodes/${owner.id}/report`, body, bearer(owner.secret))).status).toBe(401);
  });

  it("secrets_and_codes_stored_hashed_only", async () => {
    const h = harness();
    const deps = capDeps(h);
    const a = await launched(h);
    const res = await req(deps, "POST", "/internal/nodes/bootstrap", { code: a.code });
    const { secret } = (await res.json()) as { secret: string };
    const dump = JSON.stringify([
      (await env.DB.prepare("SELECT * FROM nodes").all()).results,
      (await env.DB.prepare("SELECT * FROM node_bootstrap").all()).results,
      (await env.DB.prepare("SELECT * FROM placements").all()).results,
      (await env.DB.prepare("SELECT * FROM alerts").all()).results,
    ]);
    expect(dump).not.toContain(a.code);
    expect(dump).not.toContain(secret);
    expect(dump).toMatch(/[0-9a-f]{64}/); // the hashes are there
  });

  it("admin_stop_409_while_sessions", async () => {
    const h = harness();
    const deps = capDeps(h);
    const s = await seedShowRow();
    const n = await seedNode(h);
    await report(h, n.id, { [s]: 2 });
    let res = await req(deps, "POST", `/api/admin/nodes/${n.id}/stop`, undefined, ADMIN);
    expect(res.status).toBe(409);
    expect(await res.json()).toMatchObject({ error: "has_sessions" });
    expect(h.nodes.ops("drain")).toEqual([]);
    // The database says idle but the node itself has a session: its drain answer refuses the stop.
    await report(h, n.id, {});
    await env.DB.prepare("UPDATE placements SET ended_at = ?1 WHERE ended_at IS NULL").bind(h.clock.now).run();
    h.nodes.sessions.set(n.id, 1);
    res = await req(deps, "POST", `/api/admin/nodes/${n.id}/stop`, undefined, ADMIN);
    expect(res.status).toBe(409);
    expect(await res.json()).toMatchObject({ error: "has_sessions" });
    expect(h.cloud.ops("stop")).toEqual([]);
    expect((await nodeRow(n.id)).state).toBe("running");
    // A live show blocks it too.
    h.nodes.sessions.set(n.id, 0);
    const live = await seedShowRow();
    expect((await h.core.place(live, 5, h.clock.now)).state).toBe("ready");
    res = await req(deps, "POST", `/api/admin/nodes/${n.id}/stop`, undefined, ADMIN);
    expect(res.status).toBe(409);
    expect(await res.json()).toMatchObject({ error: "live_shows" });
    // Idle and drained: stopped.
    await env.DB.prepare("UPDATE placements SET ended_at = ?1 WHERE ended_at IS NULL").bind(h.clock.now).run();
    res = await req(deps, "POST", `/api/admin/nodes/${n.id}/stop`, undefined, ADMIN);
    expect(res.status).toBe(200);
    expect(h.cloud.ops("stop")).toEqual([n.instance]);
    // Forget refuses a node in service; needs the admin key like every action.
    const fresh = await seedNode(h);
    res = await req(deps, "POST", `/api/admin/nodes/${fresh.id}/forget`, undefined, ADMIN);
    expect(res.status).toBe(409);
    expect(await res.json()).toEqual({ error: "in_service" });
    expect((await req(deps, "POST", `/api/admin/nodes/${fresh.id}/forget`, undefined, bearer(fresh.secret))).status).toBe(401);
    // Unknown node; needs the admin key.
    expect((await req(deps, "POST", `/api/admin/nodes/aaaaaaaaaaaaaaaa/stop`, undefined, ADMIN)).status).toBe(404);
    expect((await req(deps, "POST", `/api/admin/nodes/${n.id}/stop`, undefined, bearer(n.secret))).status).toBe(401);
  });

  it("admin_start_keep_on_and_settings", async () => {
    await resetCapacity({ max_nodes: 2 });
    const h = harness();
    const deps = capDeps(h);
    const n = await seedNode(h, { state: "stopped" });
    let res = await req(deps, "POST", `/api/admin/nodes/${n.id}/keep_on`, undefined, ADMIN);
    expect(await res.json()).toEqual({ keep_on: true });
    res = await req(deps, "POST", `/api/admin/nodes/${n.id}/start`, undefined, ADMIN);
    expect(res.status).toBe(200);
    expect(h.cloud.ops("start")).toEqual([n.instance]);
    expect((await req(deps, "POST", `/api/admin/nodes/${n.id}/start`, undefined, ADMIN)).status).toBe(409);
    await boot(h, n.id);
    await h.core.tick(h.clock.now);
    expect((await nodeRow(n.id)).state).toBe("running"); // kept on: not idled out
    // Starting a stopped node is refused once max_nodes are billed.
    const m = await seedNode(h, { state: "stopped" });
    await req(deps, "PUT", "/api/admin/settings", { max_nodes: 1, capacity: 100, spare_per_region: 1 }, ADMIN);
    res = await req(deps, "POST", `/api/admin/nodes/${m.id}/start`, undefined, ADMIN);
    expect(res.status).toBe(503);
    expect(await res.json()).toEqual({ error: "max_nodes" });
    // Settings validate.
    for (const bad of [{ max_nodes: -1 }, { max_nodes: 101 }, { capacity: 0 }, { capacity: 1.5 }, { spare_per_region: 11 }, { other: 1 }, []]) {
      expect((await req(deps, "PUT", "/api/admin/settings", bad, ADMIN)).status, JSON.stringify(bad)).toBe(400);
    }
    res = await req(deps, "PUT", "/api/admin/settings", { capacity: 150 }, ADMIN);
    expect(await res.json()).toEqual({ max_nodes: 1, capacity: 150, spare_per_region: 1 });
    expect((await nodeRow(n.id)).capacity).toBe(150);
  });

  it("admin_nodes_lists_state_slots_health_cost", async () => {
    const h = harness();
    const deps = capDeps(h);
    const n = await seedNode(h);
    const s = await seedShowRow();
    await h.core.place(s, 8, h.clock.now);
    await report(h, n.id, { [s]: 12 });
    h.clock.now += 7200;
    await report(h, n.id, { [s]: 12 });
    const res = await req(deps, "GET", "/api/admin/nodes", undefined, ADMIN);
    expect(res.status).toBe(200);
    const body = (await res.json()) as {
      settings: unknown;
      nodes: { id: string; state: string; shows: unknown[]; slots: unknown; health: { last_report_age_s: number }; hours_month: number; cost_month_usd: number }[];
      nodes_counted: number;
      alerts: unknown[];
    };
    expect(body.settings).toEqual({ max_nodes: 10, capacity: 100, spare_per_region: 1 });
    expect(body.nodes_counted).toBe(1);
    const row = body.nodes.find((x) => x.id === n.id)!;
    expect(row.state).toBe("running");
    expect(row.shows).toEqual([{ show: s, reserved: 8, sessions: 12 }]);
    expect(row.slots).toEqual({ used: 12, place_limit: 70, cap: 100 });
    expect(row.health.last_report_age_s).toBe(0);
    expect(row.hours_month).toBeCloseTo(2, 5);
    expect(row.cost_month_usd).toBeCloseTo(2 * Number(env.NODE_HOURLY_USD), 5);
    expect((await req(deps, "GET", "/api/admin/nodes", undefined, bearer(n.secret))).status).toBe(401);
  });

  it("admin_show_start_places_at_once", async () => {
    const h = harness();
    const deps = capDeps(h);
    const s = await seedShow(deps);
    let res = await req(deps, "POST", `/api/admin/shows/${s.show}/start`, undefined, ADMIN);
    expect(res.status).toBe(202);
    expect(await res.json()).toMatchObject({ status: "starting" });
    const node = (await livePlacement(s.show))!;
    expect(node.reserved).toBe(1 + 5); // one crew member + default guest slots
    await boot(h, node.node_id);
    res = await req(deps, "POST", `/api/admin/shows/${s.show}/start`, undefined, ADMIN);
    expect(await res.json()).toEqual({ status: "ready", node: nodeUrl(node.node_id) });
    expect((await req(deps, "POST", `/api/admin/shows/s_nosuchshow000000/start`, undefined, ADMIN)).status).toBe(404);
  });

  it("guest_join_through_capacity_placer", async () => {
    const h = harness();
    const deps = capDeps(h);
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    let res = await req(deps, "POST", "/api/guest", { code: link.code, name: "Ann" });
    expect(res.status).toBe(202);
    const node = (await livePlacement(s.show))!.node_id;
    await boot(h, node);
    res = await req(deps, "POST", "/api/guest", { code: link.code, name: "Ann" });
    expect(res.status).toBe(200);
    expect(((await res.json()) as { node: string }).node).toBe(nodeUrl(node));
  });

  it("join_endpoints_rate_limited_429", { timeout: 60_000 }, async () => {
    const deps = testDeps({ limit: limiterFrom(env) });
    const ip = `192.0.2.${1 + Math.floor(Math.random() * 200)}`;
    const send = (path: string) => call(deps, path, { method: "POST", headers: { "cf-connecting-ip": ip, ...JSON_HDR }, body: "{}" });
    // Parallel batches until a 429 (at most 2500): sent within a few seconds, so even if a limiter
    // window rolls over mid-run, one window sees more than 1200 and refuses.
    const until429 = async (path: string): Promise<Response | undefined> => {
      for (let sent = 0; sent < 2500; sent += 100) {
        const batch = await Promise.all(Array.from({ length: 100 }, () => send(path)));
        const limited = batch.find((r) => r.status === 429);
        if (limited) return limited;
        for (const r of batch) expect([400, 401]).toContain(r.status);
      }
      return undefined;
    };
    const limited = await until429("/api/guest");
    expect(limited?.status).toBe(429);
    expect(limited!.headers.get("retry-after")).toBe("60");
    expect(await limited!.json()).toEqual({ error: "rate_limited" });
    // Another address is not affected; /api/join is limited the same way.
    const other = await call(deps, "/api/guest", { method: "POST", headers: { "cf-connecting-ip": "198.51.100.77", ...JSON_HDR }, body: "{}" });
    expect(other.status).toBe(400);
    expect((await until429("/api/join"))?.status).toBe(429);
  });

  it("capacity_placer_through_the_durable_object", async () => {
    const h = harness();
    const n = await seedNode(h);
    const s = await seedShowRow();
    const live = defaultDeps({ ...env, STATIC_NODE_URL: "" });
    expect(live.placer).toBeInstanceOf(CapacityPlacer);
    expect(await live.placer.place(s, 5)).toEqual({ state: "ready", node: nodeUrl(n.id) });
    expect((await livePlacement(s))!.node_id).toBe(n.id);
    // Static mode keeps the Task 8 placer.
    expect(defaultDeps(env).placer).not.toBeInstanceOf(CapacityPlacer);
  });

  it("cron_ticks_every_active_region", async () => {
    const h = harness();
    await seedNode(h);
    await seedNode(harness("eu-west-1", h), { state: "stopped" });
    await seedShowRow({ region: "ap-south-1", starts_at: h.clock.now + 600 });
    await seedShowRow({ region: "sa-east-1", starts_at: h.clock.now + 86400 }); // not due: not ticked
    const ticked: string[] = [];
    await runCron(env.DB, (r) => ({ tick: async () => void ticked.push(r) }), h.clock.now);
    expect(ticked.sort()).toEqual(["ap-south-1", "eu-west-1", REGION]);
    void allNodes;
  });
});
