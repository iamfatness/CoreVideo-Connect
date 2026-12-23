// Servers admin (bootstrap ADMIN_KEY in phase 0; the platform-admin Servers page in phase 1).
// Authentication happens in index.ts before any of these run.
//   GET  /api/admin/nodes                               fleet, settings, alerts
//   POST /api/admin/nodes/:id/start|stop|keep_on|keep_off|forget
//   PUT  /api/admin/settings {max_nodes?, capacity?, spare_per_region?}
//   POST /api/admin/shows/:id/start                     place now ("Start show")

import { fail, HttpError, isObjectWith, json, readJson } from "../http";
import { PlacerConfigError } from "../placer";
import { SHOW_ID } from "../sign";
import { placeChecked } from "../join";
import { placeLimit, sessionsOf, type AdminResult } from "./allocator";
import { NODE_ID } from "./nodes";
import type { Ctx } from "../index";

type Row = {
  id: string;
  region: string;
  instance_id: string | null;
  name: string;
  state: string;
  capacity: number;
  keep_on: number;
  last_report_at: number | null;
  last_sessions_json: string;
  last_overruns: number | null;
  last_cpu: number | null;
  public_ip: string | null;
  hours_month: number;
  hours_month_key: string;
  billed_since: number | null;
  state_since: number;
  flag: string | null;
};

export async function listNodes(c: Ctx): Promise<Response> {
  const now = c.deps.now();
  const month = new Date(now * 1000).toISOString().slice(0, 7);
  const hourly = Number(c.env.NODE_HOURLY_USD);
  const [settings, nodes, live, alerts] = await c.env.DB.batch([
    c.env.DB.prepare("SELECT max_nodes, capacity, spare_per_region FROM settings WHERE id = 1"),
    c.env.DB.prepare(
      `SELECT id, region, instance_id, name, state, capacity, keep_on, last_report_at, last_sessions_json, last_overruns, last_cpu,
              public_ip, hours_month, hours_month_key, billed_since, state_since, flag
       FROM nodes WHERE state != 'terminated' OR state_since > ?1 ORDER BY region, created_at, id`,
    ).bind(now - 31 * 86400),
    c.env.DB.prepare("SELECT show_id, node_id, reserved FROM placements WHERE ended_at IS NULL"),
    c.env.DB.prepare("SELECT region, kind, at, detail FROM alerts ORDER BY region, kind"),
  ]);
  const placements = live!.results as { show_id: string; node_id: string; reserved: number }[];
  const out = (nodes!.results as Row[]).map((n) => {
    const s = sessionsOf(n);
    const shows = placements.filter((p) => p.node_id === n.id).map((p) => ({ show: p.show_id, reserved: p.reserved, sessions: s[p.show_id] ?? 0 }));
    const placed = new Set(shows.map((x) => x.show));
    const orphans = Object.entries(s)
      .filter(([show]) => !placed.has(show))
      .map(([show, sessions]) => ({ show, sessions }));
    const used = shows.reduce((a, x) => a + Math.max(x.reserved, x.sessions), 0) + orphans.reduce((a, x) => a + x.sessions, 0);
    const banked = n.hours_month_key === month ? n.hours_month : 0;
    const hours = banked + (n.billed_since === null ? 0 : Math.max(0, now - n.billed_since) / 3600);
    return {
      id: n.id,
      region: n.region,
      name: n.name,
      instance_id: n.instance_id,
      state: n.state,
      state_since: n.state_since,
      keep_on: n.keep_on === 1,
      flag: n.flag,
      public_ip: n.public_ip,
      shows,
      unplaced_sessions: orphans,
      slots: { used, place_limit: placeLimit(n.capacity), cap: n.capacity },
      health: {
        last_report_age_s: n.last_report_at === null ? null : now - n.last_report_at,
        overruns_per_min: n.last_overruns,
        cpu: n.last_cpu,
      },
      hours_month: hours,
      cost_month_usd: Number.isFinite(hourly) ? hours * hourly : null,
    };
  });
  return json(200, {
    settings: settings!.results[0],
    nodes_counted: out.filter((n) => n.state !== "terminated").length,
    nodes: out,
    alerts: alerts!.results,
  });
}

function adminResponse(r: AdminResult): Response {
  if (r.ok) return json(200, r.keep_on === undefined ? { state: r.state } : { keep_on: r.keep_on });
  return json(r.status, r.sessions === undefined ? { error: r.error } : { error: r.error, sessions: r.sessions });
}

export async function nodeAction(id: string, action: string, c: Ctx): Promise<Response> {
  if (!NODE_ID.test(id)) return fail(404, "not_found");
  const row = await c.env.DB.prepare("SELECT region FROM nodes WHERE id = ?1 AND state != 'terminated'").bind(id).first<{ region: string }>();
  if (!row) return fail(404, "not_found");
  const a = c.deps.allocator(row.region);
  const now = c.deps.now();
  switch (action) {
    case "start":
      return adminResponse(await a.adminStart(id, now));
    case "stop":
      return adminResponse(await a.adminStop(id, now));
    case "keep_on":
      return adminResponse(await a.setKeepOn(id, true, now));
    case "keep_off":
      return adminResponse(await a.setKeepOn(id, false, now));
    case "forget":
      return adminResponse(await a.adminForget(id, now));
  }
  return fail(404, "not_found");
}

const SETTINGS_RANGE = { max_nodes: [0, 100], capacity: [1, 10000], spare_per_region: [0, 10] } as const;

export async function putSettings(req: Request, c: Ctx): Promise<Response> {
  const body = await readJson(req, 1024);
  const keys = Object.keys(SETTINGS_RANGE) as (keyof typeof SETTINGS_RANGE)[];
  if (!isObjectWith(body, keys)) throw new HttpError(400, "body");
  const v: Partial<Record<keyof typeof SETTINGS_RANGE, number>> = {};
  for (const k of keys) {
    const x = body[k];
    if (x === undefined) continue;
    const [lo, hi] = SETTINGS_RANGE[k];
    if (!Number.isInteger(x) || (x as number) < lo || (x as number) > hi) throw new HttpError(400, k);
    v[k] = x as number;
  }
  // The measured capacity applies to every node (one instance type in phase 0).
  await c.env.DB.batch([
    c.env.DB.prepare(
      `UPDATE settings SET max_nodes = coalesce(?1, max_nodes), capacity = coalesce(?2, capacity), spare_per_region = coalesce(?3, spare_per_region) WHERE id = 1`,
    ).bind(v.max_nodes ?? null, v.capacity ?? null, v.spare_per_region ?? null),
    c.env.DB.prepare("UPDATE nodes SET capacity = ?1 WHERE ?1 IS NOT NULL AND state != 'terminated'").bind(v.capacity ?? null),
  ]);
  const s = await c.env.DB.prepare("SELECT max_nodes, capacity, spare_per_region FROM settings WHERE id = 1").first();
  return json(200, s);
}

/** "Start show": places the show now (its node starts if needed). */
export async function startShow(id: string, c: Ctx): Promise<Response> {
  if (!SHOW_ID.test(id)) return fail(404, "not_found");
  const t = await c.env.DB.prepare(
    "SELECT s.guest_slots, (SELECT count(*) FROM members m WHERE m.show_id = s.id AND m.kind = 'person') AS crew FROM shows s WHERE s.id = ?1",
  )
    .bind(id)
    .first<{ guest_slots: number; crew: number }>();
  if (!t) return fail(404, "not_found");
  const p = await placeChecked(c.deps.placer, id, t.crew + t.guest_slots);
  switch (p.state) {
    case "ready":
      return json(200, { status: "ready", node: p.node });
    case "starting":
      return json(202, { status: "starting", retry_after_s: p.retry_after_s }, { "retry-after": String(p.retry_after_s) });
    case "at_capacity":
      return json(503, { status: "at_capacity" });
  }
  throw new PlacerConfigError("unreachable");
}
