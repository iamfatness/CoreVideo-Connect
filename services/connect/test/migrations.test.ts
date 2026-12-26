// Migrations on a populated database (MIGRATE_DB: a second, empty D1 used only here). A table
// rebuild must keep every row, and every child row must still reference a member.

import { applyD1Migrations, env } from "cloudflare:test";
import { describe, expect, it } from "vitest";

const MEMBER_COLS = "show_id, id, kind, person, name, role, tally_pin, controller, all_talk, gone_at";
const TABLES = ["shows", "channels", "members", "assigns", "member_feeds", "member_ifbs", "feeds", "ifbs", "guest_links"] as const;

describe("migrations", () => {
  it("migration_0007_keeps_every_row_on_a_populated_db", async () => {
    const db = env.MIGRATE_DB;
    const all = env.TEST_MIGRATIONS;
    expect(all[6]?.name).toBe("0007_invited_members.sql");
    await applyD1Migrations(db, all.slice(0, 6));
    const S = "s_" + "M".repeat(16);
    const [P, G, X] = ["mb_" + "a".repeat(16), "mb_" + "b".repeat(16), "mb_" + "c".repeat(16)];
    await db.batch([
      db
        .prepare("INSERT INTO shows (id, org, name, slug, archived, region, starts_at, ends_at, guest_slots, ifb_duck_db, version) VALUES (?1, ?2, 'Show', 'show', 0, 'us-east-1', NULL, NULL, 5, -12, 3)")
        .bind(S, "o_" + "O".repeat(16)),
      db.prepare("INSERT INTO channels (show_id, id, name, color) VALUES (?1, 1, 'PL', '#ff0000'), (?1, 2, 'Cam', '#00ff00')").bind(S),
      db
        .prepare(
          `INSERT INTO members (${MEMBER_COLS}) VALUES
           (?1, ?2, 'person', ?5, 'Director', 'producer', 12, 1, NULL, NULL),
           (?1, ?3, 'guest_link', NULL, 'Guest', 'talent', NULL, NULL, 0, NULL),
           (?1, ?4, 'person', ?6, 'Gone', NULL, NULL, NULL, NULL, 1900000000)`,
        )
        .bind(S, P, G, X, "p_" + "P".repeat(16), "p_" + "Q".repeat(16)),
      db.prepare("INSERT INTO feeds (show_id, id, name, color, publisher) VALUES (?1, 1, 'Program', '#0000ff', ?2)").bind(S, P),
      db.prepare("INSERT INTO ifbs (show_id, id, name, talent) VALUES (?1, 1, 'Host', ?2)").bind(S, G),
      db
        .prepare("INSERT INTO assigns (show_id, member_id, channel_id, talk, listen, level_db, pan) VALUES (?1, ?2, 1, 1, 1, 0, 0), (?1, ?3, 2, 1, 0, -6, 0.5), (?1, ?4, 1, 0, 1, 0, 0)")
        .bind(S, P, G, X),
      db.prepare("INSERT INTO member_feeds (show_id, member_id, feed_id, level_db, pan) VALUES (?1, ?2, 1, -3, 0)").bind(S, G),
      db.prepare("INSERT INTO member_ifbs (show_id, member_id, ifb_id, allow) VALUES (?1, ?2, 1, 1)").bind(S, P),
      db.prepare("INSERT INTO guest_links (id, code_hash, show_id, member_id, expires_at, max_uses) VALUES (?3, 'h', ?1, ?2, 1900000000, 3)").bind(S, G, "gl_" + "a".repeat(16)),
    ]);
    const count = async (t: string) => (await db.prepare(`SELECT count(*) AS n FROM ${t}`).first<{ n: number }>())!.n;
    const counts = async () => Object.fromEntries(await Promise.all(TABLES.map(async (t) => [t, await count(t)])));
    const rows = async () => (await db.prepare(`SELECT ${MEMBER_COLS} FROM members ORDER BY id`).all()).results;
    const indexSql = async () =>
      (await db.prepare("SELECT name, sql FROM sqlite_master WHERE type = 'index' AND name IN ('members_person', 'members_gone') ORDER BY name").all()).results;
    const indexesBefore = await indexSql();
    expect(indexesBefore).toHaveLength(2);
    const before = await counts();
    const membersBefore = await rows();
    expect(before).toEqual({ shows: 1, channels: 2, members: 3, assigns: 3, member_feeds: 1, member_ifbs: 1, feeds: 1, ifbs: 1, guest_links: 1 });

    await applyD1Migrations(db, [all[6]!]);

    expect(await counts()).toEqual(before);
    expect(await rows()).toEqual(membersBefore);
    const added = (await db.prepare("SELECT invite, email, restored_at FROM members").all()).results;
    expect(added.every((r) => r.invite === null && r.email === null && r.restored_at === null)).toBe(true);
    expect((await db.prepare("PRAGMA foreign_key_check").all()).results).toEqual([]);
    const names = async (type: string) => (await db.prepare("SELECT name FROM sqlite_master WHERE type = ?1").bind(type).all<{ name: string }>()).results.map((r) => r.name);
    const tables = await names("table");
    expect(tables).not.toContain("members_old");
    expect(tables).toContain("parked_invited");
    expect(await count("parked_invited")).toBe(0);
    expect(await names("index")).toEqual(expect.arrayContaining(["members_person", "members_invite", "members_gone"]));
    // The 0005 indexes come back exactly as 0005 wrote them.
    expect(await indexSql()).toEqual(indexesBefore);
  });

  it("migration_0009_keeps_web_sessions_and_logins_as_web", async () => {
    const db = env.MIGRATE_DB;
    const all = env.TEST_MIGRATIONS;
    expect(all[8]?.name).toBe("0009_app_sessions.sql");
    // Brings MIGRATE_DB to 0008 (applyD1Migrations skips what is already applied).
    await applyD1Migrations(db, all.slice(0, 8));
    await db.batch([
      db.prepare("INSERT INTO web_logins (state_hash, verifier, expires_at) VALUES ('h1', 'v', 1900000600)"),
      db.prepare("INSERT INTO web_sessions (id_hash, person, sealed, created_at, last_seen_at, expires_at, refreshed_at) VALUES ('s1', 'p_x', 'blob', 1, 2, 3, 4)"),
    ]);
    await applyD1Migrations(db, [all[8]!]);
    expect((await db.prepare("SELECT state_hash, verifier, expires_at, app FROM web_logins WHERE state_hash = 'h1'").first())).toEqual({ state_hash: "h1", verifier: "v", expires_at: 1900000600, app: null });
    expect(await db.prepare("SELECT id_hash, person, sealed, created_at, last_seen_at, expires_at, refreshed_at, kind FROM web_sessions WHERE id_hash = 's1'").first()).toEqual({
      id_hash: "s1",
      person: "p_x",
      sealed: "blob",
      created_at: 1,
      last_seen_at: 2,
      expires_at: 3,
      refreshed_at: 4,
      kind: "web",
    });
    await expect(db.prepare("INSERT INTO web_sessions (id_hash, person, sealed, created_at, last_seen_at, expires_at, refreshed_at, kind) VALUES ('s2', 'p', 'b', 1, 1, 1, 1, 'other')").run()).rejects.toThrow();
    expect(await db.prepare("SELECT count(*) AS n FROM app_codes").first()).toEqual({ n: 0 });
  });
});
