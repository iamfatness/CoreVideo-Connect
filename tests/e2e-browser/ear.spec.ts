// Comms ear (owner ruling 2026-12-24): a per-device Both / Left / Right choice on the join card.
// Left and Right fold the whole mix to mono in that ear only; Both leaves the stereo mix as it is.
// Checks: a radio group named "Comms ear" (Both by default, arrow keys move it), the choice reaches
// the panel's audio graph (element muted, ear gains 1/0 or 0/1), it is remembered across a reload,
// and Both again plays the plain element. Shots (join card, desktop and phone, dark and light) go to
// target/e2e-browser/shots/ with axe on each.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { join as joinPath } from "node:path";
import { nextCode, peekCode, seed } from "./helpers";
import { SCRATCH } from "./seed";

const SHOTS = joinPath(SCRATCH, "shots");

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
      const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "best-practice"]).analyze();
      expect(r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => v.id)).toEqual([]);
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
