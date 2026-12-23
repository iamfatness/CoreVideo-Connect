// Where a show's mixer runs. Join code sees only `Placer`; phase 0 uses StaticPlacer (one node from
// STATIC_NODE_URL, local dev and e2e), Task 12 adds the capacity placer behind the same interface.

export type Placement = { state: "ready"; node: string } | { state: "starting"; retry_after_s: number } | { state: "at_capacity" };

export interface Placer {
  /** Places `show` needing `reservation` slots (crew members + guest slots). */
  place(show: string, reservation: number): Promise<Placement>;
}

/** Thrown when no placement is possible because of configuration (answered 500, logged). */
export class PlacerConfigError extends Error {}

const LOOPBACK = new Set(["localhost", "127.0.0.1", "[::1]"]);

/** A node URL clients may be sent to: https/wss anywhere, http/ws only on loopback (local dev). */
export function isNodeUrl(v: string): boolean {
  let u: URL;
  try {
    u = new URL(v);
  } catch {
    return false;
  }
  if (u.username || u.password || u.search || u.hash) return false;
  if (u.protocol === "https:" || u.protocol === "wss:") return true;
  return (u.protocol === "http:" || u.protocol === "ws:") && LOOPBACK.has(u.hostname);
}

/** Always `ready` on one configured node. */
export class StaticPlacer implements Placer {
  constructor(private readonly nodeUrl: string | undefined) {}

  async place(): Promise<Placement> {
    const node = this.nodeUrl ?? "";
    if (!isNodeUrl(node)) throw new PlacerConfigError("STATIC_NODE_URL is empty or not an https/wss URL");
    return { state: "ready", node };
  }
}
