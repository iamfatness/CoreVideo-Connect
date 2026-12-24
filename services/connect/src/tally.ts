// GET /internal/shows/:id/tally: a mixer node's WebSocket to the CVP tally service's show-wide
// stream (cvp-platform-core services/tally, entrypoint TallyInternal, contract #1544):
// {"v":1,"status":…,"program":[…],"preview":[…],"known":[…],"ageMs":n} on connect, on every publish
// (change or heartbeat) and on the stale alarm. The stream is passed through untouched: the node
// checks every message against the contract and applies the tally rule itself
// (crates/connect-server/src/tally.rs).
//
// Authorized in index.ts like the config routes (alloc/nodes.ts requireShowReader: a per-node secret
// only for a show live on that node; the static NODE_SECRET only while STATIC_NODE_URL is set).
// Then: WebSocket upgrade only (426), unknown show 404, archived show 409. The stream is opened
// under the show's platform slug as stored now (the tally show name is the slug, case-sensitive, no
// trailing slash), so a re-slugged show's next relay follows the new slug. The node learns the slug
// from the show config (`slug`) and reconnects only when it changes.
//
// Sockets are authorized at the upgrade only: the 101 is passed through and the Worker plays no
// further part in the stream. A node whose placement ends, or a show archived mid-run, keeps its open
// stream until the node closes it: the same show it was authorized for a moment ago, never another
// one. The node closes it when its last PIN-bound member or the show itself goes, and any reconnect
// is authorized afresh (403 or 409, after which the node backs off slowly).
//
// Upstream: the TALLY service binding. TALLY_DEV_URL (the dev harness's fake tally, local dev and
// Playwright, where the binding stays unresolved) is used instead only with ALLOW_TEST_KEY = "1";
// set without it, the route answers 500 misconfigured (logged). The tally service allows 16 internal
// sockets per show: its 429 is passed on with its retry-after, which the node waits out.

import { fail, json } from "./http";
import { SHOW_ID } from "./sign";
import type { Ctx } from "./index";

/** TALLY_DEV_URL without the test key, a bad TALLY_DEV_URL, or no TALLY binding (500, logged). */
export class TallyConfigError extends Error {}

/** The upstream request for `slug`'s watch-all stream. */
function upstream(c: Ctx, slug: string): { url: string; fetch: (r: Request) => Promise<Response> } {
  const path = `/${encodeURIComponent(slug)}/watch-all`;
  const dev = c.env.TALLY_DEV_URL;
  if (dev) {
    if (c.env.ALLOW_TEST_KEY !== "1") throw new TallyConfigError('TALLY_DEV_URL is set but ALLOW_TEST_KEY is not "1"');
    let base: URL;
    try {
      base = new URL(dev);
    } catch {
      throw new TallyConfigError("TALLY_DEV_URL is not a URL");
    }
    if (base.protocol !== "http:" && base.protocol !== "https:") throw new TallyConfigError("TALLY_DEV_URL must be http(s)");
    return { url: base.href.replace(/\/+$/, "") + path, fetch: c.deps.tallyDevFetch };
  }
  const binding = c.env.TALLY;
  if (!binding || typeof binding.fetch !== "function") throw new TallyConfigError("TALLY service binding missing");
  return { url: `https://tally.internal${path}`, fetch: (r) => binding.fetch(r) };
}

export async function tallyRelay(req: Request, id: string, c: Ctx): Promise<Response> {
  if ((req.headers.get("upgrade") ?? "").toLowerCase() !== "websocket") return fail(426, "upgrade_required");
  if (!SHOW_ID.test(id)) return fail(404, "not_found");
  const show = await c.env.DB.prepare("SELECT slug, archived FROM shows WHERE id = ?1").bind(id).first<{ slug: string; archived: number }>();
  if (!show) return fail(404, "not_found");
  if (show.archived === 1) return fail(409, "archived");
  const up = upstream(c, show.slug);
  let res: Response;
  try {
    res = await up.fetch(new Request(up.url, { headers: { upgrade: "websocket" } }));
  } catch (e) {
    console.error(JSON.stringify({ msg: "tally upstream unreachable", show: id, error: e instanceof Error ? e.message : String(e) }));
    return fail(503, "tally_unavailable");
  }
  if (res.status === 101 && res.webSocket) return res;
  if (res.status === 429) {
    const after = res.headers.get("retry-after");
    return json(429, { error: "tally_busy" }, { "retry-after": after && /^\d{1,4}$/.test(after) ? after : "30" });
  }
  console.error(JSON.stringify({ msg: "tally upstream refused", show: id, status: res.status }));
  return fail(502, "tally_upstream");
}
