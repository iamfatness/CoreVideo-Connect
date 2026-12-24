// Manage's SSO, as Connect calls it (signed-in joins plan, Shared interfaces). Production: the
// PLATFORM_SSO service binding (corevideo-platform, entrypoint PlatformSso; same Cloudflare account,
// no HTTP token endpoint exists). Errors are values (`invalid_grant`, `invalid_request`); a throw,
// a missing binding or no answer within 5 s means the platform is unavailable, and callers treat it so.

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

/** `timeoutMs` is for tests only; production uses PLATFORM_TIMEOUT_MS. */
export function platformFromEnv(env: Env, timeoutMs = PLATFORM_TIMEOUT_MS): PlatformSso {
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
