// The capacity manager (spec section 5 "Cloud capacity", plan Task 12): one Allocator Durable Object
// per region (`alloc:<region>`) places shows on mixer nodes and runs the node lifecycle. State lives
// in D1 (migrations/0002_capacity.sql); the DO serializes every decision for its region with a mutex,
// and the statements that could cut audio, overcommit a node or spend past max_nodes are conditional
// writes, so the invariants hold even if two allocators for a region ever ran at once.
//
// Node states and transitions (all conditional UPDATEs):
//   (none) --place: no room, no spare, under max_nodes--> launching --first report--> running
//   stopped --place (spare) / admin start, under max_nodes billed--> starting --report--> running
//   running --3 missed reports--> unhealthy --report--> running
//   launching|starting --no report for 10 min--> unhealthy (boot_timeout; its shows are freed)
//   running|unhealthy --idle (no live show, last report 0 sessions, none due), claim op--> draining
//   draining --node answers 200 {drained: true}, still idle, same op--> stopping --StopInstances--> stopped
//   draining --any other answer--> running (after undrain when the answer was unknown)
//   stopped (beyond spare_per_region, 24 h) --> terminated
//
// Never on air: StopInstances is called only (a) right after the node itself answered 200
// {drained: true} (it then refuses every join), and the allocator, holding the node's op lease,
// re-checked in one conditional UPDATE that it has no live show and last reported zero sessions; or
// (b) by an admin for a node that has not reported once since it was started or launched (no client
// can have been sent to it: joins are only answered `ready` for a running, reported node).

import { DurableObject } from "cloudflare:workers";
import { base32, codeHash, newGuestCode } from "../ids";
import type { Placement } from "../placer";
import { SHOW_ID } from "../sign";
import { AwsCloud } from "./aws";
import { CloudConfigError, type Cloud, type Instance } from "./cloud";
import { CloudflareDns, DNS_SETTLE_S, DnsConfigError, type Dns } from "./dns";
import { BOOTSTRAP_TTL_S, HttpNodeClient, NODE_ID, nodeSecret, type DrainAnswer, type NodeClient, type NodeRef, type NodeReport } from "./nodes";

export type { NodeReport } from "./nodes";

/** Every capacity number (plan Global Constraints). */
export const CAPACITY = {
  /** Shows are placed against 7/10 of a node's measured capacity. */
  placeNum: 7,
  placeDen: 10,
  startLeadS: 5 * 60,
  idleGraceS: 15 * 60,
  dueHoldS: 30 * 60,
  spareTtlS: 24 * 3600,
  /** Nodes report every 10 s; three missed reports make a node unhealthy. */
  staleS: 3 * 10,
  bootTimeoutS: 10 * 60,
  /** After a failed launch or a node that never booted, no automatic launch for this long. */
  launchCooldownS: 30 * 60,
  /** A drain/stop flow's lease on its node. */
  opLeaseS: 120,
  /** A scheduled show whose start passed this long ago is no longer auto-started. */
  lateStartS: 15 * 60,
  retryStartingS: 15,
  retryLaunchingS: 15,
} as const;

export const placeLimit = (capacity: number) => Math.floor((capacity * CAPACITY.placeNum) / CAPACITY.placeDen);

export type PlaceResult = Placement | { state: "misconfigured"; reason: string };
export type AdminResult = { ok: true; state?: string; keep_on?: boolean } | { ok: false; status: 404 | 409 | 502 | 503; error: string; sessions?: number };
export type TickSummary = { drained: string[]; stopped: string[]; terminated: string[]; scheduled: string[]; unhealthy: string[] };

/** What the Worker calls; the Allocator DO and AllocatorCore both provide it. */
export interface AllocatorApi {
  place(show: string, reservation: number, now: number): Promise<PlaceResult>;
  report(node: string, report: NodeReport, now: number): Promise<boolean>;
  tick(now: number): Promise<TickSummary>;
  adminStart(node: string, now: number): Promise<AdminResult>;
  adminStop(node: string, now: number): Promise<AdminResult>;
  setKeepOn(node: string, on: boolean, now: number): Promise<AdminResult>;
  adminForget(node: string, now: number): Promise<AdminResult>;
}

export type AllocDeps = { db: D1Database; cloud: Cloud; dns: Dns; nodes: NodeClient; nodeDomain: string };

type Settings = { max_nodes: number; capacity: number | null; spare_per_region: number };

export type NodeRow = {
  id: string;
  region: string;
  instance_id: string | null;
  name: string;
  state: "launching" | "starting" | "running" | "draining" | "stopping" | "stopped" | "unhealthy" | "terminated";
  capacity: number;
  secret_hash: string | null;
  keep_on: number;
  last_report_at: number | null;
  last_sessions_json: string;
  last_overruns: number | null;
  last_cpu: number | null;
  public_ip: string | null;
  /** The address the node's record holds (kept across stop/start). */
  dns_ip: string | null;
  /** When the record last changed to a different address (null: never, or only its first record). */
  dns_changed_at: number | null;
  hours_month: number;
  hours_month_key: string;
  billed_since: number | null;
  state_since: number;
  created_at: number;
  flag: string | null;
  op: string | null;
  op_at: number | null;
};

type LiveRow = { id: number; show_id: string; node_id: string; reserved: number; placed_at: number; last_member_at: number | null };

const REGION = /^[a-z]{2}(-[a-z]+)+-[0-9]$/;
const DOMAIN = /^(?=.{1,200}$)([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}$/;

// ---- small helpers ----

export function sessionsOf(n: Pick<NodeRow, "last_sessions_json">): Record<string, number> {
  try {
    const v = JSON.parse(n.last_sessions_json) as unknown;
    if (!v || typeof v !== "object" || Array.isArray(v)) return {};
    const out: Record<string, number> = {};
    for (const [k, x] of Object.entries(v as Record<string, unknown>)) if (typeof x === "number" && x > 0) out[k] = x;
    return out;
  } catch {
    return {};
  }
}

const total = (s: Record<string, number>) => Object.values(s).reduce((a, b) => a + b, 0);

/**
 * Slots a node is using: each live show counts its reservation or its actual sessions, whichever
 * is larger (guest links can admit past guest_slots), plus sessions of shows with no live placement
 * on it.
 */
export function usedSlots(n: NodeRow, live: LiveRow[]): number {
  const s = sessionsOf(n);
  let used = 0;
  const placed = new Set<string>();
  for (const p of live) {
    if (p.node_id !== n.id) continue;
    placed.add(p.show_id);
    used += Math.max(p.reserved, s[p.show_id] ?? 0);
  }
  for (const [show, k] of Object.entries(s)) if (!placed.has(show)) used += k;
  return used;
}

const fresh = (n: NodeRow, now: number) => n.last_report_at !== null && now - n.last_report_at <= CAPACITY.staleS;
/** True once the node has reported since it was last launched or started. */
const reportedThisBoot = (n: NodeRow) => n.last_report_at !== null && n.billed_since !== null && n.last_report_at >= n.billed_since;
/**
 * Seconds until every resolver has dropped the record's previous address: DNS_SETTLE_S (TTL plus
 * margin) after the record's address changed, 0 when it did not change (a warm node, an elastic IP, a first record).
 */
const dnsWaitS = (n: NodeRow, now: number) => (n.dns_changed_at === null ? 0 : Math.max(0, n.dns_changed_at + DNS_SETTLE_S - now));
/**
 * A node may be handed to clients (`ready`) only when it reported this boot, its record was written
 * for this boot (public_ip is cleared on every start) and that record has settled (dnsWaitS 0).
 */
const reachable = (n: NodeRow, now: number) => n.public_ip !== null && reportedThisBoot(n) && dnsWaitS(n, now) === 0;
/** retry_after_s for a node not yet reachable: the remaining DNS wait once that is all that is left. */
const retryFor = (n: NodeRow, now: number) =>
  n.public_ip !== null && reportedThisBoot(n) && dnsWaitS(n, now) > 0
    ? Math.ceil(dnsWaitS(n, now))
    : n.state === "launching"
      ? CAPACITY.retryLaunchingS
      : CAPACITY.retryStartingS;
const monthKey = (now: number) => new Date(now * 1000).toISOString().slice(0, 7);
/** SQL twin of !reportedThisBoot (on the row being updated). */
const SQL_NEVER_REPORTED = "(last_report_at IS NULL OR billed_since IS NULL OR last_report_at < billed_since)";

class Mutex {
  private tail: Promise<unknown> = Promise.resolve();
  run<T>(fn: () => Promise<T>): Promise<T> {
    const r = this.tail.then(fn, fn);
    this.tail = r.then(
      () => undefined,
      () => undefined,
    );
    return r;
  }
}

function log(msg: string, extra: Record<string, unknown> = {}): void {
  console.log(JSON.stringify({ msg, ...extra }));
}

const errText = (e: unknown) => (e instanceof Error ? `${e.constructor.name}: ${e.message}` : String(e));

// ---- SQL ----

/** Live placements of one show. */
const SQL_LIVE_OF_SHOW = "SELECT id, show_id, node_id, reserved, placed_at, last_member_at FROM placements WHERE show_id = ?1 AND ended_at IS NULL";

/** Zero when node ?2 last reported no sessions at all. */
const SQL_SESSIONS_OF = "(SELECT coalesce(sum(j.value), 0) FROM nodes sn, json_each(sn.last_sessions_json) j WHERE sn.id = ?2)";

/** Slots used on node ?2 (same rule as usedSlots). */
const SQL_USED = `(
  (SELECT coalesce(sum(max(p.reserved, coalesce((SELECT j.value FROM nodes un, json_each(un.last_sessions_json) j WHERE un.id = p.node_id AND j.key = p.show_id), 0))), 0)
     FROM placements p WHERE p.node_id = ?2 AND p.ended_at IS NULL)
  + (SELECT coalesce(sum(j.value), 0) FROM nodes on2, json_each(on2.last_sessions_json) j
     WHERE on2.id = ?2 AND NOT EXISTS (SELECT 1 FROM placements p2 WHERE p2.node_id = ?2 AND p2.ended_at IS NULL AND p2.show_id = j.key))
)`;

/**
 * Places show ?1 on node ?2 with reservation ?3 at ?4, only if: the show and node are both in
 * region ?5, the node is in one of the states of JSON array ?7, the show has no live placement, and
 * either (?6 = 0) the reservation fits within 70% of the node's capacity counting sessions, or
 * (?6 = 1, a show bigger than 70% of a node) the node has no live show and no sessions at all.
 */
const SQL_INSERT_PLACEMENT = `
INSERT INTO placements (show_id, node_id, reserved, placed_at, last_member_at, ended_at)
SELECT ?1, ?2, ?3, ?4, NULL, NULL
WHERE EXISTS (SELECT 1 FROM shows WHERE id = ?1 AND region = ?5)
  AND EXISTS (SELECT 1 FROM nodes WHERE id = ?2 AND region = ?5 AND state IN (SELECT value FROM json_each(?7)))
  AND NOT EXISTS (SELECT 1 FROM placements WHERE show_id = ?1 AND ended_at IS NULL)
  AND CASE WHEN ?6 = 1
        THEN NOT EXISTS (SELECT 1 FROM placements WHERE node_id = ?2 AND ended_at IS NULL) AND ${SQL_SESSIONS_OF} = 0
        ELSE ${SQL_USED} + ?3 <= (SELECT (capacity * ${CAPACITY.placeNum}) / ${CAPACITY.placeDen} FROM nodes WHERE id = ?2)
      END`;

/** Creates a launching node only while fewer than max_nodes non-terminated nodes exist. */
const SQL_INSERT_NODE = `
INSERT INTO nodes (id, region, instance_id, name, state, capacity, keep_on, last_sessions_json, billed_since, state_since, created_at)
SELECT ?1, ?2, NULL, ?3, 'launching', s.capacity, 0, '{}', ?4, ?4, ?4
FROM settings s
WHERE s.id = 1 AND s.capacity IS NOT NULL
  AND (SELECT count(*) FROM nodes WHERE state != 'terminated') < s.max_nodes`;

/** Billed (not stopped, not terminated) nodes stay under max_nodes when a stopped node starts. */
const SQL_START_NODE = `
UPDATE nodes SET state = 'starting', state_since = ?2, billed_since = ?2, public_ip = NULL, flag = NULL, op = NULL, op_at = NULL
WHERE id = ?1 AND state = 'stopped' AND instance_id IS NOT NULL
  AND (SELECT count(*) FROM nodes WHERE state NOT IN ('stopped', 'terminated')) < (SELECT max_nodes FROM settings WHERE id = 1)`;

/** Hours accounting when compute billing ends (stopped/terminated). Binds ?1 node, ?2 now, ?3 month. */
const SQL_HOURS = `
  hours_month = CASE WHEN hours_month_key = ?3 THEN hours_month ELSE 0 END
    + CASE WHEN billed_since IS NULL THEN 0 ELSE max(0, ?2 - billed_since) / 3600.0 END,
  hours_month_key = ?3, billed_since = NULL`;

const ALERT = "INSERT INTO alerts (region, kind, at, detail) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (region, kind) DO UPDATE SET at = excluded.at, detail = excluded.detail";

export class AllocatorCore implements AllocatorApi {
  private readonly mutex = new Mutex();

  constructor(
    readonly region: string,
    private readonly deps: AllocDeps,
  ) {}

  private get db(): D1Database {
    return this.deps.db;
  }

  private configProblem(): string | null {
    if (!REGION.test(this.region)) return "allocator has no valid region";
    if (!DOMAIN.test(this.deps.nodeDomain)) return "NODE_DOMAIN is not a domain";
    return null;
  }

  private async settings(): Promise<Settings> {
    const s = await this.db.prepare("SELECT max_nodes, capacity, spare_per_region FROM settings WHERE id = 1").first<Settings>();
    if (!s) throw new Error("settings row missing");
    return s;
  }

  private async node(id: string): Promise<NodeRow | null> {
    return this.db.prepare("SELECT * FROM nodes WHERE id = ?1 AND region = ?2").bind(id, this.region).first<NodeRow>();
  }

  private async regionState(): Promise<{ nodes: NodeRow[]; live: LiveRow[] }> {
    const [n, l] = await this.db.batch([
      this.db.prepare("SELECT * FROM nodes WHERE region = ?1 AND state != 'terminated' ORDER BY id").bind(this.region),
      this.db
        .prepare(
          `SELECT p.id, p.show_id, p.node_id, p.reserved, p.placed_at, p.last_member_at FROM placements p JOIN nodes n ON n.id = p.node_id
           WHERE n.region = ?1 AND p.ended_at IS NULL`,
        )
        .bind(this.region),
    ]);
    return { nodes: n!.results as NodeRow[], live: l!.results as LiveRow[] };
  }

  private url(n: Pick<NodeRow, "name">): string {
    return `https://${n.name}`;
  }

  private ref(n: Pick<NodeRow, "id" | "name">): NodeRef {
    return { id: n.id, name: n.name };
  }

  private alert(kind: string, now: number, detail = ""): D1PreparedStatement {
    return this.db.prepare(ALERT).bind(this.region, kind, now, detail);
  }

  private endPlacementsOn(node: string, now: number): D1PreparedStatement {
    return this.db.prepare("UPDATE placements SET ended_at = ?2 WHERE node_id = ?1 AND ended_at IS NULL").bind(node, now);
  }

  private async insertPlacement(show: string, n: NodeRow, reservation: number, now: number, alone: boolean, states: string[]): Promise<boolean> {
    try {
      const r = await this.db
        .prepare(SQL_INSERT_PLACEMENT)
        .bind(show, n.id, reservation, now, this.region, alone ? 1 : 0, JSON.stringify(states))
        .run();
      return r.meta.changes === 1;
    } catch (e) {
      // The unique live-placement index refused a duplicate: another placement won.
      if (/UNIQUE|constraint/i.test(errText(e))) return false;
      throw e;
    }
  }

  /** A show was placed: the region is no longer at capacity. */
  private clearAtCapacity(): Promise<unknown> {
    return this.db.prepare("DELETE FROM alerts WHERE region = ?1 AND kind = 'at_capacity'").bind(this.region).run();
  }

  // ---- placement ----

  async place(show: string, reservation: number, now: number): Promise<PlaceResult> {
    const problem = this.configProblem();
    if (problem) return { state: "misconfigured", reason: problem };
    if (!SHOW_ID.test(show) || !Number.isInteger(reservation) || reservation < 0 || reservation > 100_000 || !Number.isInteger(now)) {
      return { state: "misconfigured", reason: "bad place arguments" };
    }
    const step = await this.mutex.run(() => this.placeLocked(show, Math.max(1, reservation), now));
    return "after" in step ? step.after() : step.result;
  }

  private async placeLocked(show: string, res: number, now: number): Promise<{ result: PlaceResult } | { after: () => Promise<PlaceResult> }> {
    const settings = await this.settings();
    if (settings.capacity === null) return { result: { state: "misconfigured", reason: "node capacity is not set (Servers page: putFleetSettings)" } };
    const showRow = await this.db.prepare("SELECT region FROM shows WHERE id = ?1").bind(show).first<{ region: string }>();
    if (!showRow) return { result: { state: "misconfigured", reason: "unknown show" } };
    if (showRow.region !== this.region) return { result: { state: "misconfigured", reason: "show is in another region" } };

    for (let attempt = 0; attempt < 4; attempt++) {
      // 1. A live show stays on its node, whatever its fill (live shows are never moved).
      const live = await this.db.prepare(SQL_LIVE_OF_SHOW).bind(show).first<LiveRow>();
      if (live) {
        const n = await this.db.prepare("SELECT * FROM nodes WHERE id = ?1").bind(live.node_id).first<NodeRow>();
        if (n && (n.state === "running" || n.state === "unhealthy")) {
          if (!reachable(n, now)) return { result: { state: "starting", retry_after_s: retryFor(n, now) } };
          if (live.reserved !== res) await this.db.prepare("UPDATE placements SET reserved = ?2 WHERE id = ?1").bind(live.id, res).run();
          return { result: { state: "ready", node: this.url(n) } };
        }
        if (n && (n.state === "launching" || n.state === "starting")) {
          return { result: { state: "starting", retry_after_s: n.state === "launching" ? CAPACITY.retryLaunchingS : CAPACITY.retryStartingS } };
        }
        if (n && n.state === "draining") {
          // Cannot normally happen (only nodes without live shows are drained); the next tick
          // finds a live show on it and undrains it.
          return { result: { state: "starting", retry_after_s: CAPACITY.retryStartingS } };
        }
        // stopping / stopped / terminated: drained or gone, so nobody is on it. Free the show.
        await this.db.prepare("UPDATE placements SET ended_at = ?2 WHERE id = ?1 AND ended_at IS NULL").bind(live.id, now).run();
        continue;
      }

      const { nodes, live: allLive } = await this.regionState();
      const liveOn = (n: NodeRow) => allLive.filter((p) => p.node_id === n.id);
      const alone = (n: NodeRow) => res > placeLimit(n.capacity);
      const fits = (n: NodeRow) =>
        alone(n) ? liveOn(n).length === 0 && total(sessionsOf(n)) === 0 : usedSlots(n, allLive) + res <= placeLimit(n.capacity);
      const bestFit = (cands: NodeRow[]) =>
        cands.filter(fits).sort((a, b) => usedSlots(b, allLive) - usedSlots(a, allLive) || (a.id < b.id ? -1 : 1))[0];

      // 2. The fullest running, healthy, reachable node that fits.
      const ready = bestFit(nodes.filter((n) => n.state === "running" && fresh(n, now) && reachable(n, now)));
      if (ready) {
        if (await this.insertPlacement(show, ready, res, now, alone(ready), ["running"])) {
          await this.clearAtCapacity();
          return { result: { state: "ready", node: this.url(ready) } };
        }
        continue;
      }
      // 3. A node already on its way up that fits.
      const booting = bestFit(
        nodes.filter(
          (n) =>
            ((n.state === "launching" || n.state === "starting") && now - n.state_since < CAPACITY.bootTimeoutS) ||
            (n.state === "running" && fresh(n, now) && !reachable(n, now)),
        ),
      );
      if (booting) {
        if (await this.insertPlacement(show, booting, res, now, alone(booting), ["launching", "starting", "running"])) {
          await this.clearAtCapacity();
          return { result: { state: "starting", retry_after_s: retryFor(booting, now) } };
        }
        continue;
      }
      // 4. The stopped spare.
      const spare = nodes
        .filter(
          (n) =>
            n.state === "stopped" &&
            n.instance_id !== null &&
            n.flag !== "boot_timeout" &&
            !(n.flag === "start_failed" && now - n.state_since < CAPACITY.launchCooldownS),
        )
        .sort((a, b) => b.state_since - a.state_since || (a.id < b.id ? -1 : 1))[0];
      if (spare) {
        const started = await this.db.prepare(SQL_START_NODE).bind(spare.id, now).run();
        if (started.meta.changes !== 1) {
          await this.alert("at_capacity", now, "max_nodes billed").run();
          log("at capacity: max_nodes billed nodes", { region: this.region, show });
          return { result: { state: "at_capacity" } };
        }
        const placed = await this.insertPlacement(show, { ...spare, state: "starting" }, res, now, alone(spare), ["starting"]);
        if (placed) await this.clearAtCapacity();
        return { after: () => this.cloudStart(spare, now, placed ? null : { show, res }) };
      }
      // 5. Launch, unless a launch failed or a node never booted recently (no launch storms).
      const cool = await this.db
        .prepare("SELECT kind FROM alerts WHERE region = ?1 AND kind IN ('launch_failed', 'boot_timeout') AND at > ?2")
        .bind(this.region, now - CAPACITY.launchCooldownS)
        .first<{ kind: string }>();
      if (cool) {
        log("at capacity: launches paused", { region: this.region, show, after: cool.kind });
        return { result: { state: "at_capacity" } };
      }
      const id = base32(crypto.getRandomValues(new Uint8Array(10)));
      if (!NODE_ID.test(id)) throw new Error("node id shape");
      const name = `n-${id}.${this.deps.nodeDomain}`;
      const inserted = await this.db.prepare(SQL_INSERT_NODE).bind(id, this.region, name, now).run();
      if (inserted.meta.changes !== 1) {
        await this.alert("at_capacity", now, "max_nodes").run();
        log("at capacity: max_nodes", { region: this.region, show });
        return { result: { state: "at_capacity" } };
      }
      const code = newGuestCode();
      await this.db.prepare("INSERT INTO node_bootstrap (code_hash, node_id, expires_at, used) VALUES (?1, ?2, ?3, 0)").bind(await codeHash(code), id, now + BOOTSTRAP_TTL_S).run();
      const node = (await this.db.prepare("SELECT * FROM nodes WHERE id = ?1").bind(id).first<NodeRow>())!;
      if (!(await this.insertPlacement(show, node, res, now, alone(node), ["launching"]))) {
        // Lost a race for this show: never launch an instance nobody needs.
        await this.db.prepare("UPDATE nodes SET state = 'terminated', state_since = ?2, billed_since = NULL WHERE id = ?1 AND state = 'launching'").bind(id, now).run();
        continue;
      }
      await this.clearAtCapacity();
      return { after: () => this.cloudLaunch(node, code, now) };
    }
    return { result: { state: "starting", retry_after_s: CAPACITY.retryStartingS } };
  }

  /** StartInstances for a node this allocator just marked starting. */
  private async cloudStart(n: NodeRow, now: number, replace: { show: string; res: number } | null): Promise<PlaceResult> {
    try {
      await this.deps.cloud.start(n.instance_id!);
    } catch (e) {
      log("start failed", { region: this.region, node: n.id, error: errText(e) });
      // Nobody can be on a node that was stopped and never reported since: free its shows.
      await this.mutex.run(() =>
        this.db.batch([
          this.db
            .prepare(`UPDATE nodes SET state = 'stopped', state_since = ?2, flag = 'start_failed', ${SQL_HOURS} WHERE id = ?1 AND state = 'starting'`)
            .bind(n.id, now, monthKey(now)),
          this.endPlacementsOn(n.id, now),
          this.alert("start_failed", now, e instanceof Error ? e.message.slice(0, 200) : ""),
        ]),
      );
      if (e instanceof CloudConfigError) return { state: "misconfigured", reason: e.message };
      return { state: "starting", retry_after_s: CAPACITY.retryStartingS };
    }
    if (replace) return this.place(replace.show, replace.res, now);
    return { state: "starting", retry_after_s: CAPACITY.retryStartingS };
  }

  /** RunInstances for a node row this allocator just created; retried once, then flagged. */
  private async cloudLaunch(n: NodeRow, code: string, now: number): Promise<PlaceResult> {
    let last: unknown = null;
    for (let attempt = 0; attempt < 2; attempt++) {
      try {
        const inst = await this.deps.cloud.launch(this.region, code, n.id);
        await this.mutex.run(() =>
          this.db.prepare("UPDATE nodes SET instance_id = ?2 WHERE id = ?1 AND instance_id IS NULL").bind(n.id, inst.id).run(),
        );
        log("node launched", { region: this.region, node: n.id, instance: inst.id });
        return { state: "starting", retry_after_s: CAPACITY.retryLaunchingS };
      } catch (e) {
        last = e;
        log("launch failed", { region: this.region, node: n.id, attempt, error: errText(e) });
        if (e instanceof CloudConfigError) break;
      }
    }
    const detail = last instanceof Error ? last.message.slice(0, 200) : "";
    await this.mutex.run(() =>
      this.db.batch([
        this.db
          .prepare(`UPDATE nodes SET state = 'terminated', state_since = ?2, flag = 'launch_failed', ${SQL_HOURS} WHERE id = ?1 AND state = 'launching'`)
          .bind(n.id, now, monthKey(now)),
        this.db.prepare("UPDATE node_bootstrap SET used = 1 WHERE node_id = ?1").bind(n.id),
        this.endPlacementsOn(n.id, now),
        ...(last instanceof CloudConfigError ? [] : [this.alert("launch_failed", now, detail)]),
      ]),
    );
    if (last instanceof CloudConfigError) return { state: "misconfigured", reason: last.message };
    return { state: "at_capacity" };
  }

  // ---- reports ----

  async report(nodeId: string, rep: NodeReport, now: number): Promise<boolean> {
    const step = await this.mutex.run(async () => {
      const n = await this.node(nodeId);
      if (!n || n.state === "terminated") return null;
      const becomesRunning = n.state === "launching" || n.state === "starting" || n.state === "unhealthy" || n.state === "stopped";
      const state = becomesRunning ? "running" : n.state;
      const sessions = JSON.stringify(rep.sessions);
      const stmts: D1PreparedStatement[] = [
        this.db
          .prepare(
            `UPDATE nodes SET last_report_at = ?2, last_sessions_json = ?3, last_overruns = ?4, last_cpu = ?5, state = ?6,
               state_since = CASE WHEN state = ?6 THEN state_since ELSE ?2 END,
               flag = CASE WHEN ?6 = 'running' AND flag IN ('missed_reports', 'boot_timeout', 'stopped_outside') THEN NULL ELSE flag END,
               billed_since = coalesce(billed_since, ?2)
             WHERE id = ?1 AND state = ?7`,
          )
          .bind(n.id, now, sessions, rep.overruns_per_min, rep.cpu, state, n.state),
      ];
      for (const show of Object.keys(rep.sessions)) {
        stmts.push(
          this.db.prepare("UPDATE placements SET last_member_at = ?3 WHERE show_id = ?1 AND node_id = ?2 AND ended_at IS NULL").bind(show, n.id, now),
          // People are on this node for a show that was placed here but has ended (a late joiner
          // connected as it ended): the show is live here again, so it is never moved or freed.
          // Only a show once placed on this node: a node cannot claim (and so read) other shows.
          this.db
            .prepare(
              `INSERT INTO placements (show_id, node_id, reserved, placed_at, last_member_at, ended_at)
               SELECT ?1, ?2, ?3, ?4, ?4, NULL
               WHERE EXISTS (SELECT 1 FROM placements WHERE show_id = ?1 AND node_id = ?2)
                 AND NOT EXISTS (SELECT 1 FROM placements WHERE show_id = ?1 AND ended_at IS NULL)`,
            )
            .bind(show, n.id, rep.sessions[show]!, now),
        );
      }
      const r = await this.db.batch(stmts);
      if (r[0]!.meta.changes !== 1) return null;
      return { n: { ...n, state }, needDns: state === "running" && n.public_ip === null };
    });
    if (!step) return false;
    if (step.needDns) await this.syncDns([step.n], null, now);
    return true;
  }

  /**
   * Points each node's name at its instance's current public IP, then records the IP. When the
   * record's address changed (and it is not the first record of a node that never reported, which
   * nobody can have resolved), dns_changed_at starts the DNS_SETTLE_S wait before `ready`.
   */
  private async syncDns(nodes: NodeRow[], instances: Instance[] | null, now: number): Promise<void> {
    let list = instances;
    if (!list) {
      try {
        list = await this.deps.cloud.list(this.region);
      } catch (e) {
        log("dns sync: list failed", { region: this.region, error: errText(e) });
        return;
      }
    }
    for (const n of nodes) {
      const inst = list.find((i) => (n.instance_id !== null && i.id === n.instance_id) || i.nodeId === n.id);
      if (!inst || inst.state !== "running" || !inst.publicIp || inst.publicIp === n.public_ip) continue;
      try {
        await this.deps.dns.setA(n.name, inst.publicIp);
      } catch (e) {
        log("dns write failed", { region: this.region, node: n.id, error: errText(e) });
        continue;
      }
      const firstRecord = n.dns_ip === null && n.last_report_at === null ? 1 : 0;
      await this.mutex.run(() =>
        this.db
          .prepare(
            `UPDATE nodes SET public_ip = ?2, dns_ip = ?2,
               dns_changed_at = CASE WHEN dns_ip IS ?2 THEN dns_changed_at WHEN dns_ip IS NULL AND ?3 = 1 THEN NULL ELSE ?4 END
             WHERE id = ?1 AND state IN ('launching', 'starting', 'running', 'unhealthy', 'draining')`,
          )
          .bind(n.id, inst.publicIp, firstRecord, now)
          .run(),
      );
      log("dns rewritten", { region: this.region, node: n.id, ip: inst.publicIp, at: now });
    }
  }

  // ---- tick ----

  async tick(now: number): Promise<TickSummary> {
    const summary: TickSummary = { drained: [], stopped: [], terminated: [], scheduled: [], unhealthy: [] };
    const problem = this.configProblem();
    if (problem) {
      log("tick skipped: misconfigured", { region: this.region, problem });
      return summary;
    }
    let instances: Instance[] | null = null;
    try {
      instances = await this.deps.cloud.list(this.region);
    } catch (e) {
      log("tick: cloud list failed; reconcile skipped", { region: this.region, error: errText(e) });
    }
    const plan = await this.mutex.run(() => this.tickLocked(now, instances, summary));

    if (instances) await this.syncDns(plan.dns, instances, now);
    for (const id of plan.terminate) {
      try {
        await this.deps.cloud.terminate(id);
        summary.terminated.push(id);
      } catch (e) {
        log("terminate failed", { region: this.region, instance: id, error: errText(e) });
      }
    }
    for (const f of plan.drain) {
      summary.drained.push(f.node.id);
      if ((await this.drainAndStop(f.node, f.op, now, f.mode)).sent) summary.stopped.push(f.node.id);
    }
    for (const f of plan.undrain) await this.undrainFlow(f.node, f.op, now);
    for (const n of plan.bootStop) {
      try {
        await this.deps.cloud.stop(n.instance_id!);
        summary.stopped.push(n.id);
        log("never-booted node stopped", { region: this.region, node: n.id });
      } catch (e) {
        // Stays stopping; retried by the next tick.
        log("stop failed", { region: this.region, node: n.id, error: errText(e) });
      }
    }
    for (const s of plan.schedule) {
      const r = await this.place(s.id, s.reservation, now);
      log("scheduled start", { region: this.region, show: s.id, state: r.state });
      summary.scheduled.push(s.id);
    }
    return summary;
  }

  private async claim(n: NodeRow, now: number, toState: "draining" | "stopping" | null, extraWhere: string): Promise<string | null> {
    const op = base32(crypto.getRandomValues(new Uint8Array(10)));
    const r = await this.db
      .prepare(
        `UPDATE nodes SET op = ?2, op_at = ?3 ${toState ? ", state = ?4, state_since = CASE WHEN state = ?4 THEN state_since ELSE ?3 END" : ""}
         WHERE id = ?1 AND (op IS NULL OR op_at < ?3 - ${CAPACITY.opLeaseS}) ${extraWhere}`,
      )
      .bind(n.id, op, now, ...(toState ? [toState] : []))
      .run();
    return r.meta.changes === 1 ? op : null;
  }

  private async tickLocked(
    now: number,
    instances: Instance[] | null,
    summary: TickSummary,
  ): Promise<{
    dns: NodeRow[];
    terminate: string[];
    drain: { node: NodeRow; op: string; mode: "idle" | "restop" }[];
    undrain: { node: NodeRow; op: string }[];
    schedule: { id: string; reservation: number }[];
    bootStop: NodeRow[];
  }> {
    const plan = {
      bootStop: [] as NodeRow[],
      dns: [] as NodeRow[],
      terminate: [] as string[],
      drain: [] as { node: NodeRow; op: string; mode: "idle" | "restop" }[],
      undrain: [] as { node: NodeRow; op: string }[],
      schedule: [] as { id: string; reservation: number }[],
    };
    const settings = await this.settings();
    const mk = monthKey(now);

    // 1. Reconcile with the cloud.
    let { nodes, live } = await this.regionState();
    if (instances) {
      const stmts: D1PreparedStatement[] = [];
      const known = new Set<string>();
      for (const n of nodes) {
        const inst = instances.find((i) => (n.instance_id !== null && i.id === n.instance_id) || i.nodeId === n.id);
        if (inst) known.add(inst.id);
        if (inst && n.instance_id === null) stmts.push(this.db.prepare("UPDATE nodes SET instance_id = ?2 WHERE id = ?1 AND instance_id IS NULL").bind(n.id, inst.id));
        const quiet = (s: number) => n.last_report_at === null || now - n.last_report_at > s;
        if (inst?.state === "stopped" && n.state === "stopping") {
          stmts.push(
            this.db.prepare(`UPDATE nodes SET state = 'stopped', state_since = ?2, public_ip = NULL, op = NULL, ${SQL_HOURS} WHERE id = ?1 AND state = 'stopping'`).bind(n.id, now, mk),
            this.endPlacementsOn(n.id, now),
          );
        } else if (inst?.state === "stopped" && (n.state === "running" || n.state === "unhealthy" || n.state === "draining") && quiet(60)) {
          // Stopped outside the Worker (console, AWS). Nobody is on a stopped instance.
          stmts.push(
            this.db
              .prepare(`UPDATE nodes SET state = 'stopped', state_since = ?2, public_ip = NULL, op = NULL, flag = 'stopped_outside', ${SQL_HOURS} WHERE id = ?1 AND state = ?4`)
              .bind(n.id, now, mk, n.state),
            this.endPlacementsOn(n.id, now),
          );
        } else if (inst?.state === "terminated" && quiet(60)) {
          stmts.push(
            this.db
              .prepare(`UPDATE nodes SET state = 'terminated', state_since = ?2, public_ip = NULL, flag = coalesce(flag, 'gone'), ${SQL_HOURS} WHERE id = ?1 AND state = ?4`)
              .bind(n.id, now, mk, n.state),
            this.endPlacementsOn(n.id, now),
          );
        } else if (!inst && n.instance_id !== null && n.state !== "unhealthy" && now - n.state_since > CAPACITY.bootTimeoutS && quiet(CAPACITY.bootTimeoutS)) {
          // Missing from the listing: flagged for an operator, never assumed gone (it still counts
          // towards max_nodes, and its shows stay where they are).
          stmts.push(
            this.db.prepare("UPDATE nodes SET state = 'unhealthy', state_since = ?2, flag = 'instance_missing' WHERE id = ?1 AND state = ?3").bind(n.id, now, n.state),
            this.alert("instance_missing", now, n.id),
          );
        } else if (inst && inst.state === "running" && inst.publicIp && inst.publicIp !== n.public_ip && ["launching", "starting", "running", "unhealthy", "draining"].includes(n.state)) {
          plan.dns.push(n);
        }
      }
      // Instances with our tag that no live node row owns: a launch whose row was given up on.
      // Terminated only when the node never bootstrapped (no secret: it cannot have served anyone)
      // or the instance is already stopped.
      for (const i of instances) {
        if (known.has(i.id) || i.state === "terminated") continue;
        const row = i.nodeId
          ? await this.db.prepare("SELECT state, secret_hash FROM nodes WHERE id = ?1").bind(i.nodeId).first<{ state: string; secret_hash: string | null }>()
          : null;
        if (row && row.state === "terminated" && (row.secret_hash === null || i.state === "stopped")) plan.terminate.push(i.id);
        else stmts.push(this.alert("untracked_instance", now, i.id));
      }
      if (stmts.length) await this.db.batch(stmts);
      ({ nodes, live } = await this.regionState());
    }

    // 2. Health.
    {
      const stmts: D1PreparedStatement[] = [];
      for (const n of nodes) {
        if (n.state === "running" && !fresh(n, now)) {
          stmts.push(this.db.prepare("UPDATE nodes SET state = 'unhealthy', state_since = ?2, flag = 'missed_reports' WHERE id = ?1 AND state = 'running'").bind(n.id, now));
          summary.unhealthy.push(n.id);
          log("node unhealthy: missed reports", { region: this.region, node: n.id });
        } else if ((n.state === "launching" || n.state === "starting") && now - n.state_since >= CAPACITY.bootTimeoutS) {
          // Never reported this boot: no client was ever sent to it, so its shows are free to go.
          stmts.push(
            this.db.prepare("UPDATE nodes SET state = 'unhealthy', state_since = ?2, flag = 'boot_timeout' WHERE id = ?1 AND state = ?3").bind(n.id, now, n.state),
            this.endPlacementsOn(n.id, now),
            this.alert("boot_timeout", now, n.id),
          );
          summary.unhealthy.push(n.id);
          log("node never booted", { region: this.region, node: n.id });
        }
      }
      if (stmts.length) await this.db.batch(stmts);
    }

    // 3. Show ends: 15 minutes after the last member, or at the scheduled end if nobody joined.
    {
      const byId = new Map(nodes.map((n) => [n.id, n]));
      const shows = live.length
        ? ((
            await this.db
              .prepare("SELECT id, starts_at, ends_at FROM shows WHERE id IN (SELECT value FROM json_each(?1))")
              .bind(JSON.stringify(live.map((p) => p.show_id)))
              .all<{ id: string; starts_at: number | null; ends_at: number | null }>()
          ).results)
        : [];
      const showById = new Map(shows.map((s) => [s.id, s]));
      const stmts: D1PreparedStatement[] = [];
      for (const p of live) {
        const n = byId.get(p.node_id);
        if (!n || (sessionsOf(n)[p.show_id] ?? 0) > 0) continue;
        const s = showById.get(p.show_id);
        const endAt =
          p.last_member_at !== null
            ? p.last_member_at + CAPACITY.idleGraceS
            : s?.ends_at != null
              ? Math.max(s.ends_at, p.placed_at + CAPACITY.idleGraceS)
              : Math.max(p.placed_at, s?.starts_at ?? 0) + CAPACITY.idleGraceS;
        if (now >= endAt) {
          // Conditional on the node still reporting no sessions for it.
          stmts.push(
            this.db
              .prepare(
                `UPDATE placements SET ended_at = ?2 WHERE id = ?1 AND ended_at IS NULL
                 AND coalesce((SELECT j.value FROM nodes n, json_each(n.last_sessions_json) j WHERE n.id = ?3 AND j.key = ?4), 0) = 0`,
              )
              .bind(p.id, now, p.node_id, p.show_id),
          );
        }
      }
      if (stmts.length) await this.db.batch(stmts);
    }

    // 4. Scheduled shows: placed (and their node started) 5 minutes before; shows due within 30
    // minutes each hold one idle node back from stopping. An archived show is never scheduled.
    const due = (
      await this.db
        .prepare(
          `SELECT s.id, s.starts_at, s.guest_slots,
                  (SELECT count(*) FROM members m WHERE m.show_id = s.id AND m.kind = 'person' AND m.gone_at IS NULL) AS crew
           FROM shows s
           WHERE s.region = ?1 AND s.archived = 0 AND s.starts_at IS NOT NULL AND s.starts_at > ?2 - ${CAPACITY.lateStartS} AND s.starts_at <= ?2 + ${CAPACITY.dueHoldS}
             AND (s.ends_at IS NULL OR s.ends_at > ?2)
             AND NOT EXISTS (SELECT 1 FROM placements p WHERE p.show_id = s.id AND (p.ended_at IS NULL OR p.placed_at >= s.starts_at - ${CAPACITY.startLeadS}))`,
        )
        .bind(this.region, now)
        .all<{ id: string; starts_at: number; guest_slots: number; crew: number }>()
    ).results;
    for (const s of due) if (s.starts_at - now <= CAPACITY.startLeadS) plan.schedule.push({ id: s.id, reservation: s.crew + s.guest_slots });
    let hold = due.length;

    ({ nodes, live } = await this.regionState());
    const hasLive = (n: NodeRow) => live.some((p) => p.node_id === n.id);
    const idle = (n: NodeRow) => !hasLive(n) && total(sessionsOf(n)) === 0;
    const IDLE_WHERE = `AND NOT EXISTS (SELECT 1 FROM placements WHERE node_id = ?1 AND ended_at IS NULL)
      AND (SELECT coalesce(sum(j.value), 0) FROM nodes sn, json_each(sn.last_sessions_json) j WHERE sn.id = ?1) = 0`;

    // 5. Idle nodes: drain, then stop. Healthy nodes are held for due shows first.
    const candidates = nodes
      .filter((n) => (n.state === "running" || n.state === "unhealthy") && n.keep_on === 0 && idle(n) && reportedThisBoot(n))
      .sort((a, b) => (a.state === b.state ? (a.id < b.id ? -1 : 1) : a.state === "running" ? -1 : 1));
    for (const n of candidates) {
      if (n.state === "running" && hold > 0) {
        hold -= 1;
        continue;
      }
      const op = await this.claim(n, now, "draining", `AND state IN ('running', 'unhealthy') AND keep_on = 0 ${IDLE_WHERE}`);
      if (op) plan.drain.push({ node: n, op, mode: "idle" });
    }
    // Draining nodes left from an earlier tick: finish the drain if still idle, else undrain.
    for (const n of nodes.filter((x) => x.state === "draining")) {
      const stillIdle = idle(n) && n.keep_on === 0 && !(hold > 0 && fresh(n, now));
      const op = await this.claim(n, now, null, "AND state = 'draining'");
      if (!op) continue;
      if (stillIdle) plan.drain.push({ node: n, op, mode: "idle" });
      else plan.undrain.push({ node: n, op });
    }
    // Nodes that never reported since they were launched or started (boot_timeout): no client
    // was ever sent to one (`ready` needs a report this boot), so they stop without a drain they
    // cannot answer. They stay flagged and are never picked as the spare.
    for (const n of nodes.filter((x) => x.state === "unhealthy" && !reportedThisBoot(x) && x.instance_id !== null && x.keep_on === 0)) {
      const r = await this.db
        .prepare(`UPDATE nodes SET state = 'stopping', state_since = ?2 WHERE id = ?1 AND state = 'unhealthy' AND instance_id IS NOT NULL AND keep_on = 0 AND ${SQL_NEVER_REPORTED}`)
        .bind(n.id, now)
        .run();
      if (r.meta.changes === 1) {
        await this.endPlacementsOn(n.id, now).run();
        plan.bootStop.push(n);
      }
    }
    // Stopping nodes whose instance is still up (StopInstances failed): drain again, then stop;
    // a node that never reported this boot is stopped again directly (it cannot answer a drain).
    if (instances) {
      for (const n of nodes.filter((x) => x.state === "stopping")) {
        const inst = instances.find((i) => i.id === n.instance_id);
        if (!inst || (inst.state !== "running" && inst.state !== "pending")) continue;
        if (!reportedThisBoot(n)) {
          plan.bootStop.push(n);
          continue;
        }
        const op = await this.claim(n, now, null, "AND state = 'stopping'");
        if (op) plan.drain.push({ node: n, op, mode: "restop" });
      }
    }

    // 6. Spares: keep spare_per_region usable stopped nodes (the most recently stopped); terminate
    // the rest once stopped for 24 hours. A node that never booted (boot_timeout) is never a spare
    // (step 4 never starts it), so it never holds a spare slot either. A stopped instance has
    // nobody on it.
    const stopped = nodes.filter((n) => n.state === "stopped" && n.keep_on === 0).sort((a, b) => b.state_since - a.state_since || (a.id < b.id ? -1 : 1));
    const usable = stopped.filter((n) => n.flag !== "boot_timeout");
    const kept = new Set(usable.slice(0, settings.spare_per_region).map((n) => n.id));
    for (const n of stopped.filter((x) => !kept.has(x.id))) {
      if (now - n.state_since < CAPACITY.spareTtlS) continue;
      const r = await this.db
        .prepare(`UPDATE nodes SET state = 'terminated', state_since = ?2, public_ip = NULL, ${SQL_HOURS} WHERE id = ?1 AND state = 'stopped' AND keep_on = 0`)
        .bind(n.id, now, mk)
        .run();
      if (r.meta.changes === 1 && n.instance_id) {
        await this.endPlacementsOn(n.id, now).run();
        plan.terminate.push(n.instance_id);
      }
    }
    return plan;
  }

  /**
   * The only automatic path to StopInstances: the node must answer 200 {drained: true} (it then
   * refuses joins), and then one conditional UPDATE, under this flow's op lease, must find it still
   * with no live show and no reported sessions. `sent` is true when StopInstances was sent.
   */
  private async drainAndStop(n: NodeRow, op: string, now: number, mode: "idle" | "restop" | "admin"): Promise<{ sent: boolean; answer: DrainAnswer }> {
    const answer = await this.deps.nodes.drain(this.ref(n));
    if (answer.drained) {
      const ok = await this.mutex.run(async () => {
        const r = await this.db
          .prepare(
            `UPDATE nodes SET state = 'stopping', state_since = CASE WHEN state = 'stopping' THEN state_since ELSE ?2 END, op_at = ?2
             WHERE id = ?1 AND op = ?3 AND state IN ('draining', 'stopping') AND instance_id IS NOT NULL ${mode === "admin" ? "" : "AND keep_on = 0"}
               AND NOT EXISTS (SELECT 1 FROM placements WHERE node_id = ?1 AND ended_at IS NULL)
               AND (SELECT coalesce(sum(j.value), 0) FROM nodes sn, json_each(sn.last_sessions_json) j WHERE sn.id = ?1) = 0`,
          )
          .bind(n.id, now, op)
          .run();
        return r.meta.changes === 1;
      });
      if (!ok) {
        // Something changed while it drained (a show, keep on, another flow): give it back.
        await this.undrainFlow(n, op, now);
        return { sent: false, answer };
      }
      let sent = false;
      try {
        await this.deps.cloud.stop(n.instance_id!);
        sent = true;
        log("node stopped", { region: this.region, node: n.id, mode });
      } catch (e) {
        // Stays stopping (still drained, no new shows); the next tick drains again and retries.
        log("stop failed", { region: this.region, node: n.id, error: errText(e) });
      }
      await this.release(n.id, op);
      return { sent, answer };
    }
    if (answer.sessions === null) {
      // Unknown: it may have drained. Undrain; if that is not confirmed either, it stays draining
      // (no new shows) and the next tick tries again.
      await this.undrainFlow(n, op, now);
    } else {
      // 409: it has sessions and did not drain.
      await this.mutex.run(() =>
        this.db
          .prepare("UPDATE nodes SET state = 'running', state_since = ?2, op = NULL, op_at = NULL WHERE id = ?1 AND op = ?3 AND state IN ('draining', 'stopping')")
          .bind(n.id, now, op)
          .run(),
      );
      log("drain refused: node has sessions", { region: this.region, node: n.id, sessions: answer.sessions });
    }
    return { sent: false, answer };
  }

  private async undrainFlow(n: NodeRow, op: string, now: number): Promise<boolean> {
    const ok = await this.deps.nodes.undrain(this.ref(n));
    await this.mutex.run(() =>
      ok
        ? this.db.prepare("UPDATE nodes SET state = 'running', state_since = ?2, op = NULL, op_at = NULL WHERE id = ?1 AND op = ?3 AND state = 'draining'").bind(n.id, now, op).run()
        : this.db.prepare("UPDATE nodes SET op = NULL, op_at = NULL WHERE id = ?1 AND op = ?2").bind(n.id, op).run(),
    );
    return ok;
  }

  private release(id: string, op: string): Promise<unknown> {
    return this.mutex.run(() => this.db.prepare("UPDATE nodes SET op = NULL, op_at = NULL WHERE id = ?1 AND op = ?2").bind(id, op).run());
  }

  // ---- admin ----

  async adminStart(nodeId: string, now: number): Promise<AdminResult> {
    const step = await this.mutex.run(async (): Promise<AdminResult | NodeRow> => {
      const n = await this.node(nodeId);
      if (!n || n.state === "terminated") return { ok: false, status: 404, error: "not_found" };
      if (n.state !== "stopped") return { ok: false, status: 409, error: "not_stopped" };
      const r = await this.db.prepare(SQL_START_NODE).bind(n.id, now).run();
      if (r.meta.changes !== 1) return { ok: false, status: 503, error: "max_nodes" };
      return n;
    });
    if ("ok" in step) return step;
    const res = await this.cloudStart(step, now, null);
    if (res.state === "misconfigured") return { ok: false, status: 502, error: "cloud_misconfigured" };
    const after = await this.node(nodeId);
    return after?.state === "starting" ? { ok: true, state: "starting" } : { ok: false, status: 502, error: "cloud_error" };
  }

  async adminStop(nodeId: string, now: number): Promise<AdminResult> {
    const step = await this.mutex.run(async (): Promise<AdminResult | { n: NodeRow; op: string } | { boot: NodeRow }> => {
      const n = await this.node(nodeId);
      if (!n || n.state === "terminated") return { ok: false, status: 404, error: "not_found" };
      if (n.state === "stopped") return { ok: true, state: n.state };
      if (n.state === "stopping") {
        // A never-booted node whose StopInstances failed: send it again (it cannot answer a drain).
        // A drained node in stopping is retried by the tick (drain again, then stop).
        return !reportedThisBoot(n) && n.instance_id !== null ? { boot: n } : { ok: true, state: n.state };
      }
      const s = total(sessionsOf(n));
      if (s > 0) return { ok: false, status: 409, error: "has_sessions", sessions: s };
      // Never reported since it was started or launched: no client has been sent to it.
      if (n.state === "launching" || n.state === "starting" || (n.state === "unhealthy" && !reportedThisBoot(n))) {
        if (n.instance_id === null) return { ok: false, status: 409, error: "no_instance" };
        const r = await this.db.batch([
          this.db
            .prepare(
              `UPDATE nodes SET state = 'stopping', state_since = ?2 WHERE id = ?1 AND state = ?3 AND ${SQL_NEVER_REPORTED}`,
            )
            .bind(n.id, now, n.state),
        ]);
        if (r[0]!.meta.changes !== 1) return { ok: false, status: 409, error: "busy" };
        await this.endPlacementsOn(n.id, now).run();
        return { boot: n };
      }
      if (await this.db.prepare("SELECT 1 AS x FROM placements WHERE node_id = ?1 AND ended_at IS NULL").bind(n.id).first()) {
        return { ok: false, status: 409, error: "live_shows" };
      }
      const op = await this.claim(
        n,
        now,
        "draining",
        `AND state IN ('running', 'unhealthy', 'draining')
         AND NOT EXISTS (SELECT 1 FROM placements WHERE node_id = ?1 AND ended_at IS NULL)
         AND (SELECT coalesce(sum(j.value), 0) FROM nodes sn, json_each(sn.last_sessions_json) j WHERE sn.id = ?1) = 0`,
      );
      if (!op) return { ok: false, status: 409, error: "busy" };
      return { n, op };
    });
    if ("ok" in step) return step;
    if ("boot" in step) {
      try {
        await this.deps.cloud.stop(step.boot.instance_id!);
        return { ok: true, state: "stopping" };
      } catch (e) {
        log("stop failed", { region: this.region, node: nodeId, error: errText(e) });
        return { ok: false, status: 502, error: "cloud_error" };
      }
    }
    const { sent, answer } = await this.drainAndStop(step.n, step.op, now, "admin");
    if (sent) return { ok: true, state: "stopping" };
    if (!answer.drained) {
      if (answer.sessions === null) return { ok: false, status: 502, error: "node_unreachable" };
      return { ok: false, status: 409, error: "has_sessions", sessions: answer.sessions };
    }
    const after = await this.node(nodeId);
    return after?.state === "stopping" ? { ok: false, status: 502, error: "cloud_error" } : { ok: false, status: 409, error: "busy" };
  }

  /**
   * Removes a node the fleet can no longer use, so it stops counting towards max_nodes: only when
   * it has not reported since its last launch or start (no client was ever sent to it), or its
   * instance is stopped or gone. The instance, if it still exists, is terminated.
   */
  async adminForget(nodeId: string, now: number): Promise<AdminResult> {
    let instances: Instance[] | null = null;
    try {
      instances = await this.deps.cloud.list(this.region);
    } catch (e) {
      log("forget: cloud list failed", { region: this.region, node: nodeId, error: errText(e) });
    }
    const step = await this.mutex.run(async (): Promise<AdminResult | { terminate: string | null }> => {
      const n = await this.node(nodeId);
      if (!n || n.state === "terminated") return { ok: false, status: 404, error: "not_found" };
      const inst = instances?.find((i) => (n.instance_id !== null && i.id === n.instance_id) || i.nodeId === n.id) ?? null;
      const gone = instances !== null && (inst === null || inst.state === "terminated");
      const down = gone || inst?.state === "stopped";
      if (!down && reportedThisBoot(n)) return { ok: false, status: 409, error: "in_service" };
      const r = await this.db.batch([
        this.db
          .prepare(
            `UPDATE nodes SET state = 'terminated', state_since = ?2, public_ip = NULL, flag = 'forgotten', op = NULL, op_at = NULL, ${SQL_HOURS}
             WHERE id = ?1 AND state = ?4 AND (?5 = 1 OR ${SQL_NEVER_REPORTED})`,
          )
          .bind(n.id, now, monthKey(now), n.state, down ? 1 : 0),
      ]);
      if (r[0]!.meta.changes !== 1) return { ok: false, status: 409, error: "busy" };
      await this.db.batch([this.endPlacementsOn(n.id, now), this.db.prepare("UPDATE node_bootstrap SET used = 1 WHERE node_id = ?1").bind(n.id)]);
      log("node forgotten", { region: this.region, node: n.id, instance: inst?.id ?? n.instance_id });
      return { terminate: inst && !gone ? inst.id : null };
    });
    if ("ok" in step) return step;
    if (step.terminate) {
      try {
        await this.deps.cloud.terminate(step.terminate);
      } catch (e) {
        log("forget: terminate failed", { region: this.region, node: nodeId, error: errText(e) });
        return { ok: false, status: 502, error: "cloud_error" };
      }
    }
    return { ok: true, state: "terminated" };
  }

  async setKeepOn(nodeId: string, on: boolean, now: number): Promise<AdminResult> {
    return this.mutex.run(async () => {
      const r = await this.db
        .prepare("UPDATE nodes SET keep_on = ?3 WHERE id = ?1 AND region = ?2 AND state != 'terminated'")
        .bind(nodeId, this.region, on ? 1 : 0)
        .run();
      if (r.meta.changes !== 1) return { ok: false, status: 404, error: "not_found" };
      log("keep_on", { region: this.region, node: nodeId, on, at: now });
      return { ok: true, keep_on: on };
    });
  }
}

// ---- the Durable Object ----

/** A Cloud/Dns that refuses every call: missing configuration fails loudly, never silently. */
class Unconfigured implements Cloud, Dns {
  constructor(private readonly why: string) {}
  private fail(): never {
    throw new CloudConfigError(this.why);
  }
  list(): Promise<Instance[]> {
    return Promise.reject(new CloudConfigError(this.why));
  }
  start(): Promise<void> {
    this.fail();
  }
  stop(): Promise<void> {
    this.fail();
  }
  launch(): Promise<Instance> {
    this.fail();
  }
  terminate(): Promise<void> {
    this.fail();
  }
  setA(): Promise<void> {
    return Promise.reject(new DnsConfigError(this.why));
  }
}

export function liveAllocDeps(env: Env, region: string): AllocDeps {
  let cloud: Cloud;
  try {
    if (region !== env.AWS_REGION) throw new CloudConfigError(`no AWS configuration for region ${region} (AWS_REGION is ${env.AWS_REGION})`);
    cloud = new AwsCloud({ accessKeyId: env.AWS_ACCESS_KEY_ID, secretAccessKey: env.AWS_SECRET_ACCESS_KEY, region, launchTemplateId: env.AWS_LAUNCH_TEMPLATE_ID });
  } catch (e) {
    cloud = new Unconfigured(errText(e));
  }
  let dns: Dns;
  try {
    dns = new CloudflareDns({ zoneId: env.CF_ZONE_ID, token: env.CF_DNS_TOKEN, domain: env.NODE_DOMAIN });
  } catch (e) {
    dns = new Unconfigured(errText(e));
  }
  const nodes = new HttpNodeClient((input, init) => fetch(input, init), (id) => nodeSecret(env.NODE_SECRET_KEY, id));
  return { db: env.DB, cloud, dns, nodes, nodeDomain: env.NODE_DOMAIN };
}

/** One per region, named `alloc:<region>`. Every placement and node change for the region runs here. */
export class Allocator extends DurableObject<Env> implements AllocatorApi {
  private readonly core: AllocatorCore;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const name = ctx.id.name ?? "";
    const region = name.startsWith("alloc:") ? name.slice("alloc:".length) : "";
    this.core = new AllocatorCore(region, liveAllocDeps(env, region));
  }

  place(show: string, reservation: number, now: number): Promise<PlaceResult> {
    return this.core.place(show, reservation, now);
  }
  report(node: string, report: NodeReport, now: number): Promise<boolean> {
    return this.core.report(node, report, now);
  }
  tick(now: number): Promise<TickSummary> {
    return this.core.tick(now);
  }
  adminStart(node: string, now: number): Promise<AdminResult> {
    return this.core.adminStart(node, now);
  }
  adminStop(node: string, now: number): Promise<AdminResult> {
    return this.core.adminStop(node, now);
  }
  setKeepOn(node: string, on: boolean, now: number): Promise<AdminResult> {
    return this.core.setKeepOn(node, on, now);
  }
  adminForget(node: string, now: number): Promise<AdminResult> {
    return this.core.adminForget(node, now);
  }
}

/** The region's allocator, as the Worker sees it. */
export function allocatorFor(env: Env): (region: string) => AllocatorApi {
  return (region: string) => {
    const stub = env.ALLOCATOR.getByName(`alloc:${region}`);
    return {
      place: (show, reservation, now) => stub.place(show, reservation, now),
      report: (node, report, now) => stub.report(node, report, now),
      tick: (now) => stub.tick(now),
      adminStart: (node, now) => stub.adminStart(node, now),
      adminStop: (node, now) => stub.adminStop(node, now),
      setKeepOn: (node, on, now) => stub.setKeepOn(node, on, now),
      adminForget: (node, now) => stub.adminForget(node, now),
    };
  };
}
