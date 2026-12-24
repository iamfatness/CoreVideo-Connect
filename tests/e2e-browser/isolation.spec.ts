// Party-line isolation through real browsers, the Worker and the node (zero tolerance, like the Rust
// e2e): A latches channel 1; B listens on 1 and hears at least 90% of the bursts; C listens on 2
// only and hears nothing: no chirp detected and nothing above -60 dBFS RMS. Then a positive control:
// A talks on 2 and C hears it (an empty or broken recorder cannot pass the silence check).
import { expect, test } from "@playwright/test";
import { heard, join, latch, LEAK_DBFS, match, MIN_COVERAGE } from "./helpers";

const SECONDS = 30;
// The positive control scores 10 bursts (one every 2 s; the window is cut 100 ms after its start and
// 1 s before its end) and needs 8 of them: a single missed burst (a scheduling hiccup) must not
// fail a check whose only job is to show C's recorder and path work.
const CONTROL_BURSTS = 10;
const CONTROL_MIN_HEARD = 8;
const CONTROL_SECONDS = 2 * CONTROL_BURSTS + 4;
/** After the key changes, before the control is scored: the talk path and C's jitter settle. */
const CONTROL_SETTLE_MS = 3000;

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
  const delays = match(emits, hb.onsetsWall);
  const got = delays.filter((x) => x !== null).length;
  console.log(
    `isolation: ${emits.length} bursts; B detected ${got} (${hb.onsetsWall.length} onsets, max ${hb.maxRmsDbfs.toFixed(1)} dBFS); ` +
      `C detected ${hc.onsetsWall.length} onsets, max ${hc.maxRmsDbfs.toFixed(1)} dBFS (${hc.seconds.toFixed(1)} s recorded)`,
  );
  // Per burst, so a miss says which burst it was (ms from emit to B's detection, "-" when missed).
  console.log(`isolation: B per burst (ms): ${delays.map((d) => (d === null ? "-" : d.toFixed(0))).join(" ")}`);
  expect(emits.length).toBeGreaterThanOrEqual(SECONDS / 2 - 2);
  expect(hc.seconds).toBeGreaterThan(SECONDS - 2);
  expect(got / emits.length).toBeGreaterThanOrEqual(MIN_COVERAGE);
  expect(hc.onsetsWall).toEqual([]);
  expect(hc.maxRmsDbfs).toBeLessThanOrEqual(LEAK_DBFS);

  // Unlatching stops A being heard.
  await latch(a, 1);
  await expect(talk).toHaveAttribute("aria-pressed", "false");
  await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-active", "off");

  // Positive control: C's recorder and path do work. A talks on 2, which C listens to, and C hears it,
  // so C's silence above was isolation, not a dead recorder.
  await latch(a, 2);
  await expect(c.locator('[data-channel="2"]')).toHaveAttribute("data-active", "on");
  await c.waitForTimeout(CONTROL_SETTLE_MS);
  await c.evaluate(() => window.__connectTest!.reset());
  const from2 = Date.now();
  await c.waitForTimeout(CONTROL_SECONDS * 1000);
  const emits2 = (await a.evaluate(() => window.__connectTest!.emits()))
    .filter((t) => t >= from2 + 100 && t <= Date.now() - 1000)
    .slice(0, CONTROL_BURSTS);
  const hc2 = await heard(c, "isolation-c-control");
  const got2 = match(emits2, hc2.onsetsWall).filter((x) => x !== null).length;
  console.log(`isolation control: A on 2, C detected ${got2}/${emits2.length} (max ${hc2.maxRmsDbfs.toFixed(1)} dBFS)`);
  expect(emits2.length).toBe(CONTROL_BURSTS);
  expect(got2).toBeGreaterThanOrEqual(CONTROL_MIN_HEARD);
  expect(hc2.maxRmsDbfs).toBeGreaterThan(LEAK_DBFS);
  for (const p of [a, b, c]) await p.context().close();
});
