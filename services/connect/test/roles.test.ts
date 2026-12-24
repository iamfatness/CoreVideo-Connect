import { describe, expect, it } from "vitest";
import type { RoleTemplate } from "../src/adminApi";
import { defaultRole, resolveMember, SEED_ROLES, type MemberRow, type Overrides } from "../src/roles";
import { validateShowConfig } from "../src/validate";
import type { ShowConfig } from "../../../web/src/protocol/ShowConfig";

const A = (channel: number, talk: boolean, listen: boolean, level_db = 0, pan = 0) => ({ channel, talk, listen, level_db, pan });
const NONE: Overrides = { assigns: [], feeds: [], ifbs: [], controller: null, all_talk: null };
const row = (over: Partial<MemberRow> = {}): MemberRow => ({ id: "mb_aaaaaaaaaaaaaaaa", kind: "person", person: "p_AAAAAAAAAAAAAAAA", name: "Kim", role: "producer", tally_pin: null, ...over });
const role = (over: Partial<RoleTemplate> = {}): RoleTemplate => ({ id: "producer", assigns: [], feeds: [], ifbs: [], controller: false, all_talk: false, ...over });
const feed = (id: number) => ({ id, name: `F${id}`, color: "#112233", publisher: "mb_bbbbbbbbbbbbbbbb" });
const ifb = (id: number) => ({ id, name: `I${id}`, talent: "mb_bbbbbbbbbbbbbbbb" });
const EMPTY = { feeds: [], ifbs: [] };

describe("roles", () => {
  it("default_role_maps_crew_roles", () => {
    expect(defaultRole("producer")).toBe("producer");
    expect(defaultRole("td")).toBe("td");
    expect(defaultRole("a1")).toBe("a1");
    expect(defaultRole("a2")).toBe("a1");
    expect(defaultRole("gfx")).toBe("camera");
    expect(defaultRole(null)).toBe(null);
    // Director is pick-only: no crew role maps to it.
    for (const c of ["producer", "td", "a1", "a2", "gfx", null] as const) expect(defaultRole(c)).not.toBe("director");
  });

  it("override_replaces_role_assign_per_channel", () => {
    const r = role({ assigns: [A(1, true, true), A(2, false, true), A(3, true, true, -3, 0.5)] });
    const m = resolveMember(row(), r, { ...NONE, assigns: [A(2, true, true, -10, -1), A(4, false, true)] }, EMPTY);
    expect(m.assigns).toEqual([A(1, true, true), A(2, true, true, -10, -1), A(3, true, true, -3, 0.5), A(4, false, true)]);
  });

  it("override_talk_listen_off_removes", () => {
    const r = role({ assigns: [A(1, true, true), A(2, false, true)] });
    const m = resolveMember(row(), r, { ...NONE, assigns: [A(1, false, false), A(9, false, false)] }, EMPTY);
    expect(m.assigns).toEqual([A(2, false, true)]);
  });

  it("feeds_all_includes_feeds_added_later", () => {
    const r = role({ feeds: "all" });
    expect(resolveMember(row(), r, NONE, { feeds: [feed(1)], ifbs: [] }).feeds).toEqual([{ feed: 1, level_db: 0, pan: 0 }]);
    const later = resolveMember(row(), r, { ...NONE, feeds: [{ feed: 2, level_db: -6, pan: 1 }] }, { feeds: [feed(1), feed(2), feed(3)], ifbs: [] });
    expect(later.feeds).toEqual([
      { feed: 1, level_db: 0, pan: 0 },
      { feed: 2, level_db: -6, pan: 1 },
      { feed: 3, level_db: 0, pan: 0 },
    ]);
    // A listed role keeps only its own feeds, and only those the show still has.
    const listed = role({ feeds: [{ feed: 3, level_db: -1, pan: 0 }, { feed: 7, level_db: 0, pan: 0 }] });
    expect(resolveMember(row(), listed, NONE, { feeds: [feed(1), feed(3)], ifbs: [] }).feeds).toEqual([{ feed: 3, level_db: -1, pan: 0 }]);
  });

  it("ifbs_all_includes_ifbs_added_later", () => {
    const r = role({ ifbs: "all" });
    expect(resolveMember(row(), r, NONE, { feeds: [], ifbs: [ifb(1)] }).ifb_talk).toEqual([1]);
    expect(resolveMember(row(), r, NONE, { feeds: [], ifbs: [ifb(1), ifb(2), ifb(5)] }).ifb_talk).toEqual([1, 2, 5]);
    // A member override can take one away, or add one a listed role lacks.
    expect(resolveMember(row(), r, { ...NONE, ifbs: [{ ifb: 2, allow: false }] }, { feeds: [], ifbs: [ifb(1), ifb(2)] }).ifb_talk).toEqual([1]);
    expect(resolveMember(row(), role({ ifbs: [1] }), { ...NONE, ifbs: [{ ifb: 2, allow: true }] }, { feeds: [], ifbs: [ifb(1), ifb(2)] }).ifb_talk).toEqual([1, 2]);
  });

  it("member_override_controller_beats_role", () => {
    const r = role({ controller: true, all_talk: true });
    expect(resolveMember(row(), r, NONE, EMPTY)).toMatchObject({ controller: true, all_talk: true });
    expect(resolveMember(row(), r, { ...NONE, controller: false, all_talk: false }, EMPTY)).toMatchObject({ controller: false, all_talk: false });
    expect(resolveMember(row({ role: null }), null, { ...NONE, controller: true }, EMPTY)).toMatchObject({ controller: true, all_talk: false, role: null });
  });

  it("resolved_config_passes_validate", () => {
    const pub = "mb_bbbbbbbbbbbbbbbb";
    const channels = [1, 2, 3, 4].map((id) => ({ id, name: `C${id}`, color: "#e8606f" }));
    const feeds = [feed(1), feed(2)];
    const ifbs = [ifb(1)];
    const members = SEED_ROLES.map((r, i) =>
      resolveMember(row({ id: `mb_${"cdefghijklmnopqr"[i]!.repeat(16)}`, person: `p_${String.fromCharCode(66 + i).repeat(16)}`, role: r.id, tally_pin: i === 3 ? 12 : null }), r, NONE, { feeds, ifbs }),
    );
    members.push(resolveMember(row({ id: pub, kind: "guest_link", person: null, name: "Talent", role: "talent" }), SEED_ROLES.find((r) => r.id === "talent")!, NONE, { feeds, ifbs }));
    const cfg: ShowConfig = { show: "s_AAAAAAAAAAAAAAAA", org: "o_AAAAAAAAAAAAAAAA", name: "Show", version: 1, channels, members, feeds, ifbs, ifb_duck_db: -12, slug: "show" };
    expect(validateShowConfig(cfg)).toBeNull();
    // Display names, never ids, go to the panel.
    expect(members.map((m) => m.role)).toEqual(["Producer", "Director", "TD", "Camera", "Talent", "A1", "Stage", "Talent"]);
  });
});

describe("validateShowConfig (connect-proto v2 rules, same order)", () => {
  const M = (id: string, over: Partial<ShowConfig["members"][number]> = {}): ShowConfig["members"][number] => ({
    id,
    kind: "guest_link",
    person: null,
    name: "G",
    assigns: [],
    role: null,
    feeds: [],
    ifb_talk: [],
    controller: false,
    all_talk: false,
    tally_pin: null,
    ...over,
  });
  const a = "mb_aaaaaaaaaaaaaaaa";
  const base = (): ShowConfig => ({
    show: "s_AAAAAAAAAAAAAAAA",
    org: "o_AAAAAAAAAAAAAAAA",
    name: "Show",
    version: 1,
    channels: [{ id: 1, name: "PL", color: "#000000" }],
    members: [M(a)],
    feeds: [{ id: 1, name: "PGM", color: "#ffffff", publisher: a }],
    ifbs: [{ id: 1, name: "IFB", talent: a }],
    ifb_duck_db: -12,
    slug: "show",
  });
  const cases: [string, (c: ShowConfig) => void][] = [
    ["too_many_feeds", (c) => (c.feeds = Array.from({ length: 65 }, (_, i) => ({ id: i + 1, name: "F", color: "#000000", publisher: a })))],
    ["too_many_ifbs", (c) => (c.ifbs = Array.from({ length: 33 }, (_, i) => ({ id: i + 1, name: "I", talent: a })))],
    ["duck", (c) => (c.ifb_duck_db = 0.5)],
    ["duck", (c) => (c.ifb_duck_db = -40.01)],
    ["duck", (c) => (c.ifb_duck_db = NaN)],
    ["feed_id", (c) => (c.feeds[0]!.id = 0)],
    ["feed_id", (c) => (c.feeds[0]!.id = 65)],
    ["duplicate_feed_id", (c) => c.feeds.push({ ...c.feeds[0]! })],
    ["missing_member", (c) => (c.feeds[0]!.publisher = "mb_bbbbbbbbbbbbbbbb")],
    ["ifb_id", (c) => (c.ifbs[0]!.id = 33)],
    ["duplicate_ifb_id", (c) => c.ifbs.push({ ...c.ifbs[0]! })],
    ["missing_member", (c) => (c.ifbs[0]!.talent = "mb_bbbbbbbbbbbbbbbb")],
    ["missing_feed", (c) => (c.members[0]!.feeds = [{ feed: 2, level_db: 0, pan: 0 }])],
    ["level", (c) => (c.members[0]!.feeds = [{ feed: 1, level_db: 7, pan: 0 }])],
    ["pan", (c) => (c.members[0]!.feeds = [{ feed: 1, level_db: 0, pan: -1.5 }])],
    ["missing_ifb", (c) => (c.members[0]!.ifb_talk = [2])],
    ["tally_pin", (c) => (c.members[0]!.tally_pin = 100_000_000)],
    // Worker-only:
    ["tally_pin", (c) => (c.members[0]!.tally_pin = -1)],
    ["role", (c) => (c.members[0]!.role = "producer")],
    ["duplicate_feed_assign", (c) => (c.members[0]!.feeds = [{ feed: 1, level_db: 0, pan: 0 }, { feed: 1, level_db: 0, pan: 0 }])],
    ["duplicate_ifb_talk", (c) => (c.members[0]!.ifb_talk = [1, 1])],
    ["feed_color", (c) => (c.feeds[0]!.color = "white")],
    ["feed_name", (c) => (c.feeds[0]!.name = " ")],
    ["ifb_name", (c) => (c.ifbs[0]!.name = "")],
    // Rust order: the count rules come before any per-item rule.
    ["too_many_feeds", (c) => ((c.ifb_duck_db = 5), (c.feeds = Array.from({ length: 65 }, () => ({ id: 0, name: "F", color: "#000000", publisher: "x" }))))],
    ["duck", (c) => ((c.ifb_duck_db = 5), (c.feeds[0]!.id = 0))],
  ];
  it("validate_v2_rules_match_connect_proto", () => {
    expect(validateShowConfig(base())).toBeNull();
    for (const role of ["Producer", "Director", "TD", "Camera", "Talent", "A1", "Stage"]) {
      const c = base();
      c.members[0]!.role = role;
      expect(validateShowConfig(c), role).toBeNull();
    }
    for (const [code, f] of cases) {
      const c = base();
      f(c);
      expect(validateShowConfig(c), code).toBe(code);
    }
  });
});
