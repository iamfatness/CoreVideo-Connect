// The capacity placer: join code's `Placer`, routed to the show's region allocator (one Durable
// Object per region, so placements never race). The reservation is the crew-list size plus the
// show's guest slots; the allocator also counts the sessions nodes actually report.

import { PlacerConfigError, type Placement, type Placer } from "../placer";
import type { AllocatorApi } from "./allocator";

export class CapacityPlacer implements Placer {
  constructor(
    private readonly db: D1Database,
    private readonly allocator: (region: string) => Pick<AllocatorApi, "place">,
    private readonly now: () => number,
  ) {}

  async place(show: string, reservation: number): Promise<Placement> {
    const row = await this.db.prepare("SELECT region FROM shows WHERE id = ?1").bind(show).first<{ region: string }>();
    if (!row) throw new PlacerConfigError("show not found");
    const r = await this.allocator(row.region).place(show, reservation, this.now());
    if (r.state === "misconfigured") throw new PlacerConfigError(r.reason);
    return r;
  }
}
