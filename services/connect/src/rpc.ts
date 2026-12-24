// ConnectAdmin: the only admin surface Connect has (owner 2026-12-23, "wire it all into Manage").
// A named WorkerEntrypoint, reachable only through a service binding from a Worker in the same
// Cloudflare account: Manage (`"services": [{ "binding": "CONNECT", "service": "corevideo-connect",
// "entrypoint": "ConnectAdmin" }]`) in production, the dev harness (tests/dev-harness, never
// deployed) locally. It has no `fetch`, so no HTTP request can reach it, through a binding or
// otherwise; the Worker's public fetch handler (src/index.ts) has no admin route at all.
//
// The binding is the trust boundary; every method still re-checks the caller context Manage passes
// (org, org role, platform role) and validates every argument as untrusted input (src/showAdmin.ts
// has the rules). Methods never throw: failures come back as RpcResult errors.

import { WorkerEntrypoint } from "cloudflare:workers";
import type { Caller, Channel, CrewMember, Feed, Ifb, MemberSettings, NodeAction, PlatformShow, RoleId, RoleTemplate, ShowSettings } from "./adminApi";
import { defaultDeps } from "./index";
import { adminOps } from "./showAdmin";

/** The operations for one call. A module function, not a method: every method of the class is callable over RPC. */
const opsFor = (env: Env) => adminOps({ env, deps: defaultDeps(env) });

export class ConnectAdmin extends WorkerEntrypoint<Env> {
  getShow(c: Caller, show: PlatformShow, crew: CrewMember[]) {
    return opsFor(this.env).getShow(c, show, crew);
  }
  enableShow(c: Caller, show: PlatformShow, crew: CrewMember[], s: ShowSettings) {
    return opsFor(this.env).enableShow(c, show, crew, s);
  }
  putSettings(c: Caller, show: PlatformShow, crew: CrewMember[], s: ShowSettings) {
    return opsFor(this.env).putSettings(c, show, crew, s);
  }
  putChannels(c: Caller, show: PlatformShow, crew: CrewMember[], channels: Channel[]) {
    return opsFor(this.env).putChannels(c, show, crew, channels);
  }
  putRole(c: Caller, show: PlatformShow, crew: CrewMember[], role: RoleTemplate) {
    return opsFor(this.env).putRole(c, show, crew, role);
  }
  putMember(c: Caller, show: PlatformShow, crew: CrewMember[], m: MemberSettings) {
    return opsFor(this.env).putMember(c, show, crew, m);
  }
  addGuest(c: Caller, show: PlatformShow, crew: CrewMember[], g: { name: string; role: RoleId | null }) {
    return opsFor(this.env).addGuest(c, show, crew, g);
  }
  removeGuest(c: Caller, show: PlatformShow, crew: CrewMember[], member: string) {
    return opsFor(this.env).removeGuest(c, show, crew, member);
  }
  putFeeds(c: Caller, show: PlatformShow, crew: CrewMember[], feeds: Feed[]) {
    return opsFor(this.env).putFeeds(c, show, crew, feeds);
  }
  putIfbs(c: Caller, show: PlatformShow, crew: CrewMember[], ifbs: Ifb[]) {
    return opsFor(this.env).putIfbs(c, show, crew, ifbs);
  }
  createLink(c: Caller, show: PlatformShow, crew: CrewMember[], l: { member: string; expires_at: number; max_uses: number }) {
    return opsFor(this.env).createLink(c, show, crew, l);
  }
  revokeLink(c: Caller, show: PlatformShow, crew: CrewMember[], link: string) {
    return opsFor(this.env).revokeLink(c, show, crew, link);
  }
  startShow(c: Caller, show: PlatformShow, crew: CrewMember[]) {
    return opsFor(this.env).startShow(c, show, crew);
  }
  syncCrew(c: Caller, show: PlatformShow, crew: CrewMember[]) {
    return opsFor(this.env).syncCrew(c, show, crew);
  }
  listNodes(c: Caller) {
    return opsFor(this.env).listNodes(c);
  }
  nodeAction(c: Caller, node: string, action: NodeAction) {
    return opsFor(this.env).nodeAction(c, node, action);
  }
  putFleetSettings(c: Caller, s: { max_nodes?: number; capacity?: number; spare_per_region?: number }) {
    return opsFor(this.env).putFleetSettings(c, s);
  }
}
