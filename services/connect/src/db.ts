// D1 access. Reads of a whole show run as one batch (one transaction), so a config snapshot is
// always consistent. Config writes are optimistic: the caller validates the complete new config
// against a snapshot at version v, then every statement of the write carries the guard
// "shows.version is still v" and the batch ends with the version bump (version = v + 1 where
// version = v). A batch is one transaction, so either the whole write lands on exactly the config it
// was validated against, or none of it does and the caller re-reads and tries again.

import type { MemberConfig } from "../../../web/src/protocol/MemberConfig";
import type { ShowConfig } from "../../../web/src/protocol/ShowConfig";
import { noV2Member, noV2Show } from "./validate";

export type ShowRow = {
  id: string;
  org: string;
  name: string;
  region: string;
  starts_at: number | null;
  ends_at: number | null;
  guest_slots: number;
  version: number;
};

type ChannelRow = { id: number; name: string; color: string };
type MemberRow = { id: string; kind: "person" | "guest_link"; person: string | null; name: string };
type AssignRow = { member_id: string; channel_id: number; talk: number; listen: number; level_db: number; pan: number };

export type Snapshot = { row: ShowRow; cfg: ShowConfig };

/** The show and its full config, read in one transaction. Null when the show does not exist. */
export async function loadShow(db: D1Database, show: string): Promise<Snapshot | null> {
  const [s, ch, mem, asg] = await db.batch([
    db.prepare("SELECT id, org, name, region, starts_at, ends_at, guest_slots, version FROM shows WHERE id = ?1").bind(show),
    db.prepare("SELECT id, name, color FROM channels WHERE show_id = ?1 ORDER BY id").bind(show),
    db.prepare("SELECT id, kind, person, name FROM members WHERE show_id = ?1 ORDER BY id").bind(show),
    db.prepare("SELECT member_id, channel_id, talk, listen, level_db, pan FROM assigns WHERE show_id = ?1 ORDER BY member_id, channel_id").bind(show),
  ]);
  const row = (s!.results as ShowRow[])[0];
  if (!row) return null;
  const assigns = new Map<string, MemberConfig["assigns"]>();
  for (const a of asg!.results as AssignRow[]) {
    const list = assigns.get(a.member_id) ?? [];
    list.push({ channel: a.channel_id, talk: a.talk === 1, listen: a.listen === 1, level_db: a.level_db, pan: a.pan });
    assigns.set(a.member_id, list);
  }
  const cfg: ShowConfig = {
    show: row.id,
    org: row.org,
    name: row.name,
    version: row.version,
    channels: (ch!.results as ChannelRow[]).map((c) => ({ id: c.id, name: c.name, color: c.color })),
    members: (mem!.results as MemberRow[]).map((m) => ({ id: m.id, kind: m.kind, person: m.person, name: m.name, assigns: assigns.get(m.id) ?? [], ...noV2Member() })),
    ...noV2Show(),
  };
  return { row, cfg };
}

export async function showVersion(db: D1Database, show: string): Promise<number | null> {
  const r = await db.prepare("SELECT version FROM shows WHERE id = ?1").bind(show).first<{ version: number }>();
  return r ? r.version : null;
}

/** SQL fragment: true while show ?1 is still at version ?2. Every guarded statement binds ?1, ?2 first. */
const GUARD = "(SELECT version FROM shows WHERE id = ?1) = ?2";

/**
 * Runs `stmts` (each guarded with GUARD, binding show and version as ?1, ?2) and then the version
 * bump, in one batch. True when the write landed; false when another write got there first.
 */
async function guarded(db: D1Database, show: string, version: number, stmts: D1PreparedStatement[], bump?: D1PreparedStatement): Promise<boolean> {
  const last = bump ?? db.prepare("UPDATE shows SET version = version + 1 WHERE id = ?1 AND version = ?2").bind(show, version);
  const results = await db.batch([...stmts, last]);
  return results[results.length - 1]!.meta.changes === 1;
}

/** Creates a show at version 1. False when the id is taken. */
export async function createShow(db: D1Database, r: Omit<ShowRow, "version">): Promise<boolean> {
  const res = await db
    .prepare(
      "INSERT INTO shows (id, org, name, region, starts_at, ends_at, guest_slots, version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1) ON CONFLICT (id) DO NOTHING",
    )
    .bind(r.id, r.org, r.name, r.region, r.starts_at, r.ends_at, r.guest_slots)
    .run();
  return res.meta.changes === 1;
}

/** Updates show metadata (never `org`) as a guarded write. */
export function updateShow(db: D1Database, version: number, r: Omit<ShowRow, "version">): Promise<boolean> {
  const bump = db
    .prepare(
      "UPDATE shows SET name = ?3, region = ?4, starts_at = ?5, ends_at = ?6, guest_slots = ?7, version = version + 1 WHERE id = ?1 AND version = ?2 AND org = ?8",
    )
    .bind(r.id, version, r.name, r.region, r.starts_at, r.ends_at, r.guest_slots, r.org);
  return guarded(db, r.id, version, [], bump);
}

/** Replaces the channel list. Channels still assigned never reach here (validation refuses them). */
export function writeChannels(db: D1Database, show: string, version: number, channels: ShowConfig["channels"]): Promise<boolean> {
  const list = JSON.stringify(channels);
  return guarded(db, show, version, [
    db
      .prepare(`DELETE FROM channels WHERE show_id = ?1 AND ${GUARD} AND id NOT IN (SELECT json_extract(value, '$.id') FROM json_each(?3))`)
      .bind(show, version, list),
    db
      .prepare(
        `INSERT INTO channels (show_id, id, name, color)
         SELECT ?1, json_extract(value, '$.id'), json_extract(value, '$.name'), json_extract(value, '$.color') FROM json_each(?3) WHERE ${GUARD}
         ON CONFLICT (show_id, id) DO UPDATE SET name = excluded.name, color = excluded.color`,
      )
      .bind(show, version, list),
  ]);
}

/**
 * Creates or replaces one member and its assigns. A member that is not (or no longer) a guest_link
 * member has its guest links revoked in the same batch, so flipping its kind back later can never
 * revive an old code.
 */
export function writeMember(db: D1Database, show: string, version: number, m: MemberConfig): Promise<boolean> {
  const assigns = JSON.stringify(m.assigns);
  return guarded(db, show, version, [
    db
      .prepare(`UPDATE guest_links SET revoked = 1 WHERE show_id = ?1 AND member_id = ?3 AND ?4 != 'guest_link' AND revoked = 0 AND ${GUARD}`)
      .bind(show, version, m.id, m.kind),
    db.prepare(`DELETE FROM assigns WHERE show_id = ?1 AND member_id = ?3 AND ${GUARD}`).bind(show, version, m.id),
    db
      .prepare(
        `INSERT INTO members (show_id, id, kind, person, name) SELECT ?1, ?3, ?4, ?5, ?6 WHERE ${GUARD}
         ON CONFLICT (show_id, id) DO UPDATE SET kind = excluded.kind, person = excluded.person, name = excluded.name`,
      )
      .bind(show, version, m.id, m.kind, m.person, m.name),
    db
      .prepare(
        `INSERT INTO assigns (show_id, member_id, channel_id, talk, listen, level_db, pan)
         SELECT ?1, ?3, json_extract(value, '$.channel'), json_extract(value, '$.talk'), json_extract(value, '$.listen'),
                json_extract(value, '$.level_db'), json_extract(value, '$.pan')
         FROM json_each(?4) WHERE ${GUARD}`,
      )
      .bind(show, version, m.id, assigns),
  ]);
}

/** Deletes one member and its assigns, and revokes its guest links. */
export function deleteMember(db: D1Database, show: string, version: number, member: string): Promise<boolean> {
  return guarded(db, show, version, [
    db.prepare(`DELETE FROM assigns WHERE show_id = ?1 AND member_id = ?3 AND ${GUARD}`).bind(show, version, member),
    db.prepare(`UPDATE guest_links SET revoked = 1 WHERE show_id = ?1 AND member_id = ?3 AND ${GUARD}`).bind(show, version, member),
    db.prepare(`DELETE FROM members WHERE show_id = ?1 AND id = ?3 AND ${GUARD}`).bind(show, version, member),
  ]);
}

// ---- guest links ----

/** Inserts a link only if its member exists as a guest_link member of the show. */
export async function insertLink(
  db: D1Database,
  l: { id: string; code_hash: string; show: string; member: string; expires_at: number; max_uses: number },
): Promise<boolean> {
  const r = await db
    .prepare(
      `INSERT INTO guest_links (id, code_hash, show_id, member_id, expires_at, max_uses, uses, revoked)
       SELECT ?1, ?2, ?3, ?4, ?5, ?6, 0, 0
       WHERE EXISTS (SELECT 1 FROM members WHERE show_id = ?3 AND id = ?4 AND kind = 'guest_link')`,
    )
    .bind(l.id, l.code_hash, l.show, l.member, l.expires_at, l.max_uses)
    .run();
  return r.meta.changes === 1;
}

export async function revokeLink(db: D1Database, id: string): Promise<boolean> {
  const r = await db.prepare("UPDATE guest_links SET revoked = 1 WHERE id = ?1").bind(id).run();
  return r.meta.changes === 1;
}

export type LinkJoin = {
  id: string;
  show_id: string;
  member_id: string;
  expires_at: number;
  max_uses: number;
  uses: number;
  revoked: number;
  org: string;
  guest_slots: number;
  crew: number;
};

/** A link by code hash, with its show; only while its member is still a guest_link member. */
export function findLink(db: D1Database, hash: string): Promise<LinkJoin | null> {
  return db
    .prepare(
      `SELECT l.id, l.show_id, l.member_id, l.expires_at, l.max_uses, l.uses, l.revoked, s.org, s.guest_slots,
              (SELECT count(*) FROM members p WHERE p.show_id = l.show_id AND p.kind = 'person') AS crew
       FROM guest_links l
       JOIN shows s ON s.id = l.show_id
       JOIN members m ON m.show_id = l.show_id AND m.id = l.member_id AND m.kind = 'guest_link'
       WHERE l.code_hash = ?1`,
    )
    .bind(hash)
    .first<LinkJoin>();
}

/**
 * Counts one use, atomically: one conditional UPDATE, so concurrent joins can never take more than
 * `max_uses` between them. False when the link is used up, revoked, expired or its member gone.
 */
export async function consumeLink(db: D1Database, id: string, now: number): Promise<boolean> {
  const r = await db
    .prepare(
      `UPDATE guest_links SET uses = uses + 1
       WHERE id = ?1 AND revoked = 0 AND expires_at > ?2 AND uses < max_uses
         AND EXISTS (SELECT 1 FROM members m WHERE m.show_id = guest_links.show_id AND m.id = guest_links.member_id AND m.kind = 'guest_link')`,
    )
    .bind(id, now)
    .run();
  return r.meta.changes === 1;
}

/** How long a guest rejoin credential is honoured (seconds). */
export const REJOIN_TTL_S = 12 * 3600;

/**
 * Stores a rejoin credential's hash, bound to the link, member and normalized name, and drops
 * expired ones (housekeeping, same batch).
 */
export async function insertRejoin(db: D1Database, r: { hash: string; link: string; member: string; name: string; now: number }): Promise<void> {
  await db.batch([
    db.prepare("DELETE FROM guest_rejoins WHERE expires_at <= ?1").bind(r.now),
    db
      .prepare("INSERT INTO guest_rejoins (hash, link_id, member_id, name, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)")
      .bind(r.hash, r.link, r.member, r.name, r.now + REJOIN_TTL_S),
  ]);
}

/**
 * The link and bound name for a rejoin: the credential must belong to the link with this code hash,
 * be unexpired, and the link must be unrevoked and unexpired with its member still the same
 * guest_link member. Uses are not checked (a used-up link still rejoins). Null otherwise.
 */
export function findRejoin(db: D1Database, codeHash: string, rejoinHash: string, now: number): Promise<(LinkJoin & { name: string }) | null> {
  return db
    .prepare(
      `SELECT l.id, l.show_id, l.member_id, l.expires_at, l.max_uses, l.uses, l.revoked, s.org, s.guest_slots,
              (SELECT count(*) FROM members p WHERE p.show_id = l.show_id AND p.kind = 'person') AS crew,
              r.name
       FROM guest_rejoins r
       JOIN guest_links l ON l.id = r.link_id AND l.member_id = r.member_id
       JOIN shows s ON s.id = l.show_id
       JOIN members m ON m.show_id = l.show_id AND m.id = l.member_id AND m.kind = 'guest_link'
       WHERE r.hash = ?2 AND l.code_hash = ?1 AND r.expires_at > ?3 AND l.revoked = 0 AND l.expires_at > ?3`,
    )
    .bind(codeHash, rejoinHash, now)
    .first<LinkJoin & { name: string }>();
}

// ---- signed-in join ----

export type JoinTarget = { org: string; guest_slots: number; crew: number; member: string | null; name: string | null };

/** The show's org and reservation size, and the member for platform person `person`, if any. */
export function findJoinTarget(db: D1Database, show: string, person: string): Promise<JoinTarget | null> {
  return db
    .prepare(
      `SELECT s.org, s.guest_slots,
              (SELECT count(*) FROM members p WHERE p.show_id = s.id AND p.kind = 'person') AS crew,
              m.id AS member, m.name AS name
       FROM shows s
       LEFT JOIN members m ON m.show_id = s.id AND m.kind = 'person' AND m.person = ?2
       WHERE s.id = ?1`,
    )
    .bind(show, person)
    .first<JoinTarget>();
}
