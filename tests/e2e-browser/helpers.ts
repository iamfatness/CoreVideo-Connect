import { expect, type Browser, type Page } from "@playwright/test";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join as joinPath } from "node:path";
import { ROOT, SCRATCH, SEED_FILE, withCargoPath, type Seed } from "./seed";

export const seed = (): Seed => JSON.parse(readFileSync(SEED_FILE, "utf8")) as Seed;

/** Detections at a listener that must not hear, and its level, are checked like the Rust e2e. */
export const LEAK_DBFS = -60;
/** An allowed listener may miss at most 10% of bursts. */
export const MIN_COVERAGE = 0.9;

export type Who = keyof Seed["members"];

const USED = () => joinPath(SCRATCH, "used-links.json");
const usedLinks = (): Record<string, number> => (existsSync(USED()) ? (JSON.parse(readFileSync(USED(), "utf8")) as Record<string, number>) : {});

/** The next unused one-use link code for `who`, without spending it. */
export function peekCode(who: Who): string {
  const code = seed().members[who].codes[usedLinks()[who] ?? 0];
  if (!code) throw new Error(`no unused guest link left for ${who}`);
  return code;
}

/** The next unused one-use link code for `who`, marked as spent (a counter file under the scratch dir). */
export function nextCode(who: Who): string {
  const code = peekCode(who);
  const used = usedLinks();
  used[who] = (used[who] ?? 0) + 1;
  writeFileSync(USED(), JSON.stringify(used));
  return code;
}

/** A fresh browser context joined as `who` through an unused one-use guest link. */
export async function join(
  browser: Browser,
  who: Who,
  mic: "chirp" | "deny" = "chirp",
  opts: { colorScheme?: "light" | "dark"; viewport?: { width: number; height: number }; noMedia?: boolean; wait?: boolean; feed?: "chirp" | "tone" } = {},
): Promise<Page> {
  const s = seed();
  const ctx = await browser.newContext({ colorScheme: opts.colorScheme ?? "dark", viewport: opts.viewport ?? { width: 1440, height: 900 } });
  await ctx.addInitScript(
    ([m, noMedia, feed]) => {
      const w = window as unknown as { __connectTestMic: string; __connectTestNoMedia: boolean; __connectTestFeed: string };
      w.__connectTestMic = m;
      w.__connectTestNoMedia = noMedia;
      w.__connectTestFeed = feed;
    },
    [mic, opts.noMedia ?? false, opts.feed ?? "chirp"] as const,
  );
  const page = await ctx.newPage();
  await page.goto(`${s.origin}/j#${nextCode(who)}`);
  await page.getByLabel("Name").fill(s.members[who].name);
  await page.getByRole("button", { name: "Join" }).click();
  await expect(page.locator("main.grid")).toBeVisible();
  if (opts.wait === false) return page;
  await expect.poll(() => page.evaluate(() => window.__connectTest?.joined() ?? false)).toBe(true);
  return page;
}

/** Latches strip `n` with Shift+key (keyboard map: 1-9, 0, -, =). */
export async function latch(page: Page, n: number): Promise<void> {
  const code = n <= 9 ? `Digit${n}` : (["Digit0", "Minus", "Equal"][n - 10] ?? "");
  await page.keyboard.press(`Shift+${code}`);
}

export type Heard = {
  onsetsWall: number[];
  maxRmsDbfs: number;
  seconds: number;
  wav: string;
  /** Median level (dBFS) of the 1 kHz feed tone over 100 ms windows (Goertzel; the chirp sweeps
   *  pass 1 kHz only briefly, so the median is the tone). */
  toneDbfs: number;
};

/** One test talker frequency's level in a window, dBFS of a sine with that amplitude. */
function goertzelDbfs(pcm: Int16Array, from: number, n: number, hz: number, rate: number): number {
  const k = (2 * Math.PI * hz) / rate;
  const coeff = 2 * Math.cos(k);
  let s1 = 0;
  let s2 = 0;
  for (let i = from; i < from + n; i++) {
    const s0 = pcm[i]! / 32768 + coeff * s1 - s2;
    s2 = s1;
    s1 = s0;
  }
  const power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
  const amp = (2 * Math.sqrt(Math.max(0, power))) / n;
  return amp > 0 ? 20 * Math.log10(amp) : -Infinity;
}

/** The page's recording since its last reset: chirp detections (wall-clock ms) and peak 100 ms RMS. */
export async function heard(page: Page, label: string): Promise<Heard> {
  const r = await page.evaluate(() => window.__connectTest!.recording());
  const bytes = Buffer.from(r.pcm16, "base64");
  const pcm = new Int16Array(bytes.buffer, bytes.byteOffset, bytes.length / 2);
  const dir = joinPath(SCRATCH, "wav");
  mkdirSync(dir, { recursive: true });
  const wav = joinPath(dir, `${label}.wav`);
  writeFileSync(wav, wavFile(pcm, r.rate));

  const out = spawnSync("cargo", ["run", "-q", "-p", "chirp", "--bin", "chirp", "--", "detect", wav], { cwd: ROOT, env: withCargoPath(), encoding: "utf8", shell: process.platform === "win32" });
  if (out.status !== 0) throw new Error(`chirp detect failed: ${out.stderr}`);
  const onsets = out.stdout
    .split(/\r?\n/)
    .filter((l) => l.trim() !== "")
    .map(Number);

  const win = r.rate / 10;
  let maxRms = 0;
  for (let i = 0; i + win <= pcm.length; i += win) {
    let sum = 0;
    for (let j = i; j < i + win; j++) sum += (pcm[j]! / 32768) ** 2;
    maxRms = Math.max(maxRms, Math.sqrt(sum / win));
  }
  const tones: number[] = [];
  for (let i = 0; i + win <= pcm.length; i += win) tones.push(goertzelDbfs(pcm, i, win, 1000, r.rate));
  tones.sort((x, y) => x - y);
  return {
    onsetsWall: onsets.map((s) => r.startWall + s * 1000),
    maxRmsDbfs: maxRms > 0 ? 20 * Math.log10(maxRms) : -Infinity,
    seconds: pcm.length / r.rate,
    wav,
    toneDbfs: tones.length ? tones[Math.floor(tones.length / 2)]! : -Infinity,
  };
}

/** Per emitted burst, the matching detection's delay (ms), or null when it was not heard. */
export function match(emits: number[], onsets: number[], maxMs = 600): (number | null)[] {
  return emits.map((e) => {
    const d = onsets.map((o) => o - e).filter((x) => x >= -5 && x <= maxMs);
    return d.length ? Math.min(...d) : null;
  });
}

/** Fewest bursts a coverage window must hold: MIN_COVERAGE (0.9) then tolerates one late or lost burst
 *  rather than none (5 bursts make 0.9 mean "zero misses"). Bursts are 2 s apart, so ~34 s of listening. */
export const MIN_BURSTS = 15;
export const COVERAGE_SECONDS = 34;

/** Asserts `onsets` cover at least MIN_COVERAGE of `emits` (>= MIN_BURSTS of them); prints each burst's
 *  send time and detected onset (ms from `from`) only when it falls short. */
export function expectCoverage(label: string, emits: number[], onsets: number[], from: number): void {
  const delays = match(emits, onsets);
  const got = delays.filter((x) => x !== null).length;
  console.log(`${label}: ${emits.length} bursts; detected ${got}/${emits.length}`);
  const ratio = emits.length ? got / emits.length : 0;
  if (emits.length < MIN_BURSTS || ratio < MIN_COVERAGE) {
    console.log(`${label}: sent at ${JSON.stringify(emits.map((e) => Math.round(e - from)))} ms; heard at ${JSON.stringify(onsets.map((o) => Math.round(o - from)))} ms; missed ${JSON.stringify(emits.filter((_, i) => delays[i] === null).map((e) => Math.round(e - from)))}`);
  }
  expect(emits.length, `${label}: bursts in the window`).toBeGreaterThanOrEqual(MIN_BURSTS);
  expect(ratio, `${label}: coverage ${got}/${emits.length}`).toBeGreaterThanOrEqual(MIN_COVERAGE);
}

/** Publishes one tally message for the show through the harness's fake CVP tally. */
export async function publishTally(m: { status?: string; program?: number[]; preview?: number[]; known?: number[] }): Promise<void> {
  const sd = seed();
  const status = m.status ?? "live";
  const body = { v: 1, status, program: m.program ?? [], preview: m.preview ?? [], known: m.known ?? (status === "live" ? [1685] : []), ageMs: 0 };
  const r = await fetch(`${sd.harness}/tally/${sd.slug}/publish`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  if (!r.ok) throw new Error(`tally publish: ${r.status} ${await r.text()}`);
}

/** Starts publishing the page's only feed (the Publish key) and waits until the node says it is live. */
export async function publishFeed(page: Page): Promise<void> {
  await page.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByRole("button", { name: "Publish" })).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".feed").first()).toHaveAttribute("data-live", "on");
}

export function percentile(xs: number[], q: number): number {
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.max(0, Math.ceil(q * s.length) - 1))]!;
}

function wavFile(pcm: Int16Array, rate: number): Buffer {
  const data = Buffer.from(pcm.buffer, pcm.byteOffset, pcm.byteLength);
  const h = Buffer.alloc(44);
  h.write("RIFF", 0);
  h.writeUInt32LE(36 + data.length, 4);
  h.write("WAVE", 8);
  h.write("fmt ", 12);
  h.writeUInt32LE(16, 16);
  h.writeUInt16LE(1, 20);
  h.writeUInt16LE(1, 22);
  h.writeUInt32LE(rate, 24);
  h.writeUInt32LE(rate * 2, 28);
  h.writeUInt16LE(2, 32);
  h.writeUInt16LE(16, 34);
  h.write("data", 36);
  h.writeUInt32LE(data.length, 40);
  return Buffer.concat([h, data]);
}

declare global {
  interface Window {
    __connectTest?: {
      joined: () => boolean;
      emits: () => number[];
      reset: () => void;
      drop: () => void;
      sessions: () => number;
      recording: () => { rate: number; startWall: number; pcm16: string; frames: number };
      /** The panel's Comms ear routing, or null before the panel. */
      ear: () => { ear: string; gains: { element: boolean; left: number; right: number }; elementMuted: boolean; ctx: string | null; source: boolean } | null;
    };
  }
}
