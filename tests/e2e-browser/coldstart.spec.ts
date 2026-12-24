// Cold start (remote mode only): the time from a guest pressing Join on a show whose node is stopped
// to the first chirp heard by a second guest. Run it when the show's node is stopped (or about to be
// launched); the result is reported, not gated, and written to test-results/coldstart.json. When the
// first join fails (the form comes back with an error) A presses Join again, as a person would; each
// failure is recorded with its time.
import { expect, test } from "@playwright/test";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join as joinPath } from "node:path";
import { heard, iceRoute, join, latch, seed } from "./helpers";

const OUT = joinPath(import.meta.dirname, "test-results", "coldstart.json");
/** A node start or launch takes about a minute; allow five. */
const START_MS = 5 * 60_000;

test("cold start: join on a stopped node to first audio", async ({ browser }) => {
  test.skip(!seed().web, "remote mode only (CONNECT_E2E_ORIGIN)");
  test.setTimeout(START_MS + 120_000);
  const t0 = Date.now();
  const retries: { at_s: number; error: string }[] = [];
  const a = await join(browser, "a", "chirp", {
    timeoutMs: START_MS,
    retries: 3,
    onRetry: (error) => {
      retries.push({ at_s: Number(((Date.now() - t0) / 1000).toFixed(1)), error });
      console.log(`cold start: A's join failed at ${retries.at(-1)!.at_s} s (${error}); pressing Join again`);
    },
  });
  const tJoined = Date.now();
  const b = await join(browser, "b", "chirp", { timeoutMs: START_MS });
  await latch(a, 1);
  await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");
  await b.waitForTimeout(6000);
  const hb = await heard(b, "coldstart-b");
  expect(hb.onsetsWall.length).toBeGreaterThan(0);
  const result = {
    origin: seed().origin,
    show: seed().show,
    join_to_ready_s: Number(((tJoined - t0) / 1000).toFixed(1)),
    join_to_first_audio_s: Number(((hb.onsetsWall[0]! - t0) / 1000).toFixed(1)),
    retries,
    ice: { a: await iceRoute(a), b: await iceRoute(b) },
    definition: "t0 = A presses Join (node stopped); ready = A's panel joined; first audio = first chirp onset in B's recorded mix",
  };
  mkdirSync(dirname(OUT), { recursive: true });
  writeFileSync(OUT, JSON.stringify(result, null, 2));
  console.log(`cold start: ready ${result.join_to_ready_s} s, first audio ${result.join_to_first_audio_s} s -> ${OUT}`);
  for (const p of [a, b]) await p.context().close();
});
