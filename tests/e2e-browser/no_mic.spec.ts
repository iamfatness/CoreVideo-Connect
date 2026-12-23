// Review Focus 4: a browser without mic permission joins listen-only, the panel says so, its talk
// keys are disabled, and it still hears the party line.
import { expect, test } from "@playwright/test";
import { heard, join, latch, match, MIN_COVERAGE } from "./helpers";

const SECONDS = 20;

test("no mic: joins listen-only, talk keys disabled, hears A", async ({ browser }) => {
  const d = await join(browser, "d", "deny");
  await expect(d.getByTestId("mic-chip")).toHaveText("Listen only");
  await expect(d.getByRole("alert").filter({ hasText: "Mic blocked" })).toBeVisible();
  const talk = d.getByRole("button", { name: "Talk Production" });
  await expect(talk).toHaveAttribute("aria-disabled", "true");
  // Neither the key nor a click keys it.
  await latch(d, 1);
  await d.keyboard.down("Digit1");
  await expect(talk).toHaveAttribute("aria-pressed", "false");
  await d.keyboard.up("Digit1");
  await talk.click({ force: true });
  await expect(talk).toHaveAttribute("aria-pressed", "false");
  await expect(d.locator(".app")).toHaveAttribute("data-live", "off");

  const a = await join(browser, "a");
  await latch(a, 1);
  await expect(d.locator('[data-channel="1"] .who')).toHaveText("Kim Hale");
  await d.waitForTimeout(1500);
  await d.evaluate(() => window.__connectTest!.reset());
  const from = Date.now();
  await d.waitForTimeout(SECONDS * 1000);
  const emits = (await a.evaluate(() => window.__connectTest!.emits())).filter((t) => t >= from + 100 && t <= Date.now() - 1000);
  const hd = await heard(d, "no-mic-d");
  const got = match(emits, hd.onsetsWall).filter((x) => x !== null).length;
  console.log(`no mic: ${emits.length} bursts; listen-only D detected ${got}`);
  expect(emits.length).toBeGreaterThanOrEqual(SECONDS / 2 - 2);
  expect(got / emits.length).toBeGreaterThanOrEqual(MIN_COVERAGE);
  for (const p of [a, d]) await p.context().close();
});
