// axe on every screen of the guest flow, light and dark: zero serious or critical violations. Each
// state is also captured (target/e2e-browser/shots/) as design evidence: join, Starting, Show full,
// panel idle, talkers + own latch, incoming call, in call, phone width, connection lost, audio did
// not connect, listen-only.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Browser, type Page } from "@playwright/test";
import { join as joinPath } from "node:path";
import { join, latch, peekCode, seed } from "./helpers";
import { SCRATCH } from "./seed";

const SHOTS = joinPath(SCRATCH, "shots");

async function serious(page: Page): Promise<string[]> {
  const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "best-practice"]).analyze();
  return r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

/** Screenshot (transitions finished) and axe. */
async function evidence(page: Page, name: string, fullPage = false): Promise<void> {
  await page.screenshot({ path: joinPath(SHOTS, `${name}.png`), animations: "disabled", fullPage });
  expect(await serious(page), name).toEqual([]);
}

/** A join page whose /api/guest answers are scripted (Worker states the static placer never gives). */
async function scriptedJoin(browser: Browser, scheme: "light" | "dark", status: number, body: unknown): Promise<Page> {
  const ctx = await browser.newContext({ colorScheme: scheme });
  const page = await ctx.newPage();
  await page.route("**/api/guest", (r) => r.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) }));
  await page.goto(`${seed().origin}/j#${peekCode("b")}`);
  await page.getByLabel("Name").fill("Sam Ortiz");
  await page.getByRole("button", { name: "Join" }).click();
  return page;
}

for (const scheme of ["dark", "light"] as const) {
  test(`axe: join, Starting, Show full (${scheme})`, async ({ browser }) => {
    const ctx = await browser.newContext({ colorScheme: scheme });
    const page = await ctx.newPage();
    await page.goto(`${seed().origin}/j#${peekCode("b")}`);
    await expect(page.getByLabel("Name")).toBeVisible();
    await expect(page.locator(".meter")).toBeVisible();
    await evidence(page, `join-desktop-${scheme}`);
    await ctx.close();

    const starting = await scriptedJoin(browser, scheme, 202, { status: "starting", retry_after_s: 60 });
    await expect(starting.getByRole("heading", { name: "Starting" })).toBeVisible();
    await starting.waitForTimeout(1200);
    await evidence(starting, `starting-desktop-${scheme}`);
    await starting.context().close();

    const full = await scriptedJoin(browser, scheme, 503, { status: "at_capacity" });
    await expect(full.getByRole("heading", { name: "Show full" })).toBeVisible();
    await expect(full.getByRole("button", { name: "Try again" })).toBeVisible();
    await evidence(full, `show-full-desktop-${scheme}`);
    await full.context().close();
  });

  test(`axe: panel idle, talkers, calls, phone, connection lost (${scheme})`, async ({ browser }) => {
    const b = await join(browser, "b", "chirp", { colorScheme: scheme });
    await evidence(b, `panel-idle-desktop-${scheme}`);
    const a = await join(browser, "a");
    await latch(a, 1);
    await latch(a, 2);
    await expect(b.locator('[data-channel="2"]')).toHaveAttribute("data-active", "on");
    await latch(b, 4);
    await expect(b.locator(".app")).toHaveAttribute("data-live", "on");
    await expect(b.locator('[data-channel="4"]')).toHaveAttribute("data-active", "on");
    await evidence(b, `panel-talkers-desktop-${scheme}`);
    await latch(b, 4);
    await expect(b.locator(".app")).toHaveAttribute("data-live", "off");

    // Incoming call, then in call.
    await a.getByRole("button", { name: "Call Sam Ortiz" }).click();
    await expect(b.getByRole("button", { name: "Answer" })).toBeVisible();
    await evidence(b, `panel-call-incoming-desktop-${scheme}`);
    await b.getByRole("button", { name: "Answer" }).click();
    await expect(b.getByRole("button", { name: "Hang up" })).toBeVisible();
    await expect(a.getByRole("button", { name: "Talk to Sam Ortiz" })).toBeVisible();
    await b.waitForTimeout(1200);
    await evidence(b, `panel-in-call-desktop-${scheme}`);
    await b.getByRole("button", { name: "Hang up" }).click();
    await expect(a.getByRole("button", { name: "Call Sam Ortiz" })).toBeVisible();

    await b.setViewportSize({ width: 390, height: 844 });
    await evidence(b, `panel-talkers-phone-${scheme}`, true);
    const overflow = await b.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(overflow).toBe(0);
    await b.setViewportSize({ width: 1440, height: 900 });

    // Connection lost: the socket drops and the Worker is unreachable, so it keeps retrying.
    await b.route("**/api/guest", (r) => r.abort());
    await b.evaluate(() => window.__connectTest!.drop());
    await expect(b.getByRole("alert").filter({ hasText: "Reconnecting" })).toBeVisible();
    await expect(b.locator(".app")).toHaveAttribute("data-link", "down");
    await evidence(b, `panel-connection-lost-desktop-${scheme}`);
    for (const p of [a, b]) await p.context().close();
  });
}

// Phone, portrait and landscape: the sticky dock stays at most half the screen while ringing and in
// a call (compact call row, 48 px keys).
for (const [label, viewport] of [
  ["phone", { width: 390, height: 844 }],
  ["phone-landscape", { width: 844, height: 390 }],
] as const) {
  test(`axe: ringing and in call on a ${label}`, async ({ browser }) => {
    const b = await join(browser, "b", "chirp", { viewport });
    const a = await join(browser, "a");
    const dockAtMostHalf = async () => {
      const box = await b.locator(".dock").boundingBox();
      expect(box!.height).toBeLessThanOrEqual(viewport.height / 2 + 1);
      expect(await b.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
    };
    await a.getByRole("button", { name: "Call Sam Ortiz" }).click();
    await expect(b.getByRole("button", { name: "Answer" })).toBeVisible();
    await dockAtMostHalf();
    expect((await b.getByRole("button", { name: "Answer" }).boundingBox())!.height).toBeGreaterThanOrEqual(48);
    await evidence(b, `panel-ringing-${label}-dark`);
    await b.getByRole("button", { name: "Answer" }).click();
    const talk = b.getByRole("button", { name: "Talk to Kim Hale" });
    await expect(talk).toBeVisible();
    await b.waitForTimeout(1200);
    await dockAtMostHalf();
    expect((await talk.boundingBox())!.height).toBeGreaterThanOrEqual(48);
    expect((await b.getByRole("button", { name: "Hang up" }).boundingBox())!.height).toBeGreaterThanOrEqual(48);
    await evidence(b, `panel-in-call-${label}-dark`);
    await b.getByRole("button", { name: "Hang up" }).click();
    for (const p of [a, b]) await p.context().close();
  });
}

test("axe: audio did not connect (node's 20 s media limit)", async ({ browser }) => {
  test.setTimeout(120_000);
  const b = await join(browser, "b", "chirp", { noMedia: true });
  await expect(b.getByRole("alert").filter({ hasText: "Audio did not connect" })).toBeVisible({ timeout: 45_000 });
  await expect(b.getByRole("button", { name: "Retry" })).toBeVisible();
  await expect(b.getByRole("alert").filter({ hasText: "Reconnecting" })).toHaveCount(0);
  await evidence(b, "panel-audio-did-not-connect-desktop-dark");
  await b.context().close();
});

test("axe: listen-only panel", async ({ browser }) => {
  const d = await join(browser, "d", "deny");
  await evidence(d, "panel-listen-only-desktop-dark");
  await d.context().close();
});
