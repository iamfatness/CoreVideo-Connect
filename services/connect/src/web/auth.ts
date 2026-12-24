// Sign-in through Manage (signed-in joins plan, decision 1; platform contract C9, R67):
//   GET  /auth/signin?provider=google|microsoft  302 to Manage /sso/authorize (PKCE S256)
//   GET  /auth/callback?code&state               303 / with __Host-cc_session, else 303 /signin/failed
//                                                (303 / when the browser already has a live session)
//   POST /auth/signout                           204, cookie cleared (Origin must be PUBLIC_ORIGIN)
// Every answer carries Cache-Control: no-store and Referrer-Policy: no-referrer (set in index.ts for
// all of /auth/*), so the callback URL (the only URL-borne secret: the 60 s single-use code) is never
// cached or sent on as a referrer.
//
// Login CSRF: the `state` (256 random bits) is in the HttpOnly __Host-cc_login cookie and in the
// authorize URL; the callback goes on only when its query `state` equals the cookie (constant time)
// and a login row for it exists, which one DELETE ... RETURNING spends (single use, 10 minutes).
// The PKCE verifier never leaves the Worker except to Manage over the binding, and sits in D1 only
// sealed under the state. `redirect_uri` is always `${PUBLIC_ORIGIN}/auth/callback` and the callback
// always lands on `/`: there is no `next`, so no open redirect. A new session always gets a fresh id
// (no fixation); a session already on the request is ended and its grant revoked (best effort) first.
//
// Logs never carry the code, state, verifier, grant, a token or a session id.

import { fail, secretEquals } from "../http";
import type { Ctx } from "../index";
import type { SsoClientId, SsoGranted } from "../ssoApi";
import { b64urlEncode, orgTokens, sealLogin, unsealLogin } from "./seal";
import {
  clearCookie,
  cookieLine,
  createWebSession,
  endWebSession,
  loadWebSession,
  LOGIN_COOKIE,
  LOGIN_TTL_S,
  oneCookie,
  randomId,
  sha256Hex,
  type WebSession,
} from "./session";

const CLIENT: SsoClientId = "connect";
/** Codes (R67) and grants (C9) are 256-bit base64url; our states too. */
const SECRET_RE = /^[A-Za-z0-9_-]{43}$/;
const FAILED = "/signin/failed";

/** Headers on every /auth/* answer. */
export const AUTH_HEADERS: Record<string, string> = { "cache-control": "no-store", "referrer-policy": "no-referrer" };

function redirect(status: 302 | 303, location: string, cookies: string[] = []): Response {
  const h = new Headers(AUTH_HEADERS);
  h.set("location", location);
  for (const c of cookies) h.append("set-cookie", c);
  return new Response(null, { status, headers: h });
}

/** The parameter's value when it appears exactly once, else null (absent or repeated). */
function once(sp: URLSearchParams, name: string): string | null {
  const all = sp.getAll(name);
  return all.length === 1 ? all[0]! : null;
}

function logError(msg: string, e?: unknown, extra: Record<string, unknown> = {}): void {
  const error = e === undefined ? undefined : e instanceof Error ? e.message.slice(0, 200) : "non-error thrown";
  console.error(JSON.stringify({ msg, ...extra, ...(error === undefined ? {} : { error }) }));
}

const redirectUri = (c: Ctx) => `${c.env.PUBLIC_ORIGIN}/auth/callback`;
const clearLogin = () => cookieLine(LOGIN_COOKIE, "", 0);

async function s256(verifier: string): Promise<string> {
  return b64urlEncode(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))));
}

export async function signIn(req: Request, c: Ctx): Promise<Response> {
  const p = once(new URL(req.url).searchParams, "provider");
  const provider = p === "google" || p === "microsoft" ? p : null;
  const state = randomId();
  const verifier = randomId();
  const now = c.deps.now();
  await c.env.DB.prepare("INSERT INTO web_logins (state_hash, verifier, expires_at) VALUES (?, ?, ?)")
    .bind(await sha256Hex(state), await sealLogin(state, verifier), now + LOGIN_TTL_S)
    .run();
  const q = new URLSearchParams({
    client_id: CLIENT,
    redirect_uri: redirectUri(c),
    state,
    code_challenge: await s256(verifier),
    code_challenge_method: "S256",
  });
  if (provider) q.set("provider", provider);
  return redirect(302, `${c.deps.platform.authorizeUrl}?${q}`, [cookieLine(LOGIN_COOKIE, state, LOGIN_TTL_S)]);
}

/** A redeemed grant read as untrusted data: every field the session keeps, well formed and unexpired. */
function grantedOf(v: unknown, nowS: number): SsoGranted | null {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const person = o.person as Record<string, unknown> | null | undefined;
  if (typeof person !== "object" || person === null) return null;
  if (typeof person.id !== "string" || !/^[\x21-\x7e]{1,64}$/.test(person.id) || typeof person.name !== "string") return null;
  if (typeof o.grant !== "string" || !SECRET_RE.test(o.grant)) return null;
  if (typeof o.grant_expires_at !== "number" || !Number.isSafeInteger(o.grant_expires_at) || o.grant_expires_at <= nowS) return null;
  const orgs = orgTokens(o.orgs);
  if (!orgs) return null;
  return { person: { id: person.id, name: person.name }, orgs, grant: o.grant, grant_expires_at: o.grant_expires_at };
}

/** Ends `s` and revokes its grant (best effort: a refusal or throw is logged, the session is gone either way). */
async function endAndRevoke(c: Ctx, s: WebSession, why: string): Promise<void> {
  await endWebSession(c.env.DB, s.idHash);
  try {
    const r = await c.deps.platform.revoke({ client: CLIENT, grant: s.payload.grant });
    if (!r.ok) logError("sso revoke refused", undefined, { why, error: r.error });
  } catch (e) {
    logError("sso revoke failed; session ended anyway", e, { why });
  }
}

export async function callback(req: Request, c: Ctx): Promise<Response> {
  const db = c.env.DB;
  const now = c.deps.now();
  // A failed callback lands on / when the browser is already signed in (Back button, second tab,
  // double click), else on the failure page. `spent`: the login row is gone, so its cookie is cleared.
  const failed = async (spent: boolean): Promise<Response> => {
    const cookies = spent ? [clearLogin()] : [];
    try {
      if (await loadWebSession(req, db, now)) return redirect(303, "/", cookies);
    } catch (e) {
      logError("web session lookup failed", e);
    }
    return redirect(303, FAILED, cookies);
  };

  const sp = new URL(req.url).searchParams;
  const code = once(sp, "code");
  const state = once(sp, "state");
  const cookieState = oneCookie(req, LOGIN_COOKIE);
  if (code === null || !SECRET_RE.test(code) || state === null || !SECRET_RE.test(state) || cookieState === null) return failed(false);
  if (!(await secretEquals(state, cookieState))) return failed(false);

  let granted: SsoGranted | null;
  try {
    const row = await db
      .prepare("DELETE FROM web_logins WHERE state_hash = ? RETURNING verifier, expires_at")
      .bind(await sha256Hex(state))
      .first<{ verifier: string; expires_at: number }>();
    if (!row || row.expires_at <= now) return failed(true);
    const verifier = await unsealLogin(state, row.verifier);
    if (verifier === null) {
      logError("login row would not unseal");
      return failed(true);
    }
    let r;
    try {
      r = await c.deps.platform.redeem({ client: CLIENT, code, verifier, redirect_uri: redirectUri(c) });
    } catch (e) {
      logError("sso redeem failed: platform unavailable", e);
      return failed(true);
    }
    if (!r.ok) {
      logError("sso redeem refused", undefined, { error: r.error === "invalid_grant" ? "invalid_grant" : "invalid_request" });
      return failed(true);
    }
    granted = grantedOf(r.value, now);
    if (!granted) {
      logError("sso redeem answer malformed");
      return failed(true);
    }
  } catch (e) {
    logError("sso callback failed", e);
    return failed(true);
  }

  const old = await loadWebSession(req, db, now);
  if (old) await endAndRevoke(c, old, "replaced by sign-in");
  const { cookie } = await createWebSession(db, granted, now);
  return redirect(303, "/", [cookie, clearLogin()]);
}

export async function signOut(req: Request, c: Ctx): Promise<Response> {
  const origin = req.headers.get("origin");
  if (!c.env.PUBLIC_ORIGIN || origin !== c.env.PUBLIC_ORIGIN) return fail(403, "forbidden");
  const s = await loadWebSession(req, c.env.DB, c.deps.now());
  if (s) await endAndRevoke(c, s, "sign-out");
  const h = new Headers(AUTH_HEADERS);
  h.append("set-cookie", clearCookie());
  return new Response(null, { status: 204, headers: h });
}
