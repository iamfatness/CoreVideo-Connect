import { env } from "cloudflare:test";
import { beforeEach, describe, expect, it } from "vitest";
import { AllocatorCore } from "../../src/alloc/allocator";
import {
  alerts,
  allNodes,
  boot,
  harness,
  livePlacement,
  livePlacements,
  nodeRow,
  nodeUrl,
  REGION,
  report,
  resetCapacity,
  seedNode,
  seedPlacement,
  seedShowRow,
} from "./harness";

beforeEach(() => resetCapacity());

describe("placement", () => {
  it("best_fit_picks_fullest_node_that_fits", async () => {
    const h = harness();
    const a = await seedNode(h);
    const b = await seedNode(h);
    const c = await seedNode(h);
    await seedPlacement(await seedShowRow(), a.id, 50, h.clock.now);
    await seedPlacement(await seedShowRow(), b.id, 30, h.clock.now);
    void c;

    const s1 = await seedShowRow();
    expect(await h.core.place(s1, 15, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(a.id) }); // 65 <= 70
    const s2 = await seedShowRow();
    expect(await h.core.place(s2, 25, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(b.id) }); // a: 90 > 70; b: 55
    const s3 = await seedShowRow();
    expect(await h.core.place(s3, 5, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(a.id) }); // a: 70, fullest that fits
    expect(h.cloud.ops("launch")).toEqual([]);
  });

  it("places_against_70_percent_of_capacity", async () => {
    const h = harness();
    const n = await seedNode(h, { capacity: 100 });
    await seedPlacement(await seedShowRow(), n.id, 60, h.clock.now);
    const fits = await seedShowRow();
    expect(await h.core.place(fits, 10, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) }); // exactly 70
    const over = await seedShowRow();
    const p = await h.core.place(over, 1, h.clock.now); // 71 > 70: elsewhere (a new node)
    expect(p.state).toBe("starting");
    expect((await livePlacement(over))!.node_id).not.toBe(n.id);

    // Actual sessions count, not only reservations: a show reserving 10 with 65 people on it
    // (guest links admitted past guest_slots) leaves room for 5, not 60.
    await resetCapacity();
    const h2 = harness();
    const m = await seedNode(h2, { capacity: 100 });
    const busy = await seedShowRow();
    await seedPlacement(busy, m.id, 10, h2.clock.now);
    await report(h2, m.id, { [busy]: 65 });
    const six = await seedShowRow();
    expect((await h2.core.place(six, 6, h2.clock.now)).state).toBe("starting");
    expect((await livePlacement(six))!.node_id).not.toBe(m.id);
    const five = await seedShowRow();
    expect(await h2.core.place(five, 5, h2.clock.now)).toEqual({ state: "ready", node: nodeUrl(m.id) });
    // Sessions of a show with no placement on the node (unknown to the Worker) count too.
    await resetCapacity();
    const h3 = harness();
    const o = await seedNode(h3, { capacity: 100 });
    await report(h3, o.id, { s_unknownunknown00: 69 });
    const two = await seedShowRow();
    expect((await h3.core.place(two, 2, h3.clock.now)).state).toBe("starting");
    expect((await livePlacement(two))!.node_id).not.toBe(o.id);
  });

  it("no_room_starts_spare_before_launching", async () => {
    const h = harness();
    const full = await seedNode(h);
    await seedPlacement(await seedShowRow(), full.id, 70, h.clock.now);
    const spare = await seedNode(h, { state: "stopped" });
    const s = await seedShowRow();
    const p = await h.core.place(s, 10, h.clock.now);
    expect(p).toMatchObject({ state: "starting" });
    expect(h.cloud.ops("start")).toEqual([spare.instance]);
    expect(h.cloud.ops("launch")).toEqual([]);
    expect((await nodeRow(spare.id)).state).toBe("starting");
    expect((await livePlacement(s))!.node_id).toBe(spare.id);
  });

  it("no_spare_launches_new_node", async () => {
    const h = harness();
    const s = await seedShowRow();
    const p = await h.core.place(s, 10, h.clock.now);
    expect(p).toMatchObject({ state: "starting" });
    expect(h.cloud.ops("launch")).toHaveLength(1);
    const nodes = await allNodes();
    expect(nodes).toHaveLength(1);
    expect(nodes[0]).toMatchObject({ state: "launching", region: REGION, capacity: 100 });
    expect(nodes[0]!.instance_id).toMatch(/^i-/);
    expect((await livePlacement(s))!.node_id).toBe(nodes[0]!.id);
    // The instance got a bootstrap code (and nothing else) as its user data.
    const inst = [...h.cloud.instances.values()][0]!;
    expect(inst.userData).toMatch(/^[a-z2-7]{26}$/);
    expect(inst.nodeId).toBe(nodes[0]!.id);
  });

  it("fifty_parallel_places_never_overcommit", async () => {
    await resetCapacity({ max_nodes: 6, capacity: 100 });
    const h = harness();
    // Two allocators on the same database, as if two ever ran at once: the conditional writes alone
    // must keep every node within 70% and the fleet within max_nodes.
    const twin = new AllocatorCore(REGION, h.deps);
    const seeded = [await seedNode(h), await seedNode(h), await seedNode(h, { state: "stopped" })];
    void seeded;
    const shows = await Promise.all(Array.from({ length: 50 }, () => seedShowRow()));
    const sizes = shows.map((_, i) => 5 + ((i * 7) % 26)); // 5..30
    const results = await Promise.all(shows.map((s, i) => (i % 2 ? twin : h.core).place(s, sizes[i]!, h.clock.now)));
    for (const r of results) expect(["ready", "starting", "at_capacity"]).toContain(r.state);

    const live = await livePlacements();
    expect(new Set(live.map((p) => p.show_id)).size).toBe(live.length); // one live placement per show
    const perNode = new Map<string, number>();
    for (const p of live) perNode.set(p.node_id, (perNode.get(p.node_id) ?? 0) + p.reserved);
    for (const [node, used] of perNode) expect(used, node).toBeLessThanOrEqual(70);
    const nodes = (await allNodes()).filter((n) => n.state !== "terminated");
    expect(nodes.length).toBeLessThanOrEqual(6);
    expect(h.cloud.ops("launch").length).toBeLessThanOrEqual(3);
    // Every show was either placed or told "at capacity", never both.
    const placed = new Set(live.map((p) => p.show_id));
    results.forEach((r, i) => expect(r.state === "at_capacity", shows[i]).toBe(!placed.has(shows[i]!)));
  });

  it("max_nodes_reached_returns_at_capacity_and_flags", async () => {
    await resetCapacity({ max_nodes: 1 });
    const h = harness();
    const n = await seedNode(h);
    await seedPlacement(await seedShowRow(), n.id, 70, h.clock.now);
    const s = await seedShowRow();
    expect(await h.core.place(s, 10, h.clock.now)).toEqual({ state: "at_capacity" });
    expect(h.cloud.ops("launch")).toEqual([]);
    expect(await alerts()).toEqual([{ region: REGION, kind: "at_capacity" }]);
    expect(await livePlacement(s)).toBeNull();
    // Room again: the show is placed and the alert clears.
    await env.DB.prepare("UPDATE placements SET ended_at = ?1 WHERE node_id = ?2").bind(h.clock.now, n.id).run();
    expect(await h.core.place(s, 10, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });
    expect(await alerts()).toEqual([]);
    // A stopped node counts towards max_nodes too, so it cannot be used to launch past the cap.
    await resetCapacity({ max_nodes: 2 });
    const h2 = harness();
    const busy = await seedNode(h2);
    await seedPlacement(await seedShowRow(), busy.id, 70, h2.clock.now);
    await seedNode(h2, { state: "unhealthy", last_report_at: h2.clock.now - 600 });
    expect(await h2.core.place(await seedShowRow(), 10, h2.clock.now)).toEqual({ state: "at_capacity" });
    expect(h2.cloud.ops("launch")).toEqual([]);
  });

  it("starting_returns_retry_after", async () => {
    const h = harness();
    const s = await seedShowRow();
    const p = await h.core.place(s, 10, h.clock.now);
    expect(p.state).toBe("starting");
    if (p.state !== "starting") throw new Error();
    expect(Number.isInteger(p.retry_after_s) && p.retry_after_s >= 1 && p.retry_after_s <= 300).toBe(true);
    // Asking again while it boots answers starting again, and launches nothing more.
    expect((await h.core.place(s, 10, h.clock.now + 5)).state).toBe("starting");
    expect(h.cloud.ops("launch")).toHaveLength(1);
    const node = (await livePlacement(s))!.node_id;
    await boot(h, node);
    expect(await h.core.place(s, 10, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(node) });
  });

  it("show_stays_on_its_node_when_node_fills", async () => {
    const h = harness();
    const n = await seedNode(h);
    const a = await seedShowRow();
    expect(await h.core.place(a, 10, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });
    const b = await seedShowRow();
    expect(await h.core.place(b, 60, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });
    await report(h, n.id, { [a]: 30, [b]: 60 }); // 90 people on a 100 node: over 70%
    expect(await h.core.place(a, 40, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });
    expect((await livePlacement(a))!.node_id).toBe(n.id);
    // ...and nothing new lands there.
    const c = await seedShowRow();
    expect((await h.core.place(c, 1, h.clock.now)).state).toBe("starting");
    expect((await livePlacement(c))!.node_id).not.toBe(n.id);
  });

  it("oversize_reservation_gets_an_empty_node_to_itself", async () => {
    const h = harness();
    const used = await seedNode(h);
    await seedPlacement(await seedShowRow(), used.id, 5, h.clock.now);
    const empty = await seedNode(h);
    const big = await seedShowRow();
    expect(await h.core.place(big, 90, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(empty.id) });
    const small = await seedShowRow();
    expect(await h.core.place(small, 1, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(used.id) });
    // No empty node left: a bigger-than-a-node show is never refused for size, it gets a new node.
    const huge = await seedShowRow();
    const p = await h.core.place(huge, 150, h.clock.now);
    expect(p.state).toBe("starting");
    const on = (await livePlacement(huge))!.node_id;
    expect([used.id, empty.id]).not.toContain(on);
    // ...and is alone there.
    const next = await seedShowRow();
    await h.core.place(next, 1, h.clock.now);
    expect((await livePlacement(next))!.node_id).not.toBe(on);
  });

  it("region_isolated", async () => {
    const h = harness();
    const eu = harness("eu-west-1", { clock: h.clock, cloud: h.cloud, dns: h.dns, nodes: h.nodes });
    const euNode = await seedNode(eu);
    const s = await seedShowRow({ region: REGION });
    const p = await h.core.place(s, 5, h.clock.now);
    expect(p.state).toBe("starting");
    const placed = (await livePlacement(s))!;
    expect(placed.node_id).not.toBe(euNode.id);
    expect((await nodeRow(placed.node_id)).region).toBe(REGION);
    // An allocator never places another region's show, even when asked to.
    const euShow = await seedShowRow({ region: "eu-west-1" });
    expect((await h.core.place(euShow, 5, h.clock.now)).state).toBe("misconfigured");
    expect(await livePlacement(euShow)).toBeNull();
    expect(await eu.core.place(euShow, 5, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(euNode.id) });
  });

  it("capacity_unset_refuses_to_place", async () => {
    await resetCapacity({ capacity: null });
    const h = harness();
    expect((await h.core.place(await seedShowRow(), 5, h.clock.now)).state).toBe("misconfigured");
    expect(h.cloud.calls).toEqual([]);
    void env;
  });
});
