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
// (no fixation); a session already on the request is ended first and its grant revoked (best effort,
// under waitUntil). Once a code is redeemed, a failure to store the session revokes the new grant.
//
// Logs never carry the code, state, verifier, grant, a token or a session id, nor the text of an
// error this Worker did not raise (only its class name when that is a plain identifier; src/web/errors.ts).
//
// Native app sign-in (phase 2 plan Task 5, decision 10): `/auth/signin?app=1&app_challenge=C&app_state=S`
// (C, S exactly 43 base64url characters) is the same round trip, with {C, S} on the login row. Its
// callback (chosen by the login row, never by the query) answers 303
// `/app/signed-in?code=<256-bit app code>&state=S` (failure: `?error=failed&state=S`) and sets no
// session cookie: it never loads, ends or revokes a web session on the browser. The app swaps the
// code (60 s, single use, bound to C) with its verifier at POST /api/app/token (src/web/app.ts).
// Without app_challenge and app_state, /auth/signin is the web flow byte for byte.

import { fail, secretEquals } from "../http";
import type { Ctx } from "../index";
import type { SsoClientId, SsoGranted } from "../ssoApi";
import { errorLabel } from "./errors";
import { appCodeAad, b64urlEncode, orgTokens, sealAppCode, sealLogin, unsealLogin } from "./seal";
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
} from "./session";

const CLIENT: SsoClientId = "connect";
/** Codes (R67) and grants (C9) are 256-bit base64url; our states too. */
const SECRET_RE = /^[A-Za-z0-9_-]{43}$/;
const FAILED = "/signin/failed";
/** The app's landing page: the app's https callback (ASWebAuthenticationSession), a static page otherwise. */
export const APP_SIGNED_IN = "/app/signed-in";
/** An app code lives this long (seconds). */
export const APP_CODE_TTL_S = 60;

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
  const error = e === undefined ? undefined : errorLabel(e);
  console.error(JSON.stringify({ msg, ...extra, ...(error === undefined ? {} : { error }) }));
}

const redirectUri = (c: Ctx) => `${c.env.PUBLIC_ORIGIN}/auth/callback`;
const clearLogin = () => cookieLine(LOGIN_COOKIE, "", 0);

async function s256(verifier: string): Promise<string> {
  return b64urlEncode(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))));
}

/** An app sign-in's challenge and state, as stored on its login row (web_logins.app). */
type AppLogin = { challenge: string; state: string };

/**
 * The app parameters of a sign-in: null when neither app_challenge nor app_state is present (the web
 * flow), "bad" when present but not exactly app=1 with one well-formed value of each.
 */
function appParams(sp: URLSearchParams): AppLogin | null | "bad" {
  if (!sp.has("app_challenge") && !sp.has("app_state")) return null;
  const challenge = once(sp, "app_challenge");
  const state = once(sp, "app_state");
  if (once(sp, "app") !== "1" || challenge === null || state === null || !SECRET_RE.test(challenge) || !SECRET_RE.test(state)) return "bad";
  return { challenge, state };
}

/** A stored web_logins.app value read back (written by signIn, checked anyway); null for a web login. */
function appLoginOf(text: string | null): AppLogin | null {
  if (text === null) return null;
  try {
    const v = JSON.parse(text) as Record<string, unknown> | null;
    if (typeof v?.challenge === "string" && SECRET_RE.test(v.challenge) && typeof v.state === "string" && SECRET_RE.test(v.state)) {
      return { challenge: v.challenge, state: v.state };
    }
  } catch {
    // malformed: null below
  }
  return null;
}

export async function signIn(req: Request, c: Ctx): Promise<Response> {
  const sp = new URL(req.url).searchParams;
  const app = appParams(sp);
  if (app === "bad") return fail(400, "bad_request");
  const p = once(sp, "provider");
  const provider = p === "google" || p === "microsoft" ? p : null;
  const state = randomId();
  const verifier = randomId();
  const now = c.deps.now();
  if (app === null) {
    await c.env.DB.prepare("INSERT INTO web_logins (state_hash, verifier, expires_at) VALUES (?, ?, ?)")
      .bind(await sha256Hex(state), await sealLogin(state, verifier), now + LOGIN_TTL_S)
      .run();
  } else {
    await c.env.DB.prepare("INSERT INTO web_logins (state_hash, verifier, expires_at, app) VALUES (?, ?, ?, ?)")
      .bind(await sha256Hex(state), await sealLogin(state, verifier), now + LOGIN_TTL_S, JSON.stringify(app))
      .run();
  }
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
export function grantedOf(v: unknown, nowS: number): SsoGranted | null {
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

/** Revokes `grant` at Manage, best effort: a refusal or throw is logged, never thrown. */
export async function revokeGrant(c: Ctx, grant: string, why: string): Promise<void> {
  try {
    const r = await c.deps.platform.revoke({ client: CLIENT, grant });
    if (!r.ok) logError("sso revoke refused", undefined, { why, error: r.error === "invalid_grant" ? "invalid_grant" : "invalid_request" });
  } catch (e) {
    logError("sso revoke failed", e, { why });
  }
}

export async function callback(req: Request, c: Ctx): Promise<Response> {
  const db = c.env.DB;
  const now = c.deps.now();
  // A failed callback lands on / when the browser is already signed in (Back button, second tab,
  // double click), else on the failure page.
  // Every failure clears the login cookie: a forged callback also cancels the pending sign-in.
  const failed = async (): Promise<Response> => {
    const cookies = [clearLogin()];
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
  if (state === null || !SECRET_RE.test(state) || cookieState === null) return failed();
  if (!(await secretEquals(state, cookieState))) return failed();
  if (code === null || !SECRET_RE.test(code)) {
    // No usable code (sign-in cancelled or refused at Manage) on this browser's own state: an app
    // login is spent and the app told; a web login row is left as it always was.
    // One statement: only an app row is deleted (a web row is never matched), and two racing returns
    // cannot both see it.
    try {
      const pending = await db
        .prepare("DELETE FROM web_logins WHERE state_hash = ? AND app IS NOT NULL RETURNING app")
        .bind(await sha256Hex(state))
        .first<{ app: string }>();
      const pendingApp = pending ? appLoginOf(pending.app) : null;
      if (pending && !pendingApp) logError("app login row malformed");
      if (pendingApp) return appFailed(pendingApp);
    } catch (e) {
      logError("login lookup failed", e);
    }
    return failed();
  }

  let granted: SsoGranted | null;
  // Set once the login row is read: an app login's failures go back to the app, never through the
  // web failure path (which reads the browser's web session).
  let app: AppLogin | null = null;
  const loginFailed = (): Promise<Response> => (app ? Promise.resolve(appFailed(app)) : failed());
  try {
    const row = await db
      .prepare("DELETE FROM web_logins WHERE state_hash = ? RETURNING verifier, expires_at, app")
      .bind(await sha256Hex(state))
      .first<{ verifier: string; expires_at: number; app: string | null }>();
    if (!row) return failed();
    app = appLoginOf(row.app);
    if (row.app !== null && !app) {
      // Fail closed: an app login that will not read is never completed as a web sign-in.
      logError("app login row malformed");
      return failed();
    }
    if (row.expires_at <= now) return loginFailed();
    const verifier = await unsealLogin(state, row.verifier);
    if (verifier === null) {
      logError("login row would not unseal");
      return loginFailed();
    }
    let r;
    try {
      r = await c.deps.platform.redeem({ client: CLIENT, code, verifier, redirect_uri: redirectUri(c) });
    } catch (e) {
      logError("sso redeem failed: platform unavailable", e);
      return loginFailed();
    }
    if (!r.ok) {
      logError("sso redeem refused", undefined, { error: r.error === "invalid_grant" ? "invalid_grant" : "invalid_request" });
      return loginFailed();
    }
    granted = grantedOf(r.value, now);
    if (!granted) {
      logError("sso redeem answer malformed");
      return loginFailed();
    }
  } catch (e) {
    logError("sso callback failed", e);
    return loginFailed();
  }

  // An app login gets an app code and nothing else. This returns before the block below, so a web
  // session on this browser is never loaded, ended or revoked, and no session cookie is set.
  if (app) return appCode(c, app, granted, now);

  // The code is spent and Manage holds a live grant: from here any failure revokes it before answering.
  let cookie: string;
  try {
    const old = await loadWebSession(req, db, now);
    if (old) {
      await endWebSession(db, old.idHash);
      // The replaced session's grant is unreachable now (its blob is gone); revoking it need not hold the redirect.
      c.deps.waitUntil(revokeGrant(c, old.payload.grant, "replaced by sign-in"));
    }
    ({ cookie } = await createWebSession(db, granted, now));
  } catch (e) {
    logError("web session create failed; new grant revoked", e);
    c.deps.waitUntil(revokeGrant(c, granted.grant, "session create failed"));
    return failed();
  }
  return redirect(303, "/", [cookie, clearLogin()]);
}

/** 303 to the app's landing page with `error=failed` and the app's state; clears the login cookie only. */
function appFailed(app: AppLogin): Response {
  return redirect(303, `${APP_SIGNED_IN}?${new URLSearchParams({ error: "failed", state: app.state })}`, [clearLogin()]);
}

/**
 * Stores a fresh app code for `granted` (sealed under the code, bound to the app's challenge, 60 s)
 * and 303s to the app's landing page with it. A failure to store revokes the grant (best effort).
 */
async function appCode(c: Ctx, app: AppLogin, granted: SsoGranted, now: number): Promise<Response> {
  try {
    const code = randomId();
    const codeHash = await sha256Hex(code);
    const expiresAt = now + APP_CODE_TTL_S;
    const sealed = await sealAppCode(code, JSON.stringify(granted), appCodeAad(codeHash, app.challenge, expiresAt));
    await c.env.DB.prepare("INSERT INTO app_codes (code_hash, challenge, sealed, expires_at) VALUES (?, ?, ?, ?)").bind(codeHash, app.challenge, sealed, expiresAt).run();
    return redirect(303, `${APP_SIGNED_IN}?${new URLSearchParams({ code, state: app.state })}`, [clearLogin()]);
  } catch (e) {
    logError("app code store failed; new grant revoked", e);
    c.deps.waitUntil(revokeGrant(c, granted.grant, "app code store failed"));
    return appFailed(app);
  }
}

export async function signOut(req: Request, c: Ctx): Promise<Response> {
  const origin = req.headers.get("origin");
  if (!c.env.PUBLIC_ORIGIN || origin !== c.env.PUBLIC_ORIGIN) return fail(403, "forbidden");
  const s = await loadWebSession(req, c.env.DB, c.deps.now());
  if (s) {
    // Ended first: the session is gone even when Manage is down or slow; the revoke is awaited so
    // the grant ends at once (Review Focus 5), within the 5 s platform timeout.
    await endWebSession(c.env.DB, s.idHash);
    await revokeGrant(c, s.payload.grant, "sign-out");
  }
  const h = new Headers(AUTH_HEADERS);
  h.append("set-cookie", clearCookie());
  return new Response(null, { status: 204, headers: h });
}
