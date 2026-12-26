// CoreVideo Connect Worker (plan Tasks 8 and 12): show config in D1, guest links, the short-lived
// ES256 join tokens mixer nodes verify, and the capacity manager (src/alloc/). Routes:
//   GET    /.well-known/jwks.json                     public
//   POST   /api/guest {code, name} | {code, rejoin}  guest code (in the body: request URLs are logged); rate limited per IP;
//                                                     a 200 to {code, name} also returns a 12 h rejoin credential
//   POST   /api/join                                  platform person access token, a ConnectApp app session, or
//                                                     the web session cookie (Origin = PUBLIC_ORIGIN); rate limited per IP
//   GET    /api/me                                    the session's shows (cookie or ConnectApp; src/web/me.ts); rate limited per IP
//   POST   /internal/nodes/bootstrap {code}           single-use bootstrap code -> {node_id, secret}; rate limited per IP
//   POST   /internal/nodes/:id/report                 that node's secret
//   GET    /internal/shows/:id/config | /version      a node secret, only for shows placed on that node
//                                                     (NODE_SECRET only while STATIC_NODE_URL is set)
//   GET    /auth/signin?provider=google|microsoft     302 to Manage /sso/authorize (PKCE); rate limited per IP
//   GET    /auth/callback?code&state                 303 / with __Host-cc_session, or /signin/failed; rate limited per IP
//   POST   /auth/signout                             204, session ended, grant revoked (Origin = PUBLIC_ORIGIN); rate limited per IP
//                                                     (src/web/auth.ts; every /auth/* answer is no-store, no-referrer)
//   POST   /api/app/token {code, verifier}           native app: app code + PKCE verifier -> app session (src/web/app.ts); AUTH_LIMIT
//   POST   /api/app/signout                          `Authorization: ConnectApp <session>`; 204; AUTH_LIMIT
//   GET    /app/signed-in                            static page (the app's sign-in callback; no-store, never echoes the query)
//   GET    /.well-known/apple-app-site-association   universal links + webcredentials from APPLE_APP_ID (404 when empty)
//   GET    /internal/shows/:id/tally                  same secret; WebSocket relay of the CVP tally
//                                                     service's stream for the show's slug (src/tally.ts)
// There is no admin route: Manage administers Connect through the ConnectAdmin entrypoint
// (src/rpc.ts) over a service binding, and the phase 0 ADMIN_KEY and /api/admin/* are gone. Any
// other path answers 404 (JSON) here; the web client's assets are served before this Worker runs.
// The signing key is loaded before any route runs: an unusable key, or the committed test key
// without ALLOW_TEST_KEY = "1", answers 500 on every route (logged), so a misconfigured Worker is
// loud and never signs.

import { allocatorFor, type AllocatorApi } from "./alloc/allocator";
import { runCron } from "./alloc/cron";
import { bootstrapNode, NodeKeyError, nodeReport, requireShowReader } from "./alloc/nodes";
import { CapacityPlacer } from "./alloc/placer";
import { guestJoin } from "./guest";
import { fail, HttpError, json } from "./http";
import { showConfig, showConfigVersion } from "./internal";
import { connectJwksResponse, PlatformJwksCache } from "./jwks";
import { signedInJoin } from "./join";
import { purgeParked } from "./db";
import { purgeGoneMembers } from "./showAdmin";
import { PlacerConfigError, StaticPlacer, type Placer } from "./placer";
import { TallyConfigError, tallyRelay } from "./tally";
import type { Jwks } from "./platform-verify";
import { loadSigningKey, SigningKeyError, type SigningKey } from "./sign";
import { aasaResponse } from "./web/aasa";
import { appSignedInPage, appSignOut, appToken } from "./web/app";
import { AUTH_HEADERS, callback, signIn, signOut } from "./web/auth";
import { me } from "./web/me";
import { PlatformConfigError, platformDevOrigin, platformFromEnv, platformJwksSource, type PlatformSso } from "./web/platform";
import { sweepWebAuth } from "./web/session";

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
  /** Fetch for TALLY_DEV_URL (the dev harness's fake tally; local dev and tests only). */
  tallyDevFetch: (req: Request) => Promise<Response>;
  /** Manage's SSO (the PLATFORM_SSO binding; each call times out after 5 s). */
  platform: PlatformSso;
  /** Work that may finish after the response (the request's ExecutionContext.waitUntil). */
  waitUntil: (p: Promise<unknown>) => void;
};

/** Thrown when the rate-limit binding is missing (answered 500, logged). */
class LimiterConfigError extends Error {}

/**
 * The rate-limit bindings as a `limit` function: keys `auth:<ip>` (sign-in, /auth/*) and `me:<ip>` (/api/me) on AUTH_LIMIT
 * (300 a minute, owner 2026-12-24), every other key on JOIN_LIMIT. A limiter that errors lets the
 * request through (logged); a missing binding is a misconfiguration (500).
 */
export function limiterFrom(env: Env): (key: string) => Promise<boolean> {
  return async (key) => {
    const name = key.startsWith("auth:") || key.startsWith("me:") ? "AUTH_LIMIT" : "JOIN_LIMIT";
    const rl = name === "AUTH_LIMIT" ? env.AUTH_LIMIT : env.JOIN_LIMIT;
    if (!rl || typeof rl.limit !== "function") throw new LimiterConfigError(`${name} rate limit binding missing`);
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

export function defaultDeps(env: Env, ctx?: ExecutionContext): Deps {
  // Manage's JWKS; in dev mode (PLATFORM_DEV_URL with ALLOW_TEST_KEY = "1") the harness's fake.
  const jwks = platformJwksSource(env);
  let cache = platformCaches.get(jwks.url);
  if (!cache) {
    cache = new PlatformJwksCache(jwks.url, { loopbackHttp: jwks.loopbackHttp });
    platformCaches.set(jwks.url, cache);
  }
  const c = cache;
  const now = () => Math.floor(Date.now() / 1000);
  const allocator = allocatorFor(env);
  // A static node (local dev, e2e) when STATIC_NODE_URL is set; otherwise the capacity manager.
  const placer = env.STATIC_NODE_URL ? new StaticPlacer(env.STATIC_NODE_URL) : new CapacityPlacer(env.DB, allocator, now);
  return {
    placer,
    platformJwks: () => c.get(env.DB),
    now,
    allocator,
    limit: limiterFrom(env), tallyDevFetch: (r) => fetch(r),
    platform: platformFromEnv(env),
    // Without a request context (ConnectAdmin RPC) the work is awaited by nobody but still runs.
    waitUntil: (p) => (ctx ? ctx.waitUntil(p) : void p.catch(() => {})),
  };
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
  if (path === "/.well-known/apple-app-site-association") {
    if (m !== "GET" && m !== "HEAD") return methodNotAllowed("GET, HEAD");
    return aasaResponse(c.env, m) ?? fail(404, "not_found");
  }
  if (path === "/app/signed-in") {
    return m === "GET" || m === "HEAD" ? appSignedInPage(m) : methodNotAllowed("GET, HEAD");
  }
  if (path === "/api/guest") {
    if (m !== "POST") return methodNotAllowed("POST");
    return (await rateLimited(req, c, "guest")) ?? guestJoin(req, c);
  }
  // Every route that uses the platform refuses a PLATFORM_DEV_URL it may not honour (500).
  if (path === "/api/join" || path === "/api/me" || path.startsWith("/auth/") || path.startsWith("/api/app/")) platformDevOrigin(c.env);
  if (path === "/api/app/token" || path === "/api/app/signout") {
    if (m !== "POST") return methodNotAllowed("POST");
    return (await rateLimited(req, c, "auth")) ?? (path === "/api/app/token" ? appToken(req, c) : appSignOut(req, c));
  }
  if (path === "/api/join") {
    if (m !== "POST") return methodNotAllowed("POST");
    return (await rateLimited(req, c, "join")) ?? signedInJoin(req, c);
  }
  if (path === "/auth/signin" || path === "/auth/callback") {
    if (m !== "GET") return methodNotAllowed("GET");
    return (await rateLimited(req, c, "auth")) ?? (path === "/auth/signin" ? signIn(req, c) : callback(req, c));
  }
  if (path === "/auth/signout") {
    if (m !== "POST") return methodNotAllowed("POST");
    return (await rateLimited(req, c, "auth")) ?? signOut(req, c);
  }
  if (path === "/api/me") {
    if (m !== "GET") return methodNotAllowed("GET");
    return (await rateLimited(req, c, "me")) ?? me(req, c);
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
  if ((g = /^\/internal\/shows\/([^/]+)\/tally$/.exec(path))) {
    await requireShowReader(req, c, g[1]!);
    if (m !== "GET") return methodNotAllowed("GET");
    return tallyRelay(req, g[1]!, c);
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
  const res = await routeOrFail(req, { env, deps, key });
  // Nothing under /auth/ or the app sign-in routes is cached or passes a referrer on (the callback
  // URL carries Manage's code, /app/signed-in the app code, /api/app/token answers a session).
  const p = new URL(req.url).pathname;
  if (p.startsWith("/auth/") || p.startsWith("/api/app/") || p.startsWith("/app/")) for (const [k, v] of Object.entries(AUTH_HEADERS)) res.headers.set(k, v);
  return res;
}

async function routeOrFail(req: Request, c: Ctx): Promise<Response> {
  try {
    return await route(req, c);
  } catch (e) {
    if (e instanceof HttpError) return fail(e.status, e.code);
    if (e instanceof PlacerConfigError || e instanceof NodeKeyError || e instanceof LimiterConfigError || e instanceof TallyConfigError || e instanceof PlatformConfigError) {
      console.error(JSON.stringify({ msg: "misconfigured", error: e.message }));
      return fail(500, "misconfigured");
    }
    console.error(JSON.stringify({ msg: "unhandled error", error: e instanceof Error ? (e.stack ?? e.message) : String(e) }));
    return fail(500, "internal");
  }
}

export { Allocator } from "./alloc/allocator";
export { ConnectAdmin } from "./rpc";

export default {
  fetch(req, env, ctx) {
    return handle(req, env, defaultDeps(env, ctx));
  },
  // Every minute: each active region's allocator ticks (scheduled starts, show ends, idle
  // drain-then-stop, spares, health, DNS). Not in static mode, where no allocator runs.
  // Also every minute (static mode too): expired pending sign-ins and expired or idle web sessions are
  // deleted, crew members who left while their show was live are purged
  // once its placement has ended, and parked invited settings are purged 90 days after parking.
  scheduled(_controller, env, ctx) {
    // The time the tick runs, not the time it was scheduled for (a late tick must not act on the past).
    const now = Math.floor(Date.now() / 1000);
    ctx.waitUntil(
      sweepWebAuth(env.DB, now).catch((e: unknown) => console.error(JSON.stringify({ msg: "web session sweep failed", error: e instanceof Error ? e.message : String(e) }))),
    );
    ctx.waitUntil(
      purgeGoneMembers(env.DB, now).catch((e: unknown) => console.error(JSON.stringify({ msg: "gone member purge failed", error: e instanceof Error ? e.message : String(e) }))),
    );
    ctx.waitUntil(
      purgeParked(env.DB, now).catch((e: unknown) => console.error(JSON.stringify({ msg: "parked settings purge failed", error: e instanceof Error ? e.message : String(e) }))),
    );
    if (env.STATIC_NODE_URL) return;
    ctx.waitUntil(runCron(env.DB, allocatorFor(env), now));
  },
} satisfies ExportedHandler<Env>;
