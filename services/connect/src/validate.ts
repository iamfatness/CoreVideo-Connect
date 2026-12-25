// Show config validation and ConnectAdmin argument parsing.
//
// `validateShowConfig` first applies every rule of connect-proto v2's `validate`
// (crates/connect-proto/src/config.rs), in the same order (counts, duck, channel ids, member ids,
// feeds, IFBs, then each member's assigns, feeds, ifb_talk and tally PIN), returning the same
// `ConfigError` name (snake_case) the Rust side returns first. Then the Worker-only rules below,
// which the Rust side does not check (recorded for connect-proto to adopt). The parsers check RPC arguments (untrusted input, even over the
// service binding) field by field before a candidate config is built and validated as a whole.

import type { Assign } from "../../../web/src/protocol/Assign";
import type { Channel } from "../../../web/src/protocol/Channel";
import type { ShowConfig } from "../../../web/src/protocol/ShowConfig";
import type { Caller, CrewEntry, CrewInvite, CrewMember, CrewRole, Feed, FeedAssign, FleetSettings, Ifb, MemberSettings, NodeAction, PlatformShow, RoleId, RoleTemplate, ShowSettings } from "./adminApi";
import { HttpError, isObjectWith } from "./http";
import { MAX_NAME_CHARS, normalizeLabel, normalizeProfileName } from "./names";
import { ROLE_IDS, ROLE_NAMES } from "./roles";
import { MEMBER_ID, ORG_ID, SHOW_ID } from "./sign";

// connect-proto constants.
export const MAX_CHANNELS = 128;
export const MAX_MEMBERS = 100;
export const MIN_CHANNEL_ID = 1;
export const MAX_CHANNEL_ID = 128;
export const MIN_LEVEL_DB = -60;
export const MAX_LEVEL_DB = 6;
export const MAX_FEEDS = 64;
export const MAX_IFBS = 32;
export const MIN_DUCK_DB = -40;
export const MAX_DUCK_DB = 0;
export const DEFAULT_DUCK_DB = -12;
export const MAX_TALLY_PIN = 99_999_999;

export const PERSON_ID = /^p_[A-Za-z0-9_-]{16}$/;
/** A Manage org invite id (`newId("i")`, Manage `ID_RE.i`). */
export const INVITE_ID = /^i_[A-Za-z0-9_-]{16}$/;
export const LINK_ID = /^gl_[a-z2-7]{16}$/;
/** Platform show slug (cvp-platform-core shows.ts SLUG_RE): a DNS label of 3-48. */
export const SLUG = /^[a-z0-9](?:[a-z0-9]|-(?!-)){1,46}[a-z0-9]$/;
const COLOR = /^#[0-9a-fA-F]{6}$/;
const REGION = /^[a-z]{2}(-[a-z]+)+-[0-9]$/;
const NODE_ID = /^[a-z2-7]{16}$/;
/** Longest show name, scalars. */
export const MAX_SHOW_NAME = 80;
/** Longest guest-link life, seconds. */
export const MAX_LINK_LIFE_S = 400 * 86_400;
export const MAX_LINK_USES = 1000;
export const MAX_GUEST_SLOTS = 100;
/** Longest crew list Manage may pass (an org's people; only MAX_MEMBERS can become members). */
export const MAX_CREW = 1000;
const ROLE_DISPLAY = new Set(Object.values(ROLE_NAMES));

const bad = (code: string): never => {
  throw new HttpError(400, code);
};

const levelOk = (v: number) => v >= MIN_LEVEL_DB && v <= MAX_LEVEL_DB; // NaN fails, as RangeInclusive::contains
const panOk = (v: number) => v >= -1 && v <= 1;

/**
 * connect-proto `ConfigError` names for the same failures, then the Worker-only rules:
 * - channel and feed colors are `#rrggbb`; channel, member, feed and IFB names are 1-40 scalars
 *   after normalization; show name 1-80;
 * - member id `mb_` + 16 lower-case base32; person id `p_` + 16 base64url; kind/person agree;
 * - a platform person is at most one member of a show; a member lists each channel, feed and IFB
 *   at most once; role is null or one of the seven template names (Director included);
 *   controller/all_talk are booleans; a tally PIN is an integer 0..=99_999_999.
 */
export function validateShowConfig(cfg: ShowConfig): string | null {
  // --- connect-proto validate, same order ---
  if (cfg.channels.length > MAX_CHANNELS) return "too_many_channels";
  if (cfg.members.length > MAX_MEMBERS) return "too_many_members";
  if (cfg.feeds.length > MAX_FEEDS) return "too_many_feeds";
  if (cfg.ifbs.length > MAX_IFBS) return "too_many_ifbs";
  if (!(cfg.ifb_duck_db >= MIN_DUCK_DB && cfg.ifb_duck_db <= MAX_DUCK_DB)) return "duck";
  const channels = new Set<number>();
  for (const ch of cfg.channels) {
    if (!Number.isInteger(ch.id) || ch.id < MIN_CHANNEL_ID || ch.id > MAX_CHANNEL_ID) return "channel_id";
    if (channels.has(ch.id)) return "duplicate_channel_id";
    channels.add(ch.id);
  }
  const members = new Set<string>();
  for (const m of cfg.members) {
    if (members.has(m.id)) return "duplicate_member_id";
    members.add(m.id);
  }
  const feeds = new Set<number>();
  for (const f of cfg.feeds) {
    if (!Number.isInteger(f.id) || f.id < 1 || f.id > MAX_FEEDS) return "feed_id";
    if (feeds.has(f.id)) return "duplicate_feed_id";
    feeds.add(f.id);
    if (!members.has(f.publisher)) return "missing_member";
  }
  const ifbs = new Set<number>();
  for (const i of cfg.ifbs) {
    if (!Number.isInteger(i.id) || i.id < 1 || i.id > MAX_IFBS) return "ifb_id";
    if (ifbs.has(i.id)) return "duplicate_ifb_id";
    ifbs.add(i.id);
    if (!members.has(i.talent)) return "missing_member";
  }
  for (const m of cfg.members) {
    for (const a of m.assigns) {
      if (!channels.has(a.channel)) return "missing_channel";
      if (!levelOk(a.level_db)) return "level";
      if (!panOk(a.pan)) return "pan";
    }
    for (const a of m.feeds) {
      if (!feeds.has(a.feed)) return "missing_feed";
      if (!levelOk(a.level_db)) return "level";
      if (!panOk(a.pan)) return "pan";
    }
    if (m.ifb_talk.some((i) => !ifbs.has(i))) return "missing_ifb";
    if (m.tally_pin !== null && m.tally_pin > MAX_TALLY_PIN) return "tally_pin";
  }
  // --- Worker-only ---
  for (const ch of cfg.channels) {
    if (!COLOR.test(ch.color)) return "channel_color";
    if (!isName(ch.name)) return "channel_name";
  }
  for (const f of cfg.feeds) {
    if (!COLOR.test(f.color)) return "feed_color";
    if (!isName(f.name)) return "feed_name";
  }
  for (const i of cfg.ifbs) if (!isName(i.name)) return "ifb_name";
  const persons = new Set<string>();
  for (const m of cfg.members) {
    if (!MEMBER_ID.test(m.id)) return "member_id";
    if (!isName(m.name)) return "member_name";
    if (m.kind === "person") {
      if (typeof m.person !== "string" || !PERSON_ID.test(m.person)) return "member_person";
      if (persons.has(m.person)) return "duplicate_person";
      persons.add(m.person);
    } else if (m.kind === "guest_link") {
      if (m.person !== null) return "member_person";
    } else {
      return "member_kind";
    }
    const seen = new Set<number>();
    for (const a of m.assigns) {
      if (seen.has(a.channel)) return "duplicate_assign";
      seen.add(a.channel);
      if (typeof a.talk !== "boolean" || typeof a.listen !== "boolean") return "assign";
    }
    if (new Set(m.feeds.map((f) => f.feed)).size !== m.feeds.length) return "duplicate_feed_assign";
    if (new Set(m.ifb_talk).size !== m.ifb_talk.length) return "duplicate_ifb_talk";
    if (m.role !== null && !ROLE_DISPLAY.has(m.role)) return "role";
    if (typeof m.controller !== "boolean" || typeof m.all_talk !== "boolean") return "member_keys";
    if (m.tally_pin !== null && !(Number.isSafeInteger(m.tally_pin) && m.tally_pin >= 0)) return "tally_pin";
  }
  if (!SHOW_ID.test(cfg.show) || !ORG_ID.test(cfg.org)) return "show_id";
  if (!isName(cfg.name, MAX_SHOW_NAME)) return "show_name";
  return null;
}

function isName(s: unknown, max = MAX_NAME_CHARS): boolean {
  return typeof s === "string" && normalizeLabel(s, max) === s;
}

const isSeconds = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= 0;
const isInt = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v);
const isBool = (v: unknown): v is boolean => typeof v === "boolean";
const obj = (v: unknown, keys: readonly string[], code: string): Record<string, unknown> => {
  if (!isObjectWith(v, keys) || keys.some((k) => !(k in v))) bad(code);
  return v as Record<string, unknown>;
};
const list = (v: unknown, max: number, code: string): unknown[] => {
  if (!Array.isArray(v) || v.length > max) bad(code);
  return v as unknown[];
};

// ---- caller context ----

const ORG_ROLES = new Set(["owner", "admin", "member"]);
const CREW_ROLES = new Set<CrewRole>(["td", "a1", "a2", "gfx", "producer"]);

export function parseCaller(v: unknown): Caller {
  const o = obj(v, ["person_id", "org_id", "org_role", "platform_roles", "acting"], "caller");
  if (typeof o.person_id !== "string" || !PERSON_ID.test(o.person_id)) bad("caller");
  if (typeof o.org_id !== "string" || !ORG_ID.test(o.org_id)) bad("caller");
  if (typeof o.org_role !== "string" || !ORG_ROLES.has(o.org_role)) bad("caller");
  const roles = list(o.platform_roles, 16, "caller");
  if (!roles.every((r) => typeof r === "string" && r.length <= 64)) bad("caller");
  if (!isBool(o.acting)) bad("caller");
  return { person_id: o.person_id as string, org_id: o.org_id as string, org_role: o.org_role as Caller["org_role"], platform_roles: roles as string[], acting: o.acting as boolean };
}

/** The platform show. Its name is the platform's to choose: repaired to Connect's rule, never refused. */
export function parsePlatformShow(v: unknown): PlatformShow {
  const o = obj(v, ["id", "org_id", "name", "slug", "archived"], "show");
  if (typeof o.id !== "string" || !SHOW_ID.test(o.id)) bad("show");
  if (typeof o.org_id !== "string" || !ORG_ID.test(o.org_id)) bad("show");
  if (typeof o.slug !== "string" || !SLUG.test(o.slug)) bad("show");
  if (!isBool(o.archived)) bad("show");
  if (typeof o.name !== "string" || o.name.length > 1024) bad("show");
  const name = repairLabel(o.name as string, MAX_SHOW_NAME) || "Show";
  return { id: o.id as string, org_id: o.org_id as string, name, slug: o.slug as string, archived: o.archived as boolean };
}

// The crew. Names come from platform profiles: repaired (40 scalars), never refused.
export const isInvite = (c: CrewEntry): c is CrewInvite => "invite_id" in c;
const MAX_EMAIL = 320;
const MEMBER_KEYS = ["person_id", "name", "crew_role"] as const;
const MEMBER_FROM_KEYS = [...MEMBER_KEYS, "from_invite"] as const;
const INVITE_KEYS = ["invite_id", "name", "email", "crew_role"] as const;
const has = (v: unknown, k: string): boolean => v !== null && typeof v === "object" && k in v;
const isCrewRole = (v: unknown): v is CrewRole | null => v === null || CREW_ROLES.has(v as CrewRole);
const crewName = (v: unknown, fallback: string): string => {
  if (typeof v !== "string" || v.length > 1024) bad("crew");
  return normalizeProfileName(v as string) || fallback;
};
/** null, or a lower-case trimmed address with one `@` (as Manage normalises it). */
const isCrewEmail = (v: unknown): v is string | null =>
  v === null || (typeof v === "string" && v.length <= MAX_EMAIL && v === v.trim().toLowerCase() && v.split("@").length === 2);


/**
 * Crew entries: `{person_id, name, crew_role}`, `{person_id, name, crew_role, from_invite}` or
 * `{invite_id, name, email, crew_role}`. `from_invite` absent reads as null (Manage before invites).
 * A duplicate person or invite id, two invites with the same email, or a `from_invite` naming an
 * invite entry of the same list: 400 crew.
 */
export function parseCrew(v: unknown): CrewEntry[] {
  const people = new Set<string>();
  const invites = new Set<string>();
  const emails = new Set<string>();
  const fromInvites: string[] = [];
  const crew = list(v, MAX_CREW, "crew").map((c): CrewEntry => {
    if (has(c, "invite_id")) {
      const o = obj(c, INVITE_KEYS, "crew");
      if (typeof o.invite_id !== "string" || !INVITE_ID.test(o.invite_id) || invites.has(o.invite_id)) bad("crew");
      invites.add(o.invite_id as string);
      if (!isCrewRole(o.crew_role) || !isCrewEmail(o.email)) bad("crew");
      // One open invite per email (Manage rule): two would make parking and restoring ambiguous.
      if (o.email !== null) {
        if (emails.has(o.email as string)) bad("crew");
        emails.add(o.email as string);
      }
      return { invite_id: o.invite_id as string, name: crewName(o.name, "Invite link"), email: o.email as string | null, crew_role: o.crew_role as CrewRole | null };
    }
    const o = obj(c, has(c, "from_invite") ? MEMBER_FROM_KEYS : MEMBER_KEYS, "crew");
    if (typeof o.person_id !== "string" || !PERSON_ID.test(o.person_id) || people.has(o.person_id)) bad("crew");
    people.add(o.person_id as string);
    if (!isCrewRole(o.crew_role)) bad("crew");
    const from = o.from_invite ?? null;
    if (from !== null && (typeof from !== "string" || !INVITE_ID.test(from))) bad("crew");
    if (from !== null) fromInvites.push(from as string);
    return { person_id: o.person_id as string, name: crewName(o.name, "Member"), crew_role: o.crew_role as CrewRole | null, from_invite: from as string | null } satisfies CrewMember;
  });
  if (fromInvites.some((i) => invites.has(i))) bad("crew");
  return crew;
}

/** `normalizeProfileName` with another length limit. */
function repairLabel(v: string, max: number): string {
  const once = normalizeLabel(v, 1024);
  if (once === null) return "";
  const cut = [...once].slice(0, max).join("").trim();
  return normalizeLabel(cut, max) ?? "";
}

// ---- show settings ----

export function parseSettings(v: unknown): ShowSettings {
  const o = obj(v, ["region", "guest_slots", "starts_at", "ends_at", "ifb_duck_db"], "settings");
  if (typeof o.region !== "string" || o.region.length > 32 || !REGION.test(o.region)) bad("region");
  if (o.starts_at !== null && !isSeconds(o.starts_at)) bad("starts_at");
  if (o.ends_at !== null && !isSeconds(o.ends_at)) bad("ends_at");
  if (o.starts_at !== null && o.ends_at !== null && (o.ends_at as number) <= (o.starts_at as number)) bad("ends_at");
  if (!isInt(o.guest_slots) || o.guest_slots < 0 || o.guest_slots > MAX_GUEST_SLOTS) bad("guest_slots");
  if (typeof o.ifb_duck_db !== "number" || !(o.ifb_duck_db >= MIN_DUCK_DB && o.ifb_duck_db <= MAX_DUCK_DB)) bad("duck");
  return { region: o.region as string, guest_slots: o.guest_slots as number, starts_at: o.starts_at as number | null, ends_at: o.ends_at as number | null, ifb_duck_db: o.ifb_duck_db as number };
}

// ---- channels, roles, members, feeds, IFBs ----

export function parseChannels(v: unknown): Channel[] {
  const ids = new Set<number>();
  return list(v, MAX_CHANNELS, "channels").map((c) => {
    const o = obj(c, ["id", "name", "color"], "channel");
    if (!isInt(o.id) || o.id < MIN_CHANNEL_ID || o.id > MAX_CHANNEL_ID) bad("channel_id");
    if (ids.has(o.id as number)) bad("duplicate_channel_id");
    ids.add(o.id as number);
    if (typeof o.color !== "string" || !COLOR.test(o.color)) bad("channel_color");
    const name = normalizeLabel(o.name, MAX_NAME_CHARS) ?? bad("channel_name");
    return { id: o.id as number, name, color: (o.color as string).toLowerCase() };
  });
}

function parseAssign(a: unknown): Assign {
  const o = obj(a, ["channel", "talk", "listen", "level_db", "pan"], "assign");
  if (!isInt(o.channel)) bad("missing_channel");
  if (!isBool(o.talk) || !isBool(o.listen)) bad("assign");
  if (typeof o.level_db !== "number" || !levelOk(o.level_db)) bad("level");
  if (typeof o.pan !== "number" || !panOk(o.pan)) bad("pan");
  return { channel: o.channel as number, talk: o.talk as boolean, listen: o.listen as boolean, level_db: o.level_db as number, pan: o.pan as number };
}

function parseAssigns(v: unknown): Assign[] {
  const out = list(v, MAX_CHANNELS, "assigns").map(parseAssign);
  if (new Set(out.map((a) => a.channel)).size !== out.length) bad("duplicate_assign");
  return out;
}

function parseFeedAssign(a: unknown): FeedAssign {
  const o = obj(a, ["feed", "level_db", "pan"], "feed_assign");
  if (!isInt(o.feed)) bad("missing_feed");
  if (typeof o.level_db !== "number" || !levelOk(o.level_db)) bad("level");
  if (typeof o.pan !== "number" || !panOk(o.pan)) bad("pan");
  return { feed: o.feed as number, level_db: o.level_db as number, pan: o.pan as number };
}

function parseFeedAssigns(v: unknown): FeedAssign[] {
  const out = list(v, MAX_FEEDS, "feeds").map(parseFeedAssign);
  if (new Set(out.map((a) => a.feed)).size !== out.length) bad("duplicate_feed_assign");
  return out;
}

export function parseRoleId(v: unknown): RoleId {
  if (typeof v !== "string" || !(ROLE_IDS as readonly string[]).includes(v)) bad("role");
  return v as RoleId;
}

export function parseRole(v: unknown): RoleTemplate {
  const o = obj(v, ["id", "assigns", "feeds", "ifbs", "controller", "all_talk"], "role");
  const id = parseRoleId(o.id);
  const feeds = o.feeds === "all" ? "all" : parseFeedAssigns(o.feeds);
  let ifbs: "all" | number[];
  if (o.ifbs === "all") ifbs = "all";
  else {
    ifbs = list(o.ifbs, MAX_IFBS, "ifbs").map((i) => (isInt(i) ? i : bad("missing_ifb")));
    if (new Set(ifbs).size !== ifbs.length) bad("duplicate_ifb_talk");
  }
  if (!isBool(o.controller) || !isBool(o.all_talk)) bad("role");
  return { id, assigns: parseAssigns(o.assigns), feeds, ifbs, controller: o.controller as boolean, all_talk: o.all_talk as boolean };
}

export function parseMemberId(v: unknown): string {
  if (typeof v !== "string" || !MEMBER_ID.test(v)) bad("member_id");
  return v as string;
}

export function parseMemberSettings(v: unknown): MemberSettings {
  const o = obj(v, ["member", "role", "overrides", "tally_pin"], "member");
  const member = parseMemberId(o.member);
  const role = o.role === null ? null : parseRoleId(o.role);
  if (o.tally_pin !== null && !(isInt(o.tally_pin) && o.tally_pin >= 0 && o.tally_pin <= MAX_TALLY_PIN)) bad("tally_pin");
  const ov = obj(o.overrides, ["assigns", "feeds", "ifbs", "controller", "all_talk"], "overrides");
  const ifbs = list(ov.ifbs, MAX_IFBS, "ifbs").map((i) => {
    const x = obj(i, ["ifb", "allow"], "ifb_override");
    if (!isInt(x.ifb)) bad("missing_ifb");
    if (!isBool(x.allow)) bad("ifb_override");
    return { ifb: x.ifb as number, allow: x.allow as boolean };
  });
  if (new Set(ifbs.map((i) => i.ifb)).size !== ifbs.length) bad("duplicate_ifb_talk");
  if (ov.controller !== null && !isBool(ov.controller)) bad("member_keys");
  if (ov.all_talk !== null && !isBool(ov.all_talk)) bad("member_keys");
  return {
    member,
    role,
    overrides: { assigns: parseAssigns(ov.assigns), feeds: parseFeedAssigns(ov.feeds), ifbs, controller: ov.controller as boolean | null, all_talk: ov.all_talk as boolean | null },
    tally_pin: o.tally_pin as number | null,
  };
}

export function parseGuest(v: unknown): { name: string; role: RoleId | null } {
  const o = obj(v, ["name", "role"], "guest");
  const name = normalizeLabel(o.name, MAX_NAME_CHARS) ?? bad("member_name");
  return { name, role: o.role === null ? null : parseRoleId(o.role) };
}

export function parseFeeds(v: unknown): Feed[] {
  return list(v, MAX_FEEDS + 1, "feeds").map((f) => {
    const o = obj(f, ["id", "name", "color", "publisher"], "feed");
    if (!isInt(o.id)) bad("feed_id");
    if (typeof o.color !== "string" || !COLOR.test(o.color)) bad("feed_color");
    const name = normalizeLabel(o.name, MAX_NAME_CHARS) ?? bad("feed_name");
    return { id: o.id as number, name, color: (o.color as string).toLowerCase(), publisher: parseMemberId(o.publisher) };
  });
}

export function parseIfbs(v: unknown): Ifb[] {
  return list(v, MAX_IFBS + 1, "ifbs").map((i) => {
    const o = obj(i, ["id", "name", "talent"], "ifb");
    if (!isInt(o.id)) bad("ifb_id");
    const name = normalizeLabel(o.name, MAX_NAME_CHARS) ?? bad("ifb_name");
    return { id: o.id as number, name, talent: parseMemberId(o.talent) };
  });
}

// ---- links ----

export type LinkRequest = { member: string; expires_at: number; max_uses: number };

export function parseLinkRequest(v: unknown, now: number): LinkRequest {
  const o = obj(v, ["member", "expires_at", "max_uses"], "link");
  const member = parseMemberId(o.member);
  if (!isSeconds(o.expires_at) || o.expires_at <= now || o.expires_at > now + MAX_LINK_LIFE_S) bad("expires_at");
  if (!isInt(o.max_uses) || o.max_uses < 1 || o.max_uses > MAX_LINK_USES) bad("max_uses");
  return { member, expires_at: o.expires_at as number, max_uses: o.max_uses as number };
}

export function parseLinkId(v: unknown): string {
  if (typeof v !== "string" || !LINK_ID.test(v)) bad("link_id");
  return v as string;
}

// ---- servers ----

const NODE_ACTIONS = new Set<NodeAction>(["start", "stop", "keep_on", "keep_off", "forget"]);

export function parseNodeId(v: unknown): string {
  if (typeof v !== "string" || !NODE_ID.test(v)) bad("node_id");
  return v as string;
}

export function parseNodeAction(v: unknown): NodeAction {
  if (typeof v !== "string" || !NODE_ACTIONS.has(v as NodeAction)) bad("action");
  return v as NodeAction;
}

const FLEET_RANGE = { max_nodes: [0, 100], capacity: [1, 10000], spare_per_region: [0, 10] } as const;

export function parseFleetSettings(v: unknown): Partial<Omit<FleetSettings, "capacity"> & { capacity: number }> {
  const keys = Object.keys(FLEET_RANGE) as (keyof typeof FLEET_RANGE)[];
  if (!isObjectWith(v, keys)) bad("settings");
  const o = v as Record<string, unknown>;
  const out: Partial<Record<keyof typeof FLEET_RANGE, number>> = {};
  for (const k of keys) {
    const x = o[k];
    if (x === undefined) continue;
    const [lo, hi] = FLEET_RANGE[k];
    if (!isInt(x) || x < lo || x > hi) bad(k);
    out[k] = x as number;
  }
  return out;
}
