// POST /api/join {show} with `Authorization: Bearer <platform access token>`, or (no Authorization
// header) with the Connect web session cookie (signed-in joins plan decision 5), and the placement
// answers both join endpoints share.
//
// Session path: a live session, else 401 signed_out; Origin must equal PUBLIC_ORIGIN (403); the
// show's org is read (unknown or archived: 403 like every refusal); the session's token for that org
// is taken from the cache when every cached token has >= 120 s left, else after asking Manage (Manage
// down: cached tokens with >= 60 s left; none: 503 platform_unavailable; invalid_grant: session ended,
// 401); no token for the org yet: Manage is asked once; still none: 403. The token is verified with
// the platform JWKS (none: 503 platform_unavailable, the session path's one 503 code) and must name the session's person. A
// member who may join but whose show is not open by owner ruling 1 (src/web/me.ts joinable) gets 409
// not_open, before any placement is asked. Then personJoin, unchanged.
//
// App session path (phase 2 plan Task 5): `Authorization: ConnectApp <id>` is the native app's
// session (`kind = 'app'` rows only, never the cookie), checked exactly as the session path but
// without the Origin check: a header is not a browser-ambient credential, so it cannot be forged
// cross-site. No live app session: 401 signed_out (no cookie set). Any other scheme stays on the
// bearer path (401 unless a valid platform token).

import { findJoinTarget, type MyShowRow } from "./db";
import { bearer, fail, HttpError, isObjectWith, json, readJson } from "./http";
import { normalizeProfileName } from "./names";
import { isNodeUrl, PlacerConfigError, type Placement, type Placer } from "./placer";
import { PERSON_PRODUCTS, TokenError, verifyAccessToken, type AccessClaims } from "./platform-verify";
import { mintJoinToken, SHOW_ID } from "./sign";
import { iceServers, type IceServer } from "./turn";
import type { Ctx } from "./index";
import { hasConnect, joinable, PlatformKeysError, sessionTokensInfo, signedOut, verifiedClaims } from "./web/me";
import { platformIssuer } from "./web/platform";
import { authHeader, loadAppSession, loadWebSession, type WebSession } from "./web/session";

/** Name used when a stored member name normalizes to nothing (never from admin writes). */
const FALLBACK_NAME = "Member";

/** Asks the placer and refuses any answer outside the Placement contract (a placer bug is a 500). */
export async function placeChecked(placer: Placer, show: string, reservation: number): Promise<Placement> {
  const p = await placer.place(show, reservation);
  const ok =
    (p.state === "ready" && typeof p.node === "string" && isNodeUrl(p.node)) ||
    (p.state === "starting" && Number.isInteger(p.retry_after_s) && p.retry_after_s >= 1 && p.retry_after_s <= 300) ||
    p.state === "at_capacity";
  if (!ok) throw new PlacerConfigError("placer returned an invalid placement");
  return p;
}

/**
 * `ready` -> 200 {node, token, ice} (`ice`: RTCIceServer[], the node's TURN relay, src/turn.ts);
 * `starting` -> 202 {status, retry_after_s}; `at_capacity` -> 503.
 */
export function placementResponse(p: Placement, token?: string, ice?: IceServer[]): Response {
  switch (p.state) {
    case "ready":
      if (token === undefined || ice === undefined) throw new Error("ready placement without a token");
      return json(200, { node: p.node, token, ice });
    case "starting":
      return json(202, { status: "starting", retry_after_s: p.retry_after_s }, { "retry-after": String(p.retry_after_s) });
    case "at_capacity":
      return json(503, { status: "at_capacity" });
  }
}

export async function signedInJoin(req: Request, c: Ctx): Promise<Response> {
  const auth = authHeader(req);
  if (auth.kind === "none") return sessionJoin(req, c, "web");
  if (auth.kind === "app") return sessionJoin(req, c, "app");
  const token = bearer(req);
  if (token === null) return fail(401, "unauthorized");
  let jwks;
  try {
    jwks = await c.deps.platformJwks();
  } catch (e) {
    console.error(JSON.stringify({ msg: "platform JWKS unavailable", error: String(e) }));
    return fail(503, "platform_keys_unavailable");
  }
  const now = c.deps.now();
  let claims: AccessClaims;
  try {
    claims = await verifyAccessToken(token, { jwks, issuer: platformIssuer(c.env), nowS: now });
  } catch (e) {
    if (e instanceof TokenError) return fail(401, "unauthorized");
    throw e;
  }
  // Only people join. A machine token (Pro, Edge, Volt server) is also bound to a DPoP key this
  // endpoint does not check, so it is refused as a credential, not as a permission.
  if (claims.kind !== "person") return fail(401, "unauthorized");

  const body = await readJson(req, 1024);
  if (!isObjectWith(body, ["show"]) || typeof body.show !== "string" || !SHOW_ID.test(body.show)) throw new HttpError(400, "body");
  return personJoin(c, claims, body.show);
}

/**
 * Platform product a person needs to join a Connect show (seat counting: phase 6). Typed against
 * the vendored verifier's PERSON_PRODUCTS, so a re-copy that lost `connect` fails to compile
 * (a token carrying it would not verify at all).
 */
export const CONNECT_PRODUCT: (typeof PERSON_PRODUCTS)[number] = "connect";

/**
 * The join for verified person `claims` to `show`. One answer (403) for a token without the
 * `connect` product, an unknown or archived show, another org's show, a show outside the token's
 * `shows`, and a show the person is not (or no longer) a member of: no oracle for which shows exist.
 */
export async function personJoin(c: Ctx, claims: AccessClaims, show: string): Promise<Response> {
  const products: readonly string[] = Array.isArray(claims.product) ? claims.product : [claims.product];
  if (claims.kind !== "person" || !products.includes(CONNECT_PRODUCT)) return fail(403, "forbidden");
  const now = c.deps.now();
  const t = await findJoinTarget(c.env.DB, show, claims.sub);
  if (!t || t.org !== claims.org || !(claims.shows === "*" || claims.shows.includes(show)) || t.member === null) {
    return fail(403, "forbidden");
  }

  const placement = await placeChecked(c.deps.placer, show, t.crew + t.guest_slots);
  if (placement.state !== "ready") return placementResponse(placement);
  const name = normalizeProfileName(t.name ?? "") || FALLBACK_NAME;
  const joinToken = await mintJoinToken(c.key, { sub: t.member, show, org: t.org, name }, { now });
  return placementResponse(placement, joinToken, await iceServers(c.env, placement.node, t.member, now));
}

/**
 * POST /api/join with a Connect session: the web session cookie (no Authorization header; Origin must
 * be PUBLIC_ORIGIN) or the app session (`Authorization: ConnectApp`; no Origin check, no cookie).
 */
async function sessionJoin(req: Request, c: Ctx, kind: "web" | "app"): Promise<Response> {
  const db = c.env.DB;
  const now = c.deps.now();
  const viaCookie = kind === "web";
  const signedOut_ = () => signedOut(viaCookie);
  const s: WebSession | null = viaCookie ? await loadWebSession(req, db, now) : await loadAppSession(req, db, now);
  if (!s) return signedOut_();
  if (viaCookie && (!c.env.PUBLIC_ORIGIN || req.headers.get("origin") !== c.env.PUBLIC_ORIGIN)) return fail(403, "forbidden");
  const body = await readJson(req, 1024);
  if (!isObjectWith(body, ["show"]) || typeof body.show !== "string" || !SHOW_ID.test(body.show)) throw new HttpError(400, "body");
  const show = body.show;
  const row = await db
    .prepare(
      `SELECT s.id, s.org, s.name, s.starts_at, s.ends_at,
              EXISTS (SELECT 1 FROM placements p WHERE p.show_id = s.id AND p.ended_at IS NULL) AS live
       FROM shows s WHERE s.id = ?1 AND s.archived = 0`,
    )
    .bind(show)
    .first<MyShowRow>();
  if (!row) return fail(403, "forbidden");

  let got = await sessionTokensInfo(c, s, "cached-ok");
  if (got === "signed_out") return signedOut_();
  if (got === "unavailable") return fail(503, "platform_unavailable");
  let tok = got.tokens.find((t) => t.org_id === row.org);
  if (!tok && !got.refreshed) {
    // Added to this org after sign-in (Review Focus 4): ask Manage once.
    got = await sessionTokensInfo(c, s, "refresh");
    if (got === "signed_out") return signedOut_();
    if (got === "unavailable") return fail(503, "platform_unavailable");
    tok = got.tokens.find((t) => t.org_id === row.org);
  }
  if (!tok) return fail(403, "forbidden");

  let claims: AccessClaims | undefined;
  try {
    claims = (await verifiedClaims(c, [tok], s.person))[0];
  } catch (e) {
    if (e instanceof PlatformKeysError) return fail(503, "platform_unavailable");
    throw e;
  }
  if (!claims) return fail(403, "forbidden");

  // The member checks personJoin makes, so a show that is not open answers 409 only to its own crew.
  const t = await findJoinTarget(db, show, claims.sub);
  const member = !!t && t.org === claims.org && (claims.shows === "*" || claims.shows.includes(show)) && t.member !== null && hasConnect(claims);
  if (!member) return fail(403, "forbidden");
  if (!joinable(row, now)) return fail(409, "not_open");
  return personJoin(c, claims, show);
}
