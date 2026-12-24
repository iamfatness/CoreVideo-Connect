// Every minute (wrangler.jsonc `triggers.crons`): tick the allocator of every region that has a
// node, a live show, or a scheduled show starting within 30 minutes. A tick handles scheduled
// starts, show ends, idle drain-then-stop, spare upkeep, unhealthy marking and DNS.

import { CAPACITY } from "./allocator";

export async function runCron(db: D1Database, allocator: (region: string) => { tick(now: number): Promise<unknown> }, now: number): Promise<void> {
  const rows = await db
    .prepare(
      `SELECT region FROM nodes WHERE state != 'terminated'
       UNION SELECT region FROM shows WHERE archived = 0 AND starts_at IS NOT NULL AND starts_at > ?1 AND starts_at <= ?2
       UNION SELECT s.region FROM placements p JOIN shows s ON s.id = p.show_id WHERE p.ended_at IS NULL`,
    )
    .bind(now - CAPACITY.lateStartS, now + CAPACITY.dueHoldS)
    .all<{ region: string }>();
  const regions = rows.results.map((r) => r.region);
  const results = await Promise.allSettled(regions.map((r) => allocator(r).tick(now)));
  results.forEach((r, i) => {
    if (r.status === "rejected") {
      console.error(JSON.stringify({ msg: "allocator tick failed", region: regions[i], error: r.reason instanceof Error ? r.reason.message : String(r.reason) }));
    }
  });
}
