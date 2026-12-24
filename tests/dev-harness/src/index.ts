// Dev-only harness Worker (corevideo-connect-dev-harness): loopback HTTP to Connect's ConnectAdmin
// entrypoint, standing in for Manage so local dev and the Playwright seed drive Connect exactly the
// way production does (same entrypoint, same caller checks). NEVER deployed: its wrangler.jsonc has
// no routes, no workers.dev and no preview URLs (test/harness.test.ts harness_config_never_deployable),
// and this handler answers 404 to any host that is not loopback before reading anything.
//
//   POST /rpc/<method>  {caller, args}  ->  CONNECT.<method>(caller, ...args) as JSON (RpcResult)
//   GET  /tally/<show>/watch-all          the fake CVP tally's internal stream (src/fakeTally.ts)
//   POST /tally/<show>/publish            one internal tally message for that show
//   /platform/*                           the fake Manage SSO (src/fakePlatform.ts): authorize, rpc,
//                                         jwks.json, seed, as
//
// <method> must be one of ConnectAdmin's methods (HARNESS_METHODS). Connect's TALLY binding stays
// unresolved under `wrangler dev`; with TALLY_DEV_URL=http://127.0.0.1:<harness port>/tally (and
// ALLOW_TEST_KEY = "1") its relay opens this fake instead. Likewise PLATFORM_DEV_URL=http://127.0.0.1:<port>
// (only with ALLOW_TEST_KEY = "1") sends Connect's sign-in, token refresh and platform JWKS here.

import type { ConnectAdminApi } from "../../../services/connect/src/adminApi";
import { FakePlatformState, handleFakePlatform } from "./fakePlatform";
import { FakeTallyShow, handleFakeTally } from "./fakeTally";

export type HarnessEnv = {
  CONNECT: ConnectAdminApi;
  FAKE_TALLY?: DurableObjectNamespace<FakeTallyShow>;
  FAKE_PLATFORM?: DurableObjectNamespace<FakePlatformState>;
};

/** Exactly ConnectAdmin's methods (services/connect/test/harness.test.ts checks the two agree). */
export const HARNESS_METHODS: ReadonlySet<string> = new Set([
  "getShow",
  "enableShow",
  "putSettings",
  "putChannels",
  "putRole",
  "putMember",
  "addGuest",
  "removeGuest",
  "putFeeds",
  "putIfbs",
  "createLink",
  "revokeLink",
  "startShow",
  "syncCrew",
  "listNodes",
  "nodeAction",
  "putFleetSettings",
]);

const LOOPBACK = new Set(["127.0.0.1", "localhost", "[::1]"]);

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" } });

export async function handleHarness(req: Request, env: HarnessEnv): Promise<Response> {
  const url = new URL(req.url);
  if (!LOOPBACK.has(url.hostname)) return json(404, { error: "not_found" });
  const t = /^\/tally\/([^/]+)\/([^/]+)$/.exec(url.pathname);
  if (t) return env.FAKE_TALLY ? handleFakeTally(req, env.FAKE_TALLY, t[1]!, t[2]!) : json(404, { error: "not_found" });
  if (url.pathname.startsWith("/platform/")) return env.FAKE_PLATFORM ? handleFakePlatform(req, env.FAKE_PLATFORM) : json(404, { error: "not_found" });
  const m = /^\/rpc\/([A-Za-z]+)$/.exec(url.pathname);
  if (!m || !HARNESS_METHODS.has(m[1]!)) return json(404, { error: "not_found" });
  if (req.method !== "POST") return json(405, { error: "method_not_allowed" });
  let body: unknown;
  try {
    body = await req.json();
  } catch {
    return json(400, { error: "bad_json" });
  }
  if (!body || typeof body !== "object" || !Array.isArray((body as { args?: unknown }).args)) return json(400, { error: "body" });
  const { caller, args } = body as { caller: unknown; args: unknown[] };
  // Called on the binding itself: an RPC stub's method is not a plain function (`.call` would be sent
  // as a method name).
  const connect = env.CONNECT as unknown as Record<string, (...a: unknown[]) => Promise<unknown>>;
  return json(200, await connect[m[1]!]!(caller, ...args));
}

export { FakePlatformState, FakeTallyShow };

export default {
  fetch: (req: Request, env: HarnessEnv) => handleHarness(req, env),
};
