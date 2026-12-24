// Comms ear (owner ruling 2026-12-24): a per-device Both / Left / Right choice on the join card.
// Left and Right fold the whole mix to mono in that ear only; Both leaves the stereo mix as it is.
// Checks: a radio group named "Comms ear" (Both by default, arrow keys move it), the choice reaches
// the panel's audio graph (element muted, ear gains 1/0 or 0/1), it is remembered across a reload,
// and Both again plays the plain element; the live panel's top-bar group switches Left, Right, Both
// mid-session with no reconnect. The join card sits fully inside a 360 and 390 px viewport (16 px
// gutters, no horizontal scroll). Shots (join card and live panel, desktop and phone, dark and
// light) go to target/e2e-browser/shots/ with axe on each.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { join as joinPath } from "node:path";
import { nextCode, peekCode, seed } from "./helpers";
import { SCRATCH } from "./seed";

const SHOTS = joinPath(SCRATCH, "shots");

const serious = async (page: Page) =>
  (await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "best-practice"]).analyze()).violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);

const earNow = (page: Page) => page.evaluate(() => window.__connectTest?.ear() ?? null);

async function joinPanel(page: Page): Promise<void> {
  await page.getByRole("button", { name: "Join" }).click();
  await expect(page.locator("main.grid")).toBeVisible();
  await expect.poll(() => page.evaluate(() => window.__connectTest?.joined() ?? false)).toBe(true);
}

for (const scheme of ["dark", "light"] as const) {
  for (const [form, viewport] of [
    ["desktop", { width: 1440, height: 900 }],
    ["phone", { width: 390, height: 844 }],
  ] as const) {
    test(`comms ear: join card (${form}, ${scheme})`, async ({ browser }) => {
      const ctx = await browser.newContext({ colorScheme: scheme, viewport });
      const page = await ctx.newPage();
      await page.goto(`${seed().origin}/j#${peekCode("c")}`);
      await page.getByLabel("Name").fill(seed().members.c.name);
      const group = page.getByRole("radiogroup", { name: "Comms ear" });
      await expect(group).toBeVisible();
      await group.getByRole("radio", { name: "Left" }).check();
      await page.screenshot({ path: joinPath(SHOTS, `comms-ear-${form}-${scheme}.png`), animations: "disabled", fullPage: true });
      expect(await serious(page)).toEqual([]);
      await ctx.close();
    });

    test(`comms ear: live panel (${form}, ${scheme})`, async ({ browser }) => {
      const ctx = await browser.newContext({ colorScheme: scheme, viewport });
      await ctx.addInitScript(() => {
        (window as unknown as { __connectTestMic: string }).__connectTestMic = "chirp";
      });
      const page = await ctx.newPage();
      await page.goto(`${seed().origin}/j#${nextCode("c")}`);
      await page.getByLabel("Name").fill(seed().members.c.name);
      await joinPanel(page);
      const live = page.getByRole("radiogroup", { name: "Comms ear" });
      await expect(live).toBeVisible();
      await live.getByRole("radio", { name: "Right" }).check();
      await expect.poll(() => earNow(page)).toMatchObject({ ear: "right", gains: { element: false, left: 0, right: 1 } });
      await page.screenshot({ path: joinPath(SHOTS, `comms-ear-live-${form}-${scheme}.png`), animations: "disabled" });
      expect(await serious(page)).toEqual([]);
      await ctx.close();
    });
  }
}

test("comms ear: the choice routes the panel's audio and is remembered on the device", async ({ browser }) => {
  const s = seed();
  const ctx = await browser.newContext({ colorScheme: "dark" });
  await ctx.addInitScript(() => {
    (window as unknown as { __connectTestMic: string }).__connectTestMic = "chirp";
  });
  const page = await ctx.newPage();
  await page.goto(`${s.origin}/j#${nextCode("c")}`);
  await page.getByLabel("Name").fill(s.members.c.name);

  const group = page.getByRole("radiogroup", { name: "Comms ear" });
  const radio = (n: string) => group.getByRole("radio", { name: n });
  await expect(radio("Both")).toBeChecked();
  // Keyboard: the arrow moves the choice.
  await radio("Both").focus();
  await page.keyboard.press("ArrowRight");
  await expect(radio("Left")).toBeChecked();

  await joinPanel(page);
  await expect.poll(() => earNow(page)).toMatchObject({ ear: "left", gains: { element: false, left: 1, right: 0 }, elementMuted: true, ctx: "running", source: true });

  // Remembered across a reload (this device), then Right.
  await page.reload();
  await expect(radio("Left")).toBeChecked();
  expect(await page.evaluate(() => localStorage.getItem("connect.ear"))).toBe("left");
  await radio("Right").check();
  await joinPanel(page);
  await expect.poll(() => earNow(page)).toMatchObject({ ear: "right", gains: { element: false, left: 0, right: 1 }, elementMuted: true, ctx: "running", source: true });

  // Both: the plain stereo element again, the fold silent.
  await page.reload();
  await expect(radio("Right")).toBeChecked();
  await radio("Both").check();
  await joinPanel(page);
  await expect.poll(() => earNow(page)).toMatchObject({ ear: "both", gains: { element: true, left: 0, right: 0 }, elementMuted: false });
  await ctx.close();
});

test("comms ear: switches mid-session from the live panel with no reconnect", async ({ browser }) => {
  const s = seed();
  const ctx = await browser.newContext({ colorScheme: "dark" });
  await ctx.addInitScript(() => {
    (window as unknown as { __connectTestMic: string }).__connectTestMic = "chirp";
  });
  const page = await ctx.newPage();
  await page.goto(`${s.origin}/j#${nextCode("b")}`);
  await page.getByLabel("Name").fill(s.members.b.name);
  await page.getByRole("radiogroup", { name: "Comms ear" }).getByRole("radio", { name: "Both" }).check();
  await joinPanel(page);
  const live = page.getByRole("radiogroup", { name: "Comms ear" });
  await expect(live.getByRole("radio", { name: "Both" })).toBeChecked();
  const steps = [
    ["Left", { ear: "left", gains: { element: false, left: 1, right: 0 }, elementMuted: true, ctx: "running", source: true }],
    ["Right", { ear: "right", gains: { element: false, left: 0, right: 1 }, elementMuted: true, ctx: "running", source: true }],
    ["Both", { ear: "both", gains: { element: true, left: 0, right: 0 }, elementMuted: false }],
  ] as const;
  for (const [label, want] of steps) {
    await live.getByRole("radio", { name: label }).check();
    await expect.poll(() => earNow(page)).toMatchObject(want);
    expect(await page.evaluate(() => localStorage.getItem("connect.ear"))).toBe(want.ear);
  }
  // Same session throughout, still connected.
  expect(await page.evaluate(() => window.__connectTest!.sessions())).toBe(1);
  await expect(page.locator(".app")).toHaveAttribute("data-link", "up");
  // The talk keys still work while the control has focus (Shift+1 latches strip 1, Esc is Off).
  await expect(live.getByRole("radio", { name: "Both" })).toBeFocused();
  await page.keyboard.press("Shift+Digit1");
  await expect(page.locator(".app")).toHaveAttribute("data-live", "on");
  await page.keyboard.press("Escape");
  await expect(page.locator(".app")).toHaveAttribute("data-live", "off");
  await ctx.close();
});

for (const width of [360, 390]) {
  test(`join card fits a ${width} px phone with 16 px gutters`, async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width, height: 800 } });
    const page = await ctx.newPage();
    await page.goto(`${seed().origin}/j#${peekCode("c")}`);
    const card = page.getByRole("form", { name: "Join" });
    await expect(card).toBeVisible();
    const box = (await card.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(16);
    expect(box.x + box.width).toBeLessThanOrEqual(width - 16);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
    for (const el of await card.locator("input, select, .seg, .meter, button").all()) {
      const b = await el.boundingBox();
      if (!b) continue;
      expect(b.x).toBeGreaterThanOrEqual(box.x);
      expect(b.x + b.width).toBeLessThanOrEqual(box.x + box.width + 0.5);
    }
    await ctx.close();
  });
}
