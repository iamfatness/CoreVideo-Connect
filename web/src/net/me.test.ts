import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ShowsPage } from "../pages/Shows";
import { stoppedAction } from "../ui/stopped";
import { fetchMe, latestOnly, meRefreshMs, meStage, nextTime, type Me } from "./me";

const reply = (status: number, body?: unknown) => async () => new Response(body === undefined ? null : JSON.stringify(body), { status });

const ME: Me = {
  person: { name: "Jo Park" },
  multi_org: false,
  shows: [
    { id: "s_live", name: "Harbour Lights Live", org_name: "Harbour Lights", state: "live", starts_at: 1798100000, joinable: true },
    { id: "s_soon", name: "Morning Briefing", org_name: "Harbour Lights", state: "scheduled", starts_at: 1798106400, joinable: true },
    { id: "s_later", name: "Saturday Matinee", org_name: "Harbour Lights", state: "scheduled", starts_at: 1798362000, joinable: false },
    { id: "s_idle", name: "Rehearsal Room", org_name: "Harbour Lights", state: "idle", starts_at: null, joinable: false },
  ],
};

describe("fetchMe", () => {
  it("fetch_me_parses_and_maps_401_503", async () => {
    const calls: { url: string; init: RequestInit }[] = [];
    const f = async (url: string, init: RequestInit) => {
      calls.push({ url, init });
      return new Response(JSON.stringify(ME), { status: 200 });
    };
    expect(await fetchMe(f)).toEqual(ME);
    expect(calls[0]!.url).toBe("/api/me");
    expect(calls[0]!.init).toMatchObject({ credentials: "same-origin", cache: "no-store" });
    expect(await fetchMe(reply(401, { error: "signed_out" }))).toBe("signed_out");
    expect(await fetchMe(reply(503, { error: "platform_unavailable" }))).toBe("unavailable");
    expect(await fetchMe(reply(429, { error: "rate_limited" }))).toBe("unavailable");
    expect(await fetchMe(reply(500))).toBe("unavailable");
    expect(await fetchMe(async () => Promise.reject(new TypeError("offline")))).toBe("unavailable");
    // A malformed answer is never shown as a list.
    for (const bad of [null, {}, { person: { name: "x" }, multi_org: false, shows: "no" }, { ...ME, shows: [{ id: 1 }] }, { ...ME, shows: [{ ...ME.shows[0], state: "on_air" }] }]) {
      expect(await fetchMe(reply(200, bad)), JSON.stringify(bad)).toBe("unavailable");
    }
  });

  it("next_time_formats_in_given_zone", () => {
    const want = new Intl.DateTimeFormat("en-GB", { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", timeZone: "UTC" }).format(new Date(1798102800 * 1000));
    const got = nextTime(1798102800, "en-GB", "UTC");
    expect(got).toBe(want);
    expect(got).toContain("24");
    expect(got).toContain("09:00");
    // Another zone moves the clock.
    expect(nextTime(1798102800, "en-GB", "America/New_York")).toContain("04:00");
  });

  it("join_only_on_joinable_rows", () => {
    const html = renderToStaticMarkup(createElement(ShowsPage, { me: ME, joining: null, onJoin: () => {}, onSignOut: () => {} }));
    const joins = [...html.matchAll(/<button[^>]*data-join="(large|normal)"[^>]*>/g)];
    expect(joins.map((m) => m[1])).toEqual(["large", "normal"]);
    // Each Join names its show for a screen reader.
    expect(html).toContain('aria-label="Join Harbour Lights Live"');
    expect(html).toContain('aria-label="Join Morning Briefing"');
    expect(html).not.toContain("Join Saturday Matinee");
    expect(html).not.toContain("Join Rehearsal Room");
    // The later row shows its next time; the unscheduled row nothing.
    expect(html).toContain(nextTime(1798362000));
    // Org names only when the person is in more than one org.
    expect(html).not.toContain("Harbour Lights<");
    const multi = renderToStaticMarkup(createElement(ShowsPage, { me: { ...ME, multi_org: true }, joining: null, onJoin: () => {}, onSignOut: () => {} }));
    expect(multi.match(/Harbour Lights</g)?.length).toBe(4);
    // Header: the person's name and Sign out. Empty list: "No shows".
    expect(html).toContain("Jo Park");
    expect(html).toContain("Sign out");
    const empty = renderToStaticMarkup(createElement(ShowsPage, { me: { ...ME, shows: [] }, joining: null, onJoin: () => {}, onSignOut: () => {} }));
    expect(empty).toContain("No shows");
    expect(empty).not.toContain("data-join");
  });
});

describe("Your shows refresh", () => {
  it("me_refresh_every_10s_visible_30s_hidden", () => {
    expect(meRefreshMs("visible")).toBe(10_000);
    expect(meRefreshMs("hidden")).toBe(30_000);
  });

  it("stale_me_result_never_replaces_the_panel", async () => {
    // Two /api/me requests in flight, then a Join: neither answer may apply afterwards.
    const g = latestOnly();
    const a = g.begin();
    const b = g.begin();
    expect(g.current(a)).toBe(false); // a newer request superseded it
    expect(g.current(b)).toBe(true);
    g.cancel(); // Join pressed / panel attached
    expect(g.current(b)).toBe(false);
    // And the stage rule: a Me answer only lands on the signed-in pages, never on the panel or a join.
    const me = ME;
    expect(meStage({ kind: "panel" }, me)).toBeNull();
    expect(meStage({ kind: "starting" }, me)).toBeNull();
    expect(meStage({ kind: "shows", joining: "s_live", status: null }, me)).toBeNull();
    expect(meStage({ kind: "loading" }, me)).toEqual({ kind: "shows", joining: null, status: null });
    expect(meStage({ kind: "shows", joining: null, status: "Server unavailable" }, me)).toEqual({ kind: "shows", joining: null, status: null });
    expect(meStage({ kind: "loading" }, "signed_out")).toEqual({ kind: "signin" });
    expect(meStage({ kind: "panel" }, "signed_out")).toBeNull();
    expect(meStage({ kind: "loading" }, "unavailable")).toEqual({ kind: "final", title: "Server unavailable", retry: true, then: "shows" });
    expect(meStage({ kind: "shows", joining: null, status: null }, "unavailable")).toEqual({ kind: "shows", joining: null, status: "Server unavailable" });
  });

  it("stopped_not_on_show_has_no_retry", () => {
    expect(stoppedAction({ kind: "stopped", status: "Not on this show" })).toBe("none");
    expect(stoppedAction({ kind: "stopped", status: "Signed out", signIn: true })).toBe("signin");
    expect(stoppedAction({ kind: "stopped", status: "Link used up" })).toBe("retry");
  });
});
