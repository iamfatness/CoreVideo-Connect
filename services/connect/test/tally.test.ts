// The tally relay: GET /internal/shows/:id/tally is a node's WebSocket to the CVP tally service's
// show-wide stream (TALLY binding, entrypoint TallyInternal), opened under the platform show's slug.

import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { secretHash } from "../src/alloc/nodes";
import { call, NODE, ops, seedShow, showId, testDeps, value, type Seeded, type TestDeps } from "./helpers";

const FIXTURE_TEXT: string = env.TEST_TALLY_FIXTURE;
const FIXTURE = JSON.parse(FIXTURE_TEXT) as Record<string, unknown>[];
const UPGRADE = { upgrade: "websocket" };
/** The dev harness's fake tally (loopback only), reached through the TEST_HARNESS binding. */
const DEV = { TALLY_DEV_URL: "http://127.0.0.1:8788/tally" } as Partial<Env>;
const CAP = { STATIC_NODE_URL: "" } as Partial<Env>;

/** Deps whose dev-URL fetches go to the dev harness Worker. */
const harnessDeps = (): TestDeps => testDeps({ tallyDevFetch: (r) => env.TEST_HARNESS.fetch(r) });

const relay = (deps: TestDeps, show: string, headers: Record<string, string> = { ...NODE, ...UPGRADE }, envOver: Partial<Env> = {}) =>
  call(deps, `/internal/shows/${show}/tally`, { headers }, envOver);

/** Re-slugs the show as Manage would (the platform show changed). */
async function reslug(deps: TestDeps, s: Seeded, slug: string, archived = false): Promise<void> {
  await value(ops(deps).syncCrew(s.admin, { ...s.ps, slug, archived }, s.crewList));
}

/** Reads `n` text messages from an upgraded response's socket (2 s at most). */
async function read(res: Response, n: number): Promise<string[]> {
  const ws = res.webSocket;
  if (!ws) throw new Error(`no WebSocket (status ${res.status})`);
  const got: string[] = [];
  return new Promise((resolve, reject) => {
    const t = setTimeout(() => reject(new Error(`only ${got.length} of ${n} messages: ${JSON.stringify(got)}`)), 2000);
    ws.addEventListener("message", (e) => {
      got.push(e.data as string);
      if (got.length === n) {
        clearTimeout(t);
        resolve(got);
      }
    });
    ws.accept();
  });
}

/** A node with a per-node secret, optionally placed on `show`. */
async function node(show: string | null, ended = false): Promise<string> {
  const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => "abcdefghijklmnopqrstuvwxyz234567"[b % 32]).join("");
  const secret = `node-secret-${id}-not-a-secret-0123456789`;
  await env.DB.prepare(
    "INSERT INTO nodes (id, region, name, state, capacity, state_since, created_at, last_sessions_json, public_ip, secret_hash) VALUES (?1, 'us-east-1', ?1, 'running', 100, 0, 0, '{}', '192.0.2.1', ?2)",
  )
    .bind(id, await secretHash(secret))
    .run();
  if (show) {
    await env.DB.prepare("INSERT INTO placements (show_id, node_id, reserved, placed_at, ended_at) VALUES (?1, ?2, 5, 0, ?3)").bind(show, id, ended ? 1 : null).run();
  }
  return secret;
}

describe("tally relay", () => {
  it("tally_relay_requires_node_secret_for_placed_show", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    // Static mode (local dev, e2e): the static node secret, nothing else.
    for (const auth of <Record<string, string>[]>[{}, { authorization: `Bearer ${env.NODE_SECRET}x` }, { authorization: env.NODE_SECRET }]) {
      expect((await relay(deps, s.show, { ...auth, ...UPGRADE })).status, JSON.stringify(auth)).toBe(401);
    }
    const ok = await relay(deps, s.show);
    expect(ok.status).toBe(101);
    await read(ok, 1);

    // Capacity mode: only a node the show is placed on (a live placement).
    expect((await relay(deps, s.show, { ...NODE, ...UPGRADE }, CAP)).status).toBe(401);
    const placed = await node(s.show);
    const elsewhere = await node(null);
    const ended = await node(s.show, true);
    expect((await relay(deps, s.show, { authorization: `Bearer ${elsewhere}`, ...UPGRADE }, CAP)).status).toBe(403);
    expect((await relay(deps, s.show, { authorization: `Bearer ${ended}`, ...UPGRADE }, CAP)).status).toBe(403);
    const other = await seedShow(deps);
    expect((await relay(deps, other.show, { authorization: `Bearer ${placed}`, ...UPGRADE }, CAP)).status).toBe(403);
    const res = await relay(deps, s.show, { authorization: `Bearer ${placed}`, ...UPGRADE }, CAP);
    expect(res.status).toBe(101);
    await read(res, 1);
  });

  it("tally_relay_unknown_show_404", async () => {
    const deps = testDeps();
    expect((await relay(deps, showId())).status).toBe(404);
    expect((await relay(deps, "bogus")).status).toBe(404);
    const s = await seedShow(deps);
    // WebSocket upgrade only, GET only.
    expect((await relay(deps, s.show, NODE)).status).toBe(426);
    expect((await call(deps, `/internal/shows/${s.show}/tally`, { method: "POST", headers: { ...NODE, ...UPGRADE } })).status).toBe(405);
    // An archived platform show: 409, the tally service is never asked.
    await reslug(deps, s, s.ps.slug, true);
    const res = await relay(deps, s.show);
    expect(res.status).toBe(409);
    expect(await res.json()).toEqual({ error: "archived" });
  });

  it("tally_relay_uses_slug", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    const res = await relay(deps, s.show);
    expect(res.status).toBe(101);
    // The stub names the path it was asked for: the show's slug, exactly (never the show id).
    expect(res.headers.get("x-stub-path")).toBe(`/${s.ps.slug}/watch-all`);
    expect((await read(res, FIXTURE.length)).map((m) => JSON.parse(m))).toEqual(FIXTURE);
  });

  it("slug_change_moves_tally_subscription", async () => {
    const deps = testDeps();
    const s = await seedShow(deps);
    expect((await relay(deps, s.show)).headers.get("x-stub-path")).toBe("/booth-show/watch-all");
    const version = async () => ((await (await call(deps, `/internal/shows/${s.show}/version`, { headers: NODE })).json()) as { version: number }).version;
    const before = await version();
    await reslug(deps, s, "late-show-2");
    // The re-slug bumps the config version (the node reconnects on it) and the next relay opens the new slug.
    expect(await version()).toBe(before + 1);
    const res = await relay(deps, s.show);
    expect(res.status).toBe(101);
    expect(res.headers.get("x-stub-path")).toBe("/late-show-2/watch-all");
  });

  it("tally_dev_url_refused_without_test_key", async () => {
    // A real (non-test) signing key, so ALLOW_TEST_KEY "0" leaves the Worker otherwise working.
    const pair = (await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"])) as CryptoKeyPair;
    const jwk = { ...(await crypto.subtle.exportKey("jwk", pair.privateKey)), kid: "tally-test-real-key" };
    const realKey = { CONNECT_SIGNING_JWK: JSON.stringify(jwk) } as Partial<Env>;
    const deps = harnessDeps();
    const s = await seedShow(deps);
    for (const ALLOW_TEST_KEY of ["0", "", "true", "yes"]) {
      const res = await relay(deps, s.show, { ...NODE, ...UPGRADE }, { ...realKey, ...DEV, ALLOW_TEST_KEY });
      expect(res.status, ALLOW_TEST_KEY).toBe(500);
      expect(await res.json()).toEqual({ error: "misconfigured" });
    }
    // The same Worker without TALLY_DEV_URL relays through the binding.
    const res = await relay(deps, s.show, { ...NODE, ...UPGRADE }, { ...realKey, ALLOW_TEST_KEY: "0" });
    expect(res.status).toBe(101);
    expect(res.headers.get("x-stub-path")).toBe(`/${s.ps.slug}/watch-all`);
    await read(res, 1);
  });

  it("tally_relay_passes_fixture_messages_unchanged", async () => {
    const deps = harnessDeps();
    const s = await seedShow(deps);
    const slug = `fixture-${crypto.randomUUID().slice(0, 8)}`;
    await reslug(deps, s, slug);
    const res = await relay(deps, s.show, { ...NODE, ...UPGRADE }, DEV);
    expect(res.status).toBe(101);
    const ws = res.webSocket!;
    const got: string[] = [];
    ws.addEventListener("message", (e) => {
      got.push(e.data as string);
    });
    ws.accept();
    const until = async (n: number) => {
      for (let i = 0; i < 200 && got.length < n; i++) await new Promise((r) => setTimeout(r, 10));
      expect(got.length).toBe(n);
    };
    // Nothing published yet: the fake answers like the tally service (no-show).
    await until(1);
    expect(JSON.parse(got[0]!)).toEqual({ v: 1, status: "no-show", program: [], preview: [], known: [], ageMs: 0 });
    // Every fixture message, published as text, arrives byte for byte.
    const texts = FIXTURE.map((m) => JSON.stringify(m));
    for (const [i, text] of texts.entries()) {
      const pub = await env.TEST_HARNESS.fetch(`http://127.0.0.1:8788/tally/${slug}/publish`, { method: "POST", body: text });
      expect(pub.status, text).toBe(200);
      await until(i + 2);
    }
    expect(got.slice(1)).toEqual(texts);
    // A message outside the contract is refused by the fake and never reaches the node.
    const bad = { v: 1, status: "off", program: [3], preview: [], known: [3], ageMs: 0 };
    expect((await env.TEST_HARNESS.fetch(`http://127.0.0.1:8788/tally/${slug}/publish`, { method: "POST", body: JSON.stringify(bad) })).status).toBe(400);
    ws.close();
  });

  it("tally_relay_passes_429_retry_after", async () => {
    // The tally service allows 16 internal sockets per show; the 17th is 429 with retry-after 30,
    // passed to the node so its reconnect backoff waits it out.
    const deps = harnessDeps();
    const s = await seedShow(deps);
    await reslug(deps, s, `cap-${crypto.randomUUID().slice(0, 8)}`);
    const open: WebSocket[] = [];
    for (let i = 0; i < 16; i++) {
      const r = await relay(deps, s.show, { ...NODE, ...UPGRADE }, DEV);
      expect(r.status, `socket ${i + 1}`).toBe(101);
      r.webSocket!.accept();
      open.push(r.webSocket!);
    }
    const res = await relay(deps, s.show, { ...NODE, ...UPGRADE }, DEV);
    expect(res.status).toBe(429);
    expect(res.headers.get("retry-after")).toBe("30");
    for (const ws of open) ws.close();
  });
});
