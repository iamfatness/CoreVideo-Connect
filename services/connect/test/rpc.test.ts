// ConnectAdmin: the trust model (who may call what), the entrypoint's shape, and the show model
// behaviour Manage relies on. Trust-model cases go through the real entrypoint (`exports`, a
// loopback service binding to it, so arguments cross a real RPC boundary); the rest call the same
// operations with test deps (settable clock, scripted placer).

import { env, exports } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import type * as api from "../src/adminApi";
import { ConnectAdmin } from "../src/rpc";
import { SEED_CHANNELS, SEED_ROLES } from "../src/roles";
import { purgeGoneMembers } from "../src/showAdmin";
import { parseCrew } from "../src/validate";
import { personJoin } from "../src/join";
import type { AccessClaims } from "../src/platform-verify";
import type { Assign as PAssign } from "../../../web/src/protocol/Assign";
import type { Channel as PChannel } from "../../../web/src/protocol/Channel";
import type { Feed as PFeed } from "../../../web/src/protocol/Feed";
import type { FeedAssign as PFeedAssign } from "../../../web/src/protocol/FeedAssign";
import type { Ifb as PIfb } from "../../../web/src/protocol/Ifb";
import type { MemberConfig as PMemberConfig } from "../../../web/src/protocol/MemberConfig";
import type { ShowConfig } from "../../../web/src/protocol/ShowConfig";
import {
  call,
  caller,
  createLink,
  ctxFor,
  NO_OVERRIDES,
  NODE,
  ops,
  orgId,
  personId,
  platformShow,
  post,
  ScriptedPlacer,
  seedShow,
  SETTINGS,
  showId,
  T0,
  testDeps,
  value,
} from "./helpers";

const FORBIDDEN = { ok: false, status: 403, error: "forbidden" };
const rpc = () => exports.ConnectAdmin as unknown as api.ConnectAdminApi;
const version = async (show: string) => (await env.DB.prepare("SELECT version FROM shows WHERE id = ?").bind(show).first<{ version: number }>())?.version;
const nodeConfig = async (show: string) => (await (await call(testDeps(), `/internal/shows/${show}/config`, { headers: NODE })).json()) as ShowConfig;
const crew = (person: string, name: string, crew_role: api.CrewRole | null = null): api.CrewMember => ({ person_id: person, name, crew_role });

/** Every org-scoped method, as a thunk called with `c` and `ps` (one at a time, in order). */
function orgCalls(a: api.ConnectAdminApi, c: api.Caller, ps: api.PlatformShow, cl: api.CrewMember[], member: string): [string, () => Promise<unknown>][] {
  return [
    ["getShow", () => a.getShow(c, ps, cl)],
    ["enableShow", () => a.enableShow(c, ps, cl, SETTINGS)],
    ["putSettings", () => a.putSettings(c, ps, cl, SETTINGS)],
    ["putChannels", () => a.putChannels(c, ps, cl, [{ id: 1, name: "Stolen", color: "#000000" }])],
    ["putRole", () => a.putRole(c, ps, cl, { ...SEED_ROLES[0]!, controller: false })],
    ["putMember", () => a.putMember(c, ps, cl, { member, role: null, overrides: NO_OVERRIDES, tally_pin: null })],
    ["addGuest", () => a.addGuest(c, ps, cl, { name: "Intruder", role: null })],
    ["removeGuest", () => a.removeGuest(c, ps, cl, member)],
    ["putFeeds", () => a.putFeeds(c, ps, cl, [])],
    ["putIfbs", () => a.putIfbs(c, ps, cl, [])],
    ["createLink", () => a.createLink(c, ps, cl, { member, expires_at: Math.floor(Date.now() / 1000) + 600, max_uses: 1 })],
    ["revokeLink", () => a.revokeLink(c, ps, cl, "gl_abcdefghijklmnop")],
    ["startShow", () => a.startShow(c, ps, cl)],
    ["syncCrew", () => a.syncCrew(c, ps, cl)],
  ];
}

/** Snapshot of everything stored for a show (to prove a refused call changed nothing). */
async function dump(show: string): Promise<string> {
  const tables = ["shows", "channels", "members", "roles", "role_assigns", "role_feeds", "role_ifbs", "assigns", "member_feeds", "member_ifbs", "feeds", "ifbs", "guest_links"];
  const out: unknown[] = [];
  for (const t of tables) out.push((await env.DB.prepare(`SELECT * FROM ${t} WHERE ${t === "shows" ? "id" : "show_id"} = ?1`).bind(show).all()).results);
  return JSON.stringify(out);
}

async function livePlacement(show: string, sessions = 1): Promise<{ end: () => Promise<void> }> {
  const node = "n" + crypto.randomUUID().replace(/-/g, "").slice(0, 15).replace(/[^a-z2-7]/g, "a");
  await env.DB.prepare(
    "INSERT INTO nodes (id, region, name, state, capacity, state_since, created_at, last_sessions_json, public_ip) VALUES (?1, 'us-east-1', ?1, 'running', 100, 0, 0, ?2, '192.0.2.1')",
  )
    .bind(node, JSON.stringify({ [show]: sessions }))
    .run();
  await env.DB.prepare("INSERT INTO placements (show_id, node_id, reserved, placed_at) VALUES (?1, ?2, 5, 0)").bind(show, node).run();
  return {
    end: async () => {
      await env.DB.prepare("UPDATE placements SET ended_at = 1 WHERE show_id = ?1 AND ended_at IS NULL").bind(show).run();
    },
  };
}

const personClaims = (person: string, org: string): AccessClaims =>
  ({ iss: "https://manage.corevideo.io", sub: person, org, kind: "person", product: ["pro", "connect"], roles: ["crew"], shows: "*", iat: T0, exp: T0 + 3600, jti: "j" }) as AccessClaims;

describe("ConnectAdmin trust model", () => {
  it("rpc_refuses_member_role_403", async () => {
    const s = await seedShow(testDeps());
    const before = await dump(s.show);
    const member = caller(s.org, { org_role: "member" });
    for (const [what, p] of orgCalls(rpc(), member, s.ps, s.crewList, s.guest)) expect(await p(), what).toEqual(FORBIDDEN);
    expect(await dump(s.show)).toBe(before);
    // The same person as an admin is allowed.
    expect((await rpc().getShow({ ...member, org_role: "admin" }, s.ps, s.crewList)).ok).toBe(true);
    expect((await rpc().getShow({ ...member, org_role: "owner" }, s.ps, s.crewList)).ok).toBe(true);
  });

  it("rpc_refuses_other_org_caller_403", async () => {
    const s = await seedShow(testDeps());
    const before = await dump(s.show);
    // An admin of another org naming this show as it is (org A): refused before anything is read.
    const other = caller(orgId(), { org_role: "owner" });
    for (const [what, p] of orgCalls(rpc(), other, s.ps, s.crewList, s.guest)) expect(await p(), what).toEqual(FORBIDDEN);
    // Even a platform admin who is not acting in this org.
    const padmin = caller(orgId(), { org_role: "owner", platform_roles: ["platform_admin"] });
    expect(await rpc().getShow(padmin, s.ps, s.crewList)).toEqual(FORBIDDEN);
    expect(await dump(s.show)).toBe(before);
  });

  it("rpc_refuses_org_change_of_stored_show_403", async () => {
    // An admin of org B claims the stored show belongs to B (a forged or moved platform show). The
    // caller check passes (B names B), so the refusal is the stored-org check: the show is treated
    // as unknown to B (no 403 that would confirm it exists), and nothing changes.
    const s = await seedShow(testDeps());
    const before = await dump(s.show);
    const orgB = orgId();
    const thief = caller(orgB, { org_role: "owner" });
    const forged = platformShow(s.show, orgB, { name: "Stolen" });
    const thiefCrew = [crew(personId(), "Thief", "producer")];
    for (const [what, p] of orgCalls(rpc(), thief, forged, thiefCrew, s.guest)) {
      const r = await p();
      if (what === "getShow") expect(r, what).toMatchObject({ ok: true, value: { enabled: false, version: 0, members: [] } });
      else if (what === "enableShow") expect(r, what).toEqual({ ok: false, status: 409, error: "conflict" });
      else expect(r, what).toEqual({ ok: false, status: 404, error: "not_enabled" });
    }
    expect(await dump(s.show)).toBe(before);
    const row = await env.DB.prepare("SELECT org, name FROM shows WHERE id = ?").bind(s.show).first();
    expect(row).toEqual({ org: s.org, name: "Booth show" });
  });

  it("acting_platform_admin_as_admin_allowed", async () => {
    const s = await seedShow(testDeps());
    const acting = caller(s.org, { org_role: "admin", acting: true, platform_roles: ["platform_admin"] });
    const r = await rpc().getShow(acting, s.ps, s.crewList);
    expect(r.ok).toBe(true);
    expect((await rpc().putChannels(acting, s.ps, s.crewList, [{ id: 1, name: "One", color: "#010101" }, { id: 2, name: "Two", color: "#020202" }])).ok).toBe(true);
    // Acting with a member role is still a member.
    expect(await rpc().getShow({ ...acting, org_role: "member" }, s.ps, s.crewList)).toEqual(FORBIDDEN);
  });

  it("servers_rpc_requires_platform_admin", async () => {
    const owner = caller(orgId(), { org_role: "owner" });
    expect(await rpc().listNodes(owner)).toEqual(FORBIDDEN);
    expect(await rpc().nodeAction(owner, "aaaaaaaaaaaaaaaa", "stop")).toEqual(FORBIDDEN);
    expect(await rpc().putFleetSettings(owner, { max_nodes: 99 })).toEqual(FORBIDDEN);
    expect(await rpc().listNodes({ ...owner, platform_roles: ["support"] })).toEqual(FORBIDDEN);
    const before = await env.DB.prepare("SELECT max_nodes, capacity, spare_per_region FROM settings").first();
    expect(before!.max_nodes).not.toBe(99);
    const padmin = caller(orgId(), { org_role: "member", platform_roles: ["platform_admin"] });
    const list = await value(rpc().listNodes(padmin));
    expect(list.settings).toEqual(before);
    expect(Array.isArray(list.nodes) && Array.isArray(list.alerts)).toBe(true);
    expect(await rpc().nodeAction(padmin, "aaaaaaaaaaaaaaaa", "stop")).toEqual({ ok: false, status: 404, error: "not_found" });
    expect((await rpc().nodeAction(padmin, "aaaaaaaaaaaaaaaa", "explode" as api.NodeAction)).ok).toBe(false);
    const set = await value(rpc().putFleetSettings(padmin, { max_nodes: 7 }));
    expect(set.max_nodes).toBe(7);
    expect(await rpc().putFleetSettings(padmin, { max_nodes: 101 })).toMatchObject({ ok: false, status: 400 });
    await value(rpc().putFleetSettings(padmin, { max_nodes: before!.max_nodes as number }));
  });

  it("rpc_entrypoint_has_no_fetch", async () => {
    expect("fetch" in ConnectAdmin.prototype).toBe(false);
    const methods = Object.getOwnPropertyNames(ConnectAdmin.prototype).filter((m) => m !== "constructor").sort();
    expect(methods).toEqual(
      [
        "getShow", "enableShow", "putSettings", "putChannels", "putRole", "putMember", "addGuest", "removeGuest", "putFeeds", "putIfbs",
        "createLink", "revokeLink", "startShow", "syncCrew", "listNodes", "nodeAction", "putFleetSettings",
      ].sort(),
    );
    // Over the binding there is no HTTP surface either.
    await expect((exports.ConnectAdmin as unknown as Fetcher).fetch("https://connect.test/api/guest")).rejects.toThrow();
  });

  it("rpc_other_org_error_body_has_no_show_data", async () => {
    const s = await seedShow(testDeps());
    await createLink(testDeps(), s);
    const other = caller(orgId());
    for (const [what, p] of orgCalls(rpc(), other, s.ps, s.crewList, s.guest)) {
      const r = await p();
      expect(Object.keys(r as object).sort(), what).toEqual(["error", "ok", "status"]);
      expect(r, what).toStrictEqual(FORBIDDEN);
    }
    // An unknown show and a known one of another org answer alike (no oracle).
    expect(await rpc().getShow(other, platformShow(showId(), s.org), [])).toStrictEqual(FORBIDDEN);
    // Org B's admin naming org A's show as B's ({id: X, org_id: B}): every answer is exactly the
    // answer for a show id nobody has, except enableShow, which cannot create a taken id and gives
    // the 409 an own enabled show gives too.
    const orgB = other.org_id;
    const forged = platformShow(s.show, orgB);
    const unknown = platformShow(showId(), orgB);
    const foreign = orgCalls(rpc(), other, forged, [], s.guest).filter(([w]) => w !== "enableShow");
    const fresh = orgCalls(rpc(), other, unknown, [], s.guest).filter(([w]) => w !== "enableShow");
    for (let k = 0; k < foreign.length; k++) {
      const [what, p] = foreign[k]!;
      const r = await p();
      expect(r, what).toStrictEqual(await fresh[k]![1]());
      expect(JSON.stringify(r), what).not.toContain(s.guest);
      expect(JSON.stringify(r), what).not.toContain("Booth show");
    }
    const taken = await rpc().enableShow(other, forged, [], SETTINGS);
    expect(taken).toStrictEqual({ ok: false, status: 409, error: "conflict" });
    expect((await rpc().enableShow(other, unknown, [], SETTINGS)).ok).toBe(true);
    expect(await rpc().enableShow(other, unknown, [], SETTINGS)).toStrictEqual(taken);
    expect(await dump(s.show)).not.toContain(orgB);
  });

  it("rpc_arguments_are_validated", async () => {
    const s = await seedShow(testDeps());
    const bad: [string, () => Promise<unknown>][] = [
      ["caller not an object", () => rpc().getShow(null as never, s.ps, s.crewList)],
      ["caller extra field", () => rpc().getShow({ ...s.admin, org_role: "admin", extra: 1 } as never, s.ps, s.crewList)],
      ["caller bad org id", () => rpc().getShow({ ...s.admin, org_id: "org" }, { ...s.ps, org_id: "org" }, s.crewList)],
      ["caller bad role", () => rpc().getShow({ ...s.admin, org_role: "root" as never }, s.ps, s.crewList)],
      ["caller acting not bool", () => rpc().getShow({ ...s.admin, acting: "yes" as never }, s.ps, s.crewList)],
      ["show bad id", () => rpc().getShow(s.admin, { ...s.ps, id: "s_x" }, s.crewList)],
      ["show bad slug", () => rpc().getShow(s.admin, { ...s.ps, slug: "Bad Slug" }, s.crewList)],
      ["show archived not bool", () => rpc().getShow(s.admin, { ...s.ps, archived: 0 as never }, s.crewList)],
      ["crew not array", () => rpc().getShow(s.admin, s.ps, {} as never)],
      ["crew bad person", () => rpc().getShow(s.admin, s.ps, [crew("u_1", "X")])],
      ["crew bad role", () => rpc().getShow(s.admin, s.ps, [crew(personId(), "X", "boss" as never)])],
      ["crew duplicate person", () => rpc().getShow(s.admin, s.ps, [crew(s.person, "A"), crew(s.person, "B")])],
      ["crew too long", () => rpc().getShow(s.admin, s.ps, Array.from({ length: 1001 }, () => crew(personId(), "X")))],
    ];
    const before = await dump(s.show);
    for (const [what, f] of bad) expect(await f(), what).toMatchObject({ ok: false, status: 400 });
    expect(await dump(s.show)).toBe(before);
  });
});

describe("ConnectAdmin show model", () => {
  it("get_show_disabled_until_enabled", async () => {
    const deps = testDeps();
    const org = orgId();
    const ps = platformShow(showId(), org);
    const admin = caller(org);
    const off = await value(ops(deps).getShow(admin, ps, [crew(personId(), "Kim")]));
    expect(off).toMatchObject({ enabled: false, version: 0, channels: [], roles: [], members: [], feeds: [], ifbs: [], links: [], live: { state: "idle", sessions: 0 } });
    expect(off.settings).toEqual(SETTINGS);
    // Nothing is stored for a show that is not enabled, and nothing but getShow/enableShow works.
    expect(await version(ps.id)).toBeUndefined();
    expect(await ops(deps).putChannels(admin, ps, [], [])).toEqual({ ok: false, status: 404, error: "not_enabled" });
    expect(await ops(deps).syncCrew(admin, ps, [])).toEqual({ ok: false, status: 404, error: "not_enabled" });
    const on = await value(ops(deps).enableShow(admin, ps, [], SETTINGS));
    expect(on.enabled).toBe(true);
    expect((await value(ops(deps).getShow(admin, ps, []))).enabled).toBe(true);
    expect(await ops(deps).enableShow(admin, ps, [], SETTINGS)).toEqual({ ok: false, status: 409, error: "conflict" });
  });

  it("enable_seeds_channels_and_seven_roles", async () => {
    const deps = testDeps();
    const org = orgId();
    const ps = platformShow(showId(), org);
    const v = await value(ops(deps).enableShow(caller(org), ps, [], SETTINGS));
    expect(v.channels).toEqual([
      { id: 1, name: "Production", color: "#e8606f" },
      { id: 2, name: "Cameras", color: "#d9a326" },
      { id: 3, name: "Audio", color: "#5bbd6a" },
      { id: 4, name: "Stage", color: "#1fbf9f" },
    ]);
    expect(v.channels).toEqual(SEED_CHANNELS);
    const TL = (channel: number) => ({ channel, talk: true, listen: true, level_db: 0, pan: 0 });
    const L = (channel: number) => ({ channel, talk: false, listen: true, level_db: 0, pan: 0 });
    expect(v.roles).toEqual([
      { id: "producer", assigns: [TL(1), L(2), L(3), TL(4)], feeds: "all", ifbs: "all", controller: true, all_talk: true },
      { id: "director", assigns: [TL(1), TL(2), L(3), L(4)], feeds: "all", ifbs: "all", controller: true, all_talk: true },
      { id: "td", assigns: [TL(1), TL(2), L(3)], feeds: "all", ifbs: [], controller: true, all_talk: false },
      { id: "camera", assigns: [L(1), TL(2)], feeds: [], ifbs: [], controller: false, all_talk: false },
      { id: "talent", assigns: [], feeds: "all", ifbs: [], controller: false, all_talk: false },
      { id: "a1", assigns: [TL(1), L(2), TL(3)], feeds: "all", ifbs: [], controller: false, all_talk: false },
      { id: "stage", assigns: [TL(1), L(2), TL(4)], feeds: "all", ifbs: [], controller: false, all_talk: false },
    ]);
    expect(v.roles).toEqual(SEED_ROLES);
    expect(v.settings).toEqual(SETTINGS);
    expect(v.version).toBe(1);
  });

  it("crew_reconcile_adds_with_default_role_and_removes_gone", async () => {
    const deps = testDeps();
    const org = orgId();
    const ps = platformShow(showId(), org);
    const admin = caller(org);
    const [p1, p2, p3] = [personId(), personId(), personId()];
    const both = [crew(p1, "Kim", "producer"), crew(p2, "Sam", "a2"), crew(p3, "Lee", null)];
    let v = await value(ops(deps).enableShow(admin, ps, both, SETTINGS));
    const byPerson = (p: string) => v.members.find((m) => m.person === p);
    expect(byPerson(p1)).toMatchObject({ role: "producer", name: "Kim", kind: "person", effective: { role: "Producer", controller: true, all_talk: true } });
    expect(byPerson(p2)).toMatchObject({ role: "a1", name: "Sam" });
    expect(byPerson(p3)).toMatchObject({ role: null, effective: { assigns: [] } });
    const sam = byPerson(p2)!.member;
    await value(ops(deps).putMember(admin, ps, both, { member: sam, role: "td", overrides: { ...NO_OVERRIDES, controller: false }, tally_pin: 7 }));

    // No live placement: Sam is deleted at once, with his overrides and assigns.
    expect(await ops(deps).syncCrew(admin, ps, [both[0]!, both[2]!])).toEqual({ ok: true, value: null });
    for (const t of ["members", "assigns", "member_feeds", "member_ifbs"]) {
      const col = t === "members" ? "id" : "member_id";
      expect((await env.DB.prepare(`SELECT count(*) AS n FROM ${t} WHERE show_id = ?1 AND ${col} = ?2`).bind(ps.id, sam).first<{ n: number }>())!.n, t).toBe(0);
    }
    v = await value(ops(deps).getShow(admin, ps, [both[0]!, both[2]!]));
    expect(byPerson(p2)).toBeUndefined();
    // A rename on the platform follows; the crew role does not override a role picked by hand.
    v = await value(ops(deps).getShow(admin, ps, [crew(p1, "Kim Hale", "td"), both[2]!]));
    expect(byPerson(p1)).toMatchObject({ name: "Kim Hale", role: "producer" });
    // Sam comes back: a new member with the default role again, no old settings.
    v = await value(ops(deps).getShow(admin, ps, both));
    expect(byPerson(p2)).toMatchObject({ role: "a1", tally_pin: null, overrides: NO_OVERRIDES });
    expect(byPerson(p2)!.member).not.toBe(sam);
  });

  it("crew_removal_never_drops_live_session", async () => {
    const deps = testDeps();
    const org = orgId();
    const ps = platformShow(showId(), org);
    const admin = caller(org);
    const [p1, p2] = [personId(), personId()];
    const both = [crew(p1, "Kim", "producer"), crew(p2, "Sam", "a1")];
    const v0 = await value(ops(deps).enableShow(admin, ps, both, SETTINGS));
    const sam = v0.members.find((m) => m.person === p2)!.member;
    await value(ops(deps).putMember(admin, ps, both, { member: sam, role: "a1", overrides: { ...NO_OVERRIDES, assigns: [{ channel: 4, talk: false, listen: true, level_db: -3, pan: 0 }] }, tally_pin: 3 }));
    const live = await livePlacement(ps.id, 2);
    const before = (await nodeConfig(ps.id)).members.find((m) => m.id === sam)!;

    // Sam leaves the crew while the show is live.
    await value(ops(deps).syncCrew(admin, ps, [both[0]!]));
    const during = await nodeConfig(ps.id);
    // His session keeps hearing exactly what it heard: the node config still has him, unchanged.
    expect(during.members.find((m) => m.id === sam)).toEqual(before);
    // Manage no longer sees him, and a signed-in join for him is refused.
    const shown = await value(ops(deps).getShow(admin, ps, [both[0]!]));
    expect(shown.members.map((m) => m.member)).not.toContain(sam);
    const c = await ctxFor(deps);
    expect((await personJoin(c, personClaims(p2, org), ps.id)).status).toBe(403);
    expect((await personJoin(c, personClaims(p1, org), ps.id)).status).toBe(200);
    // Edits by Manage cannot touch a gone member.
    expect(await ops(deps).putMember(admin, ps, [both[0]!], { member: sam, role: null, overrides: NO_OVERRIDES, tally_pin: null })).toEqual({ ok: false, status: 404, error: "not_found" });

    // He comes back before the purge: same member, settings kept.
    const back = await value(ops(deps).getShow(admin, ps, both));
    expect(back.members.find((m) => m.person === p2)).toMatchObject({ member: sam, tally_pin: 3, overrides: { assigns: [{ channel: 4, talk: false, listen: true, level_db: -3, pan: 0 }] } });
    expect((await personJoin(c, personClaims(p2, org), ps.id)).status).toBe(200);

    // Gone again, then the placement ends: purged (by the cron sweep, or by the next Manage call).
    await value(ops(deps).syncCrew(admin, ps, [both[0]!]));
    expect((await nodeConfig(ps.id)).members.map((m) => m.id)).toContain(sam);
    await live.end();
    const vBefore = await version(ps.id);
    expect(await purgeGoneMembers(env.DB, T0)).toBe(1);
    expect((await nodeConfig(ps.id)).members.map((m) => m.id)).not.toContain(sam);
    expect(await version(ps.id)).toBe(vBefore! + 1);
    expect(await purgeGoneMembers(env.DB, T0)).toBe(0);
  });

  it("admin_api_imports_nothing", () => {
    const src = env.TEST_ADMIN_API_SRC;
    expect(src.length).toBeGreaterThan(100);
    expect(src).not.toMatch(/^\s*import\b/m);
    expect(src).not.toMatch(/\bimport\s*\(/);
    expect(src).not.toMatch(/\brequire\s*\(/);
    expect(src).not.toMatch(/^\s*export\s+(\*|\{[^}]*\})\s+from\b/m);
  });

  it("admin_api_mirrors_proto_types", () => {
    // Type-level (checked by `npm run typecheck`): each mirror is assignable to and from the
    // generated binding. A drift fails the typecheck, not this runtime assertion.
    // Same keys too, so an optional field added on one side only is caught.
    type Same<A, B> = [A] extends [B] ? ([B] extends [A] ? ([keyof A] extends [keyof B] ? ([keyof B] extends [keyof A] ? true : false) : false) : false) : false;
    const checks: [
      Same<api.Channel, PChannel>,
      Same<api.Assign, PAssign>,
      Same<api.Feed, PFeed>,
      Same<api.Ifb, PIfb>,
      Same<api.FeedAssign, PFeedAssign>,
      Same<api.MemberConfig, PMemberConfig>,
    ] = [true, true, true, true, true, true];
    expect(checks.every(Boolean)).toBe(true);
  });

  it("parse_crew_accepts_people_invites_and_from_invite", () => {
    const p = personId(), q = personId(), inv = "i_" + "A".repeat(16);
    const crew = parseCrew([
      { person_id: p, name: "Ann", crew_role: "td" },
      { person_id: q, name: "Bo", crew_role: null, from_invite: "i_" + "B".repeat(16) },
      { invite_id: inv, name: "cy@example.com", email: "cy@example.com", crew_role: "a1" },
    ]);
    expect(crew[0]).toEqual({ person_id: p, name: "Ann", crew_role: "td", from_invite: null });
    expect(crew[1]).toMatchObject({ from_invite: "i_" + "B".repeat(16) });
    expect(crew[2]).toEqual({ invite_id: inv, name: "cy@example.com", email: "cy@example.com", crew_role: "a1" });
  });

  it("parse_crew_refuses_bad_invite_entries", () => {
    const inv = "i_" + "A".repeat(16);
    for (const bad of [
      [{ invite_id: "inv_x", name: "a", email: null, crew_role: null }],
      [{ invite_id: inv, name: "a", email: "Upper@Example.com", crew_role: null }],
      [{ invite_id: inv, name: "a", crew_role: null }],
      [{ invite_id: inv, name: "a", email: null, crew_role: null }, { invite_id: inv, name: "b", email: null, crew_role: null }],
      [{ invite_id: inv, person_id: personId(), name: "a", email: null, crew_role: null }],
      [{ person_id: personId(), name: "a", crew_role: null, from_invite: inv }, { invite_id: inv, name: "b", email: null, crew_role: null }],
      [{ person_id: personId(), name: "a", crew_role: null, from_invite: "x" }],
      [{ invite_id: inv, name: "a", email: "a".repeat(309) + "@example.com", crew_role: null }],
      [{ invite_id: inv, name: "a", email: "a@b@example.com", crew_role: null }],
      [{ invite_id: inv, name: "a", email: null, crew_role: "bad" }],
      [{ invite_id: inv, name: "b", email: null, crew_role: null }, { person_id: personId(), name: "a", crew_role: null, from_invite: inv }],
      [{ invite_id: inv, name: "a", email: "cy@example.com", crew_role: null }, { invite_id: "i_" + "B".repeat(16), name: "b", email: "cy@example.com", crew_role: null }],
    ]) expect(() => parseCrew(bad)).toThrow(/crew/);
    // Two invites without an email are fine.
    expect(parseCrew([{ invite_id: inv, name: "", email: null, crew_role: null }, { invite_id: "i_" + "B".repeat(16), name: "", email: null, crew_role: null }])).toHaveLength(2);
    // 320 characters exactly is accepted.
    expect(parseCrew([{ invite_id: inv, name: "a", email: "a".repeat(308) + "@example.com", crew_role: null }])).toHaveLength(1);
  });

  it("invite_entry_without_name_is_named_invite_link", () => {
    expect(parseCrew([{ invite_id: "i_" + "A".repeat(16), name: "", email: null, crew_role: null }])[0]).toMatchObject({ name: "Invite link" });
  });

  it("invite_entry_never_creates_a_joinable_member", async () => {
    const deps = testDeps();
    const org = orgId(), ps = platformShow(showId(), org), admin = caller(org), p = personId();
    const cl: api.CrewEntry[] = [crew(p, "Director"), { invite_id: "i_" + "A".repeat(16), name: "cy@example.com", email: "cy@example.com", crew_role: "a1" }];
    await value(ops(deps).enableShow(admin, ps, cl, SETTINGS));
    await value(ops(deps).getShow(admin, ps, cl));
    const cfg = await nodeConfig(ps.id);
    expect(cfg.members.map((x) => [x.kind, x.person])).toEqual([["person", p]]);
    expect(cfg.members.some((x) => x.name === "cy@example.com")).toBe(false);
  });

  it("show_meta_follows_platform_name_slug_archived", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const v0 = (await version(s.show))!;
    // Same meta: no write.
    await value(ops(deps).getShow(s.admin, s.ps, s.crewList));
    expect(await version(s.show)).toBe(v0);
    const ps = { ...s.ps, name: "Late Show", slug: "late-show", archived: true };
    await value(ops(deps).syncCrew(s.admin, ps, s.crewList));
    expect(await env.DB.prepare("SELECT name, slug, archived FROM shows WHERE id = ?").bind(s.show).first()).toEqual({ name: "Late Show", slug: "late-show", archived: 1 });
    expect(await version(s.show)).toBe(v0 + 1);
    expect((await nodeConfig(s.show)).name).toBe("Late Show");
    // A platform name the node verifier would refuse is repaired, never refused.
    await value(ops(deps).syncCrew(s.admin, { ...ps, name: " ‮" + "N".repeat(90) }, s.crewList));
    expect((await nodeConfig(s.show)).name).toBe("N".repeat(80));
  });

  it("archived_show_refuses_guest_join_404", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const link = await createLink(deps, s);
    const first = await post(deps, "/api/guest", { code: link.code, name: "A" });
    expect(first.status).toBe(200);
    const { rejoin } = (await first.json()) as { rejoin: string };
    await value(ops(deps).syncCrew(s.admin, { ...s.ps, archived: true }, s.crewList));
    expect((await post(deps, "/api/guest", { code: link.code, name: "A" })).status).toBe(404);
    expect((await post(deps, "/api/guest", { code: link.code, rejoin })).status).toBe(404);
    expect((await personJoin(await ctxFor(deps), personClaims(s.person, s.org), s.show)).status).toBe(403);
    expect(await ops(deps).startShow(s.admin, { ...s.ps, archived: true }, s.crewList)).toEqual({ ok: false, status: 409, error: "archived" });
    // Unarchived: links work again (config was kept).
    await value(ops(deps).syncCrew(s.admin, s.ps, s.crewList));
    expect((await post(deps, "/api/guest", { code: link.code, name: "A" })).status).toBe(200);
  });

  it("put_member_bumps_version_and_config_poll_sees_it", async () => {
    // Review Focus 4: a role change mid-show lands as one version bump the node's poll picks up.
    const deps = testDeps();
    const org = orgId();
    const ps = platformShow(showId(), org);
    const admin = caller(org);
    const talent = personId();
    const p = personId();
    const cl = [crew(p, "Kim", "producer"), crew(talent, "Tess", null)];
    let v = await value(ops(deps).enableShow(admin, ps, cl, SETTINGS));
    const tess = v.members.find((m) => m.person === talent)!.member;
    const kim = v.members.find((m) => m.person === p)!.member;
    v = await value(ops(deps).putIfbs(admin, ps, cl, [{ id: 1, name: "Tess IFB", talent: tess }]));
    v = await value(ops(deps).putFeeds(admin, ps, cl, [{ id: 1, name: "PGM", color: "#ffffff", publisher: kim }]));
    let cfg = await nodeConfig(ps.id);
    expect(cfg.members.find((m) => m.id === kim)).toMatchObject({ controller: true, all_talk: true, ifb_talk: [1], feeds: [{ feed: 1, level_db: 0, pan: 0 }] });
    const before = cfg.version;
    v = await value(
      ops(deps).putMember(admin, ps, cl, { member: kim, role: "producer", overrides: { ...NO_OVERRIDES, ifbs: [{ ifb: 1, allow: false }], controller: false, all_talk: false, assigns: [{ channel: 4, talk: false, listen: false, level_db: 0, pan: 0 }] }, tally_pin: null }),
    );
    expect(v.version).toBe(before + 1);
    const poll = (await (await call(deps, `/internal/shows/${ps.id}/version`, { headers: NODE })).json()) as { version: number };
    expect(poll.version).toBe(before + 1);
    cfg = await nodeConfig(ps.id);
    expect(cfg.members.find((m) => m.id === kim)).toMatchObject({ controller: false, all_talk: false, ifb_talk: [], role: "Producer" });
    expect(cfg.members.find((m) => m.id === kim)!.assigns.map((a) => a.channel)).toEqual([1, 2, 3]);
    // A role edit reaches every member holding it, in one bump.
    v = await value(ops(deps).putRole(admin, ps, cl, { ...SEED_ROLES[0]!, feeds: [] }));
    expect(v.version).toBe(before + 2);
    expect((await nodeConfig(ps.id)).members.find((m) => m.id === kim)!.feeds).toEqual([]);
  });

  it("create_link_url_in_fragment_code_hash_only_stored", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const r = await value(ops(deps).createLink(s.admin, s.ps, s.crewList, { member: s.guest, expires_at: deps.clock.now + 600, max_uses: 2 }));
    expect(Object.keys(r).sort()).toEqual(["id", "url"]);
    const u = new URL(r.url);
    expect(u.origin).toBe("https://connect.corevideo.io");
    expect(u.pathname).toBe("/j");
    expect(u.search).toBe("");
    const code = u.hash.slice(1);
    expect(code).toMatch(/^[a-z2-7]{26}$/);
    const tables = await env.DB.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_cf_%' AND name != 'd1_migrations'").all<{ name: string }>();
    for (const { name } of tables.results) expect(JSON.stringify((await env.DB.prepare(`SELECT * FROM ${name}`).all()).results), name).not.toContain(code);
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(code)));
    const row = await env.DB.prepare("SELECT code_hash FROM guest_links WHERE id = ?").bind(r.id).first<{ code_hash: string }>();
    expect(row!.code_hash).toBe([...digest].map((b) => b.toString(16).padStart(2, "0")).join(""));
    // The admin view lists the link without its code.
    const v = await value(ops(deps).getShow(s.admin, s.ps, s.crewList));
    expect(v.links).toEqual([{ id: r.id, member: s.guest, expires_at: deps.clock.now + 600, max_uses: 2, uses: 0, revoked: false }]);
    expect(JSON.stringify(v)).not.toContain(code);
  });

  it("start_show_places", async () => {
    const placer = new ScriptedPlacer([{ state: "starting", retry_after_s: 20 }, { state: "ready", node: "wss://n1.test" }, { state: "at_capacity" }]);
    const deps = testDeps({ placer });
    const s = await seedShow(deps);
    expect((await value(ops(deps).startShow(s.admin, s.ps, s.crewList))).live).toEqual({ state: "starting", sessions: 0 });
    expect((await value(ops(deps).startShow(s.admin, s.ps, s.crewList))).live).toEqual({ state: "ready", sessions: 0 });
    expect((await value(ops(deps).startShow(s.admin, s.ps, s.crewList))).live).toEqual({ state: "at_capacity", sessions: 0 });
    // Reservation: crew members + guest slots.
    expect(placer.calls[0]).toEqual({ show: s.show, reservation: 1 + 5 });
  });

  it("live_state_reports_the_placement", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    await livePlacement(s.show, 3);
    expect((await value(ops(deps).getShow(s.admin, s.ps, s.crewList))).live).toEqual({ state: "ready", sessions: 3 });
  });
});
