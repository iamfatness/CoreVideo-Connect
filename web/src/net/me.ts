// The signed-in person and their shows (services/connect src/web/me.ts, GET /api/me): 200 Me |
// 401 signed_out | 503 platform_unavailable. The session is the HttpOnly __Host-cc_session cookie
// (same-origin credentials); this page never sees a token.

import type { PlaceDeps } from "./join";

export type MeShow = { id: string; name: string; org_name: string; state: "live" | "scheduled" | "idle"; starts_at: number | null; joinable: boolean };
export type Me = { person: { name: string }; multi_org: boolean; shows: MeShow[] };

const STATES = new Set(["live", "scheduled", "idle"]);

function showOf(v: unknown): MeShow | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  if (typeof o.id !== "string" || typeof o.name !== "string" || typeof o.org_name !== "string" || typeof o.joinable !== "boolean") return null;
  if (typeof o.state !== "string" || !STATES.has(o.state)) return null;
  if (o.starts_at !== null && !(typeof o.starts_at === "number" && Number.isFinite(o.starts_at))) return null;
  return { id: o.id, name: o.name, org_name: o.org_name, state: o.state as MeShow["state"], starts_at: o.starts_at, joinable: o.joinable };
}

/** The Worker's answer read as untrusted data: well formed, or null. */
function meOf(v: unknown): Me | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  const person = o.person as Record<string, unknown> | null | undefined;
  if (!person || typeof person !== "object" || typeof person.name !== "string" || typeof o.multi_org !== "boolean" || !Array.isArray(o.shows)) return null;
  const shows: MeShow[] = [];
  for (const s of o.shows) {
    const show = showOf(s);
    if (!show) return null;
    shows.push(show);
  }
  return { person: { name: person.name }, multi_org: o.multi_org, shows };
}

/** GET /api/me: the person and their shows, "signed_out" (401), or "unavailable" (anything else). */
export async function fetchMe(fetch: PlaceDeps["fetch"]): Promise<Me | "signed_out" | "unavailable"> {
  let res: Response;
  try {
    res = await fetch("/api/me", { method: "GET", credentials: "same-origin", cache: "no-store", headers: { accept: "application/json" } });
  } catch {
    return "unavailable";
  }
  if (res.status === 401) return "signed_out";
  if (res.status !== 200) return "unavailable";
  const me = meOf(await res.json().catch(() => null));
  return me ?? "unavailable";
}

/** A show's next start as the crew read it: weekday, day, month, 2-digit time ("Wed 24 Dec, 09:00"). */
export function nextTime(startsAtS: number, locale?: string, timeZone?: string): string {
  return new Intl.DateTimeFormat(locale, { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", ...(timeZone ? { timeZone } : {}) }).format(new Date(startsAtS * 1000));
}

/**
 * POST /auth/signout (204; the Worker checks Origin). Ends this browser's Connect session only. False
 * when the Worker did not answer 204: on a shared machine the page must not look signed out then.
 */
export async function signOut(fetch: PlaceDeps["fetch"]): Promise<boolean> {
  try {
    const res = await fetch("/auth/signout", { method: "POST", credentials: "same-origin", cache: "no-store" });
    return res.status === 204;
  } catch {
    return false;
  }
}
