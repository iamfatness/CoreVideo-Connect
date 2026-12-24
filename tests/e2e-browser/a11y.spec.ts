// axe on every screen of the guest flow, light and dark: zero serious or critical violations. Each
// state is also captured (target/e2e-browser/shots/) as design evidence: join, Starting, Show full,
// panel idle, talkers + own latch, incoming call, in call, phone width, connection lost, audio did
// not connect, listen-only; phase 1: the Keys row (Reply, All talk, IFB, controller Mic off), the
// Feeds row (live, no source, publishing), the talent's IFB ear and ducked feed, the tally edges
// (program, preview, no signal), a call-signal flash and the mic-killed alert, desktop and phone.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Browser, type Page } from "@playwright/test";
import { join as joinPath } from "node:path";
import { join, latch, peekCode, publishFeed, publishTally, seed } from "./helpers";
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

for (const scheme of ["dark", "light"] as const) {
  test(`axe: phase 1 keys, feeds, IFB, tally and mic kill (${scheme})`, async ({ browser }) => {
    test.setTimeout(300_000);
    const phone = { width: 390, height: 844 };
    const desk = { width: 1440, height: 900 };
    const noOverflow = async (p: Page) => expect(await p.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
    const d = await join(browser, "d", "chirp", { feed: "tone", colorScheme: scheme });
    const t = await join(browser, "t", "chirp", { colorScheme: scheme });
    const a = await join(browser, "a", "chirp", { colorScheme: scheme });
    const b = await join(browser, "b", "chirp", { colorScheme: scheme });

    // B: a feed without a source; D: the publisher's card at rest.
    await expect(b.locator('.feed[data-feed="1"]')).toHaveAttribute("data-live", "off");
    await evidence(b, `panel-feed-no-source-desktop-${scheme}`);
    await evidence(d, `panel-feed-publisher-desktop-${scheme}`);
    await publishFeed(d);
    await expect(b.locator('.feed[data-feed="1"]')).toHaveAttribute("data-live", "on");
    await evidence(b, `panel-feeds-desktop-${scheme}`);
    await evidence(d, `panel-feed-publishing-desktop-${scheme}`);

    // A: the Keys row with a reply target, and the controller's crew pills (B transmitting).
    await latch(b, 2);
    await expect(a.getByTestId("reply")).toContainText("Sam Ortiz");
    await expect(a.locator(".crew li").filter({ hasText: "Sam Ortiz" })).toHaveAttribute("data-keyed", "on");
    await evidence(a, `panel-keys-controller-desktop-${scheme}`);
    // Phone, portrait and landscape (R37): the pro keys ride in the sticky dock, compact, the dock at
    // most half the screen; seven IFB keys with long talent names read in full (never clipped).
    for (const [label, vp] of [["phone", phone], ["phone-landscape", { width: 844, height: 390 }]] as const) {
      await a.setViewportSize(vp);
      await a.waitForTimeout(200);
      await expect(a.locator(".dock").getByTestId("reply")).toBeVisible();
      await expect(a.locator(".dock").getByTestId("reply")).toContainText("Sam Ortiz");
      await expect(a.locator(".dock").getByTestId("ifb-7")).toBeAttached();
      expect((await a.getByTestId("ifb-1").boundingBox())!.height).toBeGreaterThanOrEqual(48);
      const clipped = await a.locator(".dock .pkey.ifb .pk-label").evaluateAll((els) =>
        els.filter((e) => e.scrollHeight > e.clientHeight + 1 || e.scrollWidth > e.clientWidth + 1).map((e) => e.textContent),
      );
      expect(clipped, `${label}: clipped IFB names`).toEqual([]);
      expect((await a.locator(".dock").boundingBox())!.height).toBeLessThanOrEqual(vp.height / 2 + 1);
      await evidence(a, `panel-keys-controller-${label}-${scheme}`);
      await noOverflow(a);
      // The keys past two rows scroll inside the dock: the last IFB keys with the longest names.
      await a.locator(".dock .pkeys").evaluate((e) => e.scrollTo(0, e.scrollHeight));
      await evidence(a, `panel-keys-ifb-long-names-${label}-${scheme}`);
      await a.locator(".dock .pkeys").evaluate((e) => e.scrollTo(0, 0));
      // Scrolled to the foot of the page, the IFB key is still on screen (portrait).
      if (label === "phone") {
        await a.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
        await expect(a.getByTestId("ifb-1")).toBeInViewport();
        await a.evaluate(() => window.scrollTo(0, 0));
      }
    }
    await a.setViewportSize(desk);

    // A kills B: B's alert over the top bar.
    await a.getByRole("button", { name: "Mic off Sam Ortiz" }).click();
    await expect(b.locator(".app")).toHaveAttribute("data-killed", "on");
    await evidence(b, `panel-mic-killed-desktop-${scheme}`);
    await b.setViewportSize(phone);
    await evidence(b, `panel-mic-killed-phone-${scheme}`);
    await noOverflow(b);
    await b.getByRole("button", { name: "OK", exact: true }).click();
    await expect(b.locator(".app")).toHaveAttribute("data-killed", "off");
    await evidence(b, `panel-feeds-phone-${scheme}`, true);
    await noOverflow(b);
    await b.setViewportSize(desk);

    // A call signal on Production at B (captured mid-flash; animations are frozen for the shot).
    await a.getByRole("button", { name: "Call Production" }).click();
    await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-signal", "flash");
    await evidence(b, `panel-call-signal-desktop-${scheme}`);
    await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-signal", "on", { timeout: 4500 });
    await evidence(b, `panel-call-signal-held-desktop-${scheme}`);
    await b.locator('[data-channel="1"] h2').click();

    // T: tally edges, then the IFB in T's ear with the feed ducked.
    await publishTally({ program: [1685] });
    await expect(t.locator(".app")).toHaveAttribute("data-tally", "program");
    await evidence(t, `panel-tally-program-desktop-${scheme}`);
    await a.keyboard.press("Shift+KeyZ");
    await expect(t.getByTestId("ifb-ear")).toBeVisible();
    await expect(t.locator('.feed[data-feed="1"]')).toHaveAttribute("data-ducked", "on");
    await evidence(t, `panel-ifb-ear-program-desktop-${scheme}`);
    await evidence(a, `panel-ifb-keyed-desktop-${scheme}`);
    await t.setViewportSize(phone);
    await evidence(t, `panel-ifb-ear-program-phone-${scheme}`);
    await noOverflow(t);
    await a.keyboard.press("Escape");
    await expect(t.getByTestId("ifb-ear")).toHaveCount(0);
    await publishTally({ preview: [1685] });
    await expect(t.locator(".app")).toHaveAttribute("data-tally", "preview");
    await evidence(t, `panel-tally-preview-phone-${scheme}`);
    await t.setViewportSize(desk);
    await evidence(t, `panel-tally-preview-desktop-${scheme}`);
    await publishTally({ status: "off" });
    await expect(t.locator(".app")).toHaveAttribute("data-tally", "no-signal");
    await evidence(t, `panel-tally-no-signal-desktop-${scheme}`);
    await t.setViewportSize(phone);
    await evidence(t, `panel-tally-no-signal-phone-${scheme}`);
    await noOverflow(t);
    for (const p of [a, b, d, t]) await p.context().close();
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
      // The call lies over the foot of the page, at most 40% of it.
      expect((await b.locator(".callbar").boundingBox())!.height).toBeLessThanOrEqual(viewport.height * 0.4 + 1);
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

// ---- Signed-in joins (plan Task 6): the sign-in card, the failed sign-in, Your shows (with and
// without a live show, empty) and "Signed out", desktop and 360 px phone, light and dark. ----

const DESKTOP = { width: 1440, height: 900 };
const PHONE360 = { width: 360, height: 740 };
type MeShowJson = { id: string; name: string; org_name: string; state: "live" | "scheduled" | "idle"; starts_at: number | null; joinable: boolean };

/** Your shows with a scripted /api/me answer (Worker states the seed does not hold, e.g. three live shows). */
async function scriptedShows(page: Page, shows: MeShowJson[], multi_org = false): Promise<void> {
  await page.route("**/api/me", (r) => r.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ person: { name: "Jo Park" }, multi_org, shows }) }));
  await page.goto(`${seed().origin}/`);
  await expect(page.getByRole("heading", { name: "Your shows" })).toBeVisible();
}

const nowS = () => Math.floor(Date.now() / 1000);
const row = (id: string, name: string, state: MeShowJson["state"], starts_at: number | null, joinable: boolean, org_name = "Harbour Lights"): MeShowJson => ({ id, name, org_name, state, starts_at, joinable });

for (const scheme of ["dark", "light"] as const) {
  test(`axe: sign in, failed, Your shows, Signed out (${scheme})`, async ({ browser }) => {
    const s = seed();
    for (const [label, viewport] of [["desktop", DESKTOP], ["phone", PHONE360]] as const) {
      const ctx = await browser.newContext({ colorScheme: scheme, viewport });
      const page = await ctx.newPage();
      // Signed out: the sign-in card. Failed: the same card, its two buttons the retry.
      await page.goto(`${s.origin}/`);
      await expect(page.getByRole("link", { name: "Google" })).toBeVisible();
      await expect(page.getByRole("link", { name: "Microsoft" })).toBeVisible();
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
      await evidence(page, `signin-${label}-${scheme}`);
      await page.goto(`${s.origin}/signin/failed`);
      await expect(page.getByRole("heading", { name: "Sign-in failed" })).toBeVisible();
      await expect(page.getByRole("link", { name: "Google" })).toBeVisible();
      await evidence(page, `signin-failed-${label}-${scheme}`);

      // Your shows: live, opening soon, later, unscheduled (two orgs).
      const t = nowS();
      const many = [
        row("s_aaaaaaaaaaaaaaaa", "Harbour Lights Live", "live", t - 600, true),
        row("s_bbbbbbbbbbbbbbbb", "Riverside Arts Night", "live", t - 300, true, "Riverside Arts"),
        row("s_cccccccccccccccc", "Studio B Late Edition", "live", t - 60, true),
        row("s_dddddddddddddddd", "Morning Briefing", "scheduled", t + 3600, true),
        row("s_eeeeeeeeeeeeeeee", "Saturday Matinee", "scheduled", t + 3 * 86400, false),
        row("s_ffffffffffffffff", "Rehearsal Room", "idle", null, false),
      ];
      await scriptedShows(page, [many[0]!, many[1]!, ...many.slice(3)], true);
      await evidence(page, `shows-live-${label}-${scheme}`);
      // Up to three live shows: every live Join and Sign out are on screen without scrolling.
      await scriptedShows(page, many, true);
      for (const n of ["Harbour Lights Live", "Riverside Arts Night", "Studio B Late Edition"]) {
        await expect(page.getByRole("button", { name: `Join ${n}` })).toBeInViewport({ ratio: 1 });
      }
      await expect(page.getByRole("button", { name: "Sign out" })).toBeInViewport({ ratio: 1 });
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
      await evidence(page, `shows-three-live-${label}-${scheme}`);
      // Nothing live (one org): no large Join, no org names.
      await scriptedShows(page, many.slice(3));
      await expect(page.locator('[data-join="large"]')).toHaveCount(0);
      await evidence(page, `shows-none-live-${label}-${scheme}`);
      await scriptedShows(page, []);
      await expect(page.getByText("No shows")).toBeVisible();
      await evidence(page, `shows-empty-${label}-${scheme}`);
      await ctx.close();
    }

    // The signed-in panel (the real fake-Manage sign-in), then "Signed out" after a reconnect.
    const r = await fetch(`${s.harness}/platform/as`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ person_id: s.persons.crew1.id }) });
    expect(r.ok).toBe(true);
    const ctx = await browser.newContext({ colorScheme: scheme, viewport: DESKTOP });
    await ctx.addInitScript(() => {
      (window as unknown as { __connectTestMic: string }).__connectTestMic = "chirp";
    });
    const page = await ctx.newPage();
    await page.goto(`${s.origin}/`);
    await page.getByRole("link", { name: "Google" }).click();
    await expect(page.getByRole("heading", { name: "Your shows" })).toBeVisible();
    await evidence(page, `shows-real-desktop-${scheme}`);
    await page.getByRole("button", { name: `Join ${s.showName}` }).click();
    await expect(page.locator("main.grid")).toBeVisible();
    await expect.poll(() => page.evaluate(() => window.__connectTest?.joined() ?? false)).toBe(true);
    await evidence(page, `panel-signed-in-desktop-${scheme}`);
    await page.setViewportSize({ width: 390, height: 844 });
    await evidence(page, `panel-signed-in-phone-${scheme}`);
    await page.setViewportSize(DESKTOP);
    const other = await ctx.newPage();
    await other.goto(`${s.origin}/`);
    await other.getByRole("button", { name: "Sign out" }).click();
    await expect(other.getByRole("link", { name: "Google" })).toBeVisible();
    await page.evaluate(() => window.__connectTest!.drop());
    await expect(page.getByRole("alert").filter({ hasText: "Signed out" })).toBeVisible({ timeout: 30_000 });
    await evidence(page, `panel-signed-out-desktop-${scheme}`);
    await page.setViewportSize({ width: 390, height: 844 });
    await evidence(page, `panel-signed-out-phone-${scheme}`);
    await ctx.close();
  });
}
