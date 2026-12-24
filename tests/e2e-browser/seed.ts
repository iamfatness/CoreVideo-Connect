// Playwright global setup: a whole local Connect stack on loopback.
//
// 1. Builds the web client in e2e mode (testhooks.ts: chirp mic, PCM recorder) into
//    target/e2e-web/dist, the devnode example (connect-server trusting the committed test key; dev
//    only) and the chirp CLI.
// 2. Starts `wrangler dev` (services/connect) serving that build, with a fresh local D1 (migrations
//    applied), ALLOW_TEST_KEY=1 and STATIC_NODE_URL pointing at the node.
// 3. Starts the node against that Worker (show config and JWKS from it).
// 4. Seeds a 12-channel show and four guest members through the admin CLI, and a pool of one-use
//    guest links per member through the same admin API (every fresh browser context spends one;
//    reconnects inside a page rejoin without spending, which `rejoin.spec.ts` proves).
//
// Everything lives under target/e2e-browser/ (gitignored). The returned teardown stops both
// processes. Tests read target/e2e-browser/seed.json.
//
// Remote mode (live proof against a deployed Worker): with CONNECT_E2E_ORIGIN (for example
// https://connect.corevideo.io) and CONNECT_E2E_SEED (a seed file written by remote-seed.ts for a
// test show of its own), nothing local is started. The e2e web build (chirp mic, PCM recorder) is
// served to the browser for that origin's pages (helpers.ts routes them), so the Worker, the
// capacity manager, the node, TURN and the network are all the real ones; only the page code is the
// test build. CONNECT_E2E_RELAY=b (comma-separated members) forces those members' peers to
// iceTransportPolicy "relay" (TURN on the node only).

import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { homedir } from "node:os";
import { delimiter, join, resolve } from "node:path";

export const ROOT = resolve(import.meta.dirname, "../..");
export const SCRATCH = join(ROOT, "target", "e2e-browser");
export const SEED_FILE = join(SCRATCH, "seed.json");
const WORKER_DIR = join(ROOT, "services", "connect");
const WIN = process.platform === "win32";

/** cargo from PATH, or the rustup default location. */
export function withCargoPath(env: NodeJS.ProcessEnv = process.env): NodeJS.ProcessEnv {
  const cargoBin = join(homedir(), ".cargo", "bin");
  const path = env.PATH ?? env.Path ?? "";
  return existsSync(cargoBin) && !path.includes(cargoBin) ? { ...env, PATH: `${cargoBin}${delimiter}${path}`, Path: `${cargoBin}${delimiter}${path}` } : env;
}

export type Seed = {
  origin: string;
  show: string;
  members: Record<"a" | "b" | "c" | "d", { id: string; name: string; codes: string[] }>;
  /** Remote mode: the e2e web build served for the origin's pages. */
  web?: string;
  /** Remote mode: the spent-link counter, kept beside the seed file so later runs skip spent links. */
  used?: string;
};

/** The e2e web build (`npm run build:e2e -w web`). */
export const E2E_WEB = join(ROOT, "target", "e2e-web", "dist");

const SHOW = "s_e2eshow000000000";
const ORG = "o_e2eorg0000000000";
/** One-use links per member: one per fresh browser context the specs open. */
const LINKS_PER_MEMBER = 16;
const ADMIN_KEY = "e2e-admin-key-not-a-secret-0123456789ab";
const NODE_SECRET = "e2e-node-secret-not-a-secret-0123456789";

/** Direction A's show: 12 channels. */
export const CHANNELS = [
  [1, "Production", "#e8606f"],
  [2, "Director", "#ef8a4c"],
  [3, "Cameras", "#d9a326"],
  [4, "TD", "#a8b532"],
  [5, "Audio", "#5bbd6a"],
  [6, "Stage Mgmt", "#1fbf9f"],
  [7, "Lighting", "#14b8c8"],
  [8, "Graphics", "#3aa5e8"],
  [9, "Replay", "#6b8cf0"],
  [10, "Talent", "#9b7bea"],
  [11, "Floor", "#d070d8"],
  [12, "All Call", "#e66aa8"],
] as const;

type Assign = { channel: number; talk: boolean; listen: boolean; level_db: number; pan: number };
const a = (channel: number, talk: boolean, listen: boolean): Assign => ({ channel, talk, listen, level_db: 0, pan: 0 });

// A: the talker. B: listens on 1 (the mockup's Camera 3 panel). C: listens on 2 only, never 1.
// D: joins without a mic, talk and listen on 1.
export const MEMBERS = {
  a: { id: "mb_aaaaaaaaaaaaaaaa", name: "Kim Hale", assigns: [a(1, true, true), a(2, true, true), a(3, true, true)] },
  b: {
    id: "mb_bbbbbbbbbbbbbbbb",
    name: "Sam Ortiz",
    assigns: [
      ...[1, 2, 3, 4, 5, 6, 9, 11].map((c) => a(c, true, true)),
      ...[7, 8, 10, 12].map((c) => a(c, false, true)),
    ],
  },
  c: { id: "mb_cccccccccccccccc", name: "Ray Moss", assigns: [a(2, false, true)] },
  d: { id: "mb_dddddddddddddddd", name: "Lee Chen", assigns: [a(1, true, true), a(2, false, true)] },
};

function freePort(): Promise<number> {
  return new Promise((ok, fail) => {
    const s = createServer();
    s.unref();
    s.on("error", fail);
    s.listen(0, "127.0.0.1", () => {
      const p = (s.address() as { port: number }).port;
      s.close(() => ok(p));
    });
  });
}

export function run(cmd: string, args: string[], opts: { cwd?: string; env?: NodeJS.ProcessEnv } = {}): string {
  // npm/npx/cargo are .cmd shims on Windows (a shell is needed); their arguments never hold spaces.
  const shell = WIN && cmd !== "node";
  const r = spawnSync(cmd, args, { cwd: opts.cwd ?? ROOT, env: opts.env ?? withCargoPath(), shell, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (r.status !== 0) throw new Error(`${cmd} ${args.join(" ")} failed (${r.status}):\n${r.stdout}\n${r.stderr}`);
  return r.stdout;
}

function start(name: string, cmd: string, args: string[], cwd: string, env: NodeJS.ProcessEnv): ChildProcess {
  const p = spawn(cmd, args, { cwd, env, shell: WIN && cmd === "npx", detached: !WIN, stdio: ["ignore", "pipe", "pipe"] });
  const log = join(SCRATCH, `${name}.log`);
  writeFileSync(log, "");
  const append = (d: Buffer) => writeFileSync(log, d, { flag: "a" });
  p.stdout?.on("data", append);
  p.stderr?.on("data", append);
  return p;
}

function stop(p: ChildProcess | undefined): void {
  if (!p?.pid || p.exitCode !== null) return;
  if (WIN) spawnSync("taskkill", ["/pid", String(p.pid), "/T", "/F"], { stdio: "ignore" });
  else {
    try {
      process.kill(-p.pid, "SIGTERM");
    } catch {
      /* already gone */
    }
  }
}

async function waitFor(url: string, what: string, ms: number, proc: ChildProcess): Promise<void> {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (proc.exitCode !== null) throw new Error(`${what} exited (${proc.exitCode}); see ${SCRATCH}`);
    try {
      const r = await fetch(url);
      if (r.ok) return;
    } catch {
      /* not up yet */
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`${what} not up at ${url} within ${ms} ms; see logs in ${SCRATCH}`);
}

/** Remote mode: no local stack; the seed file names the deployed origin and its test show. */
function remoteSetup(origin: string): () => Promise<void> {
  const file = process.env.CONNECT_E2E_SEED;
  if (!file) throw new Error("CONNECT_E2E_ORIGIN needs CONNECT_E2E_SEED (a seed file from remote-seed.ts)");
  const seed = JSON.parse(readFileSync(file, "utf8")) as Seed;
  if (seed.origin !== origin) throw new Error(`seed file is for ${seed.origin}, not ${origin}`);
  run("npm", ["run", "build:e2e", "-w", "web"]);
  run("cargo", ["build", "-p", "chirp", "--bin", "chirp"]);
  writeFileSync(SEED_FILE, JSON.stringify({ ...seed, web: E2E_WEB, used: `${file}.used.json` } satisfies Seed, null, 2));
  return async () => {};
}

export default async function globalSetup(): Promise<() => Promise<void>> {
  rmSync(SCRATCH, { recursive: true, force: true });
  mkdirSync(SCRATCH, { recursive: true });
  if (process.env.CONNECT_E2E_ORIGIN) return remoteSetup(process.env.CONNECT_E2E_ORIGIN);

  run("npm", ["run", "build:e2e", "-w", "web"]);
  run("cargo", ["build", "-p", "connect-server", "--example", "devnode", "-p", "chirp", "--bin", "chirp"]);

  const workerPort = await freePort();
  const nodePort = await freePort();
  const origin = `http://127.0.0.1:${workerPort}`;
  const envFile = join(SCRATCH, "worker.env");
  const signingKey = readFileSync(join(ROOT, "tests", "fixtures", "connect-test-key.jwk.json"), "utf8").replace(/\s+/g, "");
  writeFileSync(
    envFile,
    [
      "ALLOW_TEST_KEY=1",
      `CONNECT_SIGNING_JWK=${signingKey}`,
      `NODE_SECRET=${NODE_SECRET}`,
      `ADMIN_KEY=${ADMIN_KEY}`,
      `STATIC_NODE_URL=ws://127.0.0.1:${nodePort}`,
      `PUBLIC_ORIGIN=${origin}`,
      "NODE_SECRET_KEY=e2e-node-secret-key-not-a-secret-012345",
      "AWS_ACCESS_KEY_ID=AKIDE2ENOTAREALKEY000",
      "AWS_SECRET_ACCESS_KEY=e2e-aws-secret-not-a-secret-0123456789",
      "CF_DNS_TOKEN=e2e-dns-token-not-a-secret-0123456789",
      "",
    ].join("\n"),
  );
  const persist = join(SCRATCH, "wrangler-state");
  const env = withCargoPath({ ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false", NO_COLOR: "1" });
  run("npx", ["wrangler", "d1", "migrations", "apply", "corevideo-connect", "--local", "--persist-to", persist, "--env-file", envFile], { cwd: WORKER_DIR, env });

  const worker = start(
    "worker",
    "npx",
    [
      "wrangler", "dev",
      "--ip", "127.0.0.1",
      "--port", String(workerPort),
      "--persist-to", persist,
      "--env-file", envFile,
      "--assets", E2E_WEB,
      "--show-interactive-dev-session=false",
      "--log-level", "warn",
    ],
    WORKER_DIR,
    env,
  );
  let node: ChildProcess | undefined;
  const teardown = async () => {
    stop(node);
    stop(worker);
  };
  try {
    await waitFor(`${origin}/.well-known/jwks.json`, "wrangler dev", 120_000, worker);
    const devnode = join(ROOT, "target", "debug", "examples", WIN ? "devnode.exe" : "devnode");
    node = start("node", devnode, [], ROOT, {
      ...process.env,
      RUST_LOG: "info,str0m=warn",
      CONNECT_HTTP_ADDR: `127.0.0.1:${nodePort}`,
      CONNECT_UDP_ADDR: "127.0.0.1:0",
      CONNECT_PUBLIC_IP: "127.0.0.1",
      CONNECT_WORKER_URL: origin,
      CONNECT_JWKS_URL: `${origin}/.well-known/jwks.json`,
      CONNECT_NODE_SECRET: NODE_SECRET,
    });
    await waitFor(`http://127.0.0.1:${nodePort}/healthz`, "devnode", 60_000, node);

    const adminEnv = { ...env, CONNECT_URL: origin, CONNECT_ADMIN_KEY: ADMIN_KEY };
    const admin = (...args: string[]) => {
      const out = run("node", [join(WORKER_DIR, "scripts", "admin.ts"), ...args], { cwd: WORKER_DIR, env: adminEnv }).trim();
      const m = /^(\d{3}) (.*)$/s.exec(out.split("\n").at(-1) ?? "");
      if (!m || m[1] !== "200") throw new Error(`admin ${args.join(" ")}: ${out}`);
      return JSON.parse(m[2]!) as Record<string, unknown>;
    };
    admin("show", "put", SHOW, "--org", ORG, "--name", "Harbour Lights Live", "--guest-slots", "10");
    const chFile = join(SCRATCH, "channels.json");
    writeFileSync(chFile, JSON.stringify(CHANNELS.map(([id, name, color]) => ({ id, name, color }))));
    admin("channels", "put", SHOW, chFile);
    const members = {} as Seed["members"];
    for (const [k, m] of Object.entries(MEMBERS) as [keyof typeof MEMBERS, (typeof MEMBERS)["a"]][]) {
      const f = join(SCRATCH, `member-${k}.json`);
      writeFileSync(f, JSON.stringify({ id: m.id, kind: "guest_link", person: null, name: m.name, assigns: m.assigns }));
      admin("member", "put", SHOW, m.id, f);
      // The first link through the CLI, the rest of the pool straight to the same endpoint (faster).
      const codes = [String(admin("link", "create", SHOW, m.id, "--expires", "+2h", "--max-uses", "1").code)];
      while (codes.length < LINKS_PER_MEMBER) {
        const r = await fetch(`${origin}/api/admin/shows/${SHOW}/links`, {
          method: "POST",
          headers: { authorization: `Bearer ${ADMIN_KEY}`, "content-type": "application/json" },
          body: JSON.stringify({ member: m.id, expires_at: Math.floor(Date.now() / 1000) + 7200, max_uses: 1 }),
        });
        if (r.status !== 200) throw new Error(`link create: ${r.status} ${await r.text()}`);
        codes.push(((await r.json()) as { code: string }).code);
      }
      members[k] = { id: m.id, name: m.name, codes };
    }
    const seed: Seed = { origin, show: SHOW, members };
    writeFileSync(SEED_FILE, JSON.stringify(seed, null, 2));
  } catch (e) {
    await teardown();
    throw e;
  }
  return teardown;
}
