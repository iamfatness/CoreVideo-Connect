// Servers admin: what the platform-admin Servers page in Manage shows and does, through ConnectAdmin
// (src/rpc.ts; the caller is checked there). Typed values, never HTTP responses: there is no admin
// HTTP route.
//   listNodes          fleet, settings, alerts
//   nodeAction         start | stop | keep_on | keep_off | forget
//   putFleetSettings   {max_nodes?, capacity?, spare_per_region?}

import type { FleetSettings, NodeAction, NodeView, RpcResult, ServersView } from "../adminApi";
import { placeLimit, sessionsOf, type AdminResult } from "./allocator";
import type { Deps } from "../index";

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

type Ctx = { env: Env; deps: Deps };

export async function listNodes(c: Ctx): Promise<ServersView> {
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
  const out: NodeView[] = (nodes!.results as Row[]).map((n) => {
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
  return {
    settings: settings!.results[0] as FleetSettings,
    nodes_counted: out.filter((n) => n.state !== "terminated").length,
    nodes: out,
    alerts: alerts!.results as ServersView["alerts"],
  };
}

function adminResult(r: AdminResult): RpcResult<{ state?: string; keep_on?: boolean }> {
  if (r.ok) return { ok: true, value: r.keep_on === undefined ? { state: r.state } : { keep_on: r.keep_on } };
  // 502 (the cloud refused) is "unavailable" to Manage.
  return { ok: false, status: r.status === 502 ? 503 : r.status, error: r.error };
}

/** `id` and `action` are already validated (src/validate.ts). */
export async function nodeAction(id: string, action: NodeAction, c: Ctx): Promise<RpcResult<{ state?: string; keep_on?: boolean }>> {
  const row = await c.env.DB.prepare("SELECT region FROM nodes WHERE id = ?1 AND state != 'terminated'").bind(id).first<{ region: string }>();
  if (!row) return { ok: false, status: 404, error: "not_found" };
  const a = c.deps.allocator(row.region);
  const now = c.deps.now();
  switch (action) {
    case "start":
      return adminResult(await a.adminStart(id, now));
    case "stop":
      return adminResult(await a.adminStop(id, now));
    case "keep_on":
      return adminResult(await a.setKeepOn(id, true, now));
    case "keep_off":
      return adminResult(await a.setKeepOn(id, false, now));
    case "forget":
      return adminResult(await a.adminForget(id, now));
  }
}

/** `v` is already validated (src/validate.ts parseFleetSettings). */
export async function putFleetSettings(v: { max_nodes?: number; capacity?: number; spare_per_region?: number }, c: Ctx): Promise<FleetSettings> {
  // The measured capacity applies to every node (one instance type in phase 0).
  await c.env.DB.batch([
    c.env.DB.prepare(
      `UPDATE settings SET max_nodes = coalesce(?1, max_nodes), capacity = coalesce(?2, capacity), spare_per_region = coalesce(?3, spare_per_region) WHERE id = 1`,
    ).bind(v.max_nodes ?? null, v.capacity ?? null, v.spare_per_region ?? null),
    c.env.DB.prepare("UPDATE nodes SET capacity = ?1 WHERE ?1 IS NOT NULL AND state != 'terminated'").bind(v.capacity ?? null),
  ]);
  return (await c.env.DB.prepare("SELECT max_nodes, capacity, spare_per_region FROM settings WHERE id = 1").first<FleetSettings>())!;
}
