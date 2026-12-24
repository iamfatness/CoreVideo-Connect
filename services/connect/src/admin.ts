// Bootstrap admin (phase 0 only; replaced by org-admin sign-in in phase 1 and deleted then).
// Every route requires `Authorization: Bearer <ADMIN_KEY>` (constant-time, checked in index.ts
// before this module sees the request). Every config write builds the complete new ShowConfig,
// validates it (connect-proto rules + Worker rules), and lands as one version-guarded batch that
// bumps shows.version; a lost race is retried on a fresh snapshot.

import type { ShowConfig } from "../../../web/src/protocol/ShowConfig";
import { createShow, deleteMember, insertLink, loadShow, revokeLink, updateShow, writeChannels, writeMember, type Snapshot } from "./db";
import { codeHash, newGuestCode, newLinkId } from "./ids";
import { fail, HttpError, json, readJson } from "./http";
import { SHOW_ID } from "./sign";
import { LINK_ID, noV2Show, parseChannels, parseLinkRequest, parseMember, parseShowMeta, validateShowConfig } from "./validate";
import type { Ctx } from "./index";

const RETRIES = 5;

function showIdOr400(id: string): string {
  if (!SHOW_ID.test(id)) throw new HttpError(400, "show_id");
  return id;
}

/**
 * Applies `change` to a fresh snapshot until its guarded write lands. `change` returns the new
 * config (validated here) and the write to run, or a Response to answer with instead.
 */
async function configWrite(
  c: Ctx,
  show: string,
  change: (s: Snapshot) => Response | { next: ShowConfig; write: (version: number) => Promise<boolean> },
): Promise<Response> {
  for (let i = 0; i < RETRIES; i++) {
    const snap = await loadShow(c.env.DB, show);
    if (!snap) return fail(404, "not_found");
    const step = change(snap);
    if (step instanceof Response) return step;
    const problem = validateShowConfig(step.next);
    if (problem) return fail(400, problem);
    if (await step.write(snap.row.version)) return json(200, { version: snap.row.version + 1 });
  }
  return fail(409, "conflict");
}

export async function putShow(req: Request, rawId: string, c: Ctx): Promise<Response> {
  const id = showIdOr400(rawId);
  const meta = parseShowMeta(await readJson(req));
  const row = { id, ...meta };
  if (await createShow(c.env.DB, row)) {
    const problem = validateShowConfig({ show: id, org: meta.org, name: meta.name, version: 1, channels: [], members: [], ...noV2Show() });
    if (problem) throw new Error(`new show failed validation: ${problem}`);
    return json(200, { version: 1 });
  }
  return configWrite(c, id, (s) => {
    // A show never moves between organisations: that would hand its crew list to another org.
    if (s.row.org !== meta.org) return fail(409, "org_mismatch");
    return { next: { ...s.cfg, name: meta.name }, write: (v) => updateShow(c.env.DB, v, row) };
  });
}

export async function putChannels(req: Request, rawId: string, c: Ctx): Promise<Response> {
  const id = showIdOr400(rawId);
  const channels = parseChannels(await readJson(req));
  return configWrite(c, id, (s) => ({ next: { ...s.cfg, channels }, write: (v) => writeChannels(c.env.DB, id, v, channels) }));
}

export async function putMember(req: Request, rawId: string, mid: string, c: Ctx): Promise<Response> {
  const id = showIdOr400(rawId);
  const member = parseMember(mid, await readJson(req));
  return configWrite(c, id, (s) => {
    const others = s.cfg.members.filter((m) => m.id !== member.id);
    return { next: { ...s.cfg, members: [...others, member] }, write: (v) => writeMember(c.env.DB, id, v, member) };
  });
}

export async function removeMember(rawId: string, mid: string, c: Ctx): Promise<Response> {
  const id = showIdOr400(rawId);
  return configWrite(c, id, (s) => {
    if (!s.cfg.members.some((m) => m.id === mid)) return fail(404, "not_found");
    return { next: { ...s.cfg, members: s.cfg.members.filter((m) => m.id !== mid) }, write: (v) => deleteMember(c.env.DB, id, v, mid) };
  });
}

/** POST /api/admin/shows/:id/links {member, expires_at, max_uses} -> {id, code, url}. */
export async function createLink(req: Request, rawId: string, c: Ctx): Promise<Response> {
  const id = showIdOr400(rawId);
  const now = c.deps.now();
  const l = parseLinkRequest(await readJson(req), now);
  const code = newGuestCode();
  const linkId = newLinkId();
  // The member must exist in this show as a guest_link member, checked in the insert itself.
  const ok = await insertLink(c.env.DB, { id: linkId, code_hash: await codeHash(code), show: id, member: l.member, expires_at: l.expires_at, max_uses: l.max_uses });
  if (!ok) return fail(404, "not_found");
  // The code travels in the URL fragment, which browsers never send to a server or in Referer; the
  // web client reads location.hash and posts the code in a JSON body.
  const url = `${new URL(c.env.PUBLIC_ORIGIN).origin}/j#${code}`;
  return json(200, { id: linkId, code, url, expires_at: l.expires_at, max_uses: l.max_uses });
}

export async function deleteLink(id: string, c: Ctx): Promise<Response> {
  if (!LINK_ID.test(id)) return fail(404, "not_found");
  if (!(await revokeLink(c.env.DB, id))) return fail(404, "not_found");
  return json(200, { revoked: true });
}
