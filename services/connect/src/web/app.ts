// The native app's side of sign-in (phase 2 plan Task 5, decision 10; src/web/auth.ts issues the code):
//   POST /api/app/token {code, verifier}   200 {session, person:{id,name}, expires_at} | 400 {error:"invalid_grant"}
//   POST /api/app/signout                  `Authorization: ConnectApp <session>`; 204 always
//   GET  /app/signed-in                    200 static page (the app's https callback; never echoes the query)
// Every answer is no-store, no-referrer (index.ts), and /api/app/* is on AUTH_LIMIT per IP.
//
// The code is spent by the first exchange whatever its outcome (DELETE ... RETURNING), so a code
// intercepted without the verifier is worth one refused try, and that try revokes the grant behind
// it. The verifier must hash (S256) to the challenge the app sent at /auth/signin (constant-time
// compare). A good exchange stores a fresh 256-bit app session (`web_sessions.kind = 'app'`, same
// 12 h idle / 7 day life as a web session) and answers its id once; nothing here reads or sets a
// cookie. The header path is not a browser-ambient credential, so it needs no Origin check (a page
// on another origin cannot attach an Authorization header without a CORS preflight, which this
// Worker never grants). Logs never carry a code, verifier, grant, token or session id.

import { fail, isObjectWith, json, readJson, secretEquals } from "../http";
import type { Ctx } from "../index";
import { grantedOf, revokeGrant } from "./auth";
import { errorLabel } from "./errors";
import { appCodeAad, b64urlEncode, unsealAppCode } from "./seal";
import { createSession, endWebSession, loadAppSession, sha256Hex } from "./session";

const SECRET_RE = /^[A-Za-z0-9_-]{43}$/;

const log = (msg: string, extra: Record<string, unknown> = {}) => console.error(JSON.stringify({ msg, ...extra }));
const invalidGrant = () => fail(400, "invalid_grant");

async function s256(verifier: string): Promise<string> {
  return b64urlEncode(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))));
}

export async function appToken(req: Request, c: Ctx): Promise<Response> {
  const body = await readJson(req, 1024);
  if (!isObjectWith(body, ["code", "verifier"]) || typeof body.code !== "string" || typeof body.verifier !== "string") return invalidGrant();
  const { code, verifier } = body;
  if (!SECRET_RE.test(code) || !SECRET_RE.test(verifier)) return invalidGrant();
  const db = c.env.DB;
  const now = c.deps.now();
  const codeHash = await sha256Hex(code);
  const row = await db
    .prepare("DELETE FROM app_codes WHERE code_hash = ? RETURNING challenge, sealed, expires_at")
    .bind(codeHash)
    .first<{ challenge: string; sealed: string; expires_at: number }>();
  if (!row) return invalidGrant();

  let granted = null;
  const text = await unsealAppCode(code, row.sealed, appCodeAad(codeHash, row.challenge, row.expires_at));
  if (text !== null) {
    try {
      granted = grantedOf(JSON.parse(text), now);
    } catch {
      granted = null;
    }
  }
  const live = row.expires_at > now;
  const matches = await secretEquals(await s256(verifier), row.challenge);
  if (!live || !matches || !granted) {
    // The code is spent; the grant behind it is unreachable now, so it ends at Manage too.
    if (!granted) log("app code would not open");
    else c.deps.waitUntil(revokeGrant(c, granted.grant, !live ? "app code expired" : "app code refused"));
    return invalidGrant();
  }

  let session;
  try {
    session = await createSession(db, granted, now, "app");
  } catch (e) {
    log("app session create failed; grant revoked", { error: errorLabel(e) });
    c.deps.waitUntil(revokeGrant(c, granted.grant, "app session create failed"));
    return fail(503, "unavailable");
  }
  return json(200, { session: session.id, person: { id: granted.person.id, name: granted.person.name }, expires_at: session.expiresAt });
}

/**
 * Ends the app session the header names (kind 'app' only) and revokes its grant, awaited like the web
 * sign-out (bounded by the 5 s platform timeout). 204 whatever the header held.
 */
export async function appSignOut(req: Request, c: Ctx): Promise<Response> {
  const s = await loadAppSession(req, c.env.DB, c.deps.now());
  if (s) {
    await endWebSession(c.env.DB, s.idHash);
    await revokeGrant(c, s.payload.grant, "app sign-out");
  }
  return new Response(null, { status: 204, headers: { "cache-control": "no-store" } });
}

// The app's https callback (ASWebAuthenticationSession completes on the redirect to this URL). A
// browser that loads it (Apple's AASA CDN not yet updated, or a desktop browser) gets this page and
// nothing from the query: no script, nothing echoed, nothing loaded.
const SIGNED_IN_HTML =
  '<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">' +
  '<meta name="referrer" content="no-referrer"><title>Connect</title></head><body><h1>Connect</h1></body></html>';

export function appSignedInPage(method: string): Response {
  return new Response(method === "HEAD" ? null : SIGNED_IN_HTML, {
    status: 200,
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-store",
      "content-security-policy": "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
      "x-content-type-options": "nosniff",
    },
  });
}
