// Capacity manager test harness: fake clock, FakeCloud, FakeDns, fake node drain endpoint, and
// direct D1 seeding. Storage is shared by the tests of one file, so every test starts with
// resetCapacity().

import { env } from "cloudflare:test";
import { AllocatorCore, type AllocDeps } from "../../src/alloc/allocator";
import { FakeCloud, type InstanceState } from "../../src/alloc/cloud";
import { FakeDns } from "../../src/alloc/dns";
import { nodeSecret, secretHash, type DrainAnswer, type NodeClient, type NodeRef } from "../../src/alloc/nodes";
import { base32 } from "../../src/ids";
import { T0 } from "../helpers";

export const REGION = "us-east-1";
export const DOMAIN = "connect.test";

export async function resetCapacity(s: { max_nodes?: number; capacity?: number | null; spare_per_region?: number } = {}): Promise<void> {
  await env.DB.batch([
    env.DB.prepare("DELETE FROM placements"),
    env.DB.prepare("DELETE FROM node_bootstrap"),
    env.DB.prepare("DELETE FROM nodes"),
    env.DB.prepare("DELETE FROM alerts"),
    // Earlier tests' scheduled shows would otherwise hold idle nodes for "due" shows.
    env.DB.prepare("UPDATE shows SET starts_at = NULL, ends_at = NULL"),
    env.DB.prepare("UPDATE settings SET max_nodes = ?1, capacity = ?2, spare_per_region = ?3 WHERE id = 1").bind(
      s.max_nodes ?? 10,
      s.capacity === undefined ? 100 : s.capacity,
      s.spare_per_region ?? 1,
    ),
  ]);
}

/** A node that answers drain like the real one: 200 only with zero sessions, then refuses joins. */
export class FakeNodes implements NodeClient {
  readonly sessions = new Map<string, number>();
  readonly drained = new Set<string>();
  readonly calls: { op: "drain" | "undrain"; id: string }[] = [];
  /** When set, drain waits for this before answering (to interleave a join). */
  hold: Promise<void> | null = null;
  unreachable = new Set<string>();

  async drain(n: NodeRef): Promise<DrainAnswer> {
    this.calls.push({ op: "drain", id: n.id });
    if (this.hold) await this.hold;
    if (this.unreachable.has(n.id)) return { drained: false, sessions: null };
    const s = this.sessions.get(n.id) ?? 0;
    if (s > 0) return { drained: false, sessions: s };
    this.drained.add(n.id);
    return { drained: true };
  }

  async undrain(n: NodeRef): Promise<boolean> {
    this.calls.push({ op: "undrain", id: n.id });
    if (this.unreachable.has(n.id)) return false;
    this.drained.delete(n.id);
    return true;
  }

  /** A join: refused (false) once drained, exactly as the node refuses Hello with Draining. */
  join(id: string): boolean {
    if (this.drained.has(id)) return false;
    this.sessions.set(id, (this.sessions.get(id) ?? 0) + 1);
    return true;
  }

  ops(op: "drain" | "undrain"): string[] {
    return this.calls.filter((c) => c.op === op).map((c) => c.id);
  }
}

export type Harness = {
  clock: { now: number };
  cloud: FakeCloud;
  dns: FakeDns;
  nodes: FakeNodes;
  deps: AllocDeps;
  core: AllocatorCore;
  region: string;
};

export function harness(region = REGION, shared?: Partial<Pick<Harness, "clock" | "cloud" | "dns" | "nodes">>): Harness {
  const clock = shared?.clock ?? { now: T0 };
  const cloud = shared?.cloud ?? new FakeCloud(clock);
  const dns = shared?.dns ?? new FakeDns();
  const nodes = shared?.nodes ?? new FakeNodes();
  const deps: AllocDeps = { db: env.DB, cloud, dns, nodes, nodeDomain: DOMAIN };
  return { clock, cloud, dns, nodes, deps, core: new AllocatorCore(region, deps), region };
}

const rnd = (n: number) => base32(crypto.getRandomValues(new Uint8Array(n)));
export const newNodeId = () => rnd(10);
export const nodeUrl = (id: string) => `https://n-${id}.${DOMAIN}`;

/** A shows row (no channels or members needed by the allocator). */
export async function seedShowRow(o: { region?: string; starts_at?: number | null; ends_at?: number | null; guest_slots?: number; archived?: boolean } = {}): Promise<string> {
  const id = "s_" + rnd(10);
  await env.DB.prepare("INSERT INTO shows (id, org, name, slug, archived, region, starts_at, ends_at, guest_slots, version) VALUES (?1, 'o_test', 'Show', 'show', ?6, ?2, ?3, ?4, ?5, 1)")
    .bind(id, o.region ?? REGION, o.starts_at ?? null, o.ends_at ?? null, o.guest_slots ?? 5, o.archived ? 1 : 0)
    .run();
  return id;
}

const NODE_STATE_TO_INSTANCE: Record<string, InstanceState> = {
  launching: "pending",
  starting: "pending",
  running: "running",
  draining: "running",
  stopping: "stopping",
  stopped: "stopped",
  unhealthy: "running",
  terminated: "terminated",
};

let ipSeq = 1;

/** A node row (and its instance in the FakeCloud) in a given state, reported at `now`. */
export async function seedNode(
  h: Harness,
  o: {
    state?: string;
    capacity?: number;
    region?: string;
    sessions?: Record<string, number>;
    keep_on?: boolean;
    last_report_at?: number | null;
    state_since?: number;
  } = {},
): Promise<{ id: string; instance: string; ip: string; secret: string }> {
  const id = newNodeId();
  const state = o.state ?? "running";
  const region = o.region ?? h.region;
  const instance = "i-" + rnd(10);
  ipSeq += 1;
  const ip = `198.51.100.${ipSeq % 250}`;
  const billed = state === "stopped" || state === "terminated" ? null : h.clock.now;
  const secret = await nodeSecret(env.NODE_SECRET_KEY, id);
  const reported = o.last_report_at === undefined ? (state === "stopped" ? h.clock.now - 3600 : h.clock.now) : o.last_report_at;
  await env.DB.prepare(
    `INSERT INTO nodes (id, region, instance_id, name, state, capacity, secret_hash, keep_on, last_report_at, last_sessions_json,
                        public_ip, billed_since, state_since, created_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)`,
  )
    .bind(
      id,
      region,
      instance,
      `n-${id}.${DOMAIN}`,
      state,
      o.capacity ?? 100,
      await secretHash(secret),
      o.keep_on ? 1 : 0,
      reported,
      JSON.stringify(o.sessions ?? {}),
      state === "running" || state === "draining" || state === "unhealthy" ? ip : null,
      billed,
      o.state_since ?? h.clock.now,
      h.clock.now,
    )
    .run();
  h.cloud.add({ id: instance, region, state: NODE_STATE_TO_INSTANCE[state]!, ip: NODE_STATE_TO_INSTANCE[state] === "running" ? ip : null, nodeId: id });
  if (state === "running" || state === "draining" || state === "unhealthy") h.dns.records.set(`n-${id}.${DOMAIN}`, ip);
  for (const n of Object.values(o.sessions ?? {})) h.nodes.sessions.set(id, (h.nodes.sessions.get(id) ?? 0) + n);
  return { id, instance, ip, secret };
}

export async function seedPlacement(show: string, node: string, reserved: number, at: number, lastMember: number | null = null): Promise<void> {
  await env.DB.prepare("INSERT INTO placements (show_id, node_id, reserved, placed_at, last_member_at, ended_at) VALUES (?1, ?2, ?3, ?4, ?5, NULL)")
    .bind(show, node, reserved, at, lastMember)
    .run();
}

export type NodeRow = {
  id: string;
  region: string;
  state: string;
  instance_id: string | null;
  public_ip: string | null;
  flag: string | null;
  keep_on: number;
  capacity: number;
  secret_hash: string | null;
  last_sessions_json: string;
};

export async function nodeRow(id: string): Promise<NodeRow> {
  const r = await env.DB.prepare("SELECT * FROM nodes WHERE id = ?1").bind(id).first<NodeRow>();
  if (!r) throw new Error(`no node ${id}`);
  return r;
}

export async function allNodes(): Promise<NodeRow[]> {
  return (await env.DB.prepare("SELECT * FROM nodes ORDER BY created_at, id").all<NodeRow>()).results;
}

export type PlacementRow = { show_id: string; node_id: string; reserved: number; placed_at: number; last_member_at: number | null; ended_at: number | null };

export async function livePlacements(): Promise<PlacementRow[]> {
  return (await env.DB.prepare("SELECT * FROM placements WHERE ended_at IS NULL").all<PlacementRow>()).results;
}

export async function livePlacement(show: string): Promise<PlacementRow | null> {
  return env.DB.prepare("SELECT * FROM placements WHERE show_id = ?1 AND ended_at IS NULL").bind(show).first<PlacementRow>();
}

/** The node reports now (sessions per show). */
export function report(h: Harness, id: string, sessions: Record<string, number> = {}) {
  return h.core.report(id, { sessions, overruns_per_min: 0, cpu: 0.1 }, h.clock.now);
}

/** Lets the cloud boot every pending instance, then the node reports (it is then running). */
export async function boot(h: Harness, id: string): Promise<void> {
  h.clock.now += h.cloud.bootDelayS;
  await report(h, id);
}

export async function alerts(): Promise<{ region: string; kind: string }[]> {
  return (await env.DB.prepare("SELECT region, kind FROM alerts ORDER BY region, kind").all<{ region: string; kind: string }>()).results;
}
