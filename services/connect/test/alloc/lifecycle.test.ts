import { env } from "cloudflare:test";
import { beforeEach, describe, expect, it } from "vitest";
import { runCron } from "../../src/alloc/cron";
import { DNS_SETTLE_S } from "../../src/alloc/dns";
import { HttpNodeClient, nodeSecret } from "../../src/alloc/nodes";
import {
  alerts,
  allNodes,
  boot,
  DOMAIN,
  harness,
  livePlacement,
  nodeRow,
  nodeUrl,
  REGION,
  report,
  resetCapacity,
  seedNode,
  seedPlacement,
  seedShowRow,
  type Harness,
} from "./harness";

beforeEach(() => resetCapacity());

/** Advances the clock by `s` seconds, every node in `reporting` reporting every 10 s, then ticks. */
async function run(h: Harness, s: number, reporting: Record<string, Record<string, number>> = {}) {
  const end = h.clock.now + s;
  while (h.clock.now < end) {
    h.clock.now = Math.min(end, h.clock.now + 10);
    for (const [id, sessions] of Object.entries(reporting)) await report(h, id, sessions);
  }
  await h.core.tick(h.clock.now);
}

describe("lifecycle", () => {
  it("scheduled_show_starts_node_5_min_before", async () => {
    const h = harness();
    const spare = await seedNode(h, { state: "stopped" });
    const s = await seedShowRow({ starts_at: h.clock.now + 1000 });
    h.clock.now += 600; // 400 s before the start
    await h.core.tick(h.clock.now);
    expect(h.cloud.ops("start")).toEqual([]);
    expect(await livePlacement(s)).toBeNull();
    h.clock.now += 100; // exactly 5 minutes before
    await h.core.tick(h.clock.now);
    expect(h.cloud.ops("start")).toEqual([spare.instance]);
    expect((await livePlacement(s))!.node_id).toBe(spare.id);
    // Placed once: later ticks do not place it again.
    await h.core.tick(h.clock.now + 60);
    expect(h.cloud.ops("start")).toHaveLength(1);
  });

  it("archived_scheduled_show_never_gets_a_node", async () => {
    const h = harness();
    await seedNode(h, { state: "stopped" });
    const s = await seedShowRow({ starts_at: h.clock.now + 300, archived: true });
    await h.core.tick(h.clock.now);
    await h.core.tick(h.clock.now + 300);
    expect(h.cloud.ops("start")).toEqual([]);
    expect(h.cloud.ops("launch")).toEqual([]);
    expect(await livePlacement(s)).toBeNull();
    // Nor does it make the cron tick a region on its own.
    const regions: string[] = [];
    await runCron(env.DB, (r) => ({ tick: async () => void regions.push(r) }), h.clock.now);
    expect(regions).not.toContain("ap-southeast-9");
    await seedShowRow({ region: "ap-southeast-9", starts_at: h.clock.now + 600, archived: true });
    await runCron(env.DB, (r) => ({ tick: async () => void regions.push(r) }), h.clock.now);
    expect(regions).not.toContain("ap-southeast-9");
  });

  it("show_ends_15_min_after_last_member", async () => {
    const h = harness();
    const n = await seedNode(h, { keep_on: true }); // stays up between the two shows
    const s = await seedShowRow();
    expect((await h.core.place(s, 5, h.clock.now)).state).toBe("ready");
    await run(h, 120, { [n.id]: { [s]: 3 } });
    const lastMember = h.clock.now;
    // Everyone leaves; the node keeps reporting zero.
    await run(h, 890, { [n.id]: {} });
    expect(await livePlacement(s)).not.toBeNull();
    await run(h, lastMember + 900 - h.clock.now, { [n.id]: {} });
    expect(await livePlacement(s)).toBeNull();
    // A scheduled show nobody joined ends at its scheduled end.
    const t = await seedShowRow({ starts_at: h.clock.now + 300, ends_at: h.clock.now + 2000 });
    await h.core.tick(h.clock.now);
    expect(await livePlacement(t)).not.toBeNull();
    await run(h, 1990, { [n.id]: {} });
    expect(await livePlacement(t)).not.toBeNull();
    await run(h, 20, { [n.id]: {} });
    expect(await livePlacement(t)).toBeNull();
  });

  it("idle_node_drained_then_stopped", async () => {
    const h = harness();
    const n = await seedNode(h);
    await h.core.tick(h.clock.now);
    expect(h.nodes.ops("drain")).toEqual([n.id]);
    expect(h.cloud.ops("stop")).toEqual([n.instance]);
    expect((await nodeRow(n.id)).state).toBe("stopping");
    h.clock.now += 60;
    await h.core.tick(h.clock.now);
    const row = await nodeRow(n.id);
    expect(row.state).toBe("stopped");
    expect(row.public_ip).toBeNull();
    // A stop is always preceded by a successful drain of the same node.
    expect(h.nodes.drained.has(n.id)).toBe(true);
  });

  it("node_with_show_due_in_30_min_not_stopped", async () => {
    const h = harness();
    const n = await seedNode(h);
    const s = await seedShowRow({ starts_at: h.clock.now + 20 * 60 });
    await h.core.tick(h.clock.now);
    expect(h.nodes.ops("drain")).toEqual([]);
    expect(h.cloud.ops("stop")).toEqual([]);
    // At 5 minutes before it is placed on the node that was kept.
    await run(h, 15 * 60, { [n.id]: {} });
    expect((await livePlacement(s))!.node_id).toBe(n.id);
    expect(h.cloud.ops("stop")).toEqual([]);
  });

  it("drain_409_blocks_stop_even_when_db_idle", async () => {
    const h = harness();
    // The real HTTP node client against a fake node endpoint that still has a session.
    const seen: Request[] = [];
    const fakeNode = async (input: RequestInfo | URL, init?: RequestInit) => {
      const req = new Request(input, init);
      seen.push(req);
      return new Response(JSON.stringify({ sessions: 1 }), { status: 409, headers: { "content-type": "application/json" } });
    };
    h.deps.nodes = new HttpNodeClient(fakeNode as typeof fetch, (id) => nodeSecret(env.NODE_SECRET_KEY, id));
    const n = await seedNode(h); // D1: no placements, last report zero sessions
    await h.core.tick(h.clock.now);
    expect(seen).toHaveLength(1);
    expect(seen[0]!.method).toBe("POST");
    expect(seen[0]!.url).toBe(`https://n-${n.id}.${DOMAIN}/internal/drain`);
    expect(seen[0]!.headers.get("authorization")).toBe(`Bearer ${n.secret}`);
    expect(h.cloud.ops("stop")).toEqual([]);
    expect((await nodeRow(n.id)).state).toBe("running");
    // Any answer but 200 {drained: true} is "not drained": 200 with another body, 500, timeouts.
    for (const answer of [
      () => new Response(JSON.stringify({ drained: false }), { status: 200 }),
      () => new Response("{}", { status: 200 }),
      () => new Response("oops", { status: 500 }),
      () => Promise.reject(new Error("timeout")),
    ]) {
      h.deps.nodes = new HttpNodeClient((async () => answer()) as typeof fetch, (id) => nodeSecret(env.NODE_SECRET_KEY, id));
      h.clock.now += 60;
      await report(h, n.id);
      await h.core.tick(h.clock.now);
      expect(h.cloud.ops("stop")).toEqual([]);
    }
  });

  it("report_with_sessions_blocks_stop", async () => {
    const h = harness();
    const n = await seedNode(h);
    // Sessions for a show the Worker has no placement for (e.g. ended while someone was still on).
    const s = await seedShowRow();
    await seedPlacement(s, n.id, 5, h.clock.now - 7200);
    await env.DB.prepare("UPDATE placements SET ended_at = ?1 WHERE show_id = ?2").bind(h.clock.now - 3600, s).run();
    await report(h, n.id, { [s]: 2 });
    await run(h, 3600, { [n.id]: { [s]: 2 } });
    expect(h.nodes.ops("drain")).toEqual([]);
    expect(h.cloud.ops("stop")).toEqual([]);
    // The show is live again on the node its people are on.
    expect((await livePlacement(s))!.node_id).toBe(n.id);
    // Even a node that stopped reporting is not stopped while its last report had sessions.
    h.clock.now += 3 * 3600;
    await h.core.tick(h.clock.now);
    expect(h.cloud.ops("stop")).toEqual([]);
  });

  it("join_while_draining_placed_elsewhere", async () => {
    const h = harness();
    const idle = await seedNode(h);
    let release!: () => void;
    h.nodes.hold = new Promise<void>((r) => (release = r));
    const ticking = h.core.tick(h.clock.now); // claims the idle node and waits on its drain answer
    await new Promise((r) => setTimeout(r, 20));
    expect((await nodeRow(idle.id)).state).toBe("draining");
    const s = await seedShowRow();
    const p = await h.core.place(s, 5, h.clock.now);
    expect(p.state).toBe("starting");
    expect((await livePlacement(s))!.node_id).not.toBe(idle.id);
    release();
    await ticking;
    expect(h.cloud.ops("stop")).toEqual([idle.instance]);

    // A member who reached the node just before the drain keeps it running: the drain answers 409.
    await resetCapacity();
    const h2 = harness();
    const n = await seedNode(h2);
    expect(h2.nodes.join(n.id)).toBe(true);
    await h2.core.tick(h2.clock.now);
    expect(h2.cloud.ops("stop")).toEqual([]);
    expect((await nodeRow(n.id)).state).toBe("running");
    // Once drained, the node refuses joins (Draining), so the client goes back to the Worker.
    h2.nodes.sessions.set(n.id, 0);
    h2.cloud.failStop.push("RequestLimitExceeded");
    h2.clock.now += 60;
    await report(h2, n.id);
    await h2.core.tick(h2.clock.now);
    expect(h2.nodes.join(n.id)).toBe(false);
    const again = await seedShowRow();
    expect((await h2.core.place(again, 5, h2.clock.now)).state).toBe("starting");
    expect((await livePlacement(again))!.node_id).not.toBe(n.id);
  });

  it("three_missed_reports_unhealthy_no_new_shows_not_stopped", async () => {
    const h = harness();
    const n = await seedNode(h);
    const s = await seedShowRow();
    expect((await h.core.place(s, 5, h.clock.now)).state).toBe("ready");
    await report(h, n.id, { [s]: 4 });
    h.clock.now += 31; // three reports missed
    await h.core.tick(h.clock.now);
    const row = await nodeRow(n.id);
    expect(row.state).toBe("unhealthy");
    expect(row.flag).toBe("missed_reports");
    const other = await seedShowRow();
    expect((await h.core.place(other, 1, h.clock.now)).state).toBe("starting");
    expect((await livePlacement(other))!.node_id).not.toBe(n.id);
    // Its own show stays put (live shows are never moved) and the node is never stopped.
    expect(await h.core.place(s, 5, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });
    for (let i = 0; i < 5; i++) {
      h.clock.now += 3600;
      await h.core.tick(h.clock.now);
    }
    expect(h.nodes.ops("drain")).not.toContain(n.id);
    expect(h.cloud.ops("stop")).not.toContain(n.instance);
    expect((await livePlacement(s))!.node_id).toBe(n.id);
    // It reports again: healthy.
    await report(h, n.id, { [s]: 4 });
    expect((await nodeRow(n.id)).state).toBe("running");
  });

  it("keep_on_node_never_idle_stopped", async () => {
    const h = harness();
    const n = await seedNode(h, { keep_on: true });
    await run(h, 3600, { [n.id]: {} });
    expect(h.nodes.ops("drain")).toEqual([]);
    expect(h.cloud.ops("stop")).toEqual([]);
    expect((await nodeRow(n.id)).state).toBe("running");
    // Keep off: it idles out on the next tick.
    expect(await h.core.setKeepOn(n.id, false, h.clock.now)).toMatchObject({ ok: true });
    await h.core.tick(h.clock.now);
    expect(h.cloud.ops("stop")).toEqual([n.instance]);
  });

  it("one_spare_kept_extra_stopped_terminated_after_24h", async () => {
    const h = harness();
    const t = h.clock.now;
    const oldest = await seedNode(h, { state: "stopped", state_since: t - 3000 });
    const middle = await seedNode(h, { state: "stopped", state_since: t - 2000 });
    const newest = await seedNode(h, { state: "stopped", state_since: t - 1000 });
    h.clock.now = t - 3000 + 86400 - 1;
    await h.core.tick(h.clock.now);
    expect(h.cloud.ops("terminate")).toEqual([]);
    h.clock.now = t - 2000 + 86400;
    await h.core.tick(h.clock.now);
    expect(h.cloud.ops("terminate").sort()).toEqual([oldest.instance, middle.instance].sort());
    expect((await nodeRow(oldest.id)).state).toBe("terminated");
    expect((await nodeRow(middle.id)).state).toBe("terminated");
    // The spare stays, however long it is stopped.
    h.clock.now += 30 * 86400;
    await h.core.tick(h.clock.now);
    expect((await nodeRow(newest.id)).state).toBe("stopped");
    expect(h.cloud.ops("terminate")).toHaveLength(2);
    expect(h.cloud.ops("launch")).toEqual([]);
  });

  it("never_booted_stopped_node_does_not_hold_the_spare_slot", async () => {
    const h = harness();
    const t = h.clock.now;
    const usable = await seedNode(h, { state: "stopped", state_since: t - 3000 });
    const broken = await seedNode(h, { state: "stopped", state_since: t - 1000 }); // newer, but never booted
    await env.DB.prepare("UPDATE nodes SET flag = 'boot_timeout' WHERE id = ?1").bind(broken.id).run();
    h.clock.now = t - 1000 + 86400;
    await h.core.tick(h.clock.now);
    expect(h.cloud.ops("terminate")).toEqual([broken.instance]);
    expect((await nodeRow(broken.id)).state).toBe("terminated");
    expect((await nodeRow(usable.id)).state).toBe("stopped");
    // Within 24 h a broken one is left alone (an operator can still look at it).
    await resetCapacity();
    const h2 = harness();
    const b2 = await seedNode(h2, { state: "stopped", state_since: h2.clock.now - 100 });
    await env.DB.prepare("UPDATE nodes SET flag = 'boot_timeout' WHERE id = ?1").bind(b2.id).run();
    await h2.core.tick(h2.clock.now);
    expect(h2.cloud.ops("terminate")).toEqual([]);
  });

  it("dns_rewritten_when_ip_changes_on_start", async () => {
    const h = harness();
    const n = await seedNode(h, { state: "stopped" });
    const name = `n-${n.id}.${DOMAIN}`;
    h.dns.records.set(name, "192.0.2.1"); // the address of its last boot
    const s = await seedShowRow();
    expect((await h.core.place(s, 5, h.clock.now)).state).toBe("starting");
    expect((await nodeRow(n.id)).public_ip).toBeNull();
    // It reports before it has an address, then once its DNS write fails: still "starting", never
    // handed out on a stale name.
    await report(h, n.id);
    expect((await h.core.place(s, 5, h.clock.now)).state).toBe("starting");
    h.dns.fail = 1;
    await boot(h, n.id);
    expect((await nodeRow(n.id)).public_ip).toBeNull();
    expect((await h.core.place(s, 5, h.clock.now)).state).toBe("starting");
    await report(h, n.id);
    const ip = [...h.cloud.instances.values()].find((i) => i.nodeId === n.id)!.ip!;
    expect(ip).not.toBe("192.0.2.1");
    expect(h.dns.records.get(name)).toBe(ip);
    expect(h.dns.calls.at(-1)).toEqual({ name, ip });
    expect((await nodeRow(n.id)).public_ip).toBe(ip);
    // Resolvers may still hold the last boot's address for one TTL.
    expect((await h.core.place(s, 5, h.clock.now)).state).toBe("starting");
    h.clock.now += DNS_SETTLE_S;
    await report(h, n.id);
    expect(await h.core.place(s, 5, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });
  });

  it("ready_waits_for_dns_ttl_after_ip_change", async () => {
    const h = harness();
    const n = await seedNode(h, { state: "stopped" });
    const name = `n-${n.id}.${DOMAIN}`;
    h.dns.records.set(name, "192.0.2.1"); // the address of its last boot, cached by resolvers
    await env.DB.prepare("UPDATE nodes SET dns_ip = '192.0.2.1' WHERE id = ?1").bind(n.id).run();
    const s = await seedShowRow();
    expect((await h.core.place(s, 5, h.clock.now)).state).toBe("starting");
    await boot(h, n.id);
    const written = h.clock.now;
    const ip = h.dns.records.get(name)!;
    expect(ip).not.toBe("192.0.2.1");
    expect((await nodeRow(n.id)).public_ip).toBe(ip);
    // Record written for this boot, but the old address may still be cached: not ready yet, for
    // its own show nor for another show placed on it meanwhile.
    expect((await h.core.place(s, 5, h.clock.now)).state).toBe("starting");
    const other = await seedShowRow();
    expect((await h.core.place(other, 5, h.clock.now)).state).toBe("starting");
    expect((await livePlacement(other))!.node_id).toBe(n.id);
    expect(h.cloud.ops("launch")).toEqual([]);
    for (const dt of [10, 20, 30, 40, 50, DNS_SETTLE_S - 1]) {
      h.clock.now = written + dt;
      await report(h, n.id);
      expect((await h.core.place(s, 5, h.clock.now)).state).toBe("starting");
      expect((await h.core.place(other, 5, h.clock.now)).state).toBe("starting");
    }
    h.clock.now = written + DNS_SETTLE_S;
    await report(h, n.id);
    expect(await h.core.place(s, 5, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });
    expect(await h.core.place(other, 5, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });
    // A third show now finds it ready at once.
    const third = await seedShowRow();
    expect(await h.core.place(third, 5, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });
  });

  it("ready_not_delayed_when_ip_unchanged", async () => {
    // Warm: a running node that already has its record.
    const h = harness();
    const warm = await seedNode(h);
    const s = await seedShowRow();
    expect(await h.core.place(s, 5, h.clock.now)).toEqual({ state: "ready", node: nodeUrl(warm.id) });

    // A stopped node that comes back on the same address (elastic IP): no wait.
    await resetCapacity();
    const h2 = harness();
    const n = await seedNode(h2, { state: "stopped" });
    const name = `n-${n.id}.${DOMAIN}`;
    h2.cloud.instances.get(n.instance)!.elasticIp = "192.0.2.7";
    h2.dns.records.set(name, "192.0.2.7");
    await env.DB.prepare("UPDATE nodes SET dns_ip = '192.0.2.7' WHERE id = ?1").bind(n.id).run();
    const t = await seedShowRow();
    expect((await h2.core.place(t, 5, h2.clock.now)).state).toBe("starting");
    await boot(h2, n.id);
    expect(h2.dns.calls.at(-1)).toEqual({ name, ip: "192.0.2.7" }); // still written for this boot
    expect((await nodeRow(n.id)).public_ip).toBe("192.0.2.7");
    expect(await h2.core.place(t, 5, h2.clock.now)).toEqual({ state: "ready", node: nodeUrl(n.id) });

    // A first launch: the name never resolved to anything, so no resolver holds an old address.
    await resetCapacity();
    const h3 = harness();
    const u = await seedShowRow();
    expect((await h3.core.place(u, 5, h3.clock.now)).state).toBe("starting");
    const node = (await livePlacement(u))!.node_id;
    await boot(h3, node);
    expect(await h3.core.place(u, 5, h3.clock.now)).toEqual({ state: "ready", node: nodeUrl(node) });
  });

  it("retry_after_reflects_remaining_dns_wait", async () => {
    const h = harness();
    const n = await seedNode(h, { state: "stopped" });
    const s = await seedShowRow();
    const before = await h.core.place(s, 5, h.clock.now);
    expect(before).toEqual({ state: "starting", retry_after_s: 15 }); // still booting
    await boot(h, n.id);
    const written = h.clock.now;
    expect(await h.core.place(s, 5, written)).toEqual({ state: "starting", retry_after_s: DNS_SETTLE_S });
    await report(h, n.id);
    expect(await h.core.place(s, 5, written + 20)).toEqual({ state: "starting", retry_after_s: DNS_SETTLE_S - 20 });
    h.clock.now = written + 25;
    await report(h, n.id);
    const other = await seedShowRow();
    expect(await h.core.place(other, 5, h.clock.now)).toEqual({ state: "starting", retry_after_s: DNS_SETTLE_S - 25 });
    h.clock.now = written + DNS_SETTLE_S - 1;
    await report(h, n.id);
    expect(await h.core.place(s, 5, h.clock.now)).toEqual({ state: "starting", retry_after_s: 1 });
  });

  it("launch_failure_retried_once_then_flagged", async () => {
    const h = harness();
    h.cloud.failLaunch.push("InsufficientInstanceCapacity");
    const s = await seedShowRow();
    expect((await h.core.place(s, 5, h.clock.now)).state).toBe("starting");
    expect(h.cloud.ops("launch")).toHaveLength(2); // retried once, same node id (idempotency token)
    expect(new Set(h.cloud.ops("launch")).size).toBe(1);
    expect(await alerts()).toEqual([]);

    await resetCapacity();
    const h2 = harness();
    h2.cloud.failLaunch.push("InsufficientInstanceCapacity", "InsufficientInstanceCapacity");
    const t = await seedShowRow();
    expect(await h2.core.place(t, 5, h2.clock.now)).toEqual({ state: "at_capacity" });
    expect(h2.cloud.ops("launch")).toHaveLength(2);
    expect(await alerts()).toEqual([{ region: REGION, kind: "launch_failed" }]);
    expect(await livePlacement(t)).toBeNull();
    const nodes = await allNodes();
    expect(nodes.map((n) => [n.state, n.flag])).toEqual([["terminated", "launch_failed"]]);
    // No launch storm: within the cool-down further joins launch nothing.
    expect(await h2.core.place(t, 5, h2.clock.now + 60)).toEqual({ state: "at_capacity" });
    expect(h2.cloud.ops("launch")).toHaveLength(2);
  });

  it("instance_missing_from_listing_is_flagged_never_assumed_gone", async () => {
    const h = harness();
    const n = await seedNode(h);
    const s = await seedShowRow();
    await seedPlacement(s, n.id, 5, h.clock.now);
    await report(h, n.id, { [s]: 2 }); // its last word: two people on
    h.cloud.instances.delete(n.instance);
    h.clock.now += 3600;
    await h.core.tick(h.clock.now);
    expect(await nodeRow(n.id)).toMatchObject({ state: "unhealthy", flag: "instance_missing" });
    expect((await livePlacement(s))!.node_id).toBe(n.id);
    expect(h.cloud.ops("stop")).toEqual([]);
    expect(h.cloud.ops("terminate")).toEqual([]);
  });

  it("stray_instance_of_a_given_up_launch_is_terminated", async () => {
    const h = harness();
    // A launch whose answer was lost both times: the row is given up, the instance exists.
    h.cloud.failLaunch.push("RequestTimeout", "RequestTimeout");
    const s = await seedShowRow();
    expect(await h.core.place(s, 5, h.clock.now)).toEqual({ state: "at_capacity" });
    const row = (await allNodes())[0]!;
    h.cloud.add({ id: "i-stray0000000000000", region: REGION, state: "running", ip: "203.0.113.200", nodeId: row.id });
    await h.core.tick(h.clock.now + 60);
    expect(h.cloud.ops("terminate")).toEqual(["i-stray0000000000000"]);
  });

  it("booting_node_that_never_reports_is_flagged_freed_and_stopped_without_drain", async () => {
    const h = harness();
    const s = await seedShowRow();
    await h.core.place(s, 5, h.clock.now);
    const node = (await livePlacement(s))!.node_id;
    const inst = (await nodeRow(node)).instance_id!;
    h.clock.now += 601;
    await h.core.tick(h.clock.now);
    expect(await nodeRow(node)).toMatchObject({ state: "stopping", flag: "boot_timeout" });
    expect(await livePlacement(s)).toBeNull();
    expect(await alerts()).toEqual([{ region: REGION, kind: "boot_timeout" }]);
    // Stopped directly: it never reported, so no client was ever sent there; no drain is asked.
    expect(h.cloud.ops("stop")).toEqual([inst]);
    expect(h.nodes.calls).toEqual([]);
    h.clock.now += 60;
    await h.core.tick(h.clock.now);
    expect(await nodeRow(node)).toMatchObject({ state: "stopped", flag: "boot_timeout" });
    // It is never taken as the spare: after the launch pause a new show gets a new node.
    expect(await h.core.place(await seedShowRow(), 5, h.clock.now)).toEqual({ state: "at_capacity" });
    h.clock.now += 1801;
    const t = await seedShowRow();
    expect((await h.core.place(t, 5, h.clock.now)).state).toBe("starting");
    expect((await livePlacement(t))!.node_id).not.toBe(node);
    expect(h.cloud.ops("start")).toEqual([]);
  });

  it("never_booted_stop_retried_without_drain", async () => {
    const h = harness();
    const s = await seedShowRow();
    await h.core.place(s, 5, h.clock.now);
    const node = (await livePlacement(s))!.node_id;
    const inst = (await nodeRow(node)).instance_id!;
    // Admin stop of a node still launching: StopInstances fails once.
    h.cloud.failStop.push("RequestLimitExceeded");
    expect(await h.core.adminStop(node, h.clock.now)).toMatchObject({ ok: false, status: 502, error: "cloud_error" });
    expect((await nodeRow(node)).state).toBe("stopping");
    // Asking again sends StopInstances again (it cannot answer a drain).
    expect(await h.core.adminStop(node, h.clock.now)).toEqual({ ok: true, state: "stopping" });
    expect(h.cloud.ops("stop")).toEqual([inst, inst]);
    // And the tick retries on its own when the instance is still up.
    await resetCapacity();
    const h2 = harness();
    const s2 = await seedShowRow();
    await h2.core.place(s2, 5, h2.clock.now);
    const n2 = (await livePlacement(s2))!.node_id;
    h2.cloud.failStop.push("RequestLimitExceeded");
    await h2.core.adminStop(n2, h2.clock.now);
    h2.clock.now += 60;
    await h2.core.tick(h2.clock.now);
    expect(h2.cloud.ops("stop")).toHaveLength(2);
    expect(h2.nodes.calls).toEqual([]);
    h2.clock.now += 60;
    await h2.core.tick(h2.clock.now);
    expect((await nodeRow(n2)).state).toBe("stopped");
  });

  it("forget_only_never_booted_or_stopped_or_gone", async () => {
    const h = harness();
    // A running node that reported: refused.
    const live = await seedNode(h);
    expect(await h.core.adminForget(live.id, h.clock.now)).toMatchObject({ ok: false, status: 409, error: "in_service" });
    expect(h.cloud.ops("terminate")).toEqual([]);
    // A launch whose instance id was never recorded and that never reported: forgotten, and its
    // instance (found by its node tag) terminated.
    await seedPlacement(await seedShowRow(), live.id, 70, h.clock.now); // full: the next show launches
    const s = await seedShowRow();
    await h.core.place(s, 5, h.clock.now);
    const booting = (await livePlacement(s))!.node_id;
    const inst = (await nodeRow(booting)).instance_id!;
    await env.DB.prepare("UPDATE nodes SET instance_id = NULL WHERE id = ?1").bind(booting).run();
    expect(await h.core.adminForget(booting, h.clock.now)).toEqual({ ok: true, state: "terminated" });
    expect(await nodeRow(booting)).toMatchObject({ state: "terminated", flag: "forgotten" });
    expect(await livePlacement(s)).toBeNull();
    expect(h.cloud.ops("terminate")).toEqual([inst]);
    // An instance that has gone missing: forgotten, nothing to terminate.
    const missing = await seedNode(h);
    h.cloud.instances.delete(missing.instance);
    expect(await h.core.adminForget(missing.id, h.clock.now)).toEqual({ ok: true, state: "terminated" });
    expect(h.cloud.ops("terminate")).toEqual([inst]);
    // A stopped node.
    const stopped = await seedNode(h, { state: "stopped" });
    expect(await h.core.adminForget(stopped.id, h.clock.now)).toEqual({ ok: true, state: "terminated" });
    expect(h.cloud.ops("terminate")).toEqual([inst, stopped.instance]);
    expect(await h.core.adminForget(stopped.id, h.clock.now)).toMatchObject({ ok: false, status: 404 });
    // The forgotten ones no longer count towards max_nodes.
    expect((await allNodes()).filter((n) => n.state !== "terminated").map((n) => n.id)).toEqual([live.id]);
  });
});
