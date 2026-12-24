// Seeds a test show of its own on a deployed Worker for the remote-mode Playwright run (seed.ts
// "Remote mode"): the same 12 channels and four guest members as the local seed, and a pool of
// one-use guest links per member, all through the admin CLI. Writes the seed file the run reads.
//
//   CONNECT_URL=https://connect.corevideo.io CONNECT_ADMIN_KEY=... \
//     node tests/e2e-browser/remote-seed.ts --out target/e2e-remote/seed.json \
//       [--show s_e2eprodproof0000] [--org o_e2eprodproof0000] [--links 8] [--expires +3h]
//       [--guest-slots 4]   (the show's reservation: its members are guest links, not crew)
//
// The seed file holds live join codes: keep it under target/ (gitignored). Revoking is
// `admin.ts link revoke <id>` for each id in `<out>.links.json`.

import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { CHANNELS, MEMBERS, ROOT, run, type Seed } from "./seed.ts";

const { values } = parseArgs({
  options: {
    out: { type: "string" },
    show: { type: "string", default: "s_e2eprodproof0000" },
    org: { type: "string", default: "o_e2eprodproof0000" },
    links: { type: "string", default: "8" },
    expires: { type: "string", default: "+3h" },
    "guest-slots": { type: "string", default: "4" },
  },
});
const origin = process.env.CONNECT_URL;
if (!origin || !process.env.CONNECT_ADMIN_KEY) throw new Error("set CONNECT_URL and CONNECT_ADMIN_KEY");
if (!values.out) throw new Error("--out <seed.json>");
const out = resolve(values.out);
const show = values.show!;
const perMember = Number(values.links);
const workerDir = join(ROOT, "services", "connect");
const scratch = dirname(out);
mkdirSync(scratch, { recursive: true });

const admin = (...args: string[]): Record<string, unknown> => {
  const text = run("node", [join(workerDir, "scripts", "admin.ts"), ...args], { cwd: workerDir }).trim();
  const m = /^(\d{3}) (.*)$/s.exec(text.split("\n").at(-1) ?? "");
  if (!m || m[1] !== "200") throw new Error(`admin ${args.slice(0, 2).join(" ")}: ${text}`);
  return JSON.parse(m[2]!) as Record<string, unknown>;
};

admin("show", "put", show, "--org", values.org!, "--name", "E2E live proof", "--guest-slots", values["guest-slots"]!);
const chFile = join(scratch, "channels.json");
writeFileSync(chFile, JSON.stringify(CHANNELS.map(([id, name, color]) => ({ id, name, color }))));
admin("channels", "put", show, chFile);

const members = {} as Seed["members"];
const linkIds: string[] = [];
for (const [k, m] of Object.entries(MEMBERS) as [keyof typeof MEMBERS, (typeof MEMBERS)["a"]][]) {
  const f = join(scratch, `member-${k}.json`);
  writeFileSync(f, JSON.stringify({ id: m.id, kind: "guest_link", person: null, name: m.name, assigns: m.assigns }));
  admin("member", "put", show, m.id, f);
  const codes: string[] = [];
  while (codes.length < perMember) {
    const link = admin("link", "create", show, m.id, "--expires", values.expires!, "--max-uses", "1");
    codes.push(String(link.code));
    linkIds.push(String(link.id));
  }
  members[k] = { id: m.id, name: m.name, codes };
}
const seed: Seed = { origin: origin.replace(/\/$/, ""), show, members };
writeFileSync(out, JSON.stringify(seed, null, 2));
writeFileSync(`${out}.links.json`, JSON.stringify(linkIds));
console.log(`seeded ${show}: ${perMember} links per member -> ${out}`);
