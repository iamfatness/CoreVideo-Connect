// The ConnectAdmin operations (src/adminApi.ts, plan "Shared interfaces"), used by the entrypoint
// in src/rpc.ts and, with test deps, by the tests. Manage is the only caller in production.
//
// Every org method, in this order:
//   1. parses the caller, the platform show and the crew (RPC arguments are untrusted input: 400);
//   2. checks the caller: caller.org_id === show.org_id and org_role owner or admin, else exactly
//      {ok: false, status: 403, error: "forbidden"} (nothing read; no show data);
//   3. reads the stored show. A stored show whose org is not show.org_id (a platform show naming
//      another org's id) is treated exactly like an unknown show: getShow answers the disabled view,
//      every other method 404 not_enabled, and enableShow 409 conflict, the same answer as for a
//      show this org already enabled. So the answers never tell another org's show from an unknown
//      or an own one, except that enableShow says the id is taken (it cannot create it); show ids
//      are the platform's random ids and only Manage names them. A show never changes org: every
//      write is also guarded on the stored org (src/db.ts GUARD);
//   4. reconciles the stored show with the platform: name, slug, archived, and the crew (people
//      added with their crew role's default template, renamed, or removed; open invites as
//      Invited rows that carry over to the person who accepts; see reconcile), as one
//      version-guarded write when anything changed. A crew that would take the show past 100
//      members is refused (409 crew_too_large, nothing written); getShow and removeGuest still run
//      on the stored show then, so an admin can see the show and make room;
//   5. runs the operation as one version-guarded write of the whole new model, after validating
//      the resolved ShowConfig (the node's, without Invited rows) and the prospective one (every
//      Invited row as the person it would become, so a carry-over can never be invalid).
//
// Crew reconcile never cuts audio: a person missing from the crew while the show has a live
// placement is marked gone (gone_at): signed-in joins refuse them and Manage no longer sees them,
// but the node config keeps them, so a connected session is never dropped. They are purged
// (member, overrides, assigns) when the placement ends (purgeGoneMembers, run by the cron and by the
// next reconcile), or at once when no placement is live. A person who returns before the purge has
// gone_at cleared and keeps their settings.

import type {
  AdminShow,
  Caller,
  Channel,
  ConnectAdminApi,
  CrewEntry,
  CrewMember,
  MemberSettings,
  NodeAction,
  PlatformShow,
  RoleTemplate,
  RpcResult,
  ShowSettings,
} from "./adminApi";
import { sessionsOf } from "./alloc/allocator";
import { listNodes, nodeAction, putFleetSettings } from "./alloc/servers";
import { createModel, insertLink, listLinks, loadShow, PARK_TTL_S, prospectiveConfig, reservation, resolveConfig, revokeLink, showsWithDuePurge, writeModel, type MemberRec, type Model, type Snapshot } from "./db";
import { HttpError } from "./http";
import { codeHash, newGuestCode, newLinkId, newMemberId } from "./ids";
import { placeChecked } from "./join";
import { PlacerConfigError, type Placement } from "./placer";
import { defaultRole, SEED_CHANNELS, SEED_ROLES } from "./roles";
import {
  DEFAULT_DUCK_DB,
  isInvite,
  MAX_MEMBERS,
  parseCaller,
  parseChannels,
  parseCrew,
  parseFeeds,
  parseFleetSettings,
  parseGuest,
  parseIfbs,
  parseLinkId,
  parseLinkRequest,
  parseMemberId,
  parseMemberSettings,
  parseNodeAction,
  parseNodeId,
  parsePlatformShow,
  parseRole,
  parseSettings,
  validateShowConfig,
} from "./validate";
import type { Deps } from "./index";

export type AdminCtx = { env: Env; deps: Deps };

type Fail = { ok: false; status: 400 | 403 | 404 | 409 | 503; error: string };
const fail = (status: Fail["status"], error: string): Fail => ({ ok: false, status, error });
const FORBIDDEN: Fail = { ok: false, status: 403, error: "forbidden" };
const CREW_TOO_LARGE: Fail = { ok: false, status: 409, error: "crew_too_large" };
const ok = <T>(value: T): RpcResult<T> => ({ ok: true, value });

/** Write attempts before a write that keeps losing races answers 409. */
const RETRIES = 5;

const DEFAULT_SETTINGS: ShowSettings = { region: "us-east-1", guest_slots: 5, starts_at: null, ends_at: null, ifb_duck_db: DEFAULT_DUCK_DB };

const clone = <T>(v: T): T => structuredClone(v);
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
const isOrgAdmin = (c: Caller) => c.org_role === "owner" || c.org_role === "admin";
const isPlatformAdmin = (c: Caller) => c.platform_roles.includes("platform_admin");

/** Runs an operation; a parse failure is 400, anything unexpected is logged and answered 503. */
async function guard<T>(what: string, f: () => Promise<RpcResult<T>>): Promise<RpcResult<T>> {
  try {
    return await f();
  } catch (e) {
    if (e instanceof HttpError && e.status === 400) return fail(400, e.code);
    const misconfigured = e instanceof PlacerConfigError;
    console.error(JSON.stringify({ msg: misconfigured ? "ConnectAdmin misconfigured" : "ConnectAdmin failed", method: what, error: e instanceof Error ? (e.stack ?? e.message) : String(e) }));
    return fail(503, "unavailable");
  }
}

// ---- model edits (pure) ----

/** Drops role and override references to channels, feeds and IFBs the model no longer has. */
function stripRefs(m: Model): void {
  const ch = new Set(m.channels.map((c) => c.id));
  const fe = new Set(m.feeds.map((f) => f.id));
  const ib = new Set(m.ifbs.map((i) => i.id));
  for (const r of m.roles) {
    r.assigns = r.assigns.filter((a) => ch.has(a.channel));
    if (r.feeds !== "all") r.feeds = r.feeds.filter((f) => fe.has(f.feed));
    if (r.ifbs !== "all") r.ifbs = r.ifbs.filter((i) => ib.has(i));
  }
  for (const x of m.members) {
    x.overrides.assigns = x.overrides.assigns.filter((a) => ch.has(a.channel));
    x.overrides.feeds = x.overrides.feeds.filter((f) => fe.has(f.feed));
    x.overrides.ifbs = x.overrides.ifbs.filter((i) => ib.has(i.ifb));
  }
}

/** Removes members, with the feeds they publish and the IFBs they are talent of. */
function dropMembers(m: Model, ids: Set<string>): void {
  if (ids.size === 0) return;
  m.members = m.members.filter((x) => !ids.has(x.id));
  m.feeds = m.feeds.filter((f) => !ids.has(f.publisher));
  m.ifbs = m.ifbs.filter((i) => !ids.has(i.talent));
  stripRefs(m);
}

/** Every id a role or override names must exist (400 otherwise; never silently dropped). */
function checkRefs(m: Model, assigns: { channel: number }[], feeds: { feed: number }[], ifbs: number[]): Fail | null {
  const ch = new Set(m.channels.map((c) => c.id));
  const fe = new Set(m.feeds.map((f) => f.id));
  const ib = new Set(m.ifbs.map((i) => i.id));
  if (assigns.some((a) => !ch.has(a.channel))) return fail(400, "missing_channel");
  if (feeds.some((f) => !fe.has(f.feed))) return fail(400, "missing_feed");
  if (ifbs.some((i) => !ib.has(i))) return fail(400, "missing_ifb");
  return null;
}

const NO_OVERRIDES = (): MemberRec["overrides"] => ({ assigns: [], feeds: [], ifbs: [], controller: null, all_talk: null });

/**
 * The model reconciled with the platform show and crew at `now`; `live`: the show has a live
 * placement. 409 crew_too_large when the crew would take the show past MAX_MEMBERS (every row
 * counts: people, gone people, guests and invited rows).
 *
 * Invite entries (open Manage invites) are Invited rows. Only `from_invite` (the invite a person
 * accepted, recorded by Manage) turns an Invited row into that person's row; names and emails are
 * never matched. In order:
 *   0. a person row whose `invite` (provenance) is still listed as an invite entry is kept as it
 *      is (a stale or overlapping call that predates the acceptance), unless it is already gone
 *      and nothing is live (then it is dropped as any gone row would be);
 *   1. a person entry with no row whose `from_invite` names an Invited row takes that row over
 *      (id, role, overrides, tally PIN kept; the accepter's name);
 *   2. a person entry that already has a row (present or gone) wins: the Invited row its
 *      `from_invite` names is parked (when it has an email) and dropped;
 *   3. person rows: renamed, marked gone while live, or dropped;
 *   4. Invited rows whose invite left the crew are parked (when they have an email, replacing an
 *      older park for that email) and dropped at once (they are never in a node config);
 *   5. new invite entries get an Invited row, restored from a park for the same show and email
 *      younger than PARK_TTL_S (references the show no longer has are stripped; a restore keeps
 *      the parked role and ignores the new entry's crew_role);
 *   6. new person entries get a row with their crew role's default template.
 * An archived show keeps no parked settings.
 */
export function reconcile(model: Model, show: PlatformShow, entries: CrewEntry[], live: boolean, now: number): Model | Fail {
  const people = entries.filter((c): c is CrewMember => !isInvite(c));
  const invites = entries.filter(isInvite);
  const m = clone(model);
  m.row.name = show.name;
  m.row.slug = show.slug;
  m.row.archived = show.archived;
  const listedInvites = new Map(invites.map((c) => [c.invite_id, c]));
  const byPerson = new Map(people.map((c) => [c.person_id, c]));
  const personRows = new Map(m.members.filter((x) => x.kind === "person").map((x) => [x.person!, x]));
  const invitedRows = new Map(m.members.filter((x) => x.kind === "invited").map((x) => [x.invite!, x]));
  const drop = new Set<string>();
  const park = (x: MemberRec) => {
    if (x.email === null) return;
    m.parked = m.parked.filter((p) => p.email !== x.email);
    m.parked.push({ email: x.email, role: x.role, tally_pin: x.tally_pin, overrides: clone(x.overrides), parked_at: now });
  };

  // 0.
  const accepted = new Set([...personRows.values()].filter((x) => x.invite !== null && listedInvites.has(x.invite)).map((x) => x.id));
  // 1 and 2.
  for (const c of people) {
    const x = c.from_invite ? invitedRows.get(c.from_invite) : undefined;
    if (!x) continue;
    invitedRows.delete(x.invite!);
    if (personRows.has(c.person_id)) {
      park(x);
      drop.add(x.id);
    } else {
      x.kind = "person";
      x.person = c.person_id;
      x.email = null;
      x.restored_at = null;
      x.name = c.name;
      personRows.set(c.person_id, x);
    }
  }
  // 3.
  for (const x of personRows.values()) {
    const c = byPerson.get(x.person!);
    if (c) {
      x.name = c.name;
      x.gone_at = null;
    } else if (accepted.has(x.id) && (live || x.gone_at === null)) {
      // kept as it is
    } else if (live) {
      x.gone_at ??= now;
    } else {
      drop.add(x.id);
    }
  }
  // 4.
  for (const x of invitedRows.values()) {
    const c = listedInvites.get(x.invite!);
    if (c) {
      x.name = c.name;
      x.email = c.email;
    } else {
      park(x);
      drop.add(x.id);
    }
  }
  dropMembers(m, drop);
  // 5.
  const haveInvite = new Set(m.members.map((x) => x.invite).filter((v) => v !== null));
  for (const c of invites) {
    if (haveInvite.has(c.invite_id)) continue;
    const p = c.email === null ? undefined : m.parked.find((y) => y.email === c.email && y.parked_at > now - PARK_TTL_S);
    const base = { id: newMemberId(), kind: "invited" as const, person: null, invite: c.invite_id, email: c.email, name: c.name, gone_at: null };
    if (p) {
      m.parked = m.parked.filter((y) => y !== p);
      m.members.push({ ...base, restored_at: now, role: p.role, tally_pin: p.tally_pin, overrides: clone(p.overrides) });
      stripRefs(m);
    } else {
      m.members.push({ ...base, restored_at: null, role: defaultRole(c.crew_role), tally_pin: null, overrides: NO_OVERRIDES() });
    }
  }
  if (show.archived) m.parked = [];
  // 6.
  const present = new Set(m.members.map((x) => x.person));
  const added = people.filter((c) => !present.has(c.person_id));
  if (m.members.length + added.length > MAX_MEMBERS) return CREW_TOO_LARGE;
  for (const c of added) {
    m.members.push({ id: newMemberId(), kind: "person", person: c.person_id, invite: null, email: null, restored_at: null, name: c.name, role: defaultRole(c.crew_role), tally_pin: null, overrides: NO_OVERRIDES(), gone_at: null });
  }
  return m;
}

/** The node's config, then the prospective one (every Invited row as the person it would become). */
function configProblem(m: Model): string | null {
  return validateShowConfig(resolveConfig(m)) ?? validateShowConfig(prospectiveConfig(m));
}

/** Logs each Invited row `next` restored from parked settings (never the email). */
function logRestores(prev: Model, next: Model): void {
  const had = new Set(prev.members.map((x) => x.id));
  for (const x of next.members) {
    if (x.kind === "invited" && x.restored_at !== null && !had.has(x.id)) console.log(JSON.stringify({ msg: "invited settings restored", show: next.row.id, member: x.id }));
  }
}

// ---- writes ----

/**
 * Applies `change` to a fresh snapshot until its guarded write lands. `change` returns the next
 * model or a failure. The resolved config must validate (400 otherwise). Returns the snapshot the
 * write produced (or the unchanged one when nothing changed).
 */
async function configWrite(db: D1Database, show: string, first: Snapshot, change: (s: Snapshot) => Model | Fail): Promise<Snapshot | Fail> {
  let snap: Snapshot | null = first;
  for (let k = 0; k < RETRIES; k++) {
    if (k > 0) snap = await loadShow(db, show);
    if (!snap) return fail(404, "not_enabled");
    const next = change(snap);
    if ("ok" in next) return next;
    if (same(next, snap.model)) return snap;
    const problem = configProblem(next);
    if (problem) return fail(400, problem);
    if (await writeModel(db, snap.model.row.version, next)) {
      logRestores(snap.model, next);
      return (await loadShow(db, show)) ?? fail(404, "not_enabled");
    }
  }
  return fail(409, "conflict");
}

/** Purges gone members of every show whose placement has ended. Returns how many shows changed. */
export async function purgeGoneMembers(db: D1Database, _now: number): Promise<number> {
  let purged = 0;
  for (const show of await showsWithDuePurge(db)) {
    const snap = await loadShow(db, show);
    if (!snap) continue;
    const r = await configWrite(db, show, snap, (s) => {
      if (s.live) return s.model; // placed again meanwhile: keep them
      const m = clone(s.model);
      dropMembers(m, new Set(m.members.filter((x) => x.gone_at !== null).map((x) => x.id)));
      return m;
    });
    if ("ok" in r) console.error(JSON.stringify({ msg: "gone member purge failed", show, error: r.error }));
    else if (r.model.row.version !== snap.model.row.version) purged++;
  }
  return purged;
}

// ---- the view Manage gets ----

function liveState(snap: Snapshot): AdminShow["live"] {
  if (!snap.live) return { state: "idle", sessions: 0 };
  const sessions = sessionsOf({ last_sessions_json: snap.live.sessions_json })[snap.model.row.id] ?? 0;
  return { state: snap.live.node_state === "running" ? "ready" : "starting", sessions };
}

async function view(db: D1Database, snap: Snapshot, live?: AdminShow["live"]): Promise<AdminShow> {
  const m = snap.model;
  // Invited rows: the config they would get as a person, with person: null.
  const effective = new Map(prospectiveConfig(m).members.map((x) => [x.id, x]));
  const present = m.members.filter((x) => x.gone_at === null);
  return {
    enabled: true,
    version: m.row.version,
    settings: { region: m.row.region, guest_slots: m.row.guest_slots, starts_at: m.row.starts_at, ends_at: m.row.ends_at, ifb_duck_db: m.row.ifb_duck_db },
    channels: m.channels,
    roles: m.roles,
    members: present.map((x) => {
      const e = effective.get(x.id)!;
      return {
        member: x.id,
        role: x.role,
        overrides: x.overrides,
        tally_pin: x.tally_pin,
        kind: x.kind,
        person: x.person,
        invite: x.invite,
        restored_at: x.kind === "invited" ? x.restored_at : null,
        name: x.name,
        effective: x.kind === "invited" ? { ...e, person: null } : e,
      };
    }),
    members_total: m.members.length,
    feeds: m.feeds,
    ifbs: m.ifbs,
    links: await listLinks(db, m.row.id),
    live: live ?? liveState(snap),
  };
}

const DISABLED: AdminShow = { enabled: false, version: 0, settings: DEFAULT_SETTINGS, channels: [], roles: [], members: [], members_total: 0, feeds: [], ifbs: [], links: [], live: { state: "idle", sessions: 0 } };

// ---- the operations ----

type OrgArgs = { caller: Caller; show: PlatformShow; crew: CrewEntry[] };
type OrgStep<T> = (a: OrgArgs, snap: Snapshot) => Promise<RpcResult<T>>;

export function adminOps(c: AdminCtx): ConnectAdminApi {
  const db = c.env.DB;
  const now = () => c.deps.now();

  /**
   * Steps 1-4 of every org method; `step` gets a reconciled snapshot of an enabled show of the
   * caller's org. `disabled` answers for an unknown show and for another org's show alike.
   * `overCap`: run `step` on the stored snapshot when the crew is too large to reconcile.
   */
  function org<T>(
    what: string,
    rawCaller: unknown,
    rawShow: unknown,
    rawCrew: unknown,
    step: OrgStep<T>,
    o: { disabled?: (a: OrgArgs) => Promise<RpcResult<T>>; overCap?: boolean } = {},
  ) {
    return guard(what, async () => {
      const a: OrgArgs = { caller: parseCaller(rawCaller), show: parsePlatformShow(rawShow), crew: parseCrew(rawCrew) };
      if (a.caller.org_id !== a.show.org_id || !isOrgAdmin(a.caller)) return FORBIDDEN;
      const stored = await loadShow(db, a.show.id);
      const snap = stored && stored.model.row.org === a.show.org_id ? stored : null;
      if (!snap) return o.disabled ? o.disabled(a) : fail(404, "not_enabled");
      const r = await configWrite(db, a.show.id, snap, (s) => reconcile(s.model, a.show, a.crew, s.live !== null, now()));
      if ("ok" in r) {
        if (r.error === CREW_TOO_LARGE.error && o.overCap) return step(a, snap);
        return r;
      }
      return step(a, r);
    });
  }

  /** An org method that writes the model and answers with the new view. */
  function write(what: string, rawCaller: unknown, rawShow: unknown, rawCrew: unknown, change: (a: OrgArgs, model: Model, s: Snapshot) => Model | Fail, overCap = false) {
    return org<AdminShow>(
      what,
      rawCaller,
      rawShow,
      rawCrew,
      async (a, snap) => {
        const r = await configWrite(db, a.show.id, snap, (s) => change(a, clone(s.model), s));
        return "ok" in r ? r : ok(await view(db, r));
      },
      { overCap },
    );
  }

  function platform<T>(what: string, rawCaller: unknown, f: () => Promise<RpcResult<T>>) {
    return guard(what, async () => {
      if (!isPlatformAdmin(parseCaller(rawCaller))) return FORBIDDEN;
      return f();
    });
  }

  return {
    getShow: (caller, show, crew) =>
      org("getShow", caller, show, crew, async (_a, snap) => ok(await view(db, snap)), { disabled: async () => ok(DISABLED), overCap: true }),

    enableShow: (caller, show, crew, s) =>
      org<AdminShow>(
        "enableShow",
        caller,
        show,
        crew,
        // Already enabled by this org: the same 409 as for an id another org holds.
        async () => fail(409, "conflict"),
        {
          disabled: async (a) => {
          const st = parseSettings(s);
          const empty: Model = {
            row: { id: a.show.id, org: a.show.org_id, name: a.show.name, slug: a.show.slug, archived: a.show.archived, ...st, version: 1 },
            channels: clone([...SEED_CHANNELS]),
            roles: clone(SEED_ROLES),
            members: [],
            feeds: [],
            ifbs: [],
            parked: [],
          };
          const model = reconcile(empty, a.show, a.crew, false, now());
          if ("ok" in model) return model;
          const problem = configProblem(model);
          if (problem) return fail(400, problem);
          // False when the id is taken, by this org (a race) or by another one: 409 either way.
          if (!(await createModel(db, model))) return fail(409, "conflict");
          const snap = await loadShow(db, a.show.id);
          return snap && snap.model.row.org === a.show.org_id ? ok(await view(db, snap)) : fail(409, "conflict");
          },
        },
      ),

    putSettings: (caller, show, crew, s) =>
      write("putSettings", caller, show, crew, (_a, m, snap) => {
        const st = parseSettings(s);
        // A live show is never moved: its region (and so its allocator) is fixed while placed.
        if (st.region !== m.row.region && snap.live) return fail(409, "live");
        m.row = { ...m.row, ...st };
        return m;
      }),

    putChannels: (caller, show, crew, channels) =>
      write("putChannels", caller, show, crew, (_a, m) => {
        m.channels = parseChannels(channels).sort((x, y) => x.id - y.id) as Channel[];
        stripRefs(m);
        return m;
      }),

    putRole: (caller, show, crew, role) =>
      write("putRole", caller, show, crew, (_a, m) => {
        const r: RoleTemplate = parseRole(role);
        const bad = checkRefs(m, r.assigns, r.feeds === "all" ? [] : r.feeds, r.ifbs === "all" ? [] : r.ifbs);
        if (bad) return bad;
        r.assigns.sort((x, y) => x.channel - y.channel);
        m.roles = m.roles.map((x) => (x.id === r.id ? r : x));
        return m;
      }),

    putMember: (caller, show, crew, member) =>
      write("putMember", caller, show, crew, (_a, m) => {
        const s: MemberSettings = parseMemberSettings(member);
        const x = m.members.find((y) => y.id === s.member && y.gone_at === null);
        if (!x) return fail(404, "not_found");
        const o = s.overrides;
        const bad = checkRefs(m, o.assigns, o.feeds, o.ifbs.map((i) => i.ifb));
        if (bad) return bad;
        x.role = s.role;
        x.tally_pin = s.tally_pin;
        x.overrides = { ...o, assigns: [...o.assigns].sort((p, q) => p.channel - q.channel), feeds: [...o.feeds].sort((p, q) => p.feed - q.feed), ifbs: [...o.ifbs].sort((p, q) => p.ifb - q.ifb) };
        return m;
      }),

    addGuest: (caller, show, crew, g) =>
      write("addGuest", caller, show, crew, (_a, m) => {
        const guest = parseGuest(g);
        m.members.push({ id: newMemberId(), kind: "guest_link", person: null, invite: null, email: null, restored_at: null, name: guest.name, role: guest.role, tally_pin: null, overrides: NO_OVERRIDES(), gone_at: null });
        return m;
      }),

    removeGuest: (caller, show, crew, member) =>
      write("removeGuest", caller, show, crew, (_a, m) => {
        const id = parseMemberId(member);
        if (!m.members.some((x) => x.id === id && x.kind === "guest_link")) return fail(404, "not_found");
        dropMembers(m, new Set([id]));
        return m;
      }, true),

    putFeeds: (caller, show, crew, feeds) =>
      write("putFeeds", caller, show, crew, (_a, m) => {
        m.feeds = parseFeeds(feeds).sort((x, y) => x.id - y.id);
        stripRefs(m);
        return m;
      }),

    putIfbs: (caller, show, crew, ifbs) =>
      write("putIfbs", caller, show, crew, (_a, m) => {
        m.ifbs = parseIfbs(ifbs).sort((x, y) => x.id - y.id);
        stripRefs(m);
        return m;
      }),

    createLink: (caller, show, crew, l) =>
      org("createLink", caller, show, crew, async (a) => {
        const req = parseLinkRequest(l, now());
        const code = newGuestCode();
        const id = newLinkId();
        // The member must be a guest_link member of THIS show, checked in the insert itself.
        if (!(await insertLink(db, { id, code_hash: await codeHash(code), show: a.show.id, member: req.member, expires_at: req.expires_at, max_uses: req.max_uses }))) {
          return fail(404, "not_found");
        }
        // The code travels only in the URL fragment, which browsers never send to a server or in
        // Referer; the web client reads location.hash and posts the code in a JSON body.
        return ok({ id, url: `${new URL(c.env.PUBLIC_ORIGIN).origin}/j#${code}` });
      }),

    revokeLink: (caller, show, crew, link) =>
      org("revokeLink", caller, show, crew, async (a, snap) => {
        const id = parseLinkId(link);
        if (!(await revokeLink(db, a.show.id, id))) return fail(404, "not_found");
        return ok(await view(db, snap));
      }),

    startShow: (caller, show, crew) =>
      org("startShow", caller, show, crew, async (a, snap) => {
        if (snap.model.row.archived) return fail(409, "archived");
        const n = await reservation(db, a.show.id);
        if (n === null) return fail(404, "not_enabled");
        const p: Placement = await placeChecked(c.deps.placer, a.show.id, n);
        const v = await view(db, (await loadShow(db, a.show.id)) ?? snap);
        return ok({ ...v, live: { state: p.state, sessions: v.live.sessions } });
      }),

    syncCrew: (caller, show, crew) => org("syncCrew", caller, show, crew, async () => ok(null)),

    listNodes: (caller) => platform("listNodes", caller, async () => ok(await listNodes(c))),

    nodeAction: (caller, node, action) =>
      platform("nodeAction", caller, async () => {
        const id = parseNodeId(node);
        const act: NodeAction = parseNodeAction(action);
        return nodeAction(id, act, c);
      }),

    putFleetSettings: (caller, s) => platform("putFleetSettings", caller, async () => ok(await putFleetSettings(parseFleetSettings(s), c))),
  };
}
