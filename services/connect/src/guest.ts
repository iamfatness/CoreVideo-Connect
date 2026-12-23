// POST /api/guest {code, name}: join through a guest link. No other credential: the 128-bit code is
// the secret, compared only by its SHA-256. The code travels only in the JSON body, never in a URL
// path or query, because request URLs are logged (observability); links carry it in the fragment.

import { codeHash, GUEST_CODE } from "./ids";
import { consumeLink, findLink } from "./db";
import { fail, HttpError, isObjectWith, readJson } from "./http";
import { placementResponse, placeChecked } from "./join";
import { normalizeGuestName } from "./names";
import { mintJoinToken } from "./sign";
import { iceServers } from "./turn";
import type { Ctx } from "./index";

export async function guestJoin(req: Request, c: Ctx): Promise<Response> {
  const body = await readJson(req, 4096);
  if (!isObjectWith(body, ["code", "name"])) throw new HttpError(400, "body");
  const rawCode = body.code;
  if (typeof rawCode !== "string") throw new HttpError(400, "body");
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
  return placementResponse(placement, token, ice);
}
