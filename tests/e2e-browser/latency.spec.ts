// Browser A -> browser B latency over 30 bursts: network + Worker-placed node + browser buffers
// (WebRTC encoder and jitter buffer, WebAudio), excluding device I/O (testhooks.ts maps both pages'
// audio clocks to the wall clock through getOutputTimestamp). Reported, not gated (spec goal 4).
import { expect, test } from "@playwright/test";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join as joinPath } from "node:path";
import { heard, iceRoute, join, latch, match, percentile, seed } from "./helpers";

const BURSTS = 30;
const OUT = joinPath(import.meta.dirname, "test-results", "latency.json");

test("latency: A to B, 30 bursts", async ({ browser }) => {
  const a = await join(browser, "a");
  const b = await join(browser, "b");
  await latch(a, 1);
  await expect(b.locator('[data-channel="1"]')).toHaveAttribute("data-active", "on");
  await b.waitForTimeout(1500);
  await b.evaluate(() => window.__connectTest!.reset());
  const from = Date.now();
  await b.waitForTimeout((BURSTS * 2 + 1.5) * 1000);
  const emits = (await a.evaluate(() => window.__connectTest!.emits())).filter((t) => t >= from + 100 && t <= Date.now() - 1000).slice(0, BURSTS);
  const hb = await heard(b, "latency-b");
  const ms = match(emits, hb.onsetsWall).filter((x): x is number => x !== null);
  const result = {
    bursts: emits.length,
    detected: ms.length,
    p50_ms: Number(percentile(ms, 0.5).toFixed(1)),
    p95_ms: Number(percentile(ms, 0.95).toFixed(1)),
    min_ms: Number(Math.min(...ms).toFixed(1)),
    max_ms: Number(Math.max(...ms).toFixed(1)),
    samples_ms: ms.map((x) => Number(x.toFixed(1))),
    // Remote mode: each page's ICE path (host/srflx direct, or relay through TURN on the node).
    ...(seed().web ? { origin: seed().origin, ice: { a: await iceRoute(a), b: await iceRoute(b) } } : {}),
    definition: "emit = probe onset on the talker page's audio clock; receive = onset in the listener's recorded remote mix; both mapped to wall clock via getOutputTimestamp; device I/O excluded",
  };
  mkdirSync(dirname(OUT), { recursive: true });
  writeFileSync(OUT, JSON.stringify(result, null, 2));
  console.log(`latency: ${result.detected}/${result.bursts} bursts, p50 ${result.p50_ms} ms, p95 ${result.p95_ms} ms (min ${result.min_ms}, max ${result.max_ms}) -> ${OUT}`);
  expect(emits.length).toBe(BURSTS);
  expect(ms.length).toBeGreaterThanOrEqual(Math.ceil(BURSTS * 0.9));
  for (const p of [a, b]) await p.context().close();
});
