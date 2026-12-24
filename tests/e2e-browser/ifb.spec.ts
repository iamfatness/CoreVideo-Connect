// IFB through real browsers, the Worker and the node: A (Producer) holds the IFB key to talent T.
// T hears A (at least 90% of the bursts) and T's program feed (a 1 kHz tone D publishes) falls by
// the show's duck, 12 dB (+/- 2), while the key is down, and comes back after; T's panel shows the
// IFB in its ear and the feed ducked. C hears nothing of A (zero tolerance: no chirp, nothing above
// -60 dBFS RMS), then a positive control (A on 2, which C listens to).
import { expect, test } from "@playwright/test";
import { heard, join, latch, LEAK_DBFS, match, MIN_COVERAGE, publishFeed } from "./helpers";

const SECONDS = 16;

test("ifb: talent hears the producer with the feed ducked 12 dB; C hears nothing", async ({ browser }) => {
  test.setTimeout(300_000);
  const d = await join(browser, "d", "chirp", { feed: "tone" });
  const t = await join(browser, "t");
  const a = await join(browser, "a");
  const c = await join(browser, "c");
  await publishFeed(d);
  await expect(t.locator('.feed[data-feed="1"]')).toHaveAttribute("data-live", "on");
  const key = a.getByRole("button", { name: "IFB Eva Lind" });
  await expect(key).toBeVisible();
  await expect(key).toContainText("Host IFB");

  // The feed at T before the IFB.
  await t.waitForTimeout(2000);
  await t.evaluate(() => window.__connectTest!.reset());
  await t.waitForTimeout(4000);
  const before = await heard(t, "ifb-t-before");

  // A holds Z (the first IFB key) for the whole window.
  await a.keyboard.down("KeyZ");
  await expect(key).toHaveAttribute("aria-pressed", "true");
  await expect(a.locator(".app")).toHaveAttribute("data-live", "on");
  await expect(a.locator("[data-live-label]")).toHaveText("IFB Eva Lind");
  await expect(t.getByTestId("ifb-ear")).toContainText("Kim Hale");
  await expect(t.locator('.feed[data-feed="1"]')).toHaveAttribute("data-ducked", "on");
  await t.waitForTimeout(1500);
  await t.evaluate(() => window.__connectTest!.reset());
  await c.evaluate(() => window.__connectTest!.reset());
  const from = Date.now();
  await t.waitForTimeout(SECONDS * 1000);
  const emits = (await a.evaluate(() => window.__connectTest!.emits())).filter((x) => x >= from + 100 && x <= Date.now() - 1000);
  const during = await heard(t, "ifb-t-during");
  const hc = await heard(c, "ifb-c");
  await a.keyboard.up("KeyZ");
  await expect(key).toHaveAttribute("aria-pressed", "false");
  await expect(t.getByTestId("ifb-ear")).toHaveCount(0);
  await expect(t.locator('.feed[data-feed="1"]')).toHaveAttribute("data-ducked", "off");

  await t.waitForTimeout(1000);
  await t.evaluate(() => window.__connectTest!.reset());
  await t.waitForTimeout(4000);
  const after = await heard(t, "ifb-t-after");

  const got = match(emits, during.onsetsWall).filter((x) => x !== null).length;
  const duck = during.toneDbfs - before.toneDbfs;
  console.log(
    `ifb: ${emits.length} bursts; T detected ${got}; feed tone ${before.toneDbfs.toFixed(1)} -> ${during.toneDbfs.toFixed(1)} -> ${after.toneDbfs.toFixed(1)} dBFS (duck ${duck.toFixed(1)} dB); ` +
      `C detected ${hc.onsetsWall.length}, max ${hc.maxRmsDbfs.toFixed(1)} dBFS`,
  );
  expect(before.toneDbfs).toBeGreaterThan(-26);
  expect(got / emits.length).toBeGreaterThanOrEqual(MIN_COVERAGE);
  expect(duck).toBeGreaterThanOrEqual(-14);
  expect(duck).toBeLessThanOrEqual(-10);
  expect(Math.abs(after.toneDbfs - before.toneDbfs)).toBeLessThanOrEqual(2);
  expect(hc.seconds).toBeGreaterThan(SECONDS - 2);
  expect(hc.onsetsWall).toEqual([]);
  expect(hc.maxRmsDbfs).toBeLessThanOrEqual(LEAK_DBFS);

  // Positive control: A on 2 reaches C.
  await latch(a, 2);
  await expect(c.locator('[data-channel="2"]')).toHaveAttribute("data-active", "on");
  await c.waitForTimeout(3000);
  await c.evaluate(() => window.__connectTest!.reset());
  const from2 = Date.now();
  await c.waitForTimeout(24_000);
  const emits2 = (await a.evaluate(() => window.__connectTest!.emits())).filter((x) => x >= from2 + 100 && x <= Date.now() - 1000).slice(0, 10);
  const hc2 = await heard(c, "ifb-c-control");
  const got2 = match(emits2, hc2.onsetsWall).filter((x) => x !== null).length;
  console.log(`ifb control: A on 2, C detected ${got2}/${emits2.length}`);
  expect(emits2.length).toBe(10);
  expect(got2).toBeGreaterThanOrEqual(8);
  for (const p of [a, c, d, t]) await p.context().close();
});
