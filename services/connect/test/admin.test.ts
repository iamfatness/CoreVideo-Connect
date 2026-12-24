import { env } from "cloudflare:test";
import { describe, expect, it, vi } from "vitest";
import { MAX_MEMBERS } from "../src/validate";
import { ADMIN, call, createLink, memberId, NODE, orgId, personId, post, put, seedShow, showId, testDeps } from "./helpers";

const version = async (show: string) =>
  (await env.DB.prepare("SELECT version FROM shows WHERE id = ?").bind(show).first<{ version: number }>())?.version;

const member = (over: Record<string, unknown> = {}) => ({
  kind: "guest_link",
  person: null,
  name: "Guest",
  assigns: [{ channel: 1, talk: true, listen: true, level_db: 0, pan: 0 }],
  ...over,
});

describe("admin auth", () => {
  it("admin_requires_admin_key_constant_time", async () => {
    const deps = testDeps();
    const show = showId();
    const body = { org: orgId(), name: "x" };
    const key = env.ADMIN_KEY;
    const spy = vi.spyOn(crypto.subtle, "timingSafeEqual");
    try {
      for (const headers of [
        {},
        { authorization: "" },
        { authorization: key },
        { authorization: `Basic ${key}` },
        { authorization: `Bearer ${key.slice(0, -1)}` },
        { authorization: `Bearer ${key}x` },
        { authorization: `Bearer ${key.slice(0, -1)}X` },
        { authorization: `Bearer ${key.toUpperCase()}` },
        { authorization: `Bearer  ${key}` },
        NODE,
      ]) {
        const res = await put(deps, `/api/admin/shows/${show}`, body, headers as Record<string, string>);
        expect(res.status, JSON.stringify(headers)).toBe(401);
      }
      // Every comparison is between equal-length SHA-256 digests, whatever the presented length.
      expect(spy.mock.calls.length).toBeGreaterThan(0);
      for (const [a, b] of spy.mock.calls) {
        expect((a as ArrayBuffer).byteLength).toBe(32);
        expect((b as ArrayBuffer).byteLength).toBe(32);
      }
    } finally {
      spy.mockRestore();
    }
    expect(await version(show)).toBeUndefined();
    expect((await put(deps, `/api/admin/shows/${show}`, body, ADMIN)).status).toBe(200);
  });

  it("short_or_missing_admin_key_disables_admin", async () => {
    const deps = testDeps();
    for (const ADMIN_KEY of ["", "short-key"]) {
      const res = await call(
        deps,
        `/api/admin/shows/${showId()}`,
        { method: "PUT", headers: { authorization: `Bearer ${ADMIN_KEY}`, "content-type": "application/json" }, body: "{}" },
        { ADMIN_KEY },
      );
      expect(res.status).toBe(500);
    }
  });

  it("every_admin_route_requires_the_key", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const routes: [string, string][] = [
      ["PUT", `/api/admin/shows/${s.show}`],
      ["PUT", `/api/admin/shows/${s.show}/channels`],
      ["PUT", `/api/admin/shows/${s.show}/members/${s.guest}`],
      ["DELETE", `/api/admin/shows/${s.show}/members/${s.guest}`],
      ["POST", `/api/admin/shows/${s.show}/links`],
      ["DELETE", `/api/admin/links/${link.id}`],
    ];
    for (const [method, path] of routes) {
      const res = await call(deps, path, { method, headers: { authorization: "Bearer wrong", "content-type": "application/json" }, body: method === "DELETE" ? undefined : "{}" });
      expect(res.status, `${method} ${path}`).toBe(401);
    }
    expect(await version(s.show)).toBe(4);
  });
});

describe("admin writes", () => {
  it("admin_write_bumps_version", async () => {
    const deps = testDeps();
    const show = showId();
    const org = orgId();
    expect((await put(deps, `/api/admin/shows/${show}`, { org, name: "One" })).status).toBe(200);
    expect(await version(show)).toBe(1);
    expect((await put(deps, `/api/admin/shows/${show}`, { org, name: "Two" })).status).toBe(200);
    expect(await version(show)).toBe(2);
    expect((await put(deps, `/api/admin/shows/${show}/channels`, [{ id: 1, name: "PL", color: "#AABBCC" }])).status).toBe(200);
    expect(await version(show)).toBe(3);
    const m = memberId();
    expect((await put(deps, `/api/admin/shows/${show}/members/${m}`, member())).status).toBe(200);
    expect(await version(show)).toBe(4);
    expect((await call(deps, `/api/admin/shows/${show}/members/${m}`, { method: "DELETE", headers: ADMIN })).status).toBe(200);
    expect(await version(show)).toBe(5);
    const row = await env.DB.prepare("SELECT * FROM shows WHERE id = ?").bind(show).first();
    expect(row).toMatchObject({ org, name: "Two", region: "us-east-1", guest_slots: 5, starts_at: null, ends_at: null });
    const ch = await env.DB.prepare("SELECT color FROM channels WHERE show_id = ?").bind(show).first<{ color: string }>();
    expect(ch!.color).toBe("#aabbcc");
  });

  it("rejected_write_does_not_bump_version", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const v = await version(s.show);
    expect((await put(deps, `/api/admin/shows/${s.show}/channels`, [{ id: 129, name: "x", color: "#000000" }])).status).toBe(400);
    expect(await version(s.show)).toBe(v);
  });

  it("admin_rejects_invalid_config", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const ch = (over: Record<string, unknown>) => [{ id: 1, name: "PL", color: "#000000", ...over }];
    const badChannels: [string, unknown][] = [
      ["channel 129", ch({ id: 129 })],
      ["channel 0", ch({ id: 0 })],
      ["channel 1.5", ch({ id: 1.5 })],
      ["duplicate channel", [...ch({}), ...ch({})]],
      ["129 channels", Array.from({ length: 129 }, (_, i) => ({ id: (i % 128) + 1, name: "c", color: "#000000" }))],
      ["bad colour", ch({ color: "red" })],
      ["short colour", ch({ color: "#fff" })],
      ["empty name", ch({ name: " " })],
      ["long name", ch({ name: "x".repeat(41) })],
      ["unknown field", ch({ extra: 1 })],
      ["not array", { id: 1 }],
      // Channel 1 and 2 are assigned in the seeded show: dropping one leaves an assign dangling.
      ["drop assigned channel", [{ id: 1, name: "PL", color: "#000000" }]],
    ];
    for (const [what, body] of badChannels) {
      const res = await put(deps, `/api/admin/shows/${s.show}/channels`, body);
      expect(res.status, what).toBe(400);
    }
    const a = (over: Record<string, unknown>) => member({ assigns: [{ channel: 1, talk: true, listen: true, level_db: 0, pan: 0, ...over }] });
    const badMembers: [string, unknown][] = [
      ["assign to missing channel", a({ channel: 9 })],
      ["level above 6", a({ level_db: 6.01 })],
      ["level below -60", a({ level_db: -60.5 })],
      ["pan above 1", a({ pan: 1.01 })],
      ["pan below -1", a({ pan: -1.01 })],
      ["level string", a({ level_db: "0" })],
      ["talk not bool", a({ talk: 1 })],
      ["duplicate assign channel", member({ assigns: [a({}).assigns[0], a({}).assigns[0]] })],
      ["guest with person", member({ person: "p_" + "A".repeat(16) })],
      ["person without person id", member({ kind: "person", person: null })],
      ["bad person id", member({ kind: "person", person: "u_123" })],
      ["bad kind", member({ kind: "admin" })],
      ["empty name", member({ name: "\u200b" })],
      ["unknown field", member({ role: "x" })],
      ["body id mismatch", member({ id: memberId() })],
    ];
    for (const [what, body] of badMembers) {
      const res = await put(deps, `/api/admin/shows/${s.show}/members/${memberId()}`, body);
      expect(res.status, what).toBe(400);
    }
    // Non-finite numbers cannot arrive as JSON, but 1e999 parses to Infinity.
    const inf = await call(deps, `/api/admin/shows/${s.show}/members/${memberId()}`, {
      method: "PUT",
      headers: { ...ADMIN, "content-type": "application/json" },
      body: `{"kind":"guest_link","person":null,"name":"G","assigns":[{"channel":1,"talk":true,"listen":true,"level_db":1e999,"pan":0}]}`,
    });
    expect(inf.status).toBe(400);
    // Bad member id in the path.
    for (const mid of ["mb_short", "mb_ABCDEFGHIJKLMNOP", "mb_abcdefghijklmno1", "xx_abcdefghijklmnop"]) {
      expect((await put(deps, `/api/admin/shows/${s.show}/members/${mid}`, member())).status, mid).toBe(400);
    }
  });

  it("same_person_twice_in_a_show_rejected", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const res = await put(deps, `/api/admin/shows/${s.show}/members/${memberId()}`, member({ kind: "person", person: s.person }));
    expect(res.status).toBe(400);
  });

  it("member_count_capped_at_max_members", async () => {
    const deps = testDeps();
    const s = await seedShow(deps); // 2 members
    const ids = Array.from({ length: MAX_MEMBERS - 2 }, () => memberId());
    for (const id of ids) expect((await put(deps, `/api/admin/shows/${s.show}/members/${id}`, member())).status).toBe(200);
    expect((await put(deps, `/api/admin/shows/${s.show}/members/${memberId()}`, member())).status).toBe(400);
    // Updating an existing member at the cap is still allowed.
    expect((await put(deps, `/api/admin/shows/${s.show}/members/${ids[0]}`, member({ name: "Renamed" }))).status).toBe(200);
  });

  it("128_channels_allowed", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const all = Array.from({ length: 128 }, (_, i) => ({ id: i + 1, name: `C${i + 1}`, color: "#123456" }));
    expect((await put(deps, `/api/admin/shows/${s.show}/channels`, all)).status).toBe(200);
  });

  it("show_meta_validated", async () => {
    const deps = testDeps();
    const org = orgId();
    const bad: [string, string, unknown][] = [
      ["bad show id", "s_short", { org, name: "x" }],
      ["bad org", showId(), { org: "org1", name: "x" }],
      ["no name", showId(), { org }],
      ["bad region", showId(), { org, name: "x", region: "Mars" }],
      ["ends before start", showId(), { org, name: "x", starts_at: 100, ends_at: 50 }],
      ["float time", showId(), { org, name: "x", starts_at: 1.5 }],
      ["guest slots 101", showId(), { org, name: "x", guest_slots: 101 }],
      ["unknown field", showId(), { org, name: "x", version: 9 }],
    ];
    for (const [what, id, body] of bad) {
      expect((await put(deps, `/api/admin/shows/${id}`, body)).status, what).toBe(400);
    }
    const id = showId();
    expect((await put(deps, `/api/admin/shows/${id}`, { org, name: "x", region: "eu-west-2", starts_at: 10, ends_at: 20, guest_slots: 0 })).status).toBe(200);
  });

  it("show_org_cannot_change", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const res = await put(deps, `/api/admin/shows/${s.show}`, { org: orgId(), name: "Stolen" });
    expect(res.status).toBe(409);
    expect(await version(s.show)).toBe(4);
  });

  it("writes_to_unknown_show_404", async () => {
    const deps = testDeps();
    const show = showId();
    expect((await put(deps, `/api/admin/shows/${show}/channels`, [])).status).toBe(404);
    expect((await put(deps, `/api/admin/shows/${show}/members/${memberId()}`, member({ assigns: [] }))).status).toBe(404);
    expect((await call(deps, `/api/admin/shows/${show}/members/${memberId()}`, { method: "DELETE", headers: ADMIN })).status).toBe(404);
  });

  it("delete_unknown_member_404", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    expect((await call(deps, `/api/admin/shows/${s.show}/members/${memberId()}`, { method: "DELETE", headers: ADMIN })).status).toBe(404);
    expect(await version(s.show)).toBe(4);
  });

  it("concurrent_writes_never_combine_into_invalid_config", async () => {
    // Removing channel 3 races assigning a member to channel 3: whatever the interleaving, the
    // stored config must validate (no assign to a missing channel).
    for (let round = 0; round < 5; round++) {
      const deps = testDeps();
      const s = await seedShow(deps);
      const three = [
        { id: 1, name: "A", color: "#000000" },
        { id: 2, name: "B", color: "#000000" },
        { id: 3, name: "C", color: "#000000" },
      ];
      expect((await put(deps, `/api/admin/shows/${s.show}/channels`, three)).status).toBe(200);
      const m = memberId();
      const [drop, assign] = await Promise.all([
        put(deps, `/api/admin/shows/${s.show}/channels`, three.slice(0, 2)),
        put(deps, `/api/admin/shows/${s.show}/members/${m}`, member({ assigns: [{ channel: 3, talk: true, listen: true, level_db: 0, pan: 0 }] })),
      ]);
      expect([drop.status, assign.status].every((c) => [200, 400, 409].includes(c))).toBe(true);
      const cfg = (await (await call(deps, `/internal/shows/${s.show}/config`, { headers: NODE })).json()) as {
        channels: { id: number }[];
        members: { assigns: { channel: number }[] }[];
      };
      const ids = new Set(cfg.channels.map((c) => c.id));
      for (const mm of cfg.members) for (const a of mm.assigns) expect(ids.has(a.channel)).toBe(true);
    }
  });
});

describe("admin links", () => {
  it("code_hash_only_stored", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const row = await env.DB.prepare("SELECT * FROM guest_links WHERE id = ?").bind(link.id).first<Record<string, unknown>>();
    expect(row).not.toBeNull();
    const dump = JSON.stringify(row);
    expect(dump).not.toContain(link.code);
    expect(dump.toLowerCase()).not.toContain(link.code.toLowerCase());
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(link.code)));
    expect(row!.code_hash).toBe([...digest].map((b) => b.toString(16).padStart(2, "0")).join(""));
    // No other table holds it either.
    const tables = await env.DB.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_cf_%' AND name != 'd1_migrations'").all<{ name: string }>();
    for (const { name } of tables.results) {
      const all = await env.DB.prepare(`SELECT * FROM ${name}`).all();
      expect(JSON.stringify(all.results), name).not.toContain(link.code);
    }
  });

  it("codes_are_128_bit_random", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const codes = new Set<string>();
    for (let i = 0; i < 10; i++) codes.add((await createLink(deps, s)).code);
    expect(codes.size).toBe(10);
    for (const c of codes) expect(c).toMatch(/^[a-z2-7]{25}[aeimquy4]$/); // 128 bits: last char carries 3 bits
  });

  it("link_validation", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const now = deps.clock.now;
    const bad: [string, unknown][] = [
      ["person member", { member: s.crew, expires_at: now + 60, max_uses: 1 }],
      ["unknown member", { member: memberId(), expires_at: now + 60, max_uses: 1 }],
      ["past expiry", { member: s.guest, expires_at: now, max_uses: 1 }],
      ["expiry too far", { member: s.guest, expires_at: now + 401 * 86400, max_uses: 1 }],
      ["zero uses", { member: s.guest, expires_at: now + 60, max_uses: 0 }],
      ["too many uses", { member: s.guest, expires_at: now + 60, max_uses: 1001 }],
      ["float uses", { member: s.guest, expires_at: now + 60, max_uses: 1.5 }],
      ["unknown field", { member: s.guest, expires_at: now + 60, max_uses: 1, uses: -5 }],
    ];
    for (const [what, body] of bad) {
      const res = await post(deps, `/api/admin/shows/${s.show}/links`, body, ADMIN);
      expect([400, 404], what).toContain(res.status);
    }
    expect((await post(deps, `/api/admin/shows/${showId()}/links`, { member: s.guest, expires_at: now + 60, max_uses: 1 }, ADMIN)).status).toBe(404);
  });

  it("member_leaving_guest_link_kind_revokes_its_links", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const asPerson = { kind: "person", person: personId(), name: "Now crew", assigns: [] };
    expect((await put(deps, `/api/admin/shows/${s.show}/members/${s.guest}`, asPerson)).status).toBe(200);
    const row = await env.DB.prepare("SELECT revoked FROM guest_links WHERE id = ?").bind(link.id).first<{ revoked: number }>();
    expect(row!.revoked).toBe(1);
    // Flipping back does not revive the old code.
    expect((await put(deps, `/api/admin/shows/${s.show}/members/${s.guest}`, member({ assigns: [] }))).status).toBe(200);
    expect((await post(deps, "/api/guest", { code: link.code, name: "A" })).status).toBe(404);
    // A guest_link member staying guest_link keeps its links.
    const keep = await createLink(deps, s);
    expect((await put(deps, `/api/admin/shows/${s.show}/members/${s.guest}`, member({ name: "Renamed", assigns: [] }))).status).toBe(200);
    expect((await post(deps, "/api/guest", { code: keep.code, name: "A" })).status).toBe(200);
  });

  it("admin_rejects_invisible_names", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    expect((await put(deps, `/api/admin/shows/${s.show}/members/${memberId()}`, member({ name: "\u3164" }))).status).toBe(400);
    expect((await put(deps, `/api/admin/shows/${s.show}/channels`, [{ id: 1, name: "\u200d", color: "#000000" }])).status).toBe(400);
  });

  it("revoke_unknown_link_404", async () => {
    const deps = testDeps();
    expect((await call(deps, `/api/admin/links/gl_abcdefghijklmnop`, { method: "DELETE", headers: ADMIN })).status).toBe(404);
    expect((await call(deps, `/api/admin/links/nonsense`, { method: "DELETE", headers: ADMIN })).status).toBe(404);
  });

  it("link_of_another_show_member_rejected", async () => {
    const deps = testDeps();
    const a = await seedShow(deps);
    const b = await seedShow(deps);
    const res = await post(deps, `/api/admin/shows/${a.show}/links`, { member: b.guest, expires_at: deps.clock.now + 60, max_uses: 1 }, ADMIN);
    expect(res.status).toBe(404);
  });
});
