// "Your shows" and the session's person tokens (signed-in joins plan Task 4, decisions 4, 6, 7).
//   GET /api/me -> 200 Me | 401 {error:"signed_out"} | 503 {error:"platform_unavailable"}
// The list is the Connect shows the session's person could join: a person member (present) of a
// show that is not archived, in an org for which the session holds a token that verifies with the
// platform JWKS, names this person (sub) and that org, carries the `connect` product, and whose
// `shows` allow-list admits the show: the same checks personJoin makes, so the list never offers a
// show the join would refuse. Tokens are refreshed from Manage (`access`) on every call except within
// 60 s of the last refresh while every cached token has >= 120 s left; when Manage is down the cached
// tokens with at least 60 s left answer instead. A grant Manage no longer knows
// (`invalid_grant`) ends the session: signed out. Nothing here touches a node or a show config.
// The session is the cookie's (no Authorization header) or the native app's
// (`Authorization: ConnectApp <id>`, phase 2 Task 5; never a cookie fallback); any other
// Authorization header is 401 `unauthorized`. The app path's 401 sets no cookie.

import { myShowRows, type MyShowRow as ShowRow } from "../db";
import { fail, json } from "../http";
import type { Ctx } from "../index";
import { CONNECT_PRODUCT } from "../join";
import { TokenError, verifyAccessToken, type AccessClaims } from "../platform-verify";
import type { SsoOrgToken } from "../ssoApi";
import { errorLabel } from "./errors";
import { platformIssuer } from "./platform";
import { orgTokens } from "./seal";
import { authHeader, clearCookie, endWebSession, loadAppSession, loadWebSession, saveOrgs, type WebSession } from "./session";

export type { ShowRow };

export type MeShow = { id: string; name: string; org_name: string; state: "live" | "scheduled" | "idle"; starts_at: number | null; joinable: boolean };
export type Me = { person: { name: string }; multi_org: boolean; shows: MeShow[] };

/** Join opens this long before a scheduled start (owner ruling 1, 2026-12-24). */
export const JOIN_OPENS_BEFORE_S = 7200;
/** `cached-ok` trusts cached tokens with at least this long left. */
const CACHED_OK_S = 120;
/** With Manage down, cached tokens with at least this long left still answer. */
const FALLBACK_S = 60;
/** /api/me does not ask Manage again within this long of the last refresh (tokens all >= 120 s left). */
const ME_REFRESH_S = 60;

/** Thrown when the platform JWKS cannot be had (answered 503). */
export class PlatformKeysError extends Error {}

/** A show with a start and no end counts as ending this long after its start (controller ruling, 2026-12-24). */
export const OPEN_ENDED_S = 12 * 3600;

/** The scheduled end: ends_at, or starts_at + 12 h when there is none; null when unscheduled. */
function endOf(row: ShowRow): number | null {
  if (row.starts_at === null) return null;
  return row.ends_at ?? row.starts_at + OPEN_ENDED_S;
}

/** On the clock: started and not yet ended. */
function inWindow(row: ShowRow, nowS: number): boolean {
  const end = endOf(row);
  return row.starts_at !== null && end !== null && row.starts_at <= nowS && nowS < end;
}

/**
 * Owner ruling 1: a live placement, always; otherwise a scheduled show from 2 h before its start until
 * its end (no end: 12 h after the start); an unscheduled show only with a live placement.
 */
export function joinable(row: ShowRow, nowS: number): boolean {
  if (row.live === 1) return true;
  const end = endOf(row);
  if (row.starts_at === null || end === null || nowS >= end) return false;
  return row.starts_at - JOIN_OPENS_BEFORE_S <= nowS;
}

function stateOf(row: ShowRow, nowS: number): MeShow["state"] {
  if (row.live === 1 || inWindow(row, nowS)) return "live";
  if (row.starts_at !== null && row.starts_at > nowS) return "scheduled";
  return "idle";
}

const log = (msg: string, extra: Record<string, unknown> = {}) => console.error(JSON.stringify({ msg, ...extra }));

/** The tokens and whether Manage answered for them in this call. */
async function tokensOf(c: Ctx, s: WebSession, mode: "refresh" | "cached-ok"): Promise<{ tokens: SsoOrgToken[]; refreshed: boolean } | "signed_out" | "unavailable"> {
  const now = c.deps.now();
  const cache = s.payload.orgs;
  if (mode === "cached-ok" && cache.every((t) => t.exp - now >= CACHED_OK_S)) return { tokens: cache, refreshed: false };
  const fallback = () => {
    const live = cache.filter((t) => t.exp - now >= FALLBACK_S);
    return live.length > 0 ? { tokens: live, refreshed: false } : ("unavailable" as const);
  };
  let r;
  try {
    r = await c.deps.platform.access({ client: "connect", grant: s.payload.grant });
  } catch (e) {
    log("sso access failed: platform unavailable", { error: errorLabel(e) });
    return fallback();
  }
  if (!r.ok) {
    if (r.error === "invalid_grant") {
      await endWebSession(c.env.DB, s.idHash);
      return "signed_out";
    }
    log("sso access refused", { error: "invalid_request" });
    return fallback();
  }
  const v = r.value as unknown as { person?: { id?: unknown }; orgs?: unknown };
  const orgs = orgTokens(v?.orgs);
  if (!orgs || typeof v.person?.id !== "string") {
    log("sso access answer malformed");
    return fallback();
  }
  if (v.person.id !== s.person) {
    // Manage answered for someone else: this grant is not this session's person. End it.
    log("sso access answered another person; session ended");
    await endWebSession(c.env.DB, s.idHash);
    return "signed_out";
  }
  await saveOrgs(c.env.DB, s, orgs, now);
  return { tokens: orgs, refreshed: true };
}

/**
 * `refresh`: always asks Manage (`ok`: saved and returned; `invalid_grant`: session ended,
 * "signed_out"; a throw: the cached tokens with at least 60 s left, else "unavailable").
 * `cached-ok`: the cache when every token has at least 120 s left, else as `refresh`.
 */
export async function sessionTokens(c: Ctx, s: WebSession, mode: "refresh" | "cached-ok"): Promise<SsoOrgToken[] | "signed_out" | "unavailable"> {
  const r = await tokensOf(c, s, mode);
  return typeof r === "string" ? r : r.tokens;
}

/** As sessionTokens, also telling whether Manage was asked (so a caller refreshes at most once). */
export const sessionTokensInfo = tokensOf;

/**
 * Each token verified with the platform JWKS (throws PlatformKeysError when there is none). A token
 * that fails verification, is not a person token, names another person (`sub`) or another org than
 * the one it is filed under is dropped and logged (org id and reason only).
 */
export async function verifiedClaims(c: Ctx, tokens: SsoOrgToken[], person: string): Promise<AccessClaims[]> {
  if (tokens.length === 0) return [];
  let jwks;
  try {
    jwks = await c.deps.platformJwks();
  } catch {
    throw new PlatformKeysError("platform JWKS unavailable");
  }
  const now = c.deps.now();
  const out: AccessClaims[] = [];
  for (const t of tokens) {
    let claims: AccessClaims;
    try {
      claims = await verifyAccessToken(t.token, { jwks, issuer: platformIssuer(c.env), nowS: now });
    } catch (e) {
      log("platform token dropped", { org: t.org_id, reason: e instanceof TokenError ? e.reason : "error" });
      continue;
    }
    if (claims.kind !== "person" || claims.sub !== person || claims.org !== t.org_id) {
      log("platform token dropped", { org: t.org_id, reason: "not this person or org" });
      continue;
    }
    out.push(claims);
  }
  return out;
}

export function hasConnect(claims: AccessClaims): boolean {
  const products: readonly string[] = Array.isArray(claims.product) ? claims.product : [claims.product];
  return products.includes(CONNECT_PRODUCT);
}

/** 401 signed_out, clearing the session cookie (`cookie` false: the ConnectApp path, no cookie touched). */
export function signedOut(cookie = true): Response {
  return cookie ? json(401, { error: "signed_out" }, { "set-cookie": clearCookie() }) : json(401, { error: "signed_out" });
}

const byName = (a: ShowRow, b: ShowRow) => (a.name < b.name ? -1 : a.name > b.name ? 1 : a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

export async function me(req: Request, c: Ctx): Promise<Response> {
  const db = c.env.DB;
  const now = c.deps.now();
  const auth = authHeader(req);
  if (auth.kind === "bearer" || auth.kind === "other") return fail(401, "unauthorized");
  const viaCookie = auth.kind === "none";
  const signedOut_ = () => signedOut(viaCookie);
  const s = viaCookie ? await loadWebSession(req, db, now) : await loadAppSession(req, db, now);
  if (!s) return signedOut_();
  // Asked again at most once a minute while every cached token has >= 120 s left.
  const recent = now - s.refreshedAt < ME_REFRESH_S && s.payload.orgs.every((t) => t.exp - now >= CACHED_OK_S);
  const tokens = recent ? s.payload.orgs : await sessionTokens(c, s, "refresh");
  if (tokens === "signed_out") return signedOut_();
  if (tokens === "unavailable") return fail(503, "platform_unavailable");
  let claims: AccessClaims[];
  try {
    claims = (await verifiedClaims(c, tokens, s.person)).filter(hasConnect);
  } catch (e) {
    if (e instanceof PlatformKeysError) return fail(503, "platform_unavailable");
    throw e;
  }
  const byOrg = new Map(claims.map((cl) => [cl.org, cl]));
  const orgName = new Map(tokens.map((t) => [t.org_id, t.org_name]));
  const rows = (await myShowRows(db, s.person, [...byOrg.keys()])).filter((r) => {
    const cl = byOrg.get(r.org);
    return !!cl && (cl.shows === "*" || cl.shows.includes(r.id));
  });
  const states = new Map(rows.map((r) => [r.id, stateOf(r, now)]));
  const group = (st: MeShow["state"]) => rows.filter((r) => states.get(r.id) === st);
  const ordered = [
    ...group("live").sort(byName),
    ...group("scheduled").sort((a, b) => a.starts_at! - b.starts_at! || byName(a, b)),
    ...group("idle").sort(byName),
  ];
  const shows: MeShow[] = ordered.map((r) => {
    const state = states.get(r.id)!;
    return { id: r.id, name: r.name, org_name: orgName.get(r.org) ?? "", state, starts_at: state === "scheduled" ? r.starts_at : null, joinable: joinable(r, now) };
  });
  const body: Me = { person: { name: s.payload.person_name }, multi_org: new Set(rows.map((r) => r.org)).size > 1, shows };
  return json(200, body);
}
