// Show writes through the ConnectAdmin operations (the config-write cases of the deleted phase 0
// admin API, now on the Manage-owned model): every write validates the whole resolved ShowConfig
// and lands as one version-guarded batch; removed channels, feeds and IFBs take their references
// with them; a link or member of another show is never reachable.

import { env } from "cloudflare:test";
import { describe, expect, it, vi } from "vitest";
import type { Assign, Feed, Ifb, MemberSettings } from "../src/adminApi";
import { loadShow, prospectiveConfig, purgeParked, resolveConfig, writeModel } from "../src/db";
import { SEED_ROLES } from "../src/roles";
import { validateShowConfig } from "../src/validate";
import type { ShowConfig } from "../../../web/src/protocol/ShowConfig";
import { call, caller, createLink, memberId, NO_OVERRIDES, NODE, ops, orgId, personId, platformShow, post, seedShow, SETTINGS, showId, T0, testDeps, value } from "./helpers";

const version = async (show: string) => (await env.DB.prepare("SELECT version FROM shows WHERE id = ?").bind(show).first<{ version: number }>())?.version;
const config = async (show: string) => (await (await call(testDeps(), `/internal/shows/${show}/config`, { headers: NODE })).json()) as ShowConfig;
const A = (channel: number, over: Partial<Assign> = {}): Assign => ({ channel, talk: true, listen: true, level_db: 0, pan: 0, ...over });
const settings = (member: string, over: Partial<MemberSettings["overrides"]> = {}, rest: Partial<MemberSettings> = {}): MemberSettings => ({
  member,
  role: null,
  overrides: { ...NO_OVERRIDES, ...over },
  tally_pin: null,
  ...rest,
});

describe("show writes", () => {
  it("rejects_invalid_channels", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const v = await version(s.show);
    const ch = (over: Record<string, unknown>) => [{ id: 1, name: "PL", color: "#000000", ...over }];
    const bad: [string, unknown][] = [
      ["channel 129", ch({ id: 129 })],
      ["channel 0", ch({ id: 0 })],
      ["channel 1.5", ch({ id: 1.5 })],
      ["duplicate channel", [...ch({}), ...ch({})]],
      ["129 channels", Array.from({ length: 129 }, (_, i) => ({ id: (i % 128) + 1, name: "c", color: "#000000" }))],
      ["bad colour", ch({ color: "red" })],
      ["short colour", ch({ color: "#fff" })],
      ["empty name", ch({ name: " " })],
      ["long name", ch({ name: "x".repeat(41) })],
      ["invisible name", ch({ name: "‍" })],
      ["unknown field", ch({ extra: 1 })],
      ["not array", { id: 1 }],
    ];
    for (const [what, body] of bad) expect(await ops(deps).putChannels(s.admin, s.ps, s.crewList, body as never), what).toMatchObject({ ok: false, status: 400 });
    expect(await version(s.show)).toBe(v);
    const all = Array.from({ length: 128 }, (_, i) => ({ id: i + 1, name: `C${i + 1}`, color: "#ABCDEF" }));
    const r = await value(ops(deps).putChannels(s.admin, s.ps, s.crewList, all));
    expect(r.channels).toHaveLength(128);
    expect(r.channels[0]!.color).toBe("#abcdef");
  });

  it("removed_channel_takes_its_assigns_with_it", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    // Channel 2 is assigned to the guest; channel 2 also sits in several role templates.
    const r = await value(ops(deps).putChannels(s.admin, s.ps, s.crewList, [{ id: 1, name: "Production", color: "#ff0000" }]));
    expect(r.members.find((m) => m.member === s.guest)!.overrides.assigns).toEqual([]);
    for (const role of r.roles) expect(role.assigns.every((a) => a.channel === 1), role.id).toBe(true);
    expect(validateShowConfig(await config(s.show))).toBeNull();
  });

  it("rejects_invalid_member_settings", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const v = await version(s.show);
    const bad: [string, unknown][] = [
      ["assign to missing channel", settings(s.guest, { assigns: [A(9)] })],
      ["level above 6", settings(s.guest, { assigns: [A(1, { level_db: 6.01 })] })],
      ["level below -60", settings(s.guest, { assigns: [A(1, { level_db: -60.5 })] })],
      ["pan above 1", settings(s.guest, { assigns: [A(1, { pan: 1.01 })] })],
      ["level string", settings(s.guest, { assigns: [A(1, { level_db: "0" as never })] })],
      ["level infinite", settings(s.guest, { assigns: [A(1, { level_db: Infinity })] })],
      ["talk not bool", settings(s.guest, { assigns: [A(1, { talk: 1 as never })] })],
      ["duplicate override channel", settings(s.guest, { assigns: [A(1), A(1)] })],
      ["missing feed", settings(s.guest, { feeds: [{ feed: 3, level_db: 0, pan: 0 }] })],
      ["missing ifb", settings(s.guest, { ifbs: [{ ifb: 2, allow: true }] })],
      ["controller not bool or null", settings(s.guest, { controller: 1 as never })],
      ["unknown role", settings(s.guest, {}, { role: "boss" as never })],
      ["tally pin above max", settings(s.guest, {}, { tally_pin: 100_000_000 })],
      ["tally pin negative", settings(s.guest, {}, { tally_pin: -1 })],
      ["tally pin float", settings(s.guest, {}, { tally_pin: 1.5 })],
      ["unknown field", { ...settings(s.guest), kind: "person" }],
      ["unknown override field", settings(s.guest, { person: "p_x" } as never)],
      ["bad member id", settings("mb_short")],
    ];
    for (const [what, body] of bad) expect(await ops(deps).putMember(s.admin, s.ps, s.crewList, body as never), what).toMatchObject({ ok: false, status: 400 });
    expect(await ops(deps).putMember(s.admin, s.ps, s.crewList, settings("mb_aaaaaaaaaaaaaaaa"))).toEqual({ ok: false, status: 404, error: "not_found" });
    expect(await version(s.show)).toBe(v);
  });

  it("roles_validated_and_fixed", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const p = SEED_ROLES[0]!;
    for (const [what, role] of [
      ["unknown id", { ...p, id: "boss" }],
      ["missing channel", { ...p, assigns: [A(7)] }],
      ["feeds bad", { ...p, feeds: "some" }],
      ["ifbs missing", { ...p, ifbs: [4] }],
      ["extra field", { ...p, name: "Boss" }],
    ] as [string, unknown][]) {
      expect(await ops(deps).putRole(s.admin, s.ps, s.crewList, role as never), what).toMatchObject({ ok: false, status: 400 });
    }
    // The seven roles stay seven: a put replaces contents, never adds.
    const r = await value(ops(deps).putRole(s.admin, s.ps, s.crewList, { ...p, assigns: [A(2, { talk: false })] }));
    expect(r.roles.map((x) => x.id)).toEqual(["producer", "director", "td", "camera", "talent", "a1", "stage"]);
    expect(r.roles[0]!.assigns).toEqual([A(2, { talk: false })]);
  });

  it("feeds_and_ifbs_validated_and_cascade", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const f = (over: Partial<Feed> = {}): Feed => ({ id: 1, name: "PGM", color: "#123456", publisher: s.crew, ...over });
    const i = (over: Partial<Ifb> = {}): Ifb => ({ id: 1, name: "Talent", talent: s.guest, ...over });
    for (const [what, feeds] of [
      ["id 0", [f({ id: 0 })]],
      ["id 65", [f({ id: 65 })]],
      ["duplicate", [f(), f()]],
      ["65 feeds", Array.from({ length: 65 }, (_, k) => f({ id: (k % 64) + 1 }))],
      ["publisher not a member", [f({ publisher: "mb_aaaaaaaaaaaaaaaa" })]],
      ["bad colour", [f({ color: "blue" })]],
      ["empty name", [f({ name: "" })]],
    ] as [string, Feed[]][]) {
      expect(await ops(deps).putFeeds(s.admin, s.ps, s.crewList, feeds), what).toMatchObject({ ok: false, status: 400 });
    }
    for (const [what, ifbs] of [
      ["id 0", [i({ id: 0 })]],
      ["id 33", [i({ id: 33 })]],
      ["duplicate", [i(), i()]],
      ["talent not a member", [i({ talent: "mb_aaaaaaaaaaaaaaaa" })]],
    ] as [string, Ifb[]][]) {
      expect(await ops(deps).putIfbs(s.admin, s.ps, s.crewList, ifbs), what).toMatchObject({ ok: false, status: 400 });
    }
    const all = Array.from({ length: 64 }, (_, k) => f({ id: k + 1 }));
    expect((await value(ops(deps).putFeeds(s.admin, s.ps, s.crewList, all))).feeds).toHaveLength(64);
    expect((await value(ops(deps).putIfbs(s.admin, s.ps, s.crewList, Array.from({ length: 32 }, (_, k) => i({ id: k + 1 }))))).ifbs).toHaveLength(32);
    await value(ops(deps).putMember(s.admin, s.ps, s.crewList, settings(s.crew, { assigns: [A(1)], feeds: [{ feed: 5, level_db: -3, pan: 0 }], ifbs: [{ ifb: 7, allow: true }] })));
    // Dropping feed 5 and IFB 7 drops the overrides naming them.
    let r = await value(ops(deps).putFeeds(s.admin, s.ps, s.crewList, [f()]));
    r = await value(ops(deps).putIfbs(s.admin, s.ps, s.crewList, [i()]));
    const crew = r.members.find((m) => m.member === s.crew)!;
    expect(crew.overrides.feeds).toEqual([]);
    expect(crew.overrides.ifbs).toEqual([]);
    // Removing the guest (the IFB talent) removes its IFB too.
    r = await value(ops(deps).removeGuest(s.admin, s.ps, s.crewList, s.guest));
    expect(r.ifbs).toEqual([]);
    expect(validateShowConfig(await config(s.show))).toBeNull();
  });

  it("settings_validated", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    for (const [what, st] of [
      ["bad region", { ...SETTINGS, region: "Mars" }],
      ["ends before start", { ...SETTINGS, starts_at: 100, ends_at: 50 }],
      ["float time", { ...SETTINGS, starts_at: 1.5 }],
      ["guest slots 101", { ...SETTINGS, guest_slots: 101 }],
      ["duck above 0", { ...SETTINGS, ifb_duck_db: 0.5 }],
      ["duck below -40", { ...SETTINGS, ifb_duck_db: -40.5 }],
      ["duck NaN", { ...SETTINGS, ifb_duck_db: NaN }],
      ["unknown field", { ...SETTINGS, version: 9 }],
      ["missing field", { region: "us-east-1" }],
    ] as [string, unknown][]) {
      expect(await ops(deps).putSettings(s.admin, s.ps, s.crewList, st as never), what).toMatchObject({ ok: false, status: 400 });
    }
    const r = await value(ops(deps).putSettings(s.admin, s.ps, s.crewList, { region: "eu-west-2", guest_slots: 0, starts_at: 10, ends_at: 20, ifb_duck_db: -20 }));
    expect(r.settings).toEqual({ region: "eu-west-2", guest_slots: 0, starts_at: 10, ends_at: 20, ifb_duck_db: -20 });
    expect((await config(s.show)).ifb_duck_db).toBe(-20);
  });

  it("region_never_changes_while_live", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    await env.DB.prepare("INSERT INTO nodes (id, region, name, state, capacity, state_since, created_at) VALUES ('rrrrrrrrrrrrrrrr', 'us-east-1', 'rrrrrrrrrrrrrrrr', 'running', 100, 0, 0)").run();
    await env.DB.prepare("INSERT INTO placements (show_id, node_id, reserved, placed_at) VALUES (?1, 'rrrrrrrrrrrrrrrr', 5, 0)").bind(s.show).run();
    expect(await ops(deps).putSettings(s.admin, s.ps, s.crewList, { ...SETTINGS, region: "eu-west-2" })).toEqual({ ok: false, status: 409, error: "live" });
    expect((await value(ops(deps).putSettings(s.admin, s.ps, s.crewList, { ...SETTINGS, guest_slots: 9 }))).settings.guest_slots).toBe(9);
  });

  it("member_count_capped_at_100", async () => {
    const deps = testDeps();
    const s = await seedShow(deps); // 2 members
    for (let k = 0; k < 98; k++) await value(ops(deps).addGuest(s.admin, s.ps, s.crewList, { name: `G${k}`, role: "talent" }));
    expect(await ops(deps).addGuest(s.admin, s.ps, s.crewList, { name: "One too many", role: null })).toMatchObject({ ok: false, status: 400, error: "too_many_members" });
  });

  it("crew_too_large_is_refused_never_truncated", async () => {
    const deps = testDeps();
    const s = await seedShow(deps); // 1 crew + 1 guest
    for (let k = 0; k < 97; k++) await value(ops(deps).addGuest(s.admin, s.ps, s.crewList, { name: `G${k}`, role: null })); // 99 members
    const late = (n: number) => Array.from({ length: n }, (_, k) => ({ person_id: personId(), name: `Late ${k}`, crew_role: null }));
    const two = [...s.crewList, ...late(2)]; // would make 101
    const v = await version(s.show);
    const dumpMembers = async () => JSON.stringify((await env.DB.prepare("SELECT id, person FROM members WHERE show_id = ?").bind(s.show).all()).results);
    const before = await dumpMembers();
    for (const r of [
      await ops(deps).syncCrew(s.admin, s.ps, two),
      await ops(deps).putChannels(s.admin, s.ps, two, [{ id: 1, name: "PL", color: "#000000" }]),
      await ops(deps).addGuest(s.admin, s.ps, two, { name: "More", role: null }),
    ]) {
      expect(r).toEqual({ ok: false, status: 409, error: "crew_too_large" });
    }
    expect(await version(s.show)).toBe(v);
    expect(await dumpMembers()).toBe(before);
    // The admin can still see the show and make room; then the crew lands.
    const seen = await value(ops(deps).getShow(s.admin, s.ps, two));
    expect(seen.members).toHaveLength(99);
    const guest = seen.members.find((m) => m.name === "G0")!.member;
    await value(ops(deps).removeGuest(s.admin, s.ps, two, guest));
    expect(await ops(deps).syncCrew(s.admin, s.ps, two)).toEqual({ ok: true, value: null });
    expect((await value(ops(deps).getShow(s.admin, s.ps, two))).members).toHaveLength(100);
    // enableShow with an oversize crew creates nothing.
    const big = platformShow(showId(), s.org);
    expect(await ops(deps).enableShow(s.admin, big, late(101), SETTINGS)).toEqual({ ok: false, status: 409, error: "crew_too_large" });
    expect(await version(big.id)).toBeUndefined();
  });

  it("write_guard_includes_the_stored_org", async () => {
    // A write whose model names another org fires its guard on every statement: no child row is
    // touched (the version guard alone would have matched).
    const deps = testDeps();
    const s = await seedShow(deps);
    const snap = (await loadShow(env.DB, s.show))!;
    const tables = ["channels", "roles", "role_assigns", "members", "assigns", "guest_links"];
    const dumpAll = async () => {
      const out: unknown[] = [];
      for (const t of tables) out.push((await env.DB.prepare(`SELECT * FROM ${t} WHERE show_id = ?1`).bind(s.show).all()).results);
      return JSON.stringify(out);
    };
    const before = await dumpAll();
    const m = structuredClone(snap.model);
    m.row.org = orgId();
    m.channels = [];
    m.members = [];
    for (const r of m.roles) r.assigns = [];
    expect(await writeModel(env.DB, snap.model.row.version, m)).toBe(false);
    expect(await dumpAll()).toBe(before);
    expect(await version(s.show)).toBe(snap.model.row.version);
  });

  it("guest_names_and_roles", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    for (const g of [{ name: "", role: null }, { name: "ㅤ", role: null }, { name: "x".repeat(41), role: null }, { name: "Ok", role: "boss" }, { name: "Ok", role: null, extra: 1 }]) {
      expect(await ops(deps).addGuest(s.admin, s.ps, s.crewList, g as never), JSON.stringify(g)).toMatchObject({ ok: false, status: 400 });
    }
    const r = await value(ops(deps).addGuest(s.admin, s.ps, s.crewList, { name: " Tess ", role: "talent" }));
    const tess = r.members.find((m) => m.name === "Tess")!;
    expect(tess).toMatchObject({ kind: "guest_link", person: null, role: "talent", effective: { role: "Talent" } });
    // Only guests are removed by removeGuest; crew comes and goes with the platform.
    expect(await ops(deps).removeGuest(s.admin, s.ps, s.crewList, s.crew)).toEqual({ ok: false, status: 404, error: "not_found" });
  });

  it("concurrent_writes_never_combine_into_invalid_config", async () => {
    for (let round = 0; round < 5; round++) {
      const deps = testDeps();
      const s = await seedShow(deps);
      const three = [1, 2, 3].map((id) => ({ id, name: `C${id}`, color: "#000000" }));
      await value(ops(deps).putChannels(s.admin, s.ps, s.crewList, three));
      const results = await Promise.all([
        ops(deps).putChannels(s.admin, s.ps, s.crewList, three.slice(0, 2)),
        ops(deps).putMember(s.admin, s.ps, s.crewList, settings(s.guest, { assigns: [A(3)] })),
        ops(deps).putFeeds(s.admin, s.ps, s.crewList, [{ id: 1, name: "PGM", color: "#ffffff", publisher: s.guest }]),
        ops(deps).removeGuest(s.admin, s.ps, s.crewList, s.guest),
      ]);
      for (const r of results) expect(r.ok || [400, 404, 409].includes(r.status)).toBe(true);
      expect(validateShowConfig(await config(s.show))).toBeNull();
    }
  });
});

describe("links", () => {
  it("link_validation", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const now = deps.clock.now;
    const bad: [string, unknown][] = [
      ["past expiry", { member: s.guest, expires_at: now, max_uses: 1 }],
      ["expiry too far", { member: s.guest, expires_at: now + 401 * 86400, max_uses: 1 }],
      ["zero uses", { member: s.guest, expires_at: now + 60, max_uses: 0 }],
      ["too many uses", { member: s.guest, expires_at: now + 60, max_uses: 1001 }],
      ["float uses", { member: s.guest, expires_at: now + 60, max_uses: 1.5 }],
      ["unknown field", { member: s.guest, expires_at: now + 60, max_uses: 1, uses: -5 }],
    ];
    for (const [what, body] of bad) expect(await ops(deps).createLink(s.admin, s.ps, s.crewList, body as never), what).toMatchObject({ ok: false, status: 400 });
    expect(await ops(deps).createLink(s.admin, s.ps, s.crewList, { member: s.crew, expires_at: now + 60, max_uses: 1 })).toEqual({ ok: false, status: 404, error: "not_found" });
    expect(await ops(deps).createLink(s.admin, s.ps, s.crewList, { member: "mb_aaaaaaaaaaaaaaaa", expires_at: now + 60, max_uses: 1 })).toEqual({ ok: false, status: 404, error: "not_found" });
  });

  it("codes_are_128_bit_random", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const codes = new Set<string>();
    for (let k = 0; k < 10; k++) codes.add((await createLink(deps, s)).code);
    expect(codes.size).toBe(10);
    for (const c of codes) expect(c).toMatch(/^[a-z2-7]{25}[aeimquy4]$/);
  });

  it("another_shows_link_or_member_is_unreachable", async () => {
    const deps = testDeps();
    const a = await seedShow(deps);
    const b = await seedShow(deps);
    const linkB = await createLink(deps, b);
    // A's admin names B's link and B's guest through A's show: not found, nothing changed.
    expect(await ops(deps).revokeLink(a.admin, a.ps, a.crewList, linkB.id)).toEqual({ ok: false, status: 404, error: "not_found" });
    expect(await ops(deps).createLink(a.admin, a.ps, a.crewList, { member: b.guest, expires_at: deps.clock.now + 60, max_uses: 1 })).toEqual({ ok: false, status: 404, error: "not_found" });
    expect(await ops(deps).removeGuest(a.admin, a.ps, a.crewList, b.guest)).toEqual({ ok: false, status: 404, error: "not_found" });
    expect(await ops(deps).putMember(a.admin, a.ps, a.crewList, settings(b.guest))).toEqual({ ok: false, status: 404, error: "not_found" });
    expect(await ops(deps).putFeeds(a.admin, a.ps, a.crewList, [{ id: 1, name: "X", color: "#000000", publisher: b.crew }])).toMatchObject({ ok: false, status: 400 });
    expect((await post(deps, "/api/guest", { code: linkB.code, name: "B" })).status).toBe(200);
    // Same org, other show: still unreachable (links are scoped to the show named).
    const sameOrg = platformShow(showId(), a.org);
    await value(ops(deps).enableShow(a.admin, sameOrg, [], SETTINGS));
    const linkA = await createLink(deps, a);
    expect(await ops(deps).revokeLink(a.admin, sameOrg, [], linkA.id)).toEqual({ ok: false, status: 404, error: "not_found" });
    const r = await value(ops(deps).revokeLink(a.admin, a.ps, a.crewList, linkA.id));
    expect(r.links.find((l) => l.id === linkA.id)!.revoked).toBe(true);
    expect((await post(deps, "/api/guest", { code: linkA.code, name: "A" })).status).toBe(404);
    expect(caller(orgId()).org_id).not.toBe(a.org);
  });

  it("removed_guest_links_and_rejoins_stay_dead", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const { rejoin } = (await (await post(deps, "/api/guest", { code: link.code, name: "A" })).json()) as { rejoin: string };
    await value(ops(deps).removeGuest(s.admin, s.ps, s.crewList, s.guest));
    expect((await env.DB.prepare("SELECT revoked FROM guest_links WHERE id = ?").bind(link.id).first<{ revoked: number }>())!.revoked).toBe(1);
    expect((await post(deps, "/api/guest", { code: link.code, name: "A" })).status).toBe(404);
    expect((await post(deps, "/api/guest", { code: link.code, rejoin })).status).toBe(404);
  });
});

describe("invited members", () => {
  const INV = "i_" + "A".repeat(16);

  it("invited_row_round_trips_and_is_not_in_node_config", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const snap = (await loadShow(env.DB, s.show))!;
    const m = structuredClone(snap.model);
    m.members.push({ id: memberId(), kind: "invited", person: null, invite: INV, email: "cy@example.com", restored_at: null, name: "cy@example.com",
      role: "talent", tally_pin: null, overrides: NO_OVERRIDES, gone_at: null });
    expect(await writeModel(env.DB, snap.model.row.version, m)).toBe(true);
    const back = (await loadShow(env.DB, s.show))!.model;
    expect(back.members.find((x) => x.kind === "invited")).toMatchObject({ invite: INV, email: "cy@example.com", restored_at: null });
    expect(resolveConfig(back).members.some((x) => x.name === "cy@example.com")).toBe(false);
    expect(validateShowConfig(prospectiveConfig(back))).toBeNull();
    // The node's config (served) has no invited row either.
    expect((await config(s.show)).members.some((x) => x.name === "cy@example.com")).toBe(false);
  });

  it("parked_settings_round_trip_and_purge_after_90_days", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const snap = (await loadShow(env.DB, s.show))!;
    expect(snap.model.parked).toEqual([]);
    const overrides = { assigns: [A(1)], feeds: [], ifbs: [{ ifb: 3, allow: false }], controller: true, all_talk: null };
    const parked = { email: "cy@example.com", role: "talent" as const, overrides, tally_pin: 7, parked_at: T0 };
    expect(await writeModel(env.DB, snap.model.row.version, { ...structuredClone(snap.model), parked: [parked] })).toBe(true);
    const back = (await loadShow(env.DB, s.show))!.model;
    expect(back.parked).toEqual([parked]);
    // Never in any config.
    expect(JSON.stringify(resolveConfig(back))).not.toContain("cy@example.com");
    expect(JSON.stringify(prospectiveConfig(back))).not.toContain("cy@example.com");
    expect(await purgeParked(env.DB, T0 + 7_776_000 - 1)).toBe(0);
    expect((await loadShow(env.DB, s.show))!.model.parked).toHaveLength(1);
    expect(await purgeParked(env.DB, T0 + 7_776_000)).toBe(1);
    expect((await loadShow(env.DB, s.show))!.model.parked).toEqual([]);
  });

  it("members_table_refuses_inconsistent_invited_rows", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    type R = { kind: string; person?: string | null; invite?: string | null; email?: string | null; restored_at?: number | null; gone_at?: number | null };
    const ins = (r: R) =>
      env.DB.prepare(
        "INSERT INTO members (show_id, id, kind, person, name, role, tally_pin, controller, all_talk, gone_at, invite, email, restored_at) VALUES (?, ?, ?, ?, 'x', NULL, NULL, NULL, NULL, ?, ?, ?, ?)",
      )
        .bind(s.show, memberId(), r.kind, r.person ?? null, r.gone_at ?? null, r.invite ?? null, r.email ?? null, r.restored_at ?? null)
        .run();
    const bad: R[] = [
      { kind: "invited", person: personId(), invite: INV },
      { kind: "invited" },
      { kind: "guest_link", invite: INV },
      { kind: "invited", invite: INV, gone_at: T0 },
      { kind: "person", person: personId(), email: "cy@example.com" },
      { kind: "person", person: personId(), restored_at: T0 },
      { kind: "other", invite: INV },
    ];
    for (const r of bad) await expect(ins(r), JSON.stringify(r)).rejects.toThrow();
    // An invited row with email and restored_at, and a person row keeping its invite (provenance).
    await ins({ kind: "invited", invite: "i_" + "B".repeat(16), email: "b@example.com", restored_at: T0 });
    await ins({ kind: "person", person: personId(), invite: INV });
    // (show_id, invite) is unique across kinds.
    await expect(ins({ kind: "invited", invite: INV })).rejects.toThrow();
    await expect(ins({ kind: "person", person: personId(), invite: "i_" + "B".repeat(16) })).rejects.toThrow();
  });
});

describe("parked settings storage", () => {
  const park = (show: string, over: Record<string, unknown> = {}) => {
    const r = { email: "cy@example.com", role: "talent", tally_pin: 7, controller: null, all_talk: null, overrides: '{"assigns":[],"feeds":[],"ifbs":[]}', parked_at: T0, ...over };
    return env.DB.prepare("INSERT INTO parked_invited (show_id, email, role, tally_pin, controller, all_talk, overrides, parked_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
      .bind(show, r.email, r.role, r.tally_pin, r.controller, r.all_talk, r.overrides, r.parked_at)
      .run();
  };

  it("parked_table_refuses_bad_rows", async () => {
    const s = await seedShow(testDeps());
    for (const over of [
      { role: "boss" },
      { tally_pin: -1 },
      { tally_pin: 100_000_000 },
      { controller: 2 },
      { all_talk: 2 },
      { overrides: "not json" },
      { overrides: "[]" },
    ]) await expect(park(s.show, over), JSON.stringify(over)).rejects.toThrow();
    await park(s.show);
  });

  it("bad_parked_overrides_are_skipped_on_load_with_a_log_without_email", async () => {
    const s = await seedShow(testDeps());
    await park(s.show, { email: "bad@example.com", overrides: '{"assigns":5,"feeds":[],"ifbs":[]}' });
    await park(s.show, { email: "ok@example.com" });
    const logged: string[] = [];
    const spy = vi.spyOn(console, "error").mockImplementation((m: unknown) => void logged.push(String(m)));
    try {
      const snap = (await loadShow(env.DB, s.show))!;
      expect(snap.model.parked.map((p) => p.email)).toEqual(["ok@example.com"]);
    } finally {
      spy.mockRestore();
    }
    expect(logged.some((l) => l.includes("parked settings unreadable") && l.includes(s.show))).toBe(true);
    expect(logged.join("\n")).not.toContain("bad@example.com");
  });
});
