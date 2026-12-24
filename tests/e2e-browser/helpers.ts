import { expect, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { extname, join as joinPath, normalize, sep } from "node:path";
import { ROOT, SCRATCH, SEED_FILE, withCargoPath, type Seed } from "./seed";

export const seed = (): Seed => JSON.parse(readFileSync(SEED_FILE, "utf8")) as Seed;

/** Detections at a listener that must not hear, and its level, are checked like the Rust e2e. */
export const LEAK_DBFS = -60;
/** An allowed listener may miss at most 10% of bursts. */
export const MIN_COVERAGE = 0.9;

export type Who = keyof Seed["members"];

const USED = () => seed().used ?? joinPath(SCRATCH, "used-links.json");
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
  opts: {
    colorScheme?: "light" | "dark";
    viewport?: { width: number; height: number };
    noMedia?: boolean;
    wait?: boolean;
    /** A join that may wait for a node to start (the client shows Starting and retries). */
    timeoutMs?: number;
    /** Press Join again this many times when the form comes back with an error, as a person would. */
    retries?: number;
    onRetry?: (error: string) => void;
  } = {},
): Promise<Page> {
  const s = seed();
  const ctx = await browser.newContext({ colorScheme: opts.colorScheme ?? "dark", viewport: opts.viewport ?? { width: 1440, height: 900 } });
  if (s.web) await serveTestBuild(ctx, s.origin, s.web, relayed().includes(who));
  await ctx.addInitScript(
    ([m, noMedia]) => {
      const w = window as unknown as { __connectTestMic: string; __connectTestNoMedia: boolean };
      w.__connectTestMic = m;
      w.__connectTestNoMedia = noMedia;
    },
    [mic, opts.noMedia ?? false] as const,
  );
  const page = await ctx.newPage();
  await page.goto(`${s.origin}/j#${nextCode(who)}`);
  await page.getByLabel("Name").fill(s.members[who].name);
  const grid = page.locator("main.grid");
  const failed = page.locator("form p.field-error[role=alert]");
  const end = Date.now() + (opts.timeoutMs ?? 20_000);
  for (let tries = 0; ; tries++) {
    await page.getByRole("button", { name: "Join" }).click();
    if (!opts.retries) {
      await expect(grid).toBeVisible({ timeout: opts.timeoutMs });
      break;
    }
    await expect(grid.or(failed)).toBeVisible({ timeout: Math.max(1, end - Date.now()) });
    if (await grid.isVisible()) break;
    const error = (await failed.textContent()) ?? "";
    if (tries >= opts.retries) throw new Error(`join failed ${tries + 1} times: ${error}`);
    opts.onRetry?.(error);
  }
  if (opts.wait === false) return page;
  await expect.poll(() => page.evaluate(() => window.__connectTest?.joined() ?? false), { timeout: opts.timeoutMs }).toBe(true);
  if (s.web) {
    // Remote mode: say which path each member took, and prove a forced-relay member really is on TURN.
    await expect.poll(() => iceRoute(page)).not.toBe("none");
    const route = await iceRoute(page);
    console.log(`ice ${who}: ${route}`);
    if (relayed().includes(who)) expect(route).toMatch(/^relay\//);
  }
  return page;
}

/** Members whose peers are forced to TURN relay (remote mode, CONNECT_E2E_RELAY=b,c). */
export const relayed = (): Who[] =>
  (process.env.CONNECT_E2E_RELAY ?? "")
    .split(",")
    .map((x) => x.trim())
    .filter((x): x is Who => ["a", "b", "c", "d"].includes(x));

const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".map": "application/json",
  ".wasm": "application/wasm",
};

/**
 * Remote mode: the origin's pages and assets come from the local e2e build; `/api/*` and
 * `/.well-known/*` go to the real Worker. Every RTCPeerConnection is kept on `window.__connectPcs`
 * (for {@link iceRoute}); with `relay`, each is created with iceTransportPolicy "relay".
 */
async function serveTestBuild(ctx: BrowserContext, origin: string, web: string, relay: boolean): Promise<void> {
  await ctx.addInitScript((forceRelay) => {
    const Native = window.RTCPeerConnection;
    const pcs: RTCPeerConnection[] = [];
    (window as unknown as { __connectPcs: RTCPeerConnection[] }).__connectPcs = pcs;
    class Pc extends Native {
      constructor(cfg?: RTCConfiguration) {
        super(forceRelay ? { ...cfg, iceTransportPolicy: "relay" } : cfg);
        pcs.push(this);
      }
    }
    window.RTCPeerConnection = Pc;
  }, relay);
  // Diagnostics for a remote run (a cold start can fail before the panel shows): failed requests,
  // WebSocket errors and page errors, with the wall-clock time.
  const at = () => new Date().toISOString().slice(11, 23);
  ctx.on("requestfailed", (r) => console.log(`${at()} request failed: ${r.method()} ${new URL(r.url()).host}${new URL(r.url()).pathname} ${r.failure()?.errorText ?? ""}`));
  ctx.on("page", (p) => {
    p.on("websocket", (ws) => {
      const host = new URL(ws.url()).host;
      ws.on("socketerror", (e) => console.log(`${at()} websocket error ${host}: ${e}`));
      ws.on("close", () => console.log(`${at()} websocket closed ${host}`));
    });
    p.on("console", (m) => {
      if (m.type() === "error" || m.type() === "warning") console.log(`${at()} console ${m.type()}: ${m.text().slice(0, 300)}`);
    });
  });
  const root = normalize(web);
  await ctx.route(`${origin}/**`, async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path.startsWith("/api/") || path.startsWith("/.well-known/")) return route.continue();
    let file = normalize(joinPath(root, decodeURIComponent(path)));
    if (!file.startsWith(root + sep) || !existsSync(file) || extname(file) === "") file = joinPath(root, "index.html");
    return route.fulfill({ status: 200, contentType: TYPES[extname(file)] ?? "application/octet-stream", body: readFileSync(file) });
  });
}

/** The page's live peer's selected local candidate: "host/udp", "srflx/udp", "relay/udp" (TURN, with the client-to-TURN protocol). */
export async function iceRoute(page: Page): Promise<string> {
  return page.evaluate(async () => {
    const pcs = (window as unknown as { __connectPcs?: RTCPeerConnection[] }).__connectPcs ?? [];
    const pc = pcs.filter((p) => p.connectionState === "connected").at(-1);
    if (!pc) return "none";
    const stats: Record<string, unknown>[] = [];
    (await pc.getStats()).forEach((x: Record<string, unknown>) => stats.push(x));
    const t = stats.find((x) => x.type === "transport" && x.selectedCandidatePairId);
    const pair = stats.find((x) => x.id === t?.selectedCandidatePairId) ?? stats.find((x) => x.type === "candidate-pair" && x.nominated && x.state === "succeeded");
    const local = stats.find((x) => x.id === pair?.localCandidateId);
    if (!local) return "unknown";
    // Through TURN, Chrome may label the selected candidate prflx (the node learned the relayed
    // address from the check itself) while relayProtocol and the TURN url still say it is relayed.
    const viaTurn = local.candidateType === "relay" || local.relayProtocol !== undefined || String(local.url ?? "").startsWith("turn");
    if (!viaTurn) return `${String(local.candidateType)}/${String(local.protocol)}`;
    return `relay/${String(local.relayProtocol ?? local.protocol)}${local.candidateType === "relay" ? "" : ` (${String(local.candidateType)})`}`;
  });
}

/** Latches strip `n` with Shift+key (keyboard map: 1-9, 0, -, =). */
export async function latch(page: Page, n: number): Promise<void> {
  const code = n <= 9 ? `Digit${n}` : (["Digit0", "Minus", "Equal"][n - 10] ?? "");
  await page.keyboard.press(`Shift+${code}`);
}

export type Heard = { onsetsWall: number[]; maxRmsDbfs: number; seconds: number; wav: string };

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
  return {
    onsetsWall: onsets.map((s) => r.startWall + s * 1000),
    maxRmsDbfs: maxRms > 0 ? 20 * Math.log10(maxRms) : -Infinity,
    seconds: pcm.length / r.rate,
    wav,
  };
}

/** Per emitted burst, the matching detection's delay (ms), or null when it was not heard. */
export function match(emits: number[], onsets: number[], maxMs = 600): (number | null)[] {
  return emits.map((e) => {
    const d = onsets.map((o) => o - e).filter((x) => x >= -5 && x <= maxMs);
    return d.length ? Math.min(...d) : null;
  });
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
    };
  }
}
