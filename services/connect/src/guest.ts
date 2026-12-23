// POST /api/guest: join through a guest link. No other credential: the 128-bit code is the secret,
// compared only by its SHA-256. The code travels only in the JSON body, never in a URL path or
// query, because request URLs are logged (observability); links carry it in the fragment.
//
//   {code, name}    first join: counts one use (only on a 200) and returns {node, token, ice, rejoin}
//   {code, rejoin}  rejoin (reconnect, a draining node): the bound name is used, any `name` is
//                   ignored, no use is counted, and a used-up link still works while it is
//                   unrevoked and unexpired. Returns {node, token, ice}.
//
// `rejoin` is a 128-bit random credential bound to the link, member and normalized name for 12 h;
// only its SHA-256 is stored (guest_rejoins). An unknown, expired or foreign rejoin answers 404
// exactly like a bad code. 202 (starting) and 503 (at capacity) never consume or mint anything.

import { codeHash, GUEST_CODE, newGuestCode } from "./ids";
import { consumeLink, findLink, findRejoin, insertRejoin } from "./db";
import { fail, HttpError, isObjectWith, json, readJson } from "./http";
import { placementResponse, placeChecked } from "./join";
import { normalizeGuestName } from "./names";
import { mintJoinToken } from "./sign";
import { iceServers } from "./turn";
import type { Ctx } from "./index";

export async function guestJoin(req: Request, c: Ctx): Promise<Response> {
  const body = await readJson(req, 4096);
  if (!isObjectWith(body, ["code", "name", "rejoin"])) throw new HttpError(400, "body");
  const rawCode = body.code;
  if (typeof rawCode !== "string") throw new HttpError(400, "body");
  if ("rejoin" in body) return rejoin(body.rejoin, rawCode, c);
  if (rawCode.length > 64) return fail(404, "not_found");
  const name = normalizeGuestName(body.name);
  if (name === null) return fail(400, "name");

  const code = rawCode.toLowerCase();
  if (!GUEST_CODE.test(code)) return fail(404, "not_found");
  const hash = await codeHash(code);
  const now = c.deps.now();
  const link = await findLink(c.env.DB, hash);
  if (!link || link.revoked !== 0 || link.expires_at <= now) return fail(404, "not_found");
  if (link.uses >= link.max_uses) return fail(409, "used_up");

  // The use is counted only once a node is ready: a 202 (starting) or 503 leaves the link untouched.
  const placement = await placeChecked(c.deps.placer, link.show_id, link.crew + link.guest_slots);
  if (placement.state !== "ready") return placementResponse(placement);
  // Before the use is counted: a Worker that cannot mint TURN credentials (500) burns no use.
  const ice = await iceServers(c.env, placement.node, link.member_id, now);

  if (!(await consumeLink(c.env.DB, link.id, now))) {
    // Lost a race: decide between "gone" and "used up" from the current row.
    const again = await findLink(c.env.DB, hash);
    if (!again || again.revoked !== 0 || again.expires_at <= now) return fail(404, "not_found");
    return fail(409, "used_up");
  }
  const token = await mintJoinToken(c.key, { sub: link.member_id, show: link.show_id, org: link.org, name }, { now });
  const credential = newGuestCode();
  await insertRejoin(c.env.DB, { hash: await codeHash(credential), link: link.id, member: link.member_id, name, now });
  return json(200, { node: placement.node, token, ice, rejoin: credential });
}

async function rejoin(raw: unknown, rawCode: string, c: Ctx): Promise<Response> {
  if (typeof raw !== "string") throw new HttpError(400, "body");
  const code = rawCode.toLowerCase();
  // Shape first (no lookup): same 404 as an unknown code, so the answer says nothing about which
  // part was wrong.
  if (rawCode.length > 64 || raw.length > 64 || !GUEST_CODE.test(code) || !GUEST_CODE.test(raw)) return fail(404, "not_found");
  const now = c.deps.now();
  const link = await findRejoin(c.env.DB, await codeHash(code), await codeHash(raw), now);
  if (!link) return fail(404, "not_found");
  const placement = await placeChecked(c.deps.placer, link.show_id, link.crew + link.guest_slots);
  if (placement.state !== "ready") return placementResponse(placement);
  const token = await mintJoinToken(c.key, { sub: link.member_id, show: link.show_id, org: link.org, name: link.name }, { now });
  return placementResponse(placement, token, await iceServers(c.env, placement.node, link.member_id, now));
}
