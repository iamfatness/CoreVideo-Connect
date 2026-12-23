// Node-facing reads: GET /internal/shows/:id/config -> ShowConfig, /version -> {version}.
// `Authorization: Bearer <NODE_SECRET>` (constant-time, checked in index.ts). Phase 0 has one static
// node that may read every show; Task 12 replaces NODE_SECRET with per-node secrets scoped to the
// shows placed on that node.

import { loadShow, showVersion } from "./db";
import { fail, json } from "./http";
import { SHOW_ID } from "./sign";
import type { Ctx } from "./index";

export async function showConfig(id: string, c: Ctx): Promise<Response> {
  if (!SHOW_ID.test(id)) return fail(404, "not_found");
  const snap = await loadShow(c.env.DB, id);
  return snap ? json(200, snap.cfg) : fail(404, "not_found");
}

export async function showConfigVersion(id: string, c: Ctx): Promise<Response> {
  if (!SHOW_ID.test(id)) return fail(404, "not_found");
  const version = await showVersion(c.env.DB, id);
  return version === null ? fail(404, "not_found") : json(200, { version });
}
