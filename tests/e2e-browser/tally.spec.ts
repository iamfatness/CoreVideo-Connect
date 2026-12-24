// Tally edge through the whole path: the harness's fake CVP tally -> the Worker relay -> the node ->
// T's panel (bound to PIN 1685). Program is red, preview green (broadcast standard), a frame round
// the viewport plus the top bar chip; clear shows nothing; when the source stops publishing the panel
// shows "No signal" within 7 s and never keeps a colour.
import { expect, test } from "@playwright/test";
import { join, publishTally } from "./helpers";

test("tally: program, preview, clear, then no signal within 7 s of the source going quiet", async ({ browser }) => {
  const t = await join(browser, "t");
  const app = t.locator(".app");
  const chip = t.getByTestId("tally-chip");
  // A member not bound to a PIN shows no tally at all.
  const b = await join(browser, "b");
  await expect(b.locator(".app")).not.toHaveAttribute("data-tally", /.+/);
  await expect(b.getByTestId("tally-chip")).toHaveCount(0);

  await publishTally({ program: [1685], known: [1685, 1686] });
  await expect(app).toHaveAttribute("data-tally", "program");
  await expect(chip).toHaveText("On air");
  await expect(t.locator('.tally-frame[data-tally="program"]')).toBeVisible();

  await publishTally({ program: [1686], preview: [1685], known: [1685, 1686] });
  await expect(app).toHaveAttribute("data-tally", "preview");
  await expect(chip).toHaveText("Preview");
  await expect(t.locator('.tally-frame[data-tally="preview"]')).toBeVisible();

  await publishTally({ program: [1686], known: [1685, 1686] });
  await expect(app).toHaveAttribute("data-tally", "clear");
  await expect(t.locator(".tally-frame")).toHaveCount(0);
  await expect(chip).toBeHidden();

  // The source goes quiet while on air: no colour after 7 s from its last message.
  await publishTally({ program: [1685], known: [1685] });
  await expect(app).toHaveAttribute("data-tally", "program");
  const last = Date.now();
  await expect(app).toHaveAttribute("data-tally", "no-signal", { timeout: 9000 });
  const took = Date.now() - last;
  console.log(`tally: no signal ${took} ms after the last message`);
  expect(took).toBeLessThanOrEqual(7000);
  await expect(t.locator(".tally-frame")).toHaveCount(0);
  await expect(chip).toHaveText("No signal");

  // A source that is not live is "no signal" at once.
  await publishTally({ program: [1685], known: [1685] });
  await expect(app).toHaveAttribute("data-tally", "program");
  await publishTally({ status: "off" });
  await expect(app).toHaveAttribute("data-tally", "no-signal");
  for (const p of [t, b]) await p.context().close();
});
