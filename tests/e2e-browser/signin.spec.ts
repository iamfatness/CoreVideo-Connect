// Signed-in joins (plan Task 6) against the dev harness's fake Manage SSO (seed.ts): sign in with
// "Google", land on Your shows (live first, the large Join), join in one tap and hear a talker;
// another org's show is never listed; signing out never takes a connected panel off the air, and its
// next reconnect stops as "Signed out"; a second person on the same browser sees their own shows.
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { COVERAGE_SECONDS, expectCoverage, heard, join, latch, seed } from "./helpers";
import type { Person } from "./seed";

/** Who the fake Manage signs in as next. */
async function signInAs(p: Person): Promise<void> {
  const r = await fetch(`${seed().harness}/platform/as`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ person_id: p.id }) });
  if (!r.ok) throw new Error(`platform as: ${r.status}`);
}

/** A fresh browser context with the chirp mic (e2e test hooks), at `/`. */
export async function freshContext(browser: Browser, opts: { colorScheme?: "light" | "dark"; viewport?: { width: number; height: number } } = {}): Promise<BrowserContext> {
  const ctx = await browser.newContext({ colorScheme: opts.colorScheme ?? "dark", viewport: opts.viewport ?? { width: 1440, height: 900 } });
  await ctx.addInitScript(() => {
    const w = window as unknown as { __connectTestMic: string; __connectTestNoMedia: boolean; __connectTestFeed: string };
    w.__connectTestMic = "chirp";
    w.__connectTestNoMedia = false;
    w.__connectTestFeed = "chirp";
  });
  return ctx;
}

/** Signs in as `p` through the sign-in card's Google button; ends on Your shows. */
export async function signIn(page: Page, p: Person): Promise<void> {
  await signInAs(p);
  await page.goto(`${seed().origin}/`);
  await page.getByRole("link", { name: "Google" }).click();
  await expect(page.getByRole("heading", { name: "Your shows" })).toBeVisible();
  await expect(page.getByText(p.name, { exact: true })).toBeVisible();
}

const rowNames = (page: Page) => page.locator("[data-show] [data-show-name]").allInnerTexts();

/** Crew 1 hears A's latched talk on channel 1 on at least 90% of >= 15 bursts over `seconds`. */
async function hearsA(a: Page, crew: Page, label: string, seconds = COVERAGE_SECONDS): Promise<void> {
  await crew.evaluate(() => window.__connectTest!.reset());
  const from = Date.now();
  await crew.waitForTimeout(seconds * 1000);
  const emits = (await a.evaluate(() => window.__connectTest!.emits())).filter((t) => t >= from + 100 && t <= Date.now() - 1000);
  const h = await heard(crew, label);
  expectCoverage(label, emits, h.onsetsWall, from);
}

/** Joins the show on its row (one tap) and waits for the panel to be up. */
async function joinRow(page: Page, show: string): Promise<void> {
  await page.getByRole("button", { name: `Join ${show}` }).click();
  await expect(page.locator("main.grid")).toBeVisible();
  await expect.poll(() => page.evaluate(() => window.__connectTest?.joined() ?? false)).toBe(true);
}

test("sign_in_lists_live_first_and_joins", async ({ browser }) => {
  const s = seed();
  const ctx = await freshContext(browser);
  const page = await ctx.newPage();
  await signIn(page, s.persons.crew1);
  // Live first (by name), then the one opening within 2 h, then later, then unscheduled.
  expect(await rowNames(page)).toEqual([s.showName, s.crewShows.otherOrg.name, s.crewShows.soon.name, s.crewShows.later.name, s.crewShows.unscheduled.name]);
  const first = page.locator("[data-show]").first();
  await expect(first).toHaveAttribute("data-state", "live");
  await expect(first.getByRole("button", { name: `Join ${s.showName}` })).toHaveAttribute("data-join", "large");
  await expect(page.getByRole("button", { name: `Join ${s.crewShows.soon.name}` })).toHaveAttribute("data-join", "normal");
  await expect(page.getByRole("button", { name: `Join ${s.crewShows.later.name}` })).toHaveCount(0);
  await expect(page.getByRole("button", { name: `Join ${s.crewShows.unscheduled.name}` })).toHaveCount(0);
  // Crew 1 is in two orgs: every row names its org.
  await expect(page.locator(`[data-show="${s.crewShows.otherOrg.id}"]`)).toContainText(s.orgNames.other);
  await expect(first).toContainText(s.orgNames.main);

  // One tap to the panel, under the person's name, hearing A on channel 1.
  await joinRow(page, s.showName);
  await expect(page.locator(".top .me")).toContainText(s.persons.crew1.name);
  const a = await join(browser, "a");
  await latch(a, 1);
  await expect(page.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");
  await page.waitForTimeout(1000);
  await hearsA(a, page, "signin-crew1");
  // Leave returns to Your shows, still signed in.
  await page.getByRole("button", { name: "Leave" }).click();
  await expect(page.getByRole("heading", { name: "Your shows" })).toBeVisible();
  await a.context().close();
  await ctx.close();
});

test("other_org_show_never_listed", async ({ browser }) => {
  const s = seed();
  const ctx = await freshContext(browser);
  const page = await ctx.newPage();
  await signIn(page, s.persons.crew2);
  expect(await rowNames(page)).toEqual([s.showName]);
  await expect(page.getByText(s.crewShows.otherOrg.name)).toHaveCount(0);
  await expect(page.getByText(s.orgNames.other)).toHaveCount(0);
  // One org: no org names on the rows.
  await expect(page.locator("[data-show-org]")).toHaveCount(0);
  // And the join itself refuses another org's show.
  const res = await page.evaluate(async (show) => (await fetch("/api/join", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ show }) })).status, s.crewShows.otherOrg.id);
  expect(res).toBe(403);
  await ctx.close();
});

test("sign_out_returns_to_card_and_panel_audio_stays", async ({ browser }) => {
  const s = seed();
  const ctx = await freshContext(browser);
  const panel = await ctx.newPage();
  await signIn(panel, s.persons.crew1);
  await joinRow(panel, s.showName);
  const a = await join(browser, "a");
  await latch(a, 1);
  await expect(panel.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");

  // A second tab of the same browser signs out.
  const other = await ctx.newPage();
  await other.goto(`${s.origin}/`);
  await expect(other.getByRole("heading", { name: "Your shows" })).toBeVisible();
  await other.getByRole("button", { name: "Sign out" }).click();
  await expect(other.getByRole("link", { name: "Google" })).toBeVisible();
  await expect(other.getByRole("link", { name: "Microsoft" })).toBeVisible();

  // Never on air: sign-out leaves the panel connected (same session, link up) straight away, keeps it
  // so while it hears A for the whole window, and does not cost it a reconnect.
  await expect(panel.locator(".app")).toHaveAttribute("data-link", "up");
  expect(await panel.evaluate(() => window.__connectTest!.sessions())).toBe(1);
  await hearsA(a, panel, "signout-crew1");
  await expect(panel.locator(".app")).toHaveAttribute("data-link", "up");
  await expect(panel.getByRole("alert")).toHaveCount(0);
  expect(await panel.evaluate(() => window.__connectTest!.sessions())).toBe(1);
  await a.context().close();
  await ctx.close();
});

test("reconnect_after_signout_stops_signed_out", async ({ browser }) => {
  const s = seed();
  const ctx = await freshContext(browser);
  const panel = await ctx.newPage();
  await signIn(panel, s.persons.crew1);
  await joinRow(panel, s.showName);
  const other = await ctx.newPage();
  await other.goto(`${s.origin}/`);
  await other.getByRole("button", { name: "Sign out" }).click();
  await expect(other.getByRole("link", { name: "Google" })).toBeVisible();

  // The node connection drops: the reconnect is a new join, refused as signed out.
  await panel.evaluate(() => window.__connectTest!.drop());
  const alert = panel.getByRole("alert").filter({ hasText: "Signed out" });
  await expect(alert).toBeVisible({ timeout: 30_000 });
  await expect(alert.getByRole("link", { name: "Sign in" })).toBeVisible();
  await expect(panel.getByRole("alert").filter({ hasText: "Reconnecting" })).toHaveCount(0);
  await ctx.close();
});

test("shared_machine_second_person_sees_own_shows", async ({ browser }) => {
  const s = seed();
  const ctx = await freshContext(browser);
  const page = await ctx.newPage();
  await signIn(page, s.persons.crew1);
  expect(await rowNames(page)).toContain(s.crewShows.soon.name);
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("link", { name: "Google" })).toBeVisible();
  // The next person on the same browser signs in with their own account.
  await signIn(page, s.persons.crew2);
  await expect(page.getByText(s.persons.crew1.name, { exact: true })).toHaveCount(0);
  expect(await rowNames(page)).toEqual([s.showName]);
  await ctx.close();
});

test("late_me_answer_never_replaces_the_panel", async ({ browser }) => {
  const s = seed();
  const ctx = await freshContext(browser, { viewport: { width: 390, height: 844 } });
  const page = await ctx.newPage();
  await signIn(page, s.persons.crew1);
  // The next /api/me (asked on focus) is held until the panel is up.
  let release!: () => void;
  const gate = new Promise<void>((r) => (release = r));
  let held = 0;
  await page.route("**/api/me", async (route) => {
    held++;
    await gate;
    await route.continue();
  });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect.poll(() => held).toBe(1);
  await joinRow(page, s.showName);
  release();
  await page.waitForTimeout(1500);
  await expect(page.locator("main.grid")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Your shows" })).toHaveCount(0);
  // On a phone the signed-in name stays in the panel's top bar.
  await expect(page.getByTestId("me")).toBeVisible();
  await expect(page.getByTestId("me")).toContainText(s.persons.crew1.name);
  await ctx.close();
});
