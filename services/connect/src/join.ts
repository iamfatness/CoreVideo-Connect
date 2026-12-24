// POST /api/join {show} with `Authorization: Bearer <platform access token>`, and the placement
// answers both join endpoints share.

import { findJoinTarget } from "./db";
import { bearer, fail, HttpError, isObjectWith, json, readJson } from "./http";
import { normalizeProfileName } from "./names";
import { isNodeUrl, PlacerConfigError, type Placement, type Placer } from "./placer";
import { PERSON_PRODUCTS, TokenError, verifyAccessToken, type AccessClaims } from "./platform-verify";
import { mintJoinToken, SHOW_ID } from "./sign";
import { iceServers, type IceServer } from "./turn";
import type { Ctx } from "./index";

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
    claims = await verifyAccessToken(token, { jwks, issuer: c.env.PLATFORM_ISSUER, nowS: now });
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
