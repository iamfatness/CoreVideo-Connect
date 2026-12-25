// Role templates and member resolution (spec 7, plan decision 5). A show has seven role templates
// (names fixed, contents editable). A member's effective MemberConfig is its role's grants with the
// member's overrides applied:
//   assigns   an override on a channel replaces the role's assign there; talk = listen = false removes it
//   feeds     "all" = every feed of the show at 0 dB, centre (feeds added later too); a listed role
//             keeps only feeds the show still has; an override adds the feed or replaces its level/pan
//   ifb_talk  "all" = every IFB of the show; override allow true adds, false removes
//   controller, all_talk   the member's override when set, else the role's, else false
// The platform crew role picks the default template: producer -> Producer, td -> TD, a1 and a2 -> A1,
// gfx -> Camera, none -> no role. Director is picked by hand only. Guests default to Talent (Manage).

import type { Assign, Channel, CrewRole, Feed, FeedAssign, Ifb, MemberConfig, MemberSettings, RoleId, RoleTemplate } from "./adminApi";

export const ROLE_IDS: readonly RoleId[] = ["producer", "director", "td", "camera", "talent", "a1", "stage"];

/** What the panel shows (MemberConfig.role). */
export const ROLE_NAMES: Readonly<Record<RoleId, string>> = {
  producer: "Producer",
  director: "Director",
  td: "TD",
  camera: "Camera",
  talent: "Talent",
  a1: "A1",
  stage: "Stage",
};

export const SEED_CHANNELS: readonly Channel[] = [
  { id: 1, name: "Production", color: "#e8606f" },
  { id: 2, name: "Cameras", color: "#d9a326" },
  { id: 3, name: "Audio", color: "#5bbd6a" },
  { id: 4, name: "Stage", color: "#1fbf9f" },
];

const TL = (channel: number): Assign => ({ channel, talk: true, listen: true, level_db: 0, pan: 0 });
const L = (channel: number): Assign => ({ channel, talk: false, listen: true, level_db: 0, pan: 0 });

/** The seven templates every enabled show starts with, in display order. */
export const SEED_ROLES: RoleTemplate[] = [
  { id: "producer", assigns: [TL(1), L(2), L(3), TL(4)], feeds: "all", ifbs: "all", controller: true, all_talk: true },
  { id: "director", assigns: [TL(1), TL(2), L(3), L(4)], feeds: "all", ifbs: "all", controller: true, all_talk: true },
  { id: "td", assigns: [TL(1), TL(2), L(3)], feeds: "all", ifbs: [], controller: true, all_talk: false },
  { id: "camera", assigns: [L(1), TL(2)], feeds: [], ifbs: [], controller: false, all_talk: false },
  { id: "talent", assigns: [], feeds: "all", ifbs: [], controller: false, all_talk: false },
  { id: "a1", assigns: [TL(1), L(2), TL(3)], feeds: "all", ifbs: [], controller: false, all_talk: false },
  { id: "stage", assigns: [TL(1), L(2), TL(4)], feeds: "all", ifbs: [], controller: false, all_talk: false },
];

const CREW_DEFAULT: Readonly<Record<CrewRole, RoleId>> = { producer: "producer", td: "td", a1: "a1", a2: "a1", gfx: "camera" };

export function defaultRole(crew: CrewRole | null): RoleId | null {
  return crew === null ? null : (CREW_DEFAULT[crew] ?? null);
}

/** A stored member, without its overrides. "invited": an open Manage invite (never in a node config). */
export type MemberRow = {
  id: string;
  kind: "person" | "guest_link" | "invited";
  person: string | null;
  name: string;
  role: RoleId | null;
  tally_pin: number | null;
};

export type Overrides = MemberSettings["overrides"];

const byChannel = (a: Assign, b: Assign) => a.channel - b.channel;

export function resolveMember(m: MemberRow, role: RoleTemplate | null, o: Overrides, show: { feeds: Feed[]; ifbs: Ifb[] }): MemberConfig {
  // Invited rows are left out of the node config and resolve as people only in prospectiveConfig.
  if (m.kind === "invited") throw new Error("resolveMember: invited row");
  const assigns = new Map<number, Assign>();
  for (const a of role?.assigns ?? []) assigns.set(a.channel, { ...a });
  for (const a of o.assigns) {
    if (a.talk || a.listen) assigns.set(a.channel, { ...a });
    else assigns.delete(a.channel);
  }

  const feedIds = new Set(show.feeds.map((f) => f.id));
  const feeds = new Map<number, FeedAssign>();
  const roleFeeds = role?.feeds ?? [];
  if (roleFeeds === "all") for (const f of show.feeds) feeds.set(f.id, { feed: f.id, level_db: 0, pan: 0 });
  else for (const f of roleFeeds) if (feedIds.has(f.feed)) feeds.set(f.feed, { ...f });
  for (const f of o.feeds) feeds.set(f.feed, { ...f });

  const ifbIds = new Set(show.ifbs.map((i) => i.id));
  const ifbs = new Set<number>();
  const roleIfbs = role?.ifbs ?? [];
  if (roleIfbs === "all") for (const i of show.ifbs) ifbs.add(i.id);
  else for (const i of roleIfbs) if (ifbIds.has(i)) ifbs.add(i);
  for (const i of o.ifbs) {
    if (i.allow) ifbs.add(i.ifb);
    else ifbs.delete(i.ifb);
  }

  return {
    id: m.id,
    kind: m.kind,
    person: m.person,
    name: m.name,
    assigns: [...assigns.values()].sort(byChannel),
    role: m.role === null ? null : ROLE_NAMES[m.role],
    feeds: [...feeds.values()].sort((a, b) => a.feed - b.feed),
    ifb_talk: [...ifbs].sort((a, b) => a - b),
    controller: o.controller ?? role?.controller ?? false,
    all_talk: o.all_talk ?? role?.all_talk ?? false,
    tally_pin: m.tally_pin,
  };
}
