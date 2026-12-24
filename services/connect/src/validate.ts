// Show config validation. `validateShowConfig` applies connect-proto's `validate` rules exactly
// (crates/connect-proto/src/config.rs), in the same order, and then the Worker-only rules below.
// The parsers check request bodies field by field (types, unknown members, id shapes) before a
// candidate config is built and validated as a whole.

import type { Assign } from "../../../web/src/protocol/Assign";
import type { Channel } from "../../../web/src/protocol/Channel";
import type { MemberConfig } from "../../../web/src/protocol/MemberConfig";
import type { ShowConfig } from "../../../web/src/protocol/ShowConfig";
import { HttpError, isObjectWith } from "./http";
import { MAX_NAME_CHARS, normalizeLabel } from "./names";
import { MEMBER_ID, ORG_ID, SHOW_ID } from "./sign";

// connect-proto constants.
export const MAX_CHANNELS = 128;
export const MAX_MEMBERS = 100;
export const MIN_CHANNEL_ID = 1;
export const MAX_CHANNEL_ID = 128;
export const MIN_LEVEL_DB = -60;
export const MAX_LEVEL_DB = 6;

export const PERSON_ID = /^p_[A-Za-z0-9_-]{16}$/;
export const LINK_ID = /^gl_[a-z2-7]{16}$/;
const COLOR = /^#[0-9a-fA-F]{6}$/;
const REGION = /^[a-z]{2}(-[a-z]+)+-[0-9]$/;
/** Longest show name, scalars. */
const MAX_SHOW_NAME = 80;
/** Longest guest-link life, seconds. */
export const MAX_LINK_LIFE_S = 400 * 86_400;
export const MAX_LINK_USES = 1000;
export const MAX_GUEST_SLOTS = 100;

const bad = (code: string): never => {
  throw new HttpError(400, code);
};

/**
 * connect-proto `ConfigError` names (snake_case) for the same failures, plus Worker-only rules:
 * - channel color is `#rrggbb`; channel and member names are 1-40 scalars after normalization;
 * - member id is `mb_` + 16 lower-case base32; person id `p_` + 16 base64url; kind/person agree;
 * - a platform person is at most one member of a show; a member assigns each channel at most once.
 * The Rust side does not check these yet (recorded for connect-proto to adopt).
 */
export function validateShowConfig(cfg: ShowConfig): string | null {
  // --- connect-proto validate, same order ---
  if (cfg.channels.length > MAX_CHANNELS) return "too_many_channels";
  if (cfg.members.length > MAX_MEMBERS) return "too_many_members";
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
    for (const a of m.assigns) {
      if (!channels.has(a.channel)) return "missing_channel";
      // NaN and infinities fail these comparisons, as in Rust's RangeInclusive::contains.
      if (!(a.level_db >= MIN_LEVEL_DB && a.level_db <= MAX_LEVEL_DB)) return "level";
      if (!(a.pan >= -1 && a.pan <= 1)) return "pan";
    }
  }
  // --- Worker-only ---
  for (const ch of cfg.channels) {
    if (!COLOR.test(ch.color)) return "channel_color";
    if (!isName(ch.name)) return "channel_name";
  }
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
  }
  if (!SHOW_ID.test(cfg.show) || !ORG_ID.test(cfg.org)) return "show_id";
  if (!isName(cfg.name, MAX_SHOW_NAME)) return "show_name";
  return null;
}

function isName(s: unknown, max = MAX_NAME_CHARS): boolean {
  return typeof s === "string" && normalizeLabel(s, max) === s;
}

/** Admin-supplied names: the guest-name rule (strip, trim, refuse empty or too long). */
function normalizeName(v: unknown, max = MAX_NAME_CHARS): string | null {
  return normalizeLabel(v, max);
}

// ---- request bodies ----

export type ShowMeta = {
  org: string;
  name: string;
  region: string;
  starts_at: number | null;
  ends_at: number | null;
  guest_slots: number;
};

const isSeconds = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= 0;

export function parseShowMeta(body: unknown): ShowMeta {
  if (!isObjectWith(body, ["org", "name", "region", "starts_at", "ends_at", "guest_slots"])) bad("body");
  const b = body as Record<string, unknown>;
  if (typeof b.org !== "string" || !ORG_ID.test(b.org)) bad("org");
  const name = normalizeName(b.name, MAX_SHOW_NAME) ?? bad("show_name");
  const region = b.region === undefined ? "us-east-1" : b.region;
  if (typeof region !== "string" || region.length > 32 || !REGION.test(region)) bad("region");
  const starts_at = b.starts_at ?? null;
  const ends_at = b.ends_at ?? null;
  if (starts_at !== null && !isSeconds(starts_at)) bad("starts_at");
  if (ends_at !== null && !isSeconds(ends_at)) bad("ends_at");
  if (starts_at !== null && ends_at !== null && (ends_at as number) <= (starts_at as number)) bad("ends_at");
  const guest_slots = b.guest_slots ?? 5;
  if (typeof guest_slots !== "number" || !Number.isInteger(guest_slots) || guest_slots < 0 || guest_slots > MAX_GUEST_SLOTS) bad("guest_slots");
  return {
    org: b.org as string,
    name,
    region: region as string,
    starts_at: starts_at as number | null,
    ends_at: ends_at as number | null,
    guest_slots: guest_slots as number,
  };
}

export function parseChannels(body: unknown): Channel[] {
  if (!Array.isArray(body)) bad("body");
  const list = body as unknown[];
  if (list.length > MAX_CHANNELS) bad("too_many_channels");
  return list.map((c) => {
    if (!isObjectWith(c, ["id", "name", "color"])) bad("channel");
    const o = c as Record<string, unknown>;
    if (typeof o.id !== "number" || !Number.isInteger(o.id)) bad("channel_id");
    if (typeof o.color !== "string" || !COLOR.test(o.color)) bad("channel_color");
    const name = normalizeName(o.name) ?? bad("channel_name");
    return { id: o.id as number, name, color: (o.color as string).toLowerCase() };
  });
}

function parseAssign(a: unknown): Assign {
  if (!isObjectWith(a, ["channel", "talk", "listen", "level_db", "pan"])) bad("assign");
  const o = a as Record<string, unknown>;
  if (typeof o.channel !== "number" || !Number.isInteger(o.channel)) bad("missing_channel");
  if (typeof o.talk !== "boolean" || typeof o.listen !== "boolean") bad("assign");
  if (typeof o.level_db !== "number" || !Number.isFinite(o.level_db)) bad("level");
  if (typeof o.pan !== "number" || !Number.isFinite(o.pan)) bad("pan");
  return { channel: o.channel as number, talk: o.talk as boolean, listen: o.listen as boolean, level_db: o.level_db as number, pan: o.pan as number };
}

/**
 * Protocol v2 show fields this Worker does not store yet (phase 1 Task 4 does): no feeds, no IFBs,
 * the default duck. Grants nothing.
 */
export function noV2Show(): Pick<ShowConfig, "feeds" | "ifbs" | "ifb_duck_db"> {
  return { feeds: [], ifbs: [], ifb_duck_db: -12 };
}

/** Protocol v2 member fields this Worker does not store yet: nothing granted. */
export function noV2Member(): Pick<MemberConfig, "role" | "feeds" | "ifb_talk" | "controller" | "all_talk" | "tally_pin"> {
  return { role: null, feeds: [], ifb_talk: [], controller: false, all_talk: false, tally_pin: null };
}

export function parseMember(id: string, body: unknown): MemberConfig {
  if (!MEMBER_ID.test(id)) bad("member_id");
  if (!isObjectWith(body, ["id", "kind", "person", "name", "assigns"])) bad("body");
  const b = body as Record<string, unknown>;
  if (b.id !== undefined && b.id !== id) bad("member_id");
  if (b.kind !== "person" && b.kind !== "guest_link") bad("member_kind");
  const person = b.person ?? null;
  if (b.kind === "person" ? typeof person !== "string" || !PERSON_ID.test(person) : person !== null) bad("member_person");
  const name = normalizeName(b.name) ?? bad("member_name");
  if (!Array.isArray(b.assigns) || b.assigns.length > MAX_CHANNELS) bad("assigns");
  return { id, kind: b.kind as MemberConfig["kind"], person: person as string | null, name, assigns: (b.assigns as unknown[]).map(parseAssign), ...noV2Member() };
}

export type LinkRequest = { member: string; expires_at: number; max_uses: number };

export function parseLinkRequest(body: unknown, now: number): LinkRequest {
  if (!isObjectWith(body, ["member", "expires_at", "max_uses"])) bad("body");
  const b = body as Record<string, unknown>;
  if (typeof b.member !== "string" || !MEMBER_ID.test(b.member)) bad("member_id");
  if (!isSeconds(b.expires_at) || (b.expires_at as number) <= now || (b.expires_at as number) > now + MAX_LINK_LIFE_S) bad("expires_at");
  if (typeof b.max_uses !== "number" || !Number.isInteger(b.max_uses) || b.max_uses < 1 || b.max_uses > MAX_LINK_USES) bad("max_uses");
  return { member: b.member as string, expires_at: b.expires_at as number, max_uses: b.max_uses as number };
}
