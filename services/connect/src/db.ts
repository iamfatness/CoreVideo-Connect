// D1 access. A show's whole model (row, channels, roles, members with their overrides, feeds, IFBs)
// is read in one batch (one transaction), so a snapshot is always consistent. Config writes are
// optimistic: the caller builds the complete next model from a snapshot at version v, resolves and
// validates it, and `writeModel` rewrites the show's rows in one batch where every statement carries
// the guard "shows.version is still v" and the last statement bumps the version (v -> v + 1, only
// where it is still v). A batch is one transaction: either the whole write lands on exactly the
// model it was validated against, or none of it does and the caller re-reads and tries again.

import type { ShowConfig } from "../../../web/src/protocol/ShowConfig";
import type { Assign, Channel, Feed, FeedAssign, Ifb, RoleId, RoleTemplate } from "./adminApi";
import { resolveMember, ROLE_IDS, type MemberRow, type Overrides } from "./roles";
import { parseMemberSettings } from "./validate";

export type ShowRow = {
  id: string;
  org: string;
  name: string;
  slug: string;
  archived: boolean;
  region: string;
  starts_at: number | null;
  ends_at: number | null;
  guest_slots: number;
  ifb_duck_db: number;
  version: number;
};

/**
 * invite: the Manage invite id (invited rows; kept on a person row carried over from it). email and
 * restored_at: invited rows only (the invite's email; when its settings were restored from parked).
 */
export type MemberRec = MemberRow & { invite: string | null; email: string | null; restored_at: number | null; overrides: Overrides; gone_at: number | null };

/** Settings of an invited row whose invite left the crew, kept under (show, email). Never in any config. */
export type ParkedRec = { email: string; role: RoleId | null; tally_pin: number | null; overrides: Overrides; parked_at: number };

/** Parked settings are purged this long after parking (90 days). */
export const PARK_TTL_S = 7_776_000;

export type Model = {
  row: ShowRow;
  channels: Channel[];
  roles: RoleTemplate[];
  members: MemberRec[];
  feeds: Feed[];
  ifbs: Ifb[];
  parked: ParkedRec[];
};

/** A model and facts about it that are not part of it. */
export type Snapshot = { model: Model; live: LiveRow | null };
export type LiveRow = { node_id: string; node_state: string; sessions_json: string };

type Raw = Record<string, unknown>;
const b = (v: unknown) => v === 1;
const nb = (v: unknown) => (v === null ? null : v === 1);

/** The show's model and its live placement, read in one transaction. Null when not enabled. */
export async function loadShow(db: D1Database, show: string): Promise<Snapshot | null> {
  const q = (sql: string) => db.prepare(sql).bind(show);
  const [s, ch, ro, ra, rf, ri, me, as, mf, mi, fe, ib, pk, lv] = await db.batch<Raw>([
    q("SELECT id, org, name, slug, archived, region, starts_at, ends_at, guest_slots, ifb_duck_db, version FROM shows WHERE id = ?1"),
    q("SELECT id, name, color FROM channels WHERE show_id = ?1 ORDER BY id"),
    q("SELECT id, controller, all_talk, feeds_all, ifbs_all FROM roles WHERE show_id = ?1"),
    q("SELECT role_id, channel_id, talk, listen, level_db, pan FROM role_assigns WHERE show_id = ?1 ORDER BY role_id, channel_id"),
    q("SELECT role_id, feed_id, level_db, pan FROM role_feeds WHERE show_id = ?1 ORDER BY role_id, feed_id"),
    q("SELECT role_id, ifb_id FROM role_ifbs WHERE show_id = ?1 ORDER BY role_id, ifb_id"),
    q("SELECT id, kind, person, name, role, tally_pin, controller, all_talk, gone_at, invite, email, restored_at FROM members WHERE show_id = ?1 ORDER BY id"),
    q("SELECT member_id, channel_id, talk, listen, level_db, pan FROM assigns WHERE show_id = ?1 ORDER BY member_id, channel_id"),
    q("SELECT member_id, feed_id, level_db, pan FROM member_feeds WHERE show_id = ?1 ORDER BY member_id, feed_id"),
    q("SELECT member_id, ifb_id, allow FROM member_ifbs WHERE show_id = ?1 ORDER BY member_id, ifb_id"),
    q("SELECT id, name, color, publisher FROM feeds WHERE show_id = ?1 ORDER BY id"),
    q("SELECT id, name, talent FROM ifbs WHERE show_id = ?1 ORDER BY id"),
    q("SELECT email, role, tally_pin, controller, all_talk, overrides, parked_at FROM parked_invited WHERE show_id = ?1 ORDER BY email"),
    q(`SELECT p.node_id, n.state AS node_state, n.last_sessions_json AS sessions_json
       FROM placements p JOIN nodes n ON n.id = p.node_id WHERE p.show_id = ?1 AND p.ended_at IS NULL`),
  ]);
  const r = s!.results[0];
  if (!r) return null;
  const row: ShowRow = {
    id: r.id as string,
    org: r.org as string,
    name: r.name as string,
    slug: r.slug as string,
    archived: b(r.archived),
    region: r.region as string,
    starts_at: r.starts_at as number | null,
    ends_at: r.ends_at as number | null,
    guest_slots: r.guest_slots as number,
    ifb_duck_db: r.ifb_duck_db as number,
    version: r.version as number,
  };
  const group = <T>(rows: Raw[], key: string, f: (x: Raw) => T) => {
    const m = new Map<string, T[]>();
    for (const x of rows) {
      const k = x[key] as string;
      const l = m.get(k) ?? [];
      l.push(f(x));
      m.set(k, l);
    }
    return m;
  };
  const assign = (x: Raw): Assign => ({ channel: x.channel_id as number, talk: b(x.talk), listen: b(x.listen), level_db: x.level_db as number, pan: x.pan as number });
  const feedAssign = (x: Raw): FeedAssign => ({ feed: x.feed_id as number, level_db: x.level_db as number, pan: x.pan as number });
  const rAssigns = group(ra!.results, "role_id", assign);
  const rFeeds = group(rf!.results, "role_id", feedAssign);
  const rIfbs = group(ri!.results, "role_id", (x) => x.ifb_id as number);
  const byRole = new Map(ro!.results.map((x) => [x.id as string, x]));
  const roles: RoleTemplate[] = ROLE_IDS.filter((id) => byRole.has(id)).map((id) => {
    const x = byRole.get(id)!;
    return {
      id,
      assigns: rAssigns.get(id) ?? [],
      feeds: b(x.feeds_all) ? "all" : (rFeeds.get(id) ?? []),
      ifbs: b(x.ifbs_all) ? "all" : (rIfbs.get(id) ?? []),
      controller: b(x.controller),
      all_talk: b(x.all_talk),
    };
  });
  const mAssigns = group(as!.results, "member_id", assign);
  const mFeeds = group(mf!.results, "member_id", feedAssign);
  const mIfbs = group(mi!.results, "member_id", (x) => ({ ifb: x.ifb_id as number, allow: b(x.allow) }));
  const members: MemberRec[] = me!.results.map((x) => {
    const id = x.id as string;
    return {
      id,
      kind: x.kind as MemberRec["kind"],
      person: x.person as string | null,
      invite: x.invite as string | null,
      email: x.email as string | null,
      restored_at: x.restored_at as number | null,
      name: x.name as string,
      role: x.role as RoleId | null,
      tally_pin: x.tally_pin as number | null,
      gone_at: x.gone_at as number | null,
      overrides: { assigns: mAssigns.get(id) ?? [], feeds: mFeeds.get(id) ?? [], ifbs: mIfbs.get(id) ?? [], controller: nb(x.controller), all_talk: nb(x.all_talk) },
    };
  });
  const model: Model = {
    row,
    channels: ch!.results.map((x) => ({ id: x.id as number, name: x.name as string, color: x.color as string })),
    roles,
    members,
    feeds: fe!.results.map((x) => ({ id: x.id as number, name: x.name as string, color: x.color as string, publisher: x.publisher as string })),
    ifbs: ib!.results.map((x) => ({ id: x.id as number, name: x.name as string, talent: x.talent as string })),
    parked: pk!.results.flatMap((x) => {
      const p = readParked(x);
      // An unreadable entry is left out (the next write of the show deletes it). Never log the email.
      if (!p) console.error(JSON.stringify({ msg: "parked settings unreadable", show }));
      return p ? [p] : [];
    }),
  };
  const l = lv!.results[0];
  return { model, live: l ? { node_id: l.node_id as string, node_state: l.node_state as string, sessions_json: l.sessions_json as string } : null };
}

/** A parked_invited row, its overrides checked as putMember checks them; null when unreadable. */
function readParked(x: Raw): ParkedRec | null {
  try {
    const o = JSON.parse(x.overrides as string) as Record<string, unknown>;
    const s = parseMemberSettings({
      member: "mb_aaaaaaaaaaaaaaaa",
      role: x.role,
      tally_pin: x.tally_pin,
      overrides: { assigns: o.assigns, feeds: o.feeds, ifbs: o.ifbs, controller: nb(x.controller), all_talk: nb(x.all_talk) },
    });
    return { email: x.email as string, role: s.role, tally_pin: s.tally_pin, overrides: s.overrides, parked_at: x.parked_at as number };
  } catch {
    return null;
  }
}

/**
 * The ShowConfig nodes read: every member (gone ones included) resolved from its role and overrides.
 * Invited rows are left out: they cannot join, publish a feed or be IFB talent.
 */
export function resolveConfig(m: Model): ShowConfig {
  return configOf(m, m.members.filter((x) => x.kind !== "invited"));
}

/** The placeholder person an invited row validates as (`p_` + the 16 characters after `mb_`). */
export const prospectivePerson = (member: string) => "p_" + member.slice(3);

/**
 * Every member, each invited row resolved as the person it would become (placeholder person), so a
 * carry-over can never produce an invalid config. For validation and the admin view only.
 */
export function prospectiveConfig(m: Model): ShowConfig {
  return configOf(
    m,
    m.members.map((x) => (x.kind === "invited" ? { ...x, kind: "person" as const, person: prospectivePerson(x.id) } : x)),
  );
}

function configOf(m: Model, members: MemberRec[]): ShowConfig {
  const roles = new Map(m.roles.map((r) => [r.id, r]));
  const show = { feeds: m.feeds, ifbs: m.ifbs };
  return {
    show: m.row.id,
    org: m.row.org,
    name: m.row.name,
    version: m.row.version,
    channels: m.channels,
    members: members.map((x) => resolveMember(x, x.role === null ? null : (roles.get(x.role) ?? null), x.overrides, show)),
    feeds: m.feeds,
    ifbs: m.ifbs,
    ifb_duck_db: m.row.ifb_duck_db,
    slug: m.row.slug,
  };
}

export async function showVersion(db: D1Database, show: string): Promise<number | null> {
  const r = await db.prepare("SELECT version FROM shows WHERE id = ?1").bind(show).first<{ version: number }>();
  return r ? r.version : null;
}

/**
 * SQL fragment: true while show ?1 still belongs to org ?3 and is at version ?2. Every guarded
 * statement binds ?1 (show), ?2 (version), ?3 (org) first, so a write that fires its guard (another
 * write landed, or the show is not that org's) changes no row at all, child rows included.
 */
const GUARD = "(SELECT version FROM shows WHERE id = ?1 AND org = ?3) = ?2";

// Child tables in delete order (dependents first); inserts run in the reverse order.
const CHILDREN = ["parked_invited", "member_ifbs", "member_feeds", "assigns", "role_ifbs", "role_feeds", "role_assigns", "ifbs", "feeds", "members", "roles", "channels"] as const;
const i = (v: boolean) => (v ? 1 : 0);
const ni = (v: boolean | null) => (v === null ? null : v ? 1 : 0);

/**
 * Creates the show at version 1 with its whole model, in one batch. The show insert has no
 * ON CONFLICT: when the id is taken it fails, and a failed statement rolls the whole batch back, so
 * a lost race writes nothing. False when the show already exists.
 */
export async function createModel(db: D1Database, m: Model): Promise<boolean> {
  const r = m.row;
  const insert = db
    .prepare(
      `INSERT INTO shows (id, org, name, slug, archived, region, starts_at, ends_at, guest_slots, ifb_duck_db, version)
       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1)`,
    )
    .bind(r.id, r.org, r.name, r.slug, i(r.archived), r.region, r.starts_at, r.ends_at, r.guest_slots, r.ifb_duck_db);
  try {
    await db.batch([insert, ...inserts(db, r.id, 1, r.org, m)]);
    return true;
  } catch (e) {
    if ((await showVersion(db, r.id)) !== null) return false;
    throw e;
  }
}

/**
 * Rewrites the show's model as one guarded batch: show fields, every child row, and revocation of
 * the guest links of members that are no longer guest_link members. True when it landed.
 */
export async function writeModel(db: D1Database, version: number, m: Model): Promise<boolean> {
  const r = m.row;
  const show = r.id;
  const guests = JSON.stringify(m.members.filter((x) => x.kind === "guest_link").map((x) => x.id));
  const stmts: D1PreparedStatement[] = [
    db
      .prepare(`UPDATE guest_links SET revoked = 1 WHERE show_id = ?1 AND revoked = 0 AND member_id NOT IN (SELECT value FROM json_each(?4)) AND ${GUARD}`)
      .bind(show, version, r.org, guests),
    ...CHILDREN.map((t) => db.prepare(`DELETE FROM ${t} WHERE show_id = ?1 AND ${GUARD}`).bind(show, version, r.org)),
    ...inserts(db, show, version, r.org, m),
    db
      .prepare(
        `UPDATE shows SET name = ?4, slug = ?5, archived = ?6, region = ?7, starts_at = ?8, ends_at = ?9, guest_slots = ?10, ifb_duck_db = ?11,
                version = version + 1
         WHERE id = ?1 AND version = ?2 AND org = ?3`,
      )
      .bind(show, version, r.org, r.name, r.slug, i(r.archived), r.region, r.starts_at, r.ends_at, r.guest_slots, r.ifb_duck_db),
  ];
  const results = await db.batch(stmts);
  return results[results.length - 1]!.meta.changes === 1;
}

/** INSERT ... SELECT FROM json_each(?4) WHERE GUARD for every child table (parents first). */
function inserts(db: D1Database, show: string, version: number, org: string, m: Model): D1PreparedStatement[] {
  const rows = {
    channels: m.channels.map((c) => [c.id, c.name, c.color]),
    roles: m.roles.map((r) => [r.id, i(r.controller), i(r.all_talk), i(r.feeds === "all"), i(r.ifbs === "all")]),
    members: m.members.map((x) => [x.id, x.kind, x.person, x.name, x.role, x.tally_pin, ni(x.overrides.controller), ni(x.overrides.all_talk), x.gone_at, x.invite, x.email, x.restored_at]),
    feeds: m.feeds.map((f) => [f.id, f.name, f.color, f.publisher]),
    ifbs: m.ifbs.map((x) => [x.id, x.name, x.talent]),
    role_assigns: m.roles.flatMap((r) => r.assigns.map((a) => [r.id, a.channel, i(a.talk), i(a.listen), a.level_db, a.pan])),
    role_feeds: m.roles.flatMap((r) => (r.feeds === "all" ? [] : r.feeds.map((f) => [r.id, f.feed, f.level_db, f.pan]))),
    role_ifbs: m.roles.flatMap((r) => (r.ifbs === "all" ? [] : r.ifbs.map((x) => [r.id, x]))),
    assigns: m.members.flatMap((x) => x.overrides.assigns.map((a) => [x.id, a.channel, i(a.talk), i(a.listen), a.level_db, a.pan])),
    member_feeds: m.members.flatMap((x) => x.overrides.feeds.map((f) => [x.id, f.feed, f.level_db, f.pan])),
    member_ifbs: m.members.flatMap((x) => x.overrides.ifbs.map((f) => [x.id, f.ifb, i(f.allow)])),
    parked_invited: m.parked.map((p) => [
      p.email,
      p.role,
      p.tally_pin,
      ni(p.overrides.controller),
      ni(p.overrides.all_talk),
      JSON.stringify({ assigns: p.overrides.assigns, feeds: p.overrides.feeds, ifbs: p.overrides.ifbs }),
      p.parked_at,
    ]),
  };
  const cols: Record<keyof typeof rows, string[]> = {
    channels: ["id", "name", "color"],
    roles: ["id", "controller", "all_talk", "feeds_all", "ifbs_all"],
    members: ["id", "kind", "person", "name", "role", "tally_pin", "controller", "all_talk", "gone_at", "invite", "email", "restored_at"],
    feeds: ["id", "name", "color", "publisher"],
    ifbs: ["id", "name", "talent"],
    role_assigns: ["role_id", "channel_id", "talk", "listen", "level_db", "pan"],
    role_feeds: ["role_id", "feed_id", "level_db", "pan"],
    role_ifbs: ["role_id", "ifb_id"],
    assigns: ["member_id", "channel_id", "talk", "listen", "level_db", "pan"],
    member_feeds: ["member_id", "feed_id", "level_db", "pan"],
    member_ifbs: ["member_id", "ifb_id", "allow"],
    parked_invited: ["email", "role", "tally_pin", "controller", "all_talk", "overrides", "parked_at"],
  };
  return [...CHILDREN]
    .reverse()
    .filter((t) => rows[t].length > 0)
    .map((t) => {
      const c = cols[t];
      const values = c.map((_, k) => `json_extract(value, '$[${k}]')`).join(", ");
      return db
        .prepare(`INSERT INTO ${t} (show_id, ${c.join(", ")}) SELECT ?1, ${values} FROM json_each(?4) WHERE ${GUARD}`)
        .bind(show, version, org, JSON.stringify(rows[t]));
    });
}

// ---- crew purge ----

/**
 * Deletes parked invited settings PARK_TTL_S after parking. Returns how many. No version bump (parked
 * settings are in no config); a write from an older snapshot may put an entry back, and the next
 * run purges it again.
 */
export async function purgeParked(db: D1Database, now: number): Promise<number> {
  const r = await db.prepare("DELETE FROM parked_invited WHERE parked_at <= ?1").bind(now - PARK_TTL_S).run();
  return r.meta.changes;
}

/** Shows with gone members and no live placement (their purge is due). */
export async function showsWithDuePurge(db: D1Database): Promise<string[]> {
  const r = await db
    .prepare(
      `SELECT DISTINCT m.show_id FROM members m
       WHERE m.gone_at IS NOT NULL AND NOT EXISTS (SELECT 1 FROM placements p WHERE p.show_id = m.show_id AND p.ended_at IS NULL)`,
    )
    .all<{ show_id: string }>();
  return r.results.map((x) => x.show_id);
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

/** Revokes a link of this show only. False when the show has no such link. */
export async function revokeLink(db: D1Database, show: string, id: string): Promise<boolean> {
  const r = await db.prepare("UPDATE guest_links SET revoked = 1 WHERE id = ?1 AND show_id = ?2").bind(id, show).run();
  return r.meta.changes === 1;
}

export type LinkRow = { id: string; member: string; expires_at: number; max_uses: number; uses: number; revoked: boolean };

/** The show's links, newest expiry first (never their codes: only hashes are stored). */
export async function listLinks(db: D1Database, show: string): Promise<LinkRow[]> {
  const r = await db
    .prepare("SELECT id, member_id, expires_at, max_uses, uses, revoked FROM guest_links WHERE show_id = ?1 ORDER BY expires_at DESC, id")
    .bind(show)
    .all<Raw>();
  return r.results.map((x) => ({ id: x.id as string, member: x.member_id as string, expires_at: x.expires_at as number, max_uses: x.max_uses as number, uses: x.uses as number, revoked: b(x.revoked) }));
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

/** Crew members counted in a reservation: present people (gone ones are leaving). */
const CREW_COUNT = "(SELECT count(*) FROM members p WHERE p.show_id = s.id AND p.kind = 'person' AND p.gone_at IS NULL)";

/**
 * A link by code hash, with its show; only while its member is still a guest_link member and the
 * show is not archived (an archived show refuses new joins).
 */
export function findLink(db: D1Database, hash: string): Promise<LinkJoin | null> {
  return db
    .prepare(
      `SELECT l.id, l.show_id, l.member_id, l.expires_at, l.max_uses, l.uses, l.revoked, s.org, s.guest_slots, ${CREW_COUNT} AS crew
       FROM guest_links l
       JOIN shows s ON s.id = l.show_id AND s.archived = 0
       JOIN members m ON m.show_id = l.show_id AND m.id = l.member_id AND m.kind = 'guest_link'
       WHERE l.code_hash = ?1`,
    )
    .bind(hash)
    .first<LinkJoin>();
}

/**
 * Counts one use, atomically: one conditional UPDATE, so concurrent joins can never take more than
 * `max_uses` between them. False when the link is used up, revoked, expired, its member gone, or
 * its show archived.
 */
export async function consumeLink(db: D1Database, id: string, now: number): Promise<boolean> {
  const r = await db
    .prepare(
      `UPDATE guest_links SET uses = uses + 1
       WHERE id = ?1 AND revoked = 0 AND expires_at > ?2 AND uses < max_uses
         AND EXISTS (SELECT 1 FROM members m WHERE m.show_id = guest_links.show_id AND m.id = guest_links.member_id AND m.kind = 'guest_link')
         AND EXISTS (SELECT 1 FROM shows s WHERE s.id = guest_links.show_id AND s.archived = 0)`,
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
 * guest_link member and its show not archived. Uses are not checked (a used-up link still
 * rejoins). Null otherwise.
 */
export function findRejoin(db: D1Database, codeHash: string, rejoinHash: string, now: number): Promise<(LinkJoin & { name: string }) | null> {
  return db
    .prepare(
      `SELECT l.id, l.show_id, l.member_id, l.expires_at, l.max_uses, l.uses, l.revoked, s.org, s.guest_slots, ${CREW_COUNT} AS crew, r.name
       FROM guest_rejoins r
       JOIN guest_links l ON l.id = r.link_id AND l.member_id = r.member_id
       JOIN shows s ON s.id = l.show_id AND s.archived = 0
       JOIN members m ON m.show_id = l.show_id AND m.id = l.member_id AND m.kind = 'guest_link'
       WHERE r.hash = ?2 AND l.code_hash = ?1 AND r.expires_at > ?3 AND l.revoked = 0 AND l.expires_at > ?3`,
    )
    .bind(codeHash, rejoinHash, now)
    .first<LinkJoin & { name: string }>();
}

// ---- signed-in join ----

export type JoinTarget = { org: string; guest_slots: number; crew: number; member: string | null; name: string | null };

/**
 * The show's org and reservation size, and the present member for platform person `person`, if
 * any. Null for an unknown or archived show. A gone member (left the crew mid-show) is no member.
 */
export function findJoinTarget(db: D1Database, show: string, person: string): Promise<JoinTarget | null> {
  return db
    .prepare(
      `SELECT s.org, s.guest_slots, ${CREW_COUNT} AS crew, m.id AS member, m.name AS name
       FROM shows s
       LEFT JOIN members m ON m.show_id = s.id AND m.kind = 'person' AND m.person = ?2 AND m.gone_at IS NULL
       WHERE s.id = ?1 AND s.archived = 0`,
    )
    .bind(show, person)
    .first<JoinTarget>();
}

/** Crew members (present) plus guest slots: what a show reserves on a node. */
export async function reservation(db: D1Database, show: string): Promise<number | null> {
  const r = await db.prepare(`SELECT s.guest_slots + ${CREW_COUNT} AS n FROM shows s WHERE s.id = ?1`).bind(show).first<{ n: number }>();
  return r ? r.n : null;
}

/**
 * A show for "Your shows" (src/web/me.ts, where it is exported as `ShowRow`; this file's ShowRow is
 * the full show model row). `live`: the show has a live placement. Times Unix seconds.
 */
export type MyShowRow = { id: string; org: string; name: string; starts_at: number | null; ends_at: number | null; live: 0 | 1 };

/**
 * The shows where `person` is a present person member (not gone), not archived, of an org in `orgs`
 * (the orgs the session holds a verified token for). The caller still applies each token's `shows`
 * allow-list and product, as personJoin does.
 */
export async function myShowRows(db: D1Database, person: string, orgs: string[]): Promise<MyShowRow[]> {
  if (orgs.length === 0) return [];
  const r = await db
    .prepare(
      `SELECT s.id, s.org, s.name, s.starts_at, s.ends_at,
              EXISTS (SELECT 1 FROM placements p WHERE p.show_id = s.id AND p.ended_at IS NULL) AS live
       FROM shows s
       JOIN members m ON m.show_id = s.id AND m.kind = 'person' AND m.person = ?1 AND m.gone_at IS NULL
       WHERE s.archived = 0 AND s.org IN (SELECT value FROM json_each(?2))`,
    )
    .bind(person, JSON.stringify(orgs))
    .all<MyShowRow>();
  return r.results;
}
