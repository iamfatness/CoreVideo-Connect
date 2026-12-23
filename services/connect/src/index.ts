// CoreVideo Connect Worker (plan Task 8): show config in D1, guest links, and the short-lived ES256
// join tokens mixer nodes verify. Routes:
//   GET    /.well-known/jwks.json                     public
//   POST   /api/guest {code, name}                    guest code (in the body: request URLs are logged)
//   POST   /api/join                                  platform person access token
//   GET    /internal/shows/:id/config | /version      NODE_SECRET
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
import { guestJoin } from "./guest";
import { fail, HttpError, requireSecret } from "./http";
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
};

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
  return { placer: new StaticPlacer(env.STATIC_NODE_URL), platformJwks: () => c.get(), now: () => Math.floor(Date.now() / 1000) };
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
    return m === "POST" ? guestJoin(req, c) : methodNotAllowed("POST");
  }
  if (path === "/api/join") {
    return m === "POST" ? signedInJoin(req, c) : methodNotAllowed("POST");
  }
  if ((g = /^\/internal\/shows\/([^/]+)\/(config|version)$/.exec(path))) {
    await requireSecret(req, c.env.NODE_SECRET, "NODE_SECRET");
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
    if (e instanceof PlacerConfigError) {
      console.error(JSON.stringify({ msg: "placement misconfigured", error: e.message }));
      return fail(500, "misconfigured");
    }
    console.error(JSON.stringify({ msg: "unhandled error", error: e instanceof Error ? (e.stack ?? e.message) : String(e) }));
    return fail(500, "internal");
  }
}

export default {
  fetch(req, env) {
    return handle(req, env, defaultDeps(env));
  },
} satisfies ExportedHandler<Env>;
