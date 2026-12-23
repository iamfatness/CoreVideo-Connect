// Party-line isolation through real browsers, the Worker and the node (zero tolerance, like the Rust
// e2e): A latches channel 1; B listens on 1 and hears at least 90% of the bursts; C listens on 2
// only and hears nothing: no chirp detected and nothing above -60 dBFS RMS.
import { expect, test } from "@playwright/test";
import { heard, join, latch, LEAK_DBFS, match, MIN_COVERAGE } from "./helpers";

const SECONDS = 30;

test("isolation: B on channel 1 hears A, C on channel 2 hears nothing", async ({ browser }) => {
  const a = await join(browser, "a");
  const b = await join(browser, "b");
  const c = await join(browser, "c");

  await latch(a, 1);
  const talk = a.getByRole("button", { name: "Talk Production" });
  await expect(talk).toHaveAttribute("aria-pressed", "true");
  await expect(talk).toContainText("Latched");
  // B sees who is talking on the strip.
  await expect(b.locator('[data-channel="1"] .who')).toHaveText("Kim Hale");
  await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");

  await b.waitForTimeout(1500);
  await b.evaluate(() => window.__connectTest!.reset());
  await c.evaluate(() => window.__connectTest!.reset());
  const from = Date.now();
  await b.waitForTimeout(SECONDS * 1000);
  const emits = (await a.evaluate(() => window.__connectTest!.emits())).filter((t) => t >= from + 100 && t <= Date.now() - 1000);

  const hb = await heard(b, "isolation-b");
  const hc = await heard(c, "isolation-c");
  const got = match(emits, hb.onsetsWall).filter((x) => x !== null).length;
  console.log(
    `isolation: ${emits.length} bursts; B detected ${got} (${hb.onsetsWall.length} onsets, max ${hb.maxRmsDbfs.toFixed(1)} dBFS); ` +
      `C detected ${hc.onsetsWall.length} onsets, max ${hc.maxRmsDbfs.toFixed(1)} dBFS (${hc.seconds.toFixed(1)} s recorded)`,
  );
  expect(emits.length).toBeGreaterThanOrEqual(SECONDS / 2 - 2);
  expect(hc.seconds).toBeGreaterThan(SECONDS - 2);
  expect(got / emits.length).toBeGreaterThanOrEqual(MIN_COVERAGE);
  expect(hc.onsetsWall).toEqual([]);
  expect(hc.maxRmsDbfs).toBeLessThanOrEqual(LEAK_DBFS);

  // Unlatching stops A being heard.
  await latch(a, 1);
  await expect(talk).toHaveAttribute("aria-pressed", "false");
  await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-active", "off");
  for (const p of [a, b, c]) await p.context().close();
});
