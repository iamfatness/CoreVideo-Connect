// The four pro keys through real browsers, the Worker and the node: call signal (flashes the strip
// on every panel listening and plays the tone), remote mic kill (A, a controller, kills B's latched
// key: B's live bar clears, B's alert shows, and B's keys stay cleared; never disconnected), reply
// (binds to the last talker routed to A), all-talk (lights every strip A may talk on; a tap never
// latches it).
import { expect, test } from "@playwright/test";
import { join, latch } from "./helpers";

test("call signal flashes B's strip and plays the tone; A's Call key holds off 3 s", async ({ browser }) => {
  const a = await join(browser, "a");
  const b = await join(browser, "b");
  const c = await join(browser, "c");
  const tones = async () => Number(await b.locator(".app").getAttribute("data-signal-tones"));
  expect(await tones()).toBe(0);
  const call = a.getByRole("button", { name: "Call Production" });
  await call.click();
  await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-signal", "on");
  await expect(b.locator('[data-channel="1"] .who')).toHaveText("Call · Kim Hale");
  await expect.poll(tones).toBe(1);
  // C does not listen on 1: nothing.
  await expect(c.locator('[data-channel="1"]')).toHaveCount(0);
  // The sender's Call key shows it went and holds off (the node allows one per 3 s).
  await expect(call).toHaveAttribute("aria-pressed", "true");
  await expect(a.getByRole("button", { name: "Call Director" })).toHaveAttribute("aria-disabled", "true");
  // The flash ends after 3 s; the Call keys come back.
  await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-signal", "off", { timeout: 4500 });
  await expect(call).toHaveAttribute("aria-pressed", "false", { timeout: 4500 });
  await expect(call).not.toHaveAttribute("aria-disabled", "true");
  for (const p of [a, b, c]) await p.context().close();
});

test("mic kill clears B's latched key and B's keys stay cleared; B stays connected", async ({ browser }) => {
  const a = await join(browser, "a");
  const b = await join(browser, "b");
  const sessions = await b.evaluate(() => window.__connectTest!.sessions());
  await latch(b, 1);
  await latch(b, 4);
  await expect(b.locator(".app")).toHaveAttribute("data-live", "on");
  await expect(a.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");
  const pill = a.locator(".crew li").filter({ hasText: "Sam Ortiz" });
  await expect(pill).toHaveAttribute("data-keyed", "on");

  await a.getByRole("button", { name: "Mic off Sam Ortiz" }).click();
  await expect(b.locator(".app")).toHaveAttribute("data-live", "off");
  await expect(b.locator(".app")).toHaveAttribute("data-killed", "on");
  const alert = b.getByRole("alert").filter({ hasText: "Mic off" });
  await expect(alert).toBeVisible();
  await expect(alert).toContainText("Kim Hale");
  await expect(b.getByRole("button", { name: "Talk Production" })).toHaveAttribute("aria-pressed", "false");
  await expect(b.getByRole("button", { name: "Talk TD" })).toHaveAttribute("aria-pressed", "false");
  // The controller sees the kill land: B no longer transmits.
  await expect(a.locator('[data-channel="1"]')).toHaveAttribute("data-active", "off");
  await expect(pill).toHaveAttribute("data-keyed", "off");
  await expect(pill).toHaveAttribute("data-killed", "on");
  // Stays cleared (nothing re-keys it) and B is never disconnected.
  await b.waitForTimeout(1500);
  await expect(b.locator(".app")).toHaveAttribute("data-live", "off");
  await expect(a.locator('[data-channel="1"]')).toHaveAttribute("data-active", "off");
  expect(await b.evaluate(() => window.__connectTest!.sessions())).toBe(sessions);
  await expect(b.locator(".app")).toHaveAttribute("data-link", "up");

  // B's next press keys again and clears the alert.
  await latch(b, 1);
  await expect(b.locator(".app")).toHaveAttribute("data-killed", "off");
  await expect(b.locator(".app")).toHaveAttribute("data-live", "on");
  await expect(a.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");
  await b.keyboard.press("Escape");
  for (const p of [a, b]) await p.context().close();
});

test("reply binds to the last talker; all-talk lights every talk strip and never latches on a tap", async ({ browser }) => {
  const a = await join(browser, "a");
  const b = await join(browser, "b");
  const reply = a.getByTestId("reply");
  await expect(reply).toHaveAttribute("aria-disabled", "true");

  // B talks on Director (2): A's reply key binds to B there.
  await latch(b, 2);
  await expect(reply).toContainText("Sam Ortiz · Director");
  await latch(b, 2);
  await expect(b.locator(".app")).toHaveAttribute("data-live", "off");
  // The target stays after B stops; R replies on 2 while held.
  await expect(reply).toContainText("Sam Ortiz · Director");
  await a.keyboard.down("KeyR");
  await expect(a.getByRole("button", { name: "Talk Director" })).toHaveAttribute("aria-pressed", "true");
  await expect(reply).toHaveAttribute("aria-pressed", "true");
  await expect(b.locator('[data-channel="2"] .who')).toHaveText("Kim Hale");
  await a.waitForTimeout(400);
  await a.keyboard.up("KeyR");
  await expect(a.getByRole("button", { name: "Talk Director" })).toHaveAttribute("aria-pressed", "false");
  await expect(b.locator('[data-channel="2"]')).toHaveAttribute("data-active", "off");

  // All-talk: held, every strip A may talk on lights at B.
  const all = a.getByTestId("all-talk");
  await a.keyboard.down("KeyA");
  await expect(all).toHaveAttribute("aria-pressed", "true");
  await expect(a.locator("[data-live-label]")).toContainText("All talk");
  for (const ch of [1, 2, 3]) {
    await expect(b.locator(`[data-channel="${ch}"]`)).toHaveAttribute("data-active", "on");
    await expect(b.locator(`[data-channel="${ch}"] .who`)).toHaveText("Kim Hale");
  }
  // A strip A has no talk on stays dark.
  await expect(b.locator('[data-channel="4"]')).toHaveAttribute("data-active", "off");
  await a.waitForTimeout(400);
  await a.keyboard.up("KeyA");
  await expect(all).toHaveAttribute("aria-pressed", "false");
  for (const ch of [1, 2, 3]) await expect(b.locator(`[data-channel="${ch}"]`)).toHaveAttribute("data-active", "off");
  // A tap does not latch it.
  await a.keyboard.press("KeyA");
  await a.waitForTimeout(300);
  await expect(all).toHaveAttribute("aria-pressed", "false");
  await expect(a.locator(".app")).toHaveAttribute("data-live", "off");
  // Shift+A latches on purpose; Esc drops it.
  await a.keyboard.press("Shift+KeyA");
  await expect(all).toHaveAttribute("aria-pressed", "true");
  await expect(all).toContainText("Latched");
  await a.keyboard.press("Escape");
  await expect(all).toHaveAttribute("aria-pressed", "false");
  for (const p of [a, b]) await p.context().close();
});
