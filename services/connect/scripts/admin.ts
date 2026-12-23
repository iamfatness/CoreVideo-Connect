// Bootstrap admin CLI for the Connect Worker (phase 0 only; deleted with the admin key in phase 1).
//
//   CONNECT_URL=http://localhost:8787 CONNECT_ADMIN_KEY=... npm run admin -w services/connect -- <command>
//
// Commands:
//   show put <show> --org <o_...> --name <name> [--region us-east-1] [--starts-at <ISO>] [--ends-at <ISO>] [--guest-slots 5]
//   channels put <show> <channels.json>          JSON array of {id, name, color}
//   member put <show> <member> <member.json>     JSON {kind, person, name, assigns}
//   member delete <show> <member>
//   link create <show> <member> --expires <ISO or +<n>h / +<n>d> [--max-uses 1]
//                                                prints {id, code, url}; url is <origin>/j#<code> (fragment)
//   link revoke <link>
//   show start <show>                            places the show now (its node starts if needed)
//   servers list                                 nodes: state, shows, slots used/cap, health, hours, cost; settings; alerts
//   servers start <node>                         starts a stopped node
//   servers stop <node>                          drains then stops; refused (409) while it has sessions or live shows
//   servers keep-on <node> | keep-off <node>     exempt from (or back to) idle stop
//   servers forget <node>                        drop a node that never booted (or is stopped/gone) and terminate it
//   servers settings [--max-nodes N] [--capacity N] [--spare-per-region N]
//   new-member-id                                prints a fresh mb_ id
//
// The admin key is read from the environment only (never an argument, so it stays out of shell history).

import { readFileSync } from "node:fs";
import { parseArgs } from "node:util";

const B32 = "abcdefghijklmnopqrstuvwxyz234567";

function die(msg: string): never {
  console.error(msg);
  process.exit(2);
}

function seconds(v: string | undefined, what: string): number | undefined {
  if (v === undefined) return undefined;
  const rel = /^\+(\d+)([hd])$/.exec(v);
  if (rel) return Math.floor(Date.now() / 1000) + Number(rel[1]) * (rel[2] === "h" ? 3600 : 86400);
  const ms = Date.parse(v);
  if (Number.isNaN(ms)) die(`${what}: not an ISO time or +<n>h/+<n>d`);
  return Math.floor(ms / 1000);
}

async function call(method: string, path: string, body?: unknown): Promise<void> {
  const base = process.env.CONNECT_URL ?? "http://localhost:8787";
  const key = process.env.CONNECT_ADMIN_KEY ?? die("set CONNECT_ADMIN_KEY");
  const res = await fetch(new URL(path, base), {
    method,
    headers: { authorization: `Bearer ${key}`, ...(body === undefined ? {} : { "content-type": "application/json" }) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  console.log(`${res.status} ${text}`);
  if (!res.ok) process.exit(1);
}

const readJsonFile = (p: string | undefined): unknown => JSON.parse(readFileSync(p ?? die("missing JSON file"), "utf8"));

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    org: { type: "string" },
    name: { type: "string" },
    region: { type: "string" },
    "starts-at": { type: "string" },
    "ends-at": { type: "string" },
    "guest-slots": { type: "string" },
    expires: { type: "string" },
    "max-uses": { type: "string" },
    "max-nodes": { type: "string" },
    capacity: { type: "string" },
    "spare-per-region": { type: "string" },
  },
});
const [cmd, sub, a, b, c] = positionals;
const enc = encodeURIComponent;
const int = (v: string | undefined, what: string): number | undefined => {
  if (v === undefined) return undefined;
  if (!/^\d+$/.test(v)) die(`${what}: not a whole number`);
  return Number(v);
};

switch (`${cmd} ${sub ?? ""}`.trim()) {
  case "show put": {
    if (!a) die("show put <show> --org ... --name ...");
    await call("PUT", `/api/admin/shows/${enc(a)}`, {
      org: values.org,
      name: values.name,
      region: values.region,
      starts_at: seconds(values["starts-at"], "--starts-at"),
      ends_at: seconds(values["ends-at"], "--ends-at"),
      guest_slots: values["guest-slots"] === undefined ? undefined : Number(values["guest-slots"]),
    });
    break;
  }
  case "channels put":
    if (!a) die("channels put <show> <file>");
    await call("PUT", `/api/admin/shows/${enc(a)}/channels`, readJsonFile(b));
    break;
  case "member put":
    if (!a || !b) die("member put <show> <member> <file>");
    await call("PUT", `/api/admin/shows/${enc(a)}/members/${enc(b)}`, readJsonFile(c));
    break;
  case "member delete":
    if (!a || !b) die("member delete <show> <member>");
    await call("DELETE", `/api/admin/shows/${enc(a)}/members/${enc(b)}`);
    break;
  case "link create":
    if (!a || !b) die("link create <show> <member> --expires ...");
    await call("POST", `/api/admin/shows/${enc(a)}/links`, {
      member: b,
      expires_at: seconds(values.expires ?? die("--expires is required"), "--expires"),
      max_uses: Number(values["max-uses"] ?? "1"),
    });
    break;
  case "link revoke":
    if (!a) die("link revoke <link>");
    await call("DELETE", `/api/admin/links/${enc(a)}`);
    break;
  case "show start":
    if (!a) die("show start <show>");
    await call("POST", `/api/admin/shows/${enc(a)}/start`);
    break;
  case "servers list":
    await call("GET", "/api/admin/nodes");
    break;
  case "servers start":
  case "servers stop":
  case "servers keep-on":
  case "servers keep-off":
  case "servers forget": {
    if (!a) die(`servers ${sub} <node>`);
    await call("POST", `/api/admin/nodes/${enc(a)}/${sub!.replace("-", "_")}`);
    break;
  }
  case "servers settings": {
    const body = {
      max_nodes: int(values["max-nodes"], "--max-nodes"),
      capacity: int(values.capacity, "--capacity"),
      spare_per_region: int(values["spare-per-region"], "--spare-per-region"),
    };
    await call("PUT", "/api/admin/settings", body);
    break;
  }
  case "new-member-id":
    console.log("mb_" + [...crypto.getRandomValues(new Uint8Array(16))].map((x) => B32[x & 31]).join(""));
    break;
  default:
    die(
      "commands: show put | show start | channels put | member put | member delete | link create | link revoke | servers list | servers start | servers stop | servers keep-on | servers keep-off | servers forget | servers settings | new-member-id",
    );
}
