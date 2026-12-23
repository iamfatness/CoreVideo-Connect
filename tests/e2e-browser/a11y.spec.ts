// axe on the join page and the live panel, light and dark: zero serious or critical violations.
// Also captures the panel at desktop and phone width (target/e2e-browser/shots/).
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { join as joinPath } from "node:path";
import { join, latch, seed } from "./helpers";
import { SCRATCH } from "./seed";

const SHOTS = joinPath(SCRATCH, "shots");

async function serious(page: Page): Promise<string[]> {
  const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "best-practice"]).analyze();
  return r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

for (const scheme of ["dark", "light"] as const) {
  test(`axe: join page (${scheme})`, async ({ browser }) => {
    const ctx = await browser.newContext({ colorScheme: scheme });
    const page = await ctx.newPage();
    await page.goto(`${seed().origin}/j#${seed().members.b.code}`);
    await expect(page.getByLabel("Name")).toBeVisible();
    await expect(page.locator(".meter")).toBeVisible();
    await page.screenshot({ path: joinPath(SHOTS, `join-desktop-${scheme}.png`) });
    expect(await serious(page)).toEqual([]);
    await ctx.close();
  });

  test(`axe: panel with talkers and a call (${scheme})`, async ({ browser }) => {
    const b = await join(browser, "b", "chirp", { colorScheme: scheme });
    const a = await join(browser, "a");
    await latch(a, 1);
    await latch(a, 2);
    await expect(b.locator('[data-channel="2"]')).toHaveAttribute("data-active", "on");
    await latch(b, 4);
    await expect(b.locator(".app")).toHaveAttribute("data-live", "on");
    await b.screenshot({ path: joinPath(SHOTS, `panel-talkers-desktop-${scheme}.png`), animations: "disabled" });
    expect(await serious(b)).toEqual([]);
    await latch(b, 4);

    // Incoming call row.
    await a.getByRole("button", { name: "Call Sam Ortiz" }).click();
    await expect(b.getByRole("button", { name: "Answer" })).toBeVisible();
    await b.screenshot({ path: joinPath(SHOTS, `panel-call-desktop-${scheme}.png`), animations: "disabled" });
    expect(await serious(b)).toEqual([]);
    await b.getByRole("button", { name: "Answer" }).click();
    await expect(a.getByRole("button", { name: "Talk to Sam Ortiz" })).toBeVisible();
    await b.getByRole("button", { name: "Hang up" }).click();
    await expect(a.getByRole("button", { name: "Call Sam Ortiz" })).toBeVisible();

    await b.setViewportSize({ width: 390, height: 844 });
    await b.screenshot({ path: joinPath(SHOTS, `panel-talkers-phone-${scheme}.png`), fullPage: true });
    const overflow = await b.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(overflow).toBe(0);
    expect(await serious(b)).toEqual([]);
    for (const p of [a, b]) await p.context().close();
  });
}

test("axe: listen-only panel", async ({ browser }) => {
  const d = await join(browser, "d", "deny");
  await d.screenshot({ path: joinPath(SHOTS, "panel-listen-only-desktop-dark.png") });
  expect(await serious(d)).toEqual([]);
  await d.context().close();
});
