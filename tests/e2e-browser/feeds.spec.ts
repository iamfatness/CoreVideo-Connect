// Program feed isolation through real browsers, the Worker and the node (zero tolerance, like the
// Rust e2e): D publishes the chirp probe as the Program feed from the panel's Publish key (a second
// uplink track, no speech processing); B, assigned the feed, hears at least 90% of the bursts; C,
// not assigned, hears nothing: no chirp and nothing above -60 dBFS RMS. Then a positive control (B
// talks on 2, which C listens to, and C hears it) and the feed losing its source: D stops and B's
// panel shows the feed not live.
import { expect, test } from "@playwright/test";
import { heard, join, latch, LEAK_DBFS, match, MIN_COVERAGE, publishFeed } from "./helpers";

const SECONDS = 24;
const CONTROL_BURSTS = 10;
const CONTROL_MIN_HEARD = 8;

test("feeds: B assigned hears D's program feed, C unassigned hears nothing", async ({ browser }) => {
  const d = await join(browser, "d", "chirp", { feed: "chirp" });
  const b = await join(browser, "b");
  const c = await join(browser, "c");
  // C has no feed grant: no Feeds row at all.
  await expect(c.getByRole("region", { name: "Feeds" })).toHaveCount(0);
  const card = b.locator('.feed[data-feed="1"]');
  await expect(card).toHaveAttribute("data-live", "off");
  await expect(card).toContainText("No source");

  await publishFeed(d);
  await expect(card).toHaveAttribute("data-live", "on");
  await expect(card).toContainText("Live");
  await expect(d.locator('.feed[data-feed="1"]')).toContainText("Sending");

  await b.waitForTimeout(1500);
  await b.evaluate(() => window.__connectTest!.reset());
  await c.evaluate(() => window.__connectTest!.reset());
  const from = Date.now();
  await b.waitForTimeout(SECONDS * 1000);
  const emits = (await d.evaluate(() => window.__connectTest!.emits())).filter((t) => t >= from + 100 && t <= Date.now() - 1000);
  const hb = await heard(b, "feeds-b");
  const hc = await heard(c, "feeds-c");
  const got = match(emits, hb.onsetsWall).filter((x) => x !== null).length;
  console.log(
    `feeds: ${emits.length} bursts; B detected ${got} (max ${hb.maxRmsDbfs.toFixed(1)} dBFS); ` +
      `C detected ${hc.onsetsWall.length} onsets, max ${hc.maxRmsDbfs.toFixed(1)} dBFS (${hc.seconds.toFixed(1)} s recorded)`,
  );
  expect(emits.length).toBeGreaterThanOrEqual(SECONDS / 2 - 2);
  expect(hc.seconds).toBeGreaterThan(SECONDS - 2);
  expect(got / emits.length).toBeGreaterThanOrEqual(MIN_COVERAGE);
  expect(hc.onsetsWall).toEqual([]);
  expect(hc.maxRmsDbfs).toBeLessThanOrEqual(LEAK_DBFS);

  // Positive control: C's recorder and path work (B talks on 2, which C listens to).
  await latch(b, 2);
  await expect(c.locator('[data-channel="2"]')).toHaveAttribute("data-active", "on");
  await c.waitForTimeout(3000);
  await c.evaluate(() => window.__connectTest!.reset());
  const from2 = Date.now();
  await c.waitForTimeout((2 * CONTROL_BURSTS + 4) * 1000);
  const emits2 = (await b.evaluate(() => window.__connectTest!.emits())).filter((t) => t >= from2 + 100 && t <= Date.now() - 1000).slice(0, CONTROL_BURSTS);
  const hc2 = await heard(c, "feeds-c-control");
  const got2 = match(emits2, hc2.onsetsWall).filter((x) => x !== null).length;
  console.log(`feeds control: B on 2, C detected ${got2}/${emits2.length} (max ${hc2.maxRmsDbfs.toFixed(1)} dBFS)`);
  expect(emits2.length).toBe(CONTROL_BURSTS);
  expect(got2).toBeGreaterThanOrEqual(CONTROL_MIN_HEARD);
  await latch(b, 2);

  // The publisher stops: every listener sees the feed lose its source.
  await d.getByRole("button", { name: "Publish" }).click();
  await expect(d.getByRole("button", { name: "Publish" })).toHaveAttribute("aria-pressed", "false");
  await expect(card).toHaveAttribute("data-live", "off", { timeout: 3000 });
  await expect(card).toContainText("No source");
  for (const p of [b, c, d]) await p.context().close();
});

// A panel that publishes a feed and talks at once: its voice must arrive as cleanly as without the
// feed (the feed sender's encoding is inactive until publishing, see web/src/net/session.ts). D
// publishes the chirp feed (to B) and latches Production; A, on Production without the feed, hears
// every voice burst.
test("feeds: a publisher that also talks is heard on every burst", async ({ browser }) => {
  const d = await join(browser, "d", "chirp", { feed: "chirp" });
  const a = await join(browser, "a");
  const b = await join(browser, "b");
  await publishFeed(d);
  await latch(d, 1);
  await expect(a.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");
  await expect(b.locator('.feed[data-feed="1"]')).toHaveAttribute("data-live", "on");
  await a.waitForTimeout(1500);
  await a.evaluate(() => window.__connectTest!.reset());
  const from = Date.now();
  await a.waitForTimeout(31_000);
  const emits = (await d.evaluate(() => window.__connectTest!.emits())).filter((t) => t >= from + 100 && t <= Date.now() - 1000).slice(0, 15);
  const ha = await heard(a, "feeds-publish-and-talk-a");
  const got = match(emits, ha.onsetsWall).filter((x) => x !== null).length;
  console.log(`feeds publish+talk: A detected ${got}/${emits.length} of D's voice (max ${ha.maxRmsDbfs.toFixed(1)} dBFS)`);
  expect(emits.length).toBe(15);
  expect(got).toBe(15);
  // The feed kept flowing to B meanwhile.
  await expect(b.locator('.feed[data-feed="1"]')).toHaveAttribute("data-live", "on");
  for (const p of [a, b, d]) await p.context().close();
});

test("feeds: a publisher's tab closing marks the feed not live within 3 s", async ({ browser }) => {
  const d = await join(browser, "d", "chirp", { feed: "chirp" });
  const b = await join(browser, "b");
  await publishFeed(d);
  const card = b.locator('.feed[data-feed="1"]');
  await expect(card).toHaveAttribute("data-live", "on");
  await d.context().close();
  await expect(card).toHaveAttribute("data-live", "off", { timeout: 3500 });
  await b.context().close();
});
