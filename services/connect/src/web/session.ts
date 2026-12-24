// Connect's web session (signed-in joins plan, decision 3). The browser holds only
// `__Host-cc_session` = a 256-bit random id (43 base64url characters; HttpOnly, Secure,
// SameSite=Lax, Path=/, no Domain: the __Host- prefix keeps any other host, sibling subdomains
// included, from setting or shadowing it). D1 `web_sessions` keeps SHA-256(id) and the grant plus
// person tokens sealed under HKDF(id) (src/web/seal.ts): neither the table nor a log of it is a
// credential. A session ends after 12 h idle or at min(created + 7 days, grant expiry), whichever is
// first; a load past either, or of a row that will not unseal, deletes the row. The blob's AES-GCM
// AAD is the row's id hash, person and expiry, so relabelling a row in D1 makes it unreadable. The id is always
// fresh from crypto.getRandomValues at sign-in: a value the browser arrives with is never adopted.

import type { SsoGranted, SsoOrgToken } from "../ssoApi";
import { b64urlEncode, seal, sessionAad, unseal, type SessionPayload } from "./seal";

export const SESSION_COOKIE = "__Host-cc_session";
export const LOGIN_COOKIE = "__Host-cc_login";

export const SESSION_IDLE_S = 12 * 3600;
export const SESSION_ABSOLUTE_S = 7 * 24 * 3600;
/** last_seen_at is written at most this often (seconds). */
export const SESSION_TOUCH_S = 300;
export const LOGIN_TTL_S = 600;

const ID_RE = /^[A-Za-z0-9_-]{43}$/;

/** `refreshedAt`: when the sealed tokens last came from Manage (Unix seconds). */
export type WebSession = { id: string; idHash: string; person: string; payload: SessionPayload; expiresAt: number; refreshedAt: number };

/** 32 random bytes, base64url (43 characters). */
export function randomId(): string {
  return b64urlEncode(crypto.getRandomValues(new Uint8Array(32)));
}

/** SHA-256 of `s`, lower-case hex. */
export async function sha256Hex(s: string): Promise<string> {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s)));
  return [...d].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Every value of cookie `name` in the request's Cookie header, in order (names compared exactly;
 * values not decoded: ours are base64url).
 */
export function cookieValues(req: Request, name: string): string[] {
  const h = req.headers.get("cookie");
  if (h === null) return [];
  const out: string[] = [];
  for (const part of h.split(";")) {
    const eq = part.indexOf("=");
    if (eq < 0) continue;
    if (part.slice(0, eq).trim() === name) out.push(part.slice(eq + 1).trim());
  }
  return out;
}

/** The one value of cookie `name` with our 43-character shape; null when absent, repeated or malformed. */
export function oneCookie(req: Request, name: string): string | null {
  const v = cookieValues(req, name);
  return v.length === 1 && ID_RE.test(v[0]!) ? v[0]! : null;
}

export function cookieLine(name: string, value: string, maxAge: number): string {
  return `${name}=${value}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=${Math.max(0, Math.floor(maxAge))}`;
}

export function clearCookie(): string {
  return cookieLine(SESSION_COOKIE, "", 0);
}

/** A new session for a redeemed grant. The caller has checked `g` (src/web/auth.ts) and that it has not expired. */
export async function createWebSession(db: D1Database, g: SsoGranted, nowS: number): Promise<{ cookie: string }> {
  const id = randomId();
  const expiresAt = Math.min(nowS + SESSION_ABSOLUTE_S, g.grant_expires_at);
  if (!(expiresAt > nowS)) throw new Error("grant already expired");
  const payload: SessionPayload = { grant: g.grant, grant_expires_at: g.grant_expires_at, person_name: g.person.name, orgs: g.orgs };
  const idHash = await sha256Hex(id);
  await db
    .prepare("INSERT INTO web_sessions (id_hash, person, sealed, created_at, last_seen_at, expires_at, refreshed_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
    .bind(idHash, g.person.id, await seal(id, payload, sessionAad(idHash, g.person.id, expiresAt)), nowS, nowS, expiresAt, nowS)
    .run();
  return { cookie: cookieLine(SESSION_COOKIE, id, expiresAt - nowS) };
}

type Row = { person: string; sealed: string; last_seen_at: number; expires_at: number; refreshed_at: number };

/**
 * The live session the request's cookie names, or null. A row idle 12 h, past its expiry, or that
 * will not unseal is deleted. last_seen_at is touched when at least 5 minutes old.
 */
export async function loadWebSession(req: Request, db: D1Database, nowS: number): Promise<WebSession | null> {
  const id = oneCookie(req, SESSION_COOKIE);
  if (id === null) return null;
  const idHash = await sha256Hex(id);
  const row = await db.prepare("SELECT person, sealed, last_seen_at, expires_at, refreshed_at FROM web_sessions WHERE id_hash = ?").bind(idHash).first<Row>();
  if (!row) return null;
  if (nowS >= row.expires_at || nowS - row.last_seen_at >= SESSION_IDLE_S) {
    await endWebSession(db, idHash);
    return null;
  }
  const payload = await unseal(id, row.sealed, sessionAad(idHash, row.person, row.expires_at));
  if (!payload) {
    console.error(JSON.stringify({ msg: "web session would not unseal; ended" }));
    await endWebSession(db, idHash);
    return null;
  }
  if (nowS - row.last_seen_at >= SESSION_TOUCH_S) {
    await db.prepare("UPDATE web_sessions SET last_seen_at = ? WHERE id_hash = ? AND last_seen_at < ?").bind(nowS, idHash, nowS).run();
  }
  return { id, idHash, person: row.person, payload, expiresAt: row.expires_at, refreshedAt: row.refreshed_at };
}

/** Replaces the session's cached org tokens (re-sealed under its id), fresh from Manage at `nowS`. */
export async function saveOrgs(db: D1Database, s: WebSession, orgs: SsoOrgToken[], nowS: number): Promise<void> {
  const payload: SessionPayload = { ...s.payload, orgs };
  await db
    .prepare("UPDATE web_sessions SET sealed = ?, last_seen_at = MAX(last_seen_at, ?2), refreshed_at = ?2 WHERE id_hash = ?3")
    .bind(await seal(s.id, payload, sessionAad(s.idHash, s.person, s.expiresAt)), nowS, s.idHash)
    .run();
  s.payload = payload;
  s.refreshedAt = nowS;
}

export async function endWebSession(db: D1Database, idHash: string): Promise<void> {
  await db.prepare("DELETE FROM web_sessions WHERE id_hash = ?").bind(idHash).run();
}

/** Cron: deletes expired pending sign-ins and expired or idle sessions. */
export async function sweepWebAuth(db: D1Database, nowS: number): Promise<void> {
  await db.batch([
    db.prepare("DELETE FROM web_logins WHERE expires_at <= ?").bind(nowS),
    db.prepare("DELETE FROM web_sessions WHERE expires_at <= ? OR last_seen_at <= ?").bind(nowS, nowS - SESSION_IDLE_S),
  ]);
}
