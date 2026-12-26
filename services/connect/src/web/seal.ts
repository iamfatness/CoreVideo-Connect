// Sealing for Connect's web session (signed-in joins plan, decision 3). The session id (256 random
// bits, only in the __Host-cc_session cookie) is the key material: key = HKDF-SHA256(ikm = the id's
// UTF-8 bytes, salt = "connect-web-session", info = "seal") -> AES-GCM-256, and the blob is
// base64url(12-byte random IV || ciphertext with its 16-byte tag). D1 keeps only SHA-256(id) and the
// blob, so a copy of the database (or a log of it) holds no grant or token. Any failure to open (other
// id, a changed bit, a wrong shape inside) is null, never an exception and never a partial payload.
//
// The pending sign-in's PKCE verifier is sealed the same way under its `state` (salt
// "connect-web-login", info "verifier"): the state lives only in the browser's login cookie.

import { SSO_MAX_ORGS, type SsoOrgToken } from "../ssoApi";

/** What a session holds, sealed. Times Unix seconds. */
export type SessionPayload = { grant: string; grant_expires_at: number; person_name: string; orgs: SsoOrgToken[] };

const enc = new TextEncoder();
const IV_BYTES = 12;
const TAG_BYTES = 16;

async function aesKey(secret: string, salt: string, info: string): Promise<CryptoKey> {
  const ikm = await crypto.subtle.importKey("raw", enc.encode(secret), "HKDF", false, ["deriveKey"]);
  return crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: enc.encode(salt), info: enc.encode(info) },
    ikm,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
}

export function b64urlEncode(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function b64urlDecode(s: string): Uint8Array | null {
  if (!/^[A-Za-z0-9_-]*$/.test(s) || s.length % 4 === 1) return null;
  try {
    const bin = atob(s.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (s.length % 4)) % 4));
    return Uint8Array.from(bin, (c) => c.charCodeAt(0));
  } catch {
    return null;
  }
}

async function sealText(secret: string, salt: string, info: string, text: string, aad: string): Promise<string> {
  const iv = crypto.getRandomValues(new Uint8Array(IV_BYTES));
  const ct = new Uint8Array(
    await crypto.subtle.encrypt({ name: "AES-GCM", iv, additionalData: enc.encode(aad) }, await aesKey(secret, salt, info), enc.encode(text)),
  );
  const out = new Uint8Array(IV_BYTES + ct.byteLength);
  out.set(iv);
  out.set(ct, IV_BYTES);
  return b64urlEncode(out);
}

async function unsealText(secret: string, salt: string, info: string, sealed: string, aad: string): Promise<string | null> {
  if (typeof secret !== "string" || secret.length === 0 || typeof sealed !== "string" || typeof aad !== "string") return null;
  const bytes = b64urlDecode(sealed);
  if (!bytes || bytes.byteLength < IV_BYTES + TAG_BYTES) return null;
  try {
    const pt = await crypto.subtle.decrypt({ name: "AES-GCM", iv: bytes.slice(0, IV_BYTES), additionalData: enc.encode(aad) }, await aesKey(secret, salt, info), bytes.slice(IV_BYTES));
    return new TextDecoder("utf-8", { fatal: true }).decode(pt);
  } catch {
    return null;
  }
}

const isStr = (v: unknown): v is string => typeof v === "string";
const isTime = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= 0;

/** An SsoOrgToken read from untrusted data (only its four fields kept), or null. */
export function orgToken(v: unknown): SsoOrgToken | null {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  if (!isStr(o.org_id) || !isStr(o.org_name) || !isStr(o.token) || !isTime(o.exp)) return null;
  return { org_id: o.org_id, org_name: o.org_name, token: o.token, exp: o.exp };
}

/** The org token list read from untrusted data (at most SSO_MAX_ORGS, each well formed), or null. */
export function orgTokens(v: unknown): SsoOrgToken[] | null {
  if (!Array.isArray(v) || v.length > SSO_MAX_ORGS) return null;
  const out: SsoOrgToken[] = [];
  for (const x of v) {
    const t = orgToken(x);
    if (!t) return null;
    out.push(t);
  }
  return out;
}

function payloadOf(v: unknown): SessionPayload | null {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const orgs = orgTokens(o.orgs);
  if (!isStr(o.grant) || o.grant.length === 0 || !isTime(o.grant_expires_at) || !isStr(o.person_name) || !orgs) return null;
  return { grant: o.grant, grant_expires_at: o.grant_expires_at, person_name: o.person_name, orgs };
}

/**
 * `aad` (authenticated, not secret) binds the blob to where it is stored: the session row passes
 * `sessionAad(idHash, person, expiresAt)`, so a blob relabelled to another person or a longer expiry
 * in D1 does not open. Empty by default.
 */
export async function seal(id: string, payload: SessionPayload, aad = ""): Promise<string> {
  return sealText(id, "connect-web-session", "seal", JSON.stringify(payload), aad);
}

export async function unseal(id: string, sealed: string, aad = ""): Promise<SessionPayload | null> {
  const text = await unsealText(id, "connect-web-session", "seal", sealed, aad);
  if (text === null) return null;
  try {
    return payloadOf(JSON.parse(text));
  } catch {
    return null;
  }
}

/** The PKCE verifier sealed under the sign-in's state (web_logins.verifier). */
export function sealLogin(state: string, verifier: string): Promise<string> {
  return sealText(state, "connect-web-login", "verifier", verifier, "");
}

export function unsealLogin(state: string, sealed: string): Promise<string | null> {
  return unsealText(state, "connect-web-login", "verifier", sealed, "");
}

/** The AAD of a web_sessions row's blob. */
export function sessionAad(idHash: string, person: string, expiresAt: number): string {
  return `web_sessions|${idHash}|${person}|${expiresAt}`;
}

/**
 * An issued app code's redeemed grant (app_codes.sealed), sealed under the code (salt
 * "connect-app-code", info "granted") with AAD `appCodeAad(...)`. The text is JSON the caller
 * re-checks on open (src/web/app.ts).
 */
export function sealAppCode(code: string, grantedJson: string, aad: string): Promise<string> {
  return sealText(code, "connect-app-code", "granted", grantedJson, aad);
}

export function unsealAppCode(code: string, sealed: string, aad: string): Promise<string | null> {
  return unsealText(code, "connect-app-code", "granted", sealed, aad);
}

/** The AAD of an app_codes row's blob. */
export function appCodeAad(codeHash: string, challenge: string, expiresAt: number): string {
  return `app_codes|${codeHash}|${challenge}|${expiresAt}`;
}
