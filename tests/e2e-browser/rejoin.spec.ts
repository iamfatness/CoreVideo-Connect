// Guest rejoin (controller ruling, fix round 1): B joins through a one-use link, its connection
// drops, and the panel reconnects through the Worker with the rejoin credential (no use spent), then
// hears A again. The same link opened fresh in another tab is used up.
import { expect, test } from "@playwright/test";
import { heard, join, latch, match, MIN_COVERAGE, peekCode, seed } from "./helpers";

const SECONDS = 12;

test("rejoin: a dropped connection reconnects on a one-use link and hears again", async ({ browser }) => {
  const a = await join(browser, "a");
  // B's link, read before join() spends it, to open it again fresh below.
  const code = peekCode("b");
  const b = await join(browser, "b");
  await latch(a, 1);
  await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");
  expect(await b.evaluate(() => window.__connectTest!.sessions())).toBe(1);

  // Drop B's control socket: keys released, reconnect through the Worker.
  await b.evaluate(() => window.__connectTest!.drop());
  await expect.poll(() => b.evaluate(() => window.__connectTest!.sessions()), { timeout: 30_000 }).toBe(2);
  await expect(b.locator(".app")).toHaveAttribute("data-link", "up");
  await expect(b.getByRole("alert").filter({ hasText: "Reconnecting" })).toHaveCount(0);
  await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");

  // And B hears A again on the new session.
  await b.waitForTimeout(1500);
  await b.evaluate(() => window.__connectTest!.reset());
  const from = Date.now();
  await b.waitForTimeout(SECONDS * 1000);
  const emits = (await a.evaluate(() => window.__connectTest!.emits())).filter((t) => t >= from + 100 && t <= Date.now() - 1000);
  const hb = await heard(b, "rejoin-b");
  const got = match(emits, hb.onsetsWall).filter((x) => x !== null).length;
  console.log(`rejoin: after reconnect B detected ${got}/${emits.length}`);
  expect(got / emits.length).toBeGreaterThanOrEqual(MIN_COVERAGE);

  // The link itself is used up: a fresh tab (no rejoin credential) cannot join with it.
  const ctx = await browser.newContext();
  const fresh = await ctx.newPage();
  await fresh.goto(`${seed().origin}/j#${code}`);
  await fresh.getByLabel("Name").fill("Sam Ortiz");
  await fresh.getByRole("button", { name: "Join" }).click();
  await expect(fresh.getByRole("heading", { name: "Link used up" })).toBeVisible();
  for (const p of [a, b, fresh]) await p.context().close();
});
