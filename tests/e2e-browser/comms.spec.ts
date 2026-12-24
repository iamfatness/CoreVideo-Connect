// Comms fixes (comms-ui-critique.md, phase 0): Off / Esc drop every open key; the dock (top bar with
// the live bar, alert and call rows) never scrolls away; an incoming call rings and flags the tab
// title; the call's talk key is a full-size key with the Backquote hotkey.
import { expect, test } from "@playwright/test";
import { join, latch } from "./helpers";

test("Off and Esc drop every latched key at once", async ({ browser }) => {
  const a = await join(browser, "a");
  const talk = (name: string) => a.getByRole("button", { name: `Talk ${name}` });
  await latch(a, 1);
  await latch(a, 2);
  await expect(a.locator(".app")).toHaveAttribute("data-live", "on");
  await a.keyboard.press("Escape");
  await expect(talk("Production")).toHaveAttribute("aria-pressed", "false");
  await expect(talk("Director")).toHaveAttribute("aria-pressed", "false");
  await expect(a.locator(".app")).toHaveAttribute("data-live", "off");

  await latch(a, 1);
  await latch(a, 3);
  const off = a.getByRole("button", { name: "Off", exact: true });
  await expect(off).toBeVisible();
  const box = await off.boundingBox();
  expect(box!.height).toBeGreaterThanOrEqual(44);
  await off.click();
  await expect(talk("Production")).toHaveAttribute("aria-pressed", "false");
  await expect(talk("Cameras")).toHaveAttribute("aria-pressed", "false");
  await expect(a.locator(".app")).toHaveAttribute("data-live", "off");
  await a.context().close();
});

test("the dock stays in view on a phone scrolled to the last strip", async ({ browser }) => {
  const b = await join(browser, "b", "chirp", { viewport: { width: 390, height: 844 } });
  await latch(b, 1);
  await expect(b.locator(".app")).toHaveAttribute("data-live", "on");
  await b.locator('[data-strip="12"]').scrollIntoViewIfNeeded();
  await b.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
  expect(await b.evaluate(() => window.scrollY)).toBeGreaterThan(500);
  const dock = await b.locator(".dock").boundingBox();
  expect(Math.round(dock!.y)).toBe(0);
  await expect(b.locator(".livebar")).toBeInViewport();
  await expect(b.getByRole("button", { name: "Off", exact: true })).toBeInViewport();
  await b.getByRole("button", { name: "Off", exact: true }).click();
  await expect(b.locator(".app")).toHaveAttribute("data-live", "off");
  await b.context().close();
});

test("incoming call rings and flags the title; the call key is full size on Backquote", async ({ browser }) => {
  const b = await join(browser, "b");
  const a = await join(browser, "a");
  const title = await b.title();
  await a.getByRole("button", { name: "Call Sam Ortiz" }).click();
  await expect(b.locator(".app")).toHaveAttribute("data-ring", "on");
  await expect(b).toHaveTitle(`Call · Kim Hale · ${title}`);
  // The caller does not ring.
  await expect(a.locator(".app")).toHaveAttribute("data-ring", "off");
  // The ringing row lies over the foot of the page (fixed, always in view).
  await expect(b.locator(".callbar").getByRole("button", { name: "Answer" })).toBeVisible();

  await b.getByRole("button", { name: "Answer" }).click();
  await expect(b.locator(".app")).toHaveAttribute("data-ring", "off");
  await expect(b).toHaveTitle(title);

  const callTalk = b.getByRole("button", { name: "Talk to Kim Hale" });
  await expect(callTalk).toBeVisible();
  // A full talk key: at least the 96 px talk-key height (tile keys stretch to fill their tile).
  const key = await callTalk.boundingBox();
  expect(key!.height).toBeGreaterThanOrEqual(96);
  expect(key!.width).toBeGreaterThanOrEqual(200);

  // Hold Backquote: talks while held (longer than the 260 ms tap).
  await b.keyboard.down("Backquote");
  await expect(callTalk).toHaveAttribute("aria-pressed", "true");
  await expect(b.locator(".app")).toHaveAttribute("data-live", "on");
  await b.waitForTimeout(400);
  await b.keyboard.up("Backquote");
  await expect(callTalk).toHaveAttribute("aria-pressed", "false");
  // A tap latches; Esc drops it.
  await b.keyboard.press("Backquote");
  await expect(callTalk).toHaveAttribute("aria-pressed", "true");
  await b.keyboard.press("Escape");
  await expect(callTalk).toHaveAttribute("aria-pressed", "false");
  await b.getByRole("button", { name: "Hang up" }).click();
  for (const p of [a, b]) await p.context().close();
});

// Owner rule: talk keys never move. Starting, ringing, answering and ending a call leaves every
// strip and every pro key exactly where it was (desktop and phone).
for (const [label, viewport] of [
  ["desktop", { width: 1440, height: 900 }],
  ["phone", { width: 390, height: 844 }],
] as const) {
  test(`a call moves no strip and no key (${label})`, async ({ browser }) => {
    const a = await join(browser, "a", "chirp", { viewport });
    const b = await join(browser, "b");
    const boxes = async () =>
      a.evaluate(() =>
        Array.from(document.querySelectorAll(".tile, .keysrow .pkey")).map((e) => {
          const r = e.getBoundingClientRect();
          return [e.getAttribute("data-strip") ?? e.getAttribute("data-testid"), Math.round(r.x), Math.round(r.y + window.scrollY), Math.round(r.width), Math.round(r.height)].join(",");
        }),
      );
    const before = await boxes();
    expect(before.length).toBeGreaterThan(3);
    await b.getByRole("button", { name: "Call Kim Hale" }).click();
    await expect(a.getByRole("button", { name: "Answer" })).toBeVisible();
    expect(await boxes(), "ringing").toEqual(before);
    await a.getByRole("button", { name: "Answer" }).click();
    await expect(a.getByRole("button", { name: "Talk to Sam Ortiz" })).toBeVisible();
    expect(await boxes(), "in call").toEqual(before);
    await a.getByRole("button", { name: "Hang up" }).click();
    await expect(a.getByRole("button", { name: "Hang up" })).toHaveCount(0);
    expect(await boxes(), "after").toEqual(before);
    for (const p of [a, b]) await p.context().close();
  });
}

// The call bar grows with a second call (an active call and another ringing); scrolled to the end,
// the last strip is still wholly above it (desktop, phone portrait and landscape).
for (const [label, viewport] of [
  ["desktop", { width: 1440, height: 900 }],
  ["phone", { width: 390, height: 844 }],
  ["phone-landscape", { width: 844, height: 390 }],
] as const) {
  test(`two calls: the last strip scrolls clear of the call bar (${label})`, async ({ browser }) => {
    const b = await join(browser, "b", "chirp", { viewport });
    const a = await join(browser, "a");
    const c = await join(browser, "c");
    await a.getByRole("button", { name: "Call Sam Ortiz" }).click();
    await b.getByRole("button", { name: "Answer" }).click();
    await expect(b.getByRole("button", { name: "Talk to Kim Hale" })).toBeVisible();
    await c.getByRole("button", { name: "Call Sam Ortiz" }).click();
    await expect(b.getByRole("button", { name: "Answer" })).toBeVisible();
    await expect(b.locator(".callbar .row")).toHaveCount(2);
    await b.waitForTimeout(300);
    await b.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
    await b.waitForTimeout(200);
    const tile = (await b.locator(".tile").last().boundingBox())!;
    const bar = (await b.locator(".callbar").boundingBox())!;
    expect(bar.height).toBeLessThanOrEqual(viewport.height * 0.4 + 1);
    expect(tile.y + tile.height).toBeLessThanOrEqual(bar.y);
    for (const p of [a, b, c]) await p.context().close();
  });
}

test("a ring the browser will not play falls back to a pulsing call row and flipping title", async ({ browser }) => {
  // Every media play() is refused in B's page (as before any gesture): the ring cannot be heard.
  const b = await join(browser, "b");
  await b.evaluate(() => {
    HTMLMediaElement.prototype.play = () => Promise.reject(new DOMException("no gesture", "NotAllowedError"));
  });
  const a = await join(browser, "a");
  const title = await b.title();
  await a.getByRole("button", { name: "Call Sam Ortiz" }).click();
  await expect(b.locator(".app")).toHaveAttribute("data-ring", "on");
  await expect(b.locator(".app")).toHaveAttribute("data-ring-audible", "no");
  const row = b.locator(".call.ringing");
  expect(await row.evaluate((el) => getComputedStyle(el).animationName)).toBe("ringpulse");
  // The title flips between the short and the full label.
  const seen = new Set<string>();
  for (let i = 0; i < 12 && seen.size < 2; i++) {
    seen.add(await b.title());
    await b.waitForTimeout(200);
  }
  expect([...seen].sort()).toEqual(["Call · Kim Hale", `Call · Kim Hale · ${title}`].sort());
  await b.getByRole("button", { name: "Decline" }).click();
  await expect(b.locator(".app")).toHaveAttribute("data-ring", "off");
  await expect(b).toHaveTitle(title);
  for (const p of [a, b]) await p.context().close();
});
