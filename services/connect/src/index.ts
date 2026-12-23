// CoreVideo Connect Worker (plan Tasks 8 and 12): show config in D1, guest links, the short-lived
// ES256 join tokens mixer nodes verify, and the capacity manager (src/alloc/). Routes:
//   GET    /.well-known/jwks.json                     public
//   POST   /api/guest {code, name} | {code, rejoin}  guest code (in the body: request URLs are logged); rate limited per IP;
//                                                     a 200 to {code, name} also returns a 12 h rejoin credential
//   POST   /api/join                                  platform person access token; rate limited per IP
//   POST   /internal/nodes/bootstrap {code}           single-use bootstrap code -> {node_id, secret}; rate limited per IP
//   POST   /internal/nodes/:id/report                 that node's secret
//   GET    /internal/shows/:id/config | /version      a node secret, only for shows placed on that node
//                                                     (NODE_SECRET only while STATIC_NODE_URL is set)
//   GET    /api/admin/nodes                           ADMIN_KEY: fleet, slots, health, hours, cost
//   POST   /api/admin/nodes/:id/start|stop|keep_on|keep_off|forget   ADMIN_KEY (stop: 409 while it has
//                                                     sessions; forget: only a never-reported or stopped/gone node)
//   PUT    /api/admin/settings                        ADMIN_KEY {max_nodes, capacity, spare_per_region}
//   POST   /api/admin/shows/:id/start                 ADMIN_KEY: place the show now
//   PUT    /api/admin/shows/:id                       ADMIN_KEY (phase 0 bootstrap)
//   PUT    /api/admin/shows/:id/channels              ADMIN_KEY
//   PUT    /api/admin/shows/:id/members/:mid          ADMIN_KEY
//   DELETE /api/admin/shows/:id/members/:mid          ADMIN_KEY
//   POST   /api/admin/shows/:id/links                 ADMIN_KEY
//   DELETE /api/admin/links/:id                       ADMIN_KEY
// The signing key is loaded before any route runs: an unusable key, or the committed test key
// without ALLOW_TEST_KEY = "1", answers 500 on every route (logged), so a misconfigured Worker is
// loud and never signs.

import { createLink, deleteLink, putChannels, putMember, putShow, removeMember } from "./admin";
import { allocatorFor, type AllocatorApi } from "./alloc/allocator";
import { runCron } from "./alloc/cron";
import { bootstrapNode, NodeKeyError, nodeReport, requireShowReader } from "./alloc/nodes";
import { CapacityPlacer } from "./alloc/placer";
import { listNodes, nodeAction, putSettings, startShow } from "./alloc/servers";
import { guestJoin } from "./guest";
import { fail, HttpError, json, requireSecret } from "./http";
import { showConfig, showConfigVersion } from "./internal";
import { connectJwksResponse, PlatformJwksCache } from "./jwks";
import { signedInJoin } from "./join";
import { PlacerConfigError, StaticPlacer, type Placer } from "./placer";
import type { Jwks } from "./platform-verify";
import { loadSigningKey, SigningKeyError, type SigningKey } from "./sign";

export type Deps = {
  placer: Placer;
  /** The platform's current public keys. */
  platformJwks: () => Promise<Jwks>;
  /** Wall clock, Unix seconds. */
  now: () => number;
  /** The region's allocator (the Allocator Durable Object `alloc:<region>`). */
  allocator: (region: string) => AllocatorApi;
  /** True when a request under this rate-limit key may proceed. */
  limit: (key: string) => Promise<boolean>;
};

/** Thrown when the rate-limit binding is missing (answered 500, logged). */
class LimiterConfigError extends Error {}

/** The JOIN_LIMIT binding as a `limit` function. A limiter that errors lets the request through (logged). */
export function limiterFrom(env: Env): (key: string) => Promise<boolean> {
  return async (key) => {
    const rl = env.JOIN_LIMIT;
    if (!rl || typeof rl.limit !== "function") throw new LimiterConfigError("JOIN_LIMIT rate limit binding missing");
    try {
      return (await rl.limit({ key })).success;
    } catch (e) {
      console.error(JSON.stringify({ msg: "rate limiter failed; request allowed", error: String(e) }));
      return true;
    }
  };
}

/** What a handler gets: env, deps and the loaded signing key. */
export type Ctx = { env: Env; deps: Deps; key: SigningKey };

// Per-isolate caches of configuration-derived values (not request state): the imported signing key
// for the current secret text (only settled results are kept, never a pending promise, which a later
// request must not await), and one platform JWKS cache per URL.
let keyCache: { text: string; allow: string | undefined; key: SigningKey } | null = null;
const platformCaches = new Map<string, PlatformJwksCache>();

async function signingKey(env: Env): Promise<SigningKey> {
  const text = env.CONNECT_SIGNING_JWK;
  const allow = env.ALLOW_TEST_KEY;
  if (keyCache && keyCache.text === text && keyCache.allow === allow) return keyCache.key;
  const key = await loadSigningKey(text, allow);
  keyCache = { text, allow, key };
  return key;
}

export function defaultDeps(env: Env): Deps {
  let cache = platformCaches.get(env.PLATFORM_JWKS_URL);
  if (!cache) {
    cache = new PlatformJwksCache(env.PLATFORM_JWKS_URL);
    platformCaches.set(env.PLATFORM_JWKS_URL, cache);
  }
  const c = cache;
  const now = () => Math.floor(Date.now() / 1000);
  const allocator = allocatorFor(env);
  // A static node (local dev, e2e) when STATIC_NODE_URL is set; otherwise the capacity manager.
  const placer = env.STATIC_NODE_URL ? new StaticPlacer(env.STATIC_NODE_URL) : new CapacityPlacer(env.DB, allocator, now);
  return { placer, platformJwks: () => c.get(), now, allocator, limit: limiterFrom(env) };
}

/** 429 when this client address is over its limit for `what` (keyed per endpoint and IP). */
async function rateLimited(req: Request, c: Ctx, what: string): Promise<Response | null> {
  const ip = req.headers.get("cf-connecting-ip") ?? "unknown";
  if (await c.deps.limit(`${what}:${ip}`)) return null;
  return json(429, { error: "rate_limited" }, { "retry-after": "60" });
}

const methodNotAllowed = (allow: string) => {
  const r = fail(405, "method_not_allowed");
  r.headers.set("allow", allow);
  return r;
};

async function route(req: Request, c: Ctx): Promise<Response> {
  const path = new URL(req.url).pathname;
  const m = req.method;
  let g: RegExpExecArray | null;

  if (path === "/.well-known/jwks.json") {
    return m === "GET" || m === "HEAD" ? connectJwksResponse(c.key) : methodNotAllowed("GET, HEAD");
  }
  if (path === "/api/guest") {
    if (m !== "POST") return methodNotAllowed("POST");
    return (await rateLimited(req, c, "guest")) ?? guestJoin(req, c);
  }
  if (path === "/api/join") {
    if (m !== "POST") return methodNotAllowed("POST");
    return (await rateLimited(req, c, "join")) ?? signedInJoin(req, c);
  }
  if (path === "/internal/nodes/bootstrap") {
    if (m !== "POST") return methodNotAllowed("POST");
    return (await rateLimited(req, c, "bootstrap")) ?? bootstrapNode(req, c);
  }
  if ((g = /^\/internal\/nodes\/([^/]+)\/report$/.exec(path))) {
    return m === "POST" ? nodeReport(req, g[1]!, c) : methodNotAllowed("POST");
  }
  if ((g = /^\/internal\/shows\/([^/]+)\/(config|version)$/.exec(path))) {
    await requireShowReader(req, c, g[1]!);
    if (m !== "GET") return methodNotAllowed("GET");
    return g[2] === "config" ? showConfig(g[1]!, c) : showConfigVersion(g[1]!, c);
  }
  if (path.startsWith("/api/admin/")) {
    // Authenticate before looking at anything else in the request.
    await requireSecret(req, c.env.ADMIN_KEY, "ADMIN_KEY");
    if ((g = /^\/api\/admin\/shows\/([^/]+)$/.exec(path))) {
      return m === "PUT" ? putShow(req, g[1]!, c) : methodNotAllowed("PUT");
    }
    if ((g = /^\/api\/admin\/shows\/([^/]+)\/channels$/.exec(path))) {
      return m === "PUT" ? putChannels(req, g[1]!, c) : methodNotAllowed("PUT");
    }
    if ((g = /^\/api\/admin\/shows\/([^/]+)\/members\/([^/]+)$/.exec(path))) {
      if (m === "PUT") return putMember(req, g[1]!, g[2]!, c);
      if (m === "DELETE") return removeMember(g[1]!, g[2]!, c);
      return methodNotAllowed("PUT, DELETE");
    }
    if ((g = /^\/api\/admin\/shows\/([^/]+)\/links$/.exec(path))) {
      return m === "POST" ? createLink(req, g[1]!, c) : methodNotAllowed("POST");
    }
    if ((g = /^\/api\/admin\/links\/([^/]+)$/.exec(path))) {
      return m === "DELETE" ? deleteLink(g[1]!, c) : methodNotAllowed("DELETE");
    }
    if (path === "/api/admin/nodes") {
      return m === "GET" ? listNodes(c) : methodNotAllowed("GET");
    }
    if ((g = /^\/api\/admin\/nodes\/([^/]+)\/(start|stop|keep_on|keep_off|forget)$/.exec(path))) {
      return m === "POST" ? nodeAction(g[1]!, g[2]!, c) : methodNotAllowed("POST");
    }
    if (path === "/api/admin/settings") {
      return m === "PUT" ? putSettings(req, c) : methodNotAllowed("PUT");
    }
    if ((g = /^\/api\/admin\/shows\/([^/]+)\/start$/.exec(path))) {
      return m === "POST" ? startShow(g[1]!, c) : methodNotAllowed("POST");
    }
  }
  return fail(404, "not_found");
}

/** The Worker's request handler, with injectable deps (tests pass fakes). */
export async function handle(req: Request, env: Env, deps: Deps): Promise<Response> {
  let key: SigningKey;
  try {
    key = await signingKey(env);
  } catch (e) {
    console.error(JSON.stringify({ msg: "signing key refused; every route answers 500", error: e instanceof SigningKeyError ? e.message : String(e) }));
    return fail(500, "misconfigured");
  }
  try {
    return await route(req, { env, deps, key });
  } catch (e) {
    if (e instanceof HttpError) return fail(e.status, e.code);
    if (e instanceof PlacerConfigError || e instanceof NodeKeyError || e instanceof LimiterConfigError) {
      console.error(JSON.stringify({ msg: "misconfigured", error: e.message }));
      return fail(500, "misconfigured");
    }
    console.error(JSON.stringify({ msg: "unhandled error", error: e instanceof Error ? (e.stack ?? e.message) : String(e) }));
    return fail(500, "internal");
  }
}

export { Allocator } from "./alloc/allocator";

export default {
  fetch(req, env) {
    return handle(req, env, defaultDeps(env));
  },
  // Every minute: each active region's allocator ticks (scheduled starts, show ends, idle
  // drain-then-stop, spares, health, DNS). Not in static mode, where no allocator runs.
  scheduled(_controller, env, ctx) {
    if (env.STATIC_NODE_URL) return;
    // The time the tick runs, not the time it was scheduled for (a late tick must not act on the past).
    ctx.waitUntil(runCron(env.DB, allocatorFor(env), Math.floor(Date.now() / 1000)));
  },
} satisfies ExportedHandler<Env>;
