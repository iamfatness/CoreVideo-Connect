// Playwright global setup: a whole local Connect stack on loopback.
//
// 1. Builds the web client in e2e mode (testhooks.ts: chirp mic, PCM recorder) into
//    target/e2e-web/dist, the devnode example (connect-server trusting the committed test key; dev
//    only) and the chirp CLI.
// 2. Starts `wrangler dev` (services/connect) serving that build, with a fresh local D1 (migrations
//    applied), ALLOW_TEST_KEY=1 and STATIC_NODE_URL pointing at the node, and beside it the dev
//    harness (tests/dev-harness: loopback HTTP -> the ConnectAdmin entrypoint, found through a
//    wrangler dev registry private to this run).
// 3. Starts the node against that Worker (show config and JWKS from it).
// 4. Seeds a 12-channel show, five guest members, a program feed, an IFB, the Producer and Talent
//    roles, a tally PIN and a pool of one-use guest links per member through the harness, the way
//    Manage does over its service binding (every fresh browser context spends one link; reconnects
//    inside a page rejoin without spending, which `rejoin.spec.ts` proves). The Worker's tally relay
//    reads the harness's fake CVP tally (TALLY_DEV_URL), which `tally.spec.ts` publishes to.
// 5. Signed-in joins: the Worker's PLATFORM_DEV_URL is the harness's fake Manage SSO, seeded with two
//    crew persons (`seed.persons`) on the e2e show, which is scheduled live (static mode places
//    nothing, so a signed-in Join needs a schedule). Crew 1 is also on a show starting within 2 h, one
//    days away and one unscheduled, and in a second org with its own live show; crew 2 is in the e2e
//    org only and on the e2e show only. `POST <harness>/platform/as {person_id}` picks who signs in.
//
// Everything lives under target/e2e-browser/ (gitignored). The returned teardown stops both
// processes. Tests read target/e2e-browser/seed.json and CONNECT_E2E_ORIGIN.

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

export type Person = { id: string; name: string };
export type Seed = {
  origin: string;
  show: string;
  /** Platform persons the fake Manage signs in as (POST <harness>/platform/as). */
  persons: Record<"crew1" | "crew2", Person>;
  /** Crew 1's other shows, by what Your shows should make of them. */
  crewShows: Record<"soon" | "later" | "unscheduled" | "otherOrg", { id: string; name: string }>;
  /** The e2e show's name and its org's name, and the second org's. */
  showName: string;
  orgNames: { main: string; other: string };
  /** The dev harness (loopback): `POST <harness>/tally/<slug>/publish` drives tally. */
  harness: string;
  slug: string;
  members: Record<"a" | "b" | "c" | "d" | "t", { id: string; name: string; codes: string[] }>;
};

/** The feed D publishes, the IFB A keys into T's ear, and T's tally PIN. */
export const FEED_ID = 1;
export const IFB_ID = 1;
/** Six more IFBs (2-7) to talents with long names who never join: a producer with seven IFB keys,
 *  so the phone dock's compact keys are shown and checked with real-length names. */
export const MORE_IFB_TALENTS = [
  "Alexandra Whitfield-Okafor",
  "Maximilian Oyelaran",
  "Priyanka Venkataraman",
  "Bartholomew Achterberg",
  "Siobhan Ní Fhlannagáin",
  "Christopher Delacroix-Ward",
] as const;
export const TALLY_PIN = 1685;

const SHOW = "s_e2eshow000000000";
const ORG = "o_e2eorg0000000000";
/** A second org: crew 1 is a member, crew 2 never. */
const ORG2 = "o_e2eorg2000000000";
const ORG_NAMES = { main: "Harbour Lights", other: "Riverside Arts" };
const PERSONS: Seed["persons"] = {
  crew1: { id: "p_e2ecrew100000000", name: "Jo Park" },
  crew2: { id: "p_e2ecrew200000000", name: "Ana Ruiz" },
};
const CREW_SHOWS: Seed["crewShows"] = {
  soon: { id: "s_e2esoon000000000", name: "Morning Briefing" },
  later: { id: "s_e2elater00000000", name: "Saturday Matinee" },
  unscheduled: { id: "s_e2eunsched000000", name: "Rehearsal Room" },
  otherOrg: { id: "s_e2eother00000000", name: "Riverside Arts Night" },
};
/** One-use links per member: one per fresh browser context the specs open. */
const LINKS_PER_MEMBER = 32;
const NODE_SECRET = "e2e-node-secret-not-a-secret-0123456789";

/** Direction A's show: 12 channels. */
const CHANNELS = [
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
type RpcResult<T> = { ok: true; value: T } | { ok: false; status: number; error: string };
type AdminShow = { members: { member: string; name: string; kind: string }[] };
const a = (channel: number, talk: boolean, listen: boolean): Assign => ({ channel, talk, listen, level_db: 0, pan: 0 });

type FeedAssign = { feed: number; level_db: number; pan: number };
type Grant = { name: string; role: "producer" | "talent" | null; assigns: Assign[]; feeds: FeedAssign[]; ifbs: number[]; controller: boolean | null; all_talk: boolean | null; tally_pin: number | null };
const g = (name: string, assigns: Assign[], more: Partial<Grant> = {}): Grant => ({ name, role: null, assigns, feeds: [], ifbs: [], controller: null, all_talk: null, tally_pin: null, ...more });

// A: the talker, and the Producer: keys the IFB into T's ear, all-talk, controller (mic kill).
// B: listens on 1 (the mockup's Camera 3 panel) and hears the program feed. C: listens on 2 only,
// never 1, never the feed or the IFB. D: joins without a mic, talk and listen on 1; publishes the
// program feed. T: the talent: hears the feed and the IFB only (listen on Talent, where nobody in the
// specs talks), bound to tally PIN 1685. The Producer and Talent templates are emptied first, so
// every grant is the member's own overrides and the isolation specs' expectations hold.
const MEMBERS: Record<"a" | "b" | "c" | "d" | "t", Grant> = {
  a: g("Kim Hale", [a(1, true, true), a(2, true, true), a(3, true, true)], {
    role: "producer",
    ifbs: [IFB_ID, ...MORE_IFB_TALENTS.map((_, i) => i + 2)],
    controller: true,
    all_talk: true,
  }),
  b: g(
    "Sam Ortiz",
    [...[1, 2, 3, 4, 5, 6, 9, 11].map((c) => a(c, true, true)), ...[7, 8, 10, 12].map((c) => a(c, false, true))],
    { feeds: [{ feed: FEED_ID, level_db: 0, pan: 0 }] },
  ),
  c: g("Ray Moss", [a(2, false, true)]),
  d: g("Lee Chen", [a(1, true, true), a(2, false, true)]),
  t: g("Eva Lind", [a(10, false, true)], { role: "talent", feeds: [{ feed: FEED_ID, level_db: 0, pan: 0 }], tally_pin: TALLY_PIN }),
};

/** The org admin the harness calls as (what Manage passes for a signed-in admin). */
const CALLER = { person_id: "p_e2eadmin00000000", org_id: ORG, org_role: "owner", platform_roles: [], acting: false };
const PLATFORM_SHOW = { id: SHOW, org_id: ORG, name: "Harbour Lights Live", slug: "harbour-lights-live", archived: false };
type Crew = { person_id: string; name: string; crew_role: null }[];
const crewOf = (...p: Person[]): Crew => p.map((x) => ({ person_id: x.id, name: x.name, crew_role: null }));
/** The e2e show's crew: both persons (every call on the show passes it: Manage reconciles the crew each time). */
const CREW = crewOf(PERSONS.crew1, PERSONS.crew2);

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

function run(cmd: string, args: string[], opts: { cwd?: string; env?: NodeJS.ProcessEnv } = {}): string {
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

/** Waits until `url` answers 2xx (or any status at all, with `anyStatus`). */
async function waitFor(url: string, what: string, ms: number, proc: ChildProcess, anyStatus = false): Promise<void> {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (proc.exitCode !== null) throw new Error(`${what} exited (${proc.exitCode}); see ${SCRATCH}`);
    try {
      const r = await fetch(url);
      if (r.ok || anyStatus) return;
    } catch {
      /* not up yet */
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`${what} not up at ${url} within ${ms} ms; see logs in ${SCRATCH}`);
}

export default async function globalSetup(): Promise<() => Promise<void>> {
  rmSync(SCRATCH, { recursive: true, force: true });
  mkdirSync(SCRATCH, { recursive: true });

  run("npm", ["run", "build:e2e", "-w", "web"]);
  run("cargo", ["build", "-p", "connect-server", "--example", "devnode", "-p", "chirp", "--bin", "chirp"]);

  const workerPort = await freePort();
  const nodePort = await freePort();
  const origin = `http://127.0.0.1:${workerPort}`;
  // The harness port is fixed before the Worker starts: the Worker's TALLY_DEV_URL names it.
  const harnessPort = await freePort();
  const envFile = join(SCRATCH, "worker.env");
  const signingKey = readFileSync(join(ROOT, "tests", "fixtures", "connect-test-key.jwk.json"), "utf8").replace(/\s+/g, "");
  writeFileSync(
    envFile,
    [
      "ALLOW_TEST_KEY=1",
      `CONNECT_SIGNING_JWK=${signingKey}`,
      `NODE_SECRET=${NODE_SECRET}`,
      `STATIC_NODE_URL=ws://127.0.0.1:${nodePort}`,
      `PUBLIC_ORIGIN=${origin}`,
      "NODE_SECRET_KEY=e2e-node-secret-key-not-a-secret-012345",
      "AWS_ACCESS_KEY_ID=AKIDE2ENOTAREALKEY000",
      "AWS_SECRET_ACCESS_KEY=e2e-aws-secret-not-a-secret-0123456789",
      "CF_DNS_TOKEN=e2e-dns-token-not-a-secret-0123456789",
      `TALLY_DEV_URL=http://127.0.0.1:${harnessPort}/tally`,
      `PLATFORM_DEV_URL=http://127.0.0.1:${harnessPort}`,
      "",
    ].join("\n"),
  );
  const persist = join(SCRATCH, "wrangler-state");
  // A dev registry private to this run, so the harness binds this run's Connect and nothing else.
  const registry = join(SCRATCH, "wrangler-registry");
  const env = withCargoPath({ ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false", NO_COLOR: "1", WRANGLER_REGISTRY_PATH: registry });
  run("npx", ["wrangler", "d1", "migrations", "apply", "corevideo-connect", "--local", "--persist-to", persist, "--env-file", envFile], { cwd: WORKER_DIR, env });

  const worker = start(
    "worker",
    "npx",
    [
      "wrangler", "dev",
      "--ip", "127.0.0.1",
      "--port", String(workerPort),
      // wrangler.jsonc's route (connect.corevideo.io) would otherwise be the upstream, and wrangler
      // dev rewrites a same-host Origin header to it: the session path's Origin check
      // (PUBLIC_ORIGIN) would refuse every signed-in join and sign-out.
      "--local-upstream", `127.0.0.1:${workerPort}`,
      "--persist-to", persist,
      "--env-file", envFile,
      "--assets", join(ROOT, "target", "e2e-web", "dist"),
      "--show-interactive-dev-session=false",
      "--log-level", "warn",
    ],
    WORKER_DIR,
    env,
  );
  let harness: ChildProcess | undefined;
  let node: ChildProcess | undefined;
  const teardown = async () => {
    stop(node);
    stop(harness);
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

    /** One ConnectAdmin call through the harness, as an admin of `show`'s org. */
    const rpcOn = async <T>(show: typeof PLATFORM_SHOW, crew: Crew, method: string, ...args: unknown[]): Promise<T> => {
      const r = await fetch(`http://127.0.0.1:${harnessPort}/rpc/${method}`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ caller: { ...CALLER, org_id: show.org_id }, args: [show, crew, ...args] }),
      });
      const text = await r.text();
      let body: RpcResult<T>;
      try {
        body = JSON.parse(text) as RpcResult<T>;
      } catch {
        throw new Error(`${method}: ${r.status} ${text.slice(0, 200)}`);
      }
      if (!body.ok) throw new Error(`${method}: ${body.status} ${body.error}`);
      return body.value;
    };
    /** One ConnectAdmin call on the e2e show. */
    const rpc = <T>(method: string, ...args: unknown[]): Promise<T> => rpcOn<T>(PLATFORM_SHOW, CREW, method, ...args);
    // The harness starts once Connect is up, on its own inspector port (two wrangler sessions
    // booting at once both claimed the default inspector port on CI); a start that still exits
    // early is retried on a fresh inspector port (same HTTP port: the Worker's TALLY_DEV_URL names
    // it). It is up once it answers at all,
    // and bound once Connect has registered: retry the first call until it reaches ConnectAdmin.
    for (let attempt = 1; ; attempt++) {
      harness = start(
        "harness",
        "npx",
        ["wrangler", "dev", "-c", join(ROOT, "tests", "dev-harness", "wrangler.jsonc"), "--ip", "127.0.0.1", "--port", String(harnessPort), "--inspector-port", String(await freePort()), "--show-interactive-dev-session=false", "--log-level", "warn"],
        ROOT,
        env,
      );
      try {
        await waitFor(`http://127.0.0.1:${harnessPort}/`, "dev harness", 120_000, harness, true);
        break;
      } catch (e) {
        stop(harness);
        if (attempt >= 3) throw e;
        writeFileSync(join(SCRATCH, `harness-attempt-${attempt}.log`), readFileSync(join(SCRATCH, "harness.log")));
      }
    }
    const end = Date.now() + 60_000;
    for (;;) {
      try {
        await rpc("getShow");
        break;
      } catch (e) {
        if (Date.now() > end) throw new Error(`dev harness never reached ConnectAdmin: ${String(e)}; see ${SCRATCH}`);
        await new Promise((r) => setTimeout(r, 500));
      }
    }
    // Scheduled live for the whole run: under STATIC_NODE_URL nothing records a live placement, so a
    // signed-in Join needs the schedule (guest links do not look at it).
    const nowS = Math.floor(Date.now() / 1000);
    const settings = (starts_at: number | null, ends_at: number | null) => ({ region: "us-east-1", guest_slots: 10, starts_at, ends_at, ifb_duck_db: -12 });
    await rpc("enableShow", settings(nowS - 600, nowS + 12 * 3600));
    await rpc("putChannels", CHANNELS.map(([id, name, color]) => ({ id, name, color })));
    for (const id of ["producer", "talent"]) await rpc("putRole", { id, assigns: [], feeds: [], ifbs: [], controller: false, all_talk: false });
    const members = {} as Seed["members"];
    const expires_at = Math.floor(Date.now() / 1000) + 7200;
    const ids = {} as Record<keyof typeof MEMBERS, string>;
    for (const [k, m] of Object.entries(MEMBERS) as [keyof typeof MEMBERS, Grant][]) {
      const show = await rpc<AdminShow>("addGuest", { name: m.name, role: null });
      ids[k] = show.members.find((x) => x.kind === "guest_link" && x.name === m.name)!.member;
    }
    // The feed (published by D) and the IFB (into T's ear) name members, so they come after them.
    await rpc("putFeeds", [{ id: FEED_ID, name: "Program", color: "#3aa5e8", publisher: ids.d }]);
    const more: string[] = [];
    for (const name of MORE_IFB_TALENTS) {
      const show = await rpc<AdminShow>("addGuest", { name, role: null });
      more.push(show.members.find((x) => x.kind === "guest_link" && x.name === name)!.member);
    }
    await rpc("putIfbs", [{ id: IFB_ID, name: "Host IFB", talent: ids.t }, ...more.map((talent, i) => ({ id: i + 2, name: `Guest ${i + 1} IFB`, talent }))]);
    for (const [k, m] of Object.entries(MEMBERS) as [keyof typeof MEMBERS, Grant][]) {
      const id = ids[k];
      await rpc("putMember", {
        member: id,
        role: m.role,
        overrides: { assigns: m.assigns, feeds: m.feeds, ifbs: m.ifbs.map((ifb) => ({ ifb, allow: true })), controller: m.controller, all_talk: m.all_talk },
        tally_pin: m.tally_pin,
      });
      const codes: string[] = [];
      while (codes.length < LINKS_PER_MEMBER) {
        const l = await rpc<{ id: string; url: string }>("createLink", { member: id, expires_at, max_uses: 1 });
        codes.push(new URL(l.url).hash.slice(1));
      }
      members[k] = { id, name: m.name, codes };
    }
    // Signed-in crew (person members, from the crew): crew 1 talks and listens on 1, crew 2 listens on 1.
    const show = await rpc<AdminShow>("getShow");
    const personMember = (p: Person) => show.members.find((x) => x.kind === "person" && x.name === p.name)!.member;
    const crewAssigns: [Person, Assign[]][] = [
      [PERSONS.crew1, [a(1, true, true), a(2, false, true)]],
      [PERSONS.crew2, [a(1, false, true)]],
    ];
    for (const [p, assigns] of crewAssigns) {
      await rpc("putMember", { member: personMember(p), role: null, overrides: { assigns, feeds: [], ifbs: [], controller: null, all_talk: null }, tally_pin: null });
    }
    // Crew 1's other shows: one opening within 2 h, one days away, one unscheduled, one in the second org (live).
    const other = (id: string, org: string, name: string) => ({ id, org_id: org, name, slug: name.toLowerCase().replace(/ /g, "-"), archived: false });
    const crew1 = crewOf(PERSONS.crew1);
    const c = CREW_SHOWS;
    await rpcOn(other(c.soon.id, ORG, c.soon.name), crew1, "enableShow", settings(nowS + 3600, nowS + 3 * 3600));
    await rpcOn(other(c.later.id, ORG, c.later.name), crew1, "enableShow", settings(nowS + 3 * 24 * 3600, nowS + 3 * 24 * 3600 + 7200));
    await rpcOn(other(c.unscheduled.id, ORG, c.unscheduled.name), crew1, "enableShow", settings(null, null));
    await rpcOn(other(c.otherOrg.id, ORG2, c.otherOrg.name), crew1, "enableShow", settings(nowS - 300, nowS + 6 * 3600));
    // The fake Manage: both persons in the e2e org, crew 1 also in the second org (connect in each).
    const platform = async (path: string, body: unknown) => {
      const r = await fetch(`http://127.0.0.1:${harnessPort}/platform/${path}`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
      if (r.status !== 200) throw new Error(`platform ${path}: ${r.status} ${await r.text()}`);
    };
    await platform("seed", {
      connect_origin: origin,
      persons: [PERSONS.crew1, PERSONS.crew2],
      orgs: [
        { id: ORG, name: ORG_NAMES.main },
        { id: ORG2, name: ORG_NAMES.other },
      ],
      memberships: [
        { person_id: PERSONS.crew1.id, org_id: ORG, products: ["connect"], shows: null },
        { person_id: PERSONS.crew1.id, org_id: ORG2, products: ["connect"], shows: null },
        { person_id: PERSONS.crew2.id, org_id: ORG, products: ["connect"], shows: null },
      ],
    });
    await platform("as", { person_id: PERSONS.crew1.id });

    const seed: Seed = {
      origin,
      show: SHOW,
      persons: PERSONS,
      crewShows: CREW_SHOWS,
      showName: PLATFORM_SHOW.name,
      orgNames: ORG_NAMES,
      harness: `http://127.0.0.1:${harnessPort}`,
      slug: PLATFORM_SHOW.slug,
      members,
    };
    writeFileSync(SEED_FILE, JSON.stringify(seed, null, 2));
    process.env.CONNECT_E2E_ORIGIN = origin;
  } catch (e) {
    await teardown();
    throw e;
  }
  return teardown;
}
