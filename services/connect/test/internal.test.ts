import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import type { ShowConfig } from "../../../web/src/protocol/ShowConfig";
import { call, NODE, ops, seedShow, showId, testDeps, value } from "./helpers";

const SEEDED_VERSION = 5; // enable, channels, crew settings, guest added, guest settings

describe("internal node API", () => {
  it("internal_requires_node_secret", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    for (const path of [`/internal/shows/${s.show}/config`, `/internal/shows/${s.show}/version`]) {
      for (const headers of [{}, { authorization: "Bearer test-admin-key-not-a-secret-0123456789ab" } as Record<string, string>, { authorization: `Bearer ${env.NODE_SECRET}x` }, { authorization: env.NODE_SECRET }]) {
        const res = await call(deps, path, { headers });
        expect(res.status, `${path} ${JSON.stringify(headers)}`).toBe(401);
      }
      expect((await call(deps, path, { headers: NODE })).status).toBe(200);
    }
  });

  it("short_or_missing_node_secret_disables_internal", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    for (const NODE_SECRET of ["", "short"]) {
      const res = await call(deps, `/internal/shows/${s.show}/version`, { headers: { authorization: `Bearer ${NODE_SECRET}` } }, { NODE_SECRET });
      expect(res.status).toBe(500);
    }
  });

  const NOTHING_V2 = { role: null, feeds: [], ifb_talk: [], controller: false, all_talk: false, tally_pin: null };

  it("config_is_the_show_config", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const res = await call(deps, `/internal/shows/${s.show}/config`, { headers: NODE });
    expect(res.headers.get("cache-control")).toBe("no-store");
    const cfg = (await res.json()) as ShowConfig;
    const expected: ShowConfig = {
      show: s.show,
      org: s.org,
      name: "Booth show",
      version: SEEDED_VERSION,
      channels: [
        { id: 1, name: "Production", color: "#ff0000" },
        { id: 2, name: "Camera", color: "#00ff00" },
      ],
      members: [
        { id: s.crew, kind: "person", person: s.person, name: "Director", assigns: [{ channel: 1, talk: true, listen: true, level_db: 0, pan: 0 }], ...NOTHING_V2 },
        { id: s.guest, kind: "guest_link", person: null, name: "Guest", assigns: [{ channel: 2, talk: true, listen: true, level_db: -6, pan: 0.5 }], ...NOTHING_V2 },
      ].sort((a, b) => (a.id < b.id ? -1 : 1)) as ShowConfig["members"],
      feeds: [],
      ifbs: [],
      ifb_duck_db: -12,
      slug: "booth-show",
    };
    expect(cfg).toEqual(expected);
  });

  it("version_tracks_writes", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const v = async () => ((await (await call(deps, `/internal/shows/${s.show}/version`, { headers: NODE })).json()) as { version: number }).version;
    expect(await v()).toBe(SEEDED_VERSION);
    await value(ops(deps).syncCrew(s.admin, { ...s.ps, name: "Renamed" }, s.crewList));
    expect(await v()).toBe(SEEDED_VERSION + 1);
  });

  it("unknown_show_404", async () => {
    const deps = testDeps();
    expect((await call(deps, `/internal/shows/${showId()}/config`, { headers: NODE })).status).toBe(404);
    expect((await call(deps, `/internal/shows/${showId()}/version`, { headers: NODE })).status).toBe(404);
    expect((await call(deps, `/internal/shows/bogus/version`, { headers: NODE })).status).toBe(404);
  });
});
