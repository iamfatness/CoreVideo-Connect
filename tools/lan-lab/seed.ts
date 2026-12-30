// The LAN lab's show (plan Task 12 step 4): seeded through the dev harness's ConnectAdmin RPC, as
// Manage calls it and as tests/e2e-browser/seed.ts does. Two channels and two guest members, each
// with one one-use link:
//
//   iPhone     talks on 1, listens on 2
//   Reference  talks on 2, listens on 1  (connect-probe on the Mac)
//
// Usage (lan-lab.sh runs it): node --experimental-strip-types tools/lan-lab/seed.ts \
//   --harness http://127.0.0.1:8788 --origin https://<host>:8444 --out <links.json>
//
// Prints both links and writes them to --out as {"iphone": url, "reference": url}. Node 22.6 or
// later (type stripping); no dependencies.

import { writeFileSync } from "node:fs";

type Assign = { channel: number; talk: boolean; listen: boolean; level_db: number; pan: number };
type RpcResult<T> = { ok: true; value: T } | { ok: false; status: number; error: string };
type AdminShow = { members: { member: string; name: string; kind: string }[] };

const SHOW = { id: "s_lanlab0000000000", org_id: "o_lanlab0000000000", name: "LAN Lab", slug: "lan-lab", archived: false };
const CALLER = { person_id: "p_lanlabadmin00000", org_id: SHOW.org_id, org_role: "owner", platform_roles: [], acting: false };
const CHANNELS = [
  { id: 1, name: "iPhone", color: "#e8606f" },
  { id: 2, name: "Reference", color: "#3aa5e8" },
];
const a = (channel: number, talk: boolean, listen: boolean): Assign => ({ channel, talk, listen, level_db: 0, pan: 0 });
const MEMBERS: { key: "iphone" | "reference"; name: string; assigns: Assign[] }[] = [
  { key: "iphone", name: "iPhone", assigns: [a(1, true, false), a(2, false, true)] },
  { key: "reference", name: "Reference", assigns: [a(2, true, false), a(1, false, true)] },
];

function arg(name: string): string {
  const i = process.argv.indexOf(`--${name}`);
  const v = i >= 0 ? process.argv[i + 1] : undefined;
  if (!v) {
    console.error(`seed.ts: --${name} is required`);
    process.exit(2);
  }
  return v;
}

const harness = arg("harness");
const origin = arg("origin");
const out = arg("out");

async function rpc<T>(method: string, ...args: unknown[]): Promise<T> {
  const r = await fetch(`${harness}/rpc/${method}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ caller: CALLER, args: [SHOW, [], ...args] }),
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
}

// The harness is up before Connect has registered with it: retry the first call for a minute.
const end = Date.now() + 60_000;
for (;;) {
  try {
    await rpc("getShow");
    break;
  } catch (e) {
    if (Date.now() > end) throw new Error(`the dev harness never reached ConnectAdmin: ${String(e)}`);
    await new Promise((r) => setTimeout(r, 500));
  }
}

const now = Math.floor(Date.now() / 1000);
await rpc("enableShow", { region: "us-east-1", guest_slots: 10, starts_at: now - 600, ends_at: now + 12 * 3600, ifb_duck_db: -12 });
await rpc("putChannels", CHANNELS);
const links: Record<string, string> = {};
for (const m of MEMBERS) {
  const show = await rpc<AdminShow>("addGuest", { name: m.name, role: null });
  const member = show.members.find((x) => x.kind === "guest_link" && x.name === m.name)?.member;
  if (!member) throw new Error(`addGuest ${m.name}: no member`);
  await rpc("putMember", {
    member,
    role: null,
    overrides: { assigns: m.assigns, feeds: [], ifbs: [], controller: null, all_talk: null },
    tally_pin: null,
  });
  const l = await rpc<{ id: string; url: string }>("createLink", { member, expires_at: now + 12 * 3600, max_uses: 1 });
  links[m.key] = `${origin}/j${new URL(l.url).hash}`;
}
writeFileSync(out, JSON.stringify(links, null, 2) + "\n");
console.log(`iPhone     (talk 1, listen 2): ${links.iphone}`);
console.log(`Reference  (talk 2, listen 1): ${links.reference}`);
