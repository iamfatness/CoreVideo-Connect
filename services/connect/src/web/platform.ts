// Manage's SSO, as Connect calls it (signed-in joins plan, Shared interfaces). Production: the
// PLATFORM_SSO service binding (corevideo-platform, entrypoint PlatformSso; same Cloudflare account,
// no HTTP token endpoint exists). Errors are values (`invalid_grant`, `invalid_request`); a throw,
// a missing binding or no answer within 5 s means the platform is unavailable, and callers treat it so.
//
// Local dev and Playwright only: PLATFORM_DEV_URL (a loopback origin, the dev harness) replaces
// Manage with the harness's fake (tests/dev-harness/src/fakePlatform.ts): the browser is sent to
// `${PLATFORM_DEV_URL}/platform/authorize`, redeem/access/revoke are POSTs to
// `${PLATFORM_DEV_URL}/platform/rpc/<method>`, tokens are verified on `${PLATFORM_DEV_URL}/platform/jwks.json`
// (the only place a loopback http JWKS is allowed) under the issuer `${PLATFORM_DEV_URL}/platform`.
// Honoured only with ALLOW_TEST_KEY = "1"; set without it (or not a loopback origin), every route that
// uses the platform (/auth/*, /api/me, /api/join) answers 500 misconfigured. wrangler.jsonc always says "".

import type { SsoAccess, SsoGrantArgs, SsoGranted, SsoRedeemArgs, SsoResult } from "../ssoApi";

export type PlatformSso = {
  redeem(a: SsoRedeemArgs): Promise<SsoResult<SsoGranted>>;
  access(a: SsoGrantArgs): Promise<SsoResult<SsoAccess>>;
  revoke(a: SsoGrantArgs): Promise<SsoResult<null>>;
  /** Where the browser is sent: `${PLATFORM_ISSUER}/sso/authorize` (prod). */
  authorizeUrl: string;
};

/** Each platform call gives up after this long (throws: the platform is unavailable). */
export const PLATFORM_TIMEOUT_MS = 5000;

/** PLATFORM_DEV_URL set without ALLOW_TEST_KEY = "1", or not a loopback http(s) origin (500, logged). */
export class PlatformConfigError extends Error {}

const LOOPBACK = new Set(["127.0.0.1", "localhost", "[::1]"]);

/**
 * The dev fake platform's origin when PLATFORM_DEV_URL is set, else null (production: Manage).
 * Throws PlatformConfigError when it is set without ALLOW_TEST_KEY = "1" or is not a loopback origin.
 */
export function platformDevOrigin(env: Env): string | null {
  const dev = env.PLATFORM_DEV_URL;
  if (!dev) return null;
  if (env.ALLOW_TEST_KEY !== "1") throw new PlatformConfigError('PLATFORM_DEV_URL is set but ALLOW_TEST_KEY is not "1"');
  let u: URL;
  try {
    u = new URL(dev);
  } catch {
    throw new PlatformConfigError("PLATFORM_DEV_URL is not a URL");
  }
  if (u.protocol !== "http:" && u.protocol !== "https:") throw new PlatformConfigError("PLATFORM_DEV_URL must be http(s)");
  if (!LOOPBACK.has(u.hostname)) throw new PlatformConfigError("PLATFORM_DEV_URL must be a loopback address");
  if (u.pathname !== "/" || u.search !== "" || u.hash !== "" || u.username !== "" || u.password !== "") throw new PlatformConfigError("PLATFORM_DEV_URL must be an origin");
  return u.origin;
}

/** `iss` of the platform person tokens this Worker accepts. */
export function platformIssuer(env: Env): string {
  const dev = platformDevOrigin(env);
  return dev ? `${dev}/platform` : env.PLATFORM_ISSUER;
}

/** The dev origin, or null when unset or refused (a refused one answers 500 per route). */
function devOriginOrNull(env: Env): string | null {
  try {
    return platformDevOrigin(env);
  } catch {
    return null;
  }
}

/** Where the platform JWKS is fetched, and whether it may be loopback http (dev mode only). */
export function platformJwksSource(env: Env): { url: string; loopbackHttp: boolean } {
  const dev = devOriginOrNull(env);
  return dev ? { url: `${dev}/platform/jwks.json`, loopbackHttp: true } : { url: env.PLATFORM_JWKS_URL, loopbackHttp: false };
}

/** The methods of Manage's PlatformSso entrypoint (cvp-platform-core services/platform/src/sso/entrypoint.ts). */
type PlatformSsoBinding = {
  ssoRedeem(a: SsoRedeemArgs): Promise<SsoResult<SsoGranted>>;
  ssoAccess(a: SsoGrantArgs): Promise<SsoResult<SsoAccess>>;
  ssoRevoke(a: SsoGrantArgs): Promise<SsoResult<null>>;
};

async function withTimeout<T>(what: string, ms: number, run: () => Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`platform ${what} timed out`)), ms);
  });
  try {
    return await Promise.race([run(), timeout]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

/** The dev harness's fake over HTTP (POST JSON, SsoResult answers; anything but a 200 throws). */
function devPlatform(origin: string, timeoutMs: number, devFetch: (r: Request) => Promise<Response>): PlatformSso {
  const rpc = <T>(method: "redeem" | "access" | "revoke", a: unknown) =>
    withTimeout(method, timeoutMs, async () => {
      const req = new Request(`${origin}/platform/rpc/${method}`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(a), redirect: "manual" });
      const res = await devFetch(req);
      if (res.status !== 200) {
        await res.body?.cancel();
        throw new Error(`dev platform ${method} HTTP ${res.status}`);
      }
      return (await res.json()) as SsoResult<T>;
    });
  return {
    redeem: (a) => rpc<SsoGranted>("redeem", a),
    access: (a) => rpc<SsoAccess>("access", a),
    revoke: (a) => rpc<null>("revoke", a),
    authorizeUrl: `${origin}/platform/authorize`,
  };
}

/**
 * `timeoutMs` and `devFetch` are for tests only; production uses PLATFORM_TIMEOUT_MS and the binding.
 * A refused PLATFORM_DEV_URL falls back to the binding here; every route that uses the platform
 * checks it first (platformDevOrigin) and answers 500.
 */
export function platformFromEnv(env: Env, timeoutMs = PLATFORM_TIMEOUT_MS, devFetch: (r: Request) => Promise<Response> = (r) => fetch(r)): PlatformSso {
  const dev = devOriginOrNull(env);
  if (dev) return devPlatform(dev, timeoutMs, devFetch);
  const binding = (): PlatformSsoBinding => {
    const b = (env as { PLATFORM_SSO?: unknown }).PLATFORM_SSO as Partial<PlatformSsoBinding> | undefined;
    if (!b) throw new Error("PLATFORM_SSO service binding missing");
    return b as PlatformSsoBinding;
  };
  return {
    redeem: (a) => withTimeout("redeem", timeoutMs, () => binding().ssoRedeem(a)),
    access: (a) => withTimeout("access", timeoutMs, () => binding().ssoAccess(a)),
    revoke: (a) => withTimeout("revoke", timeoutMs, () => binding().ssoRevoke(a)),
    authorizeUrl: `${env.PLATFORM_ISSUER}/sso/authorize`,
  };
}
