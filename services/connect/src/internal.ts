// Node-facing reads: GET /internal/shows/:id/config -> the resolved v2 ShowConfig (roles and
// per-member overrides applied, src/roles.ts; members who left the crew mid-show stay until the
// placement ends), /version -> {version}.
// Authorized in index.ts (alloc/nodes.ts requireShowReader): a per-node secret reads only shows live
// on that node (403 otherwise); the static NODE_SECRET reads every show, and only while
// STATIC_NODE_URL is set (local dev and e2e).

import { loadShow, resolveConfig, showVersion } from "./db";
import { fail, json } from "./http";
import { SHOW_ID } from "./sign";
import type { Ctx } from "./index";

export async function showConfig(id: string, c: Ctx): Promise<Response> {
  if (!SHOW_ID.test(id)) return fail(404, "not_found");
  const snap = await loadShow(c.env.DB, id);
  return snap ? json(200, resolveConfig(snap.model)) : fail(404, "not_found");
}

export async function showConfigVersion(id: string, c: Ctx): Promise<Response> {
  if (!SHOW_ID.test(id)) return fail(404, "not_found");
  const version = await showVersion(c.env.DB, id);
  return version === null ? fail(404, "not_found") : json(200, { version });
}
