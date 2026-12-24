# Connect Phase 1: Feeds, IFB, Tally, Pro Keys and Management in Manage Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A CVP show's producer IFBs talent while the talent's panel shows tally on air, with every
Connect show setting managed on the show in manage.corevideo.io and the owner running the cloud fleet
from a Servers page there.

**Architecture:** The pure mixer gains three routes (program feeds, IFB with feed ducking, all-talk)
and four panel keys (call signal, reply, remote mic kill, all-talk); the node carries a second
uplink track for feeds and relays tally per member. The Connect Worker stores show config keyed by
the platform show id and resolves role templates plus per-member overrides into the `ShowConfig`
nodes read. Manage (cvp-platform-core `services/platform`) owns every admin surface and reaches
Connect only through a service binding to a `ConnectAdmin` RPC entrypoint; the phase 0 admin key and
HTTP admin routes are deleted. Tally comes from the CVP tally service (`services/tally`) through a new
internal, binding-only `TallyInternal` entrypoint that streams a show's full program/preview PIN lists.

**Tech Stack:** Rust (connect-proto, connect-mixer, connect-server: tokio, axum, str0m, opus,
tokio-tungstenite), TypeScript (Cloudflare Workers, D1, Durable Objects, service bindings / Workers
RPC, wrangler 4.176.0, vitest), React + Vite, Playwright; in cvp-platform-core: the platform Worker
(server-rendered pages + vanilla JS) and the tally Worker (plain `.mjs`).

**Spec:** `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` (approved 2026-12-19,
amended 2026-12-24 in this branch: sections 5 Servers page and 7 Admin page). Phase 1 row of section
13; sections 5, 6, 7, 10, 11. Platform contract: cvp-platform-core
`docs/superpowers/specs/2026-12-19-corevideo-platform-design.md` (sections 6, 7, 9.5, 12.1) and
`docs/reference/platform-api.md`. Tally contract: cvp-platform-core `services/tally/README.md` and
`docs/reference/panelist-tally.md`.

## Global Constraints

Everything in the phase 0 plan's Global Constraints still holds (copied in `CLAUDE.md`). Added for
phase 1:

- Up to 128 channels, 100 members, **64 feeds** and **32 IFBs** per show (spec 7; the IFB cap is a call).
- IFB ducks the talent's feeds by the show's `ifb_duck_db`, **default -12 dB** (spec 7), range
  -40..=0 dB.
- Feeds are listen-only. Per-listener volume -60..=+6 dB and pan -1..=1 (spec 7).
- Tally states: program (red), preview (green), none (spec 7). A tally colour is never shown from
  stale data: no tally message for 6 s, or a source that is not `live`, shows "no signal".
- Channel, feed, IFB and tally access is enforced in the mixer/node from show config, never from
  client claims. Every new route is in the zero-tolerance isolation proof.
- Remote mic kill never disconnects anyone (spec 7). Call signal is rate-limited per member (spec 7).
- **Manage owns the admin surface (owner 2026-12-23).** No Connect-hosted admin UI and no public
  Connect admin HTTP route in production. Manage reaches Connect only through the `CONNECT` service
  binding (`entrypoint: "ConnectAdmin"`). The binding is the trust boundary; Connect re-checks the
  caller context (org, org role, platform role) on every call as defence in depth.
- **Connect shows are platform shows** (spec 5): keyed by the platform show id; org, name, slug and
  archived come from the platform show on every Manage call.
- Platform person products gain `connect` (controller decision 4). Seat counting stays phase 6.
- Signed-in joins stay out of scope (need platform person tokens, platform phase 3). Nothing in this
  plan may block them: `POST /api/join` stays, now also requiring `connect` in the token's products.
- `PROTOCOL_VERSION = 2`. Nodes refuse v1 with `BadVersion`; the web panel answers `BadVersion` with
  a reload action.
- UI: Manage pages follow Manage's existing visual system (`public/manage.css`); web panel additions
  follow Direction A (`docs/design/web-panel.md`). No explanatory UI copy (owner rule). Every UI task
  loads the `impeccable` skill and ends with a comms-domain check (judged against professional
  intercom panels: RTS/Clear-Com keypanels, Unity, not only fidelity to a mockup). The owner reviews
  the new UI on screenshots before any production deploy.
- Production deploys (Connect Worker, Manage Worker, tally Worker, node AMI/launch template) need
  the owner's explicit yes, each time.
- Cross-repo: platform and tally changes are PRs in cvp-platform-core following its `CLAUDE.md`,
  `AGENTS.md` and platform spec 12.1; branch from fresh `origin/main` there (other sessions work in
  that repo), merge as you go. Connect PRs in CoreVideo-Connect. Never stack PRs in either repo.
- macOS CI is advisory in both repos (Connect's macOS e2e is being fixed separately on
  `fix/macos-e2e`); gate on the ubuntu, windows, worker and web checks.
- Commit attribution: end commit messages with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Controller and owner decisions written into this plan

| # | Decision | By |
|---|---|---|
| 1 | Connect show settings (channels, crew, roles, guest links, feeds, IFB, tally bindings) live on the show in Manage for org admins; Servers is a platform-admin page in Manage | owner 2026-12-23 |
| 2 | Manage → Connect over a service binding to `ConnectAdmin`; caller context re-checked; `/api/admin/*` and `ADMIN_KEY` deleted; local seeding through a dev-only harness Worker that binds the same entrypoint (never deployed, no production surface) | controller |
| 3 | Connect config keyed by platform show id; org/name/slug/archived from the platform show; the phase 0 test show is dropped | controller |
| 4 | `connect` added to platform person products | controller |
| 5 | Seven role templates per show (Producer, Director, TD, Camera, Talent, A1, Stage), names fixed, contents editable; crew role picks the default: `producer`→Producer, `td`→TD, `a1`→A1, `a2`→A1, `gfx`→Camera, none→no role; Director is pick-only (no crew role maps to it); guests default to Talent; per-member overrides | controller (Director: controller ruling after review; gfx mapping: planner call) |
| 6 | Feeds: a web member allowed to publish a feed publishes a chosen audio input on a second uplink track; listen-only routing | controller |
| 7 | IFB key talks into the talent's ear and ducks that talent's feeds by `ifb_duck_db` (default -12) | controller |
| 8 | Tally: members bound to a source; CVP via the tally service, cloud side; the web panel shows a colour edge | controller |
| 9 | Call signal, reply key, remote mic kill, all-talk exactly as spec 7 | owner 2026-12-23 |
| 10 | Signed-in joins out of scope (platform phase 3, with the owner) | controller |
| 11 | UI rules above; owner reviews screenshots before production deploy | controller |
| 12 | Last task is deploy + live proof behind an owner yes | controller |
| 13 | Tally colours in Connect: red = program, green = preview (broadcast standard). The tally page's own scheme (red / yellow preview / green off air, cvp-platform-core `services/tally/worker.mjs:28-30`) is **not** copied | controller |
| 14 | `connect` joins `ALL_PRODUCTS`, so new org creators and invite defaults get it: intended | controller |
| 15 | Platform, tally and Connect Workers are all in Cloudflare account `2ada3c6114b6e32dc14f32affd7afafc` (verified); tally's route stays `tally.iamfatness.us` (the binding needs no host) | controller (verified) |

Calls made while planning (overrule freely):

- **Tally binding is a panelist number (PIN).** The tally service publishes only integer PINs (README:
  "No names, Zoom ids or source ids, ever"). A camera operator is bound by giving their CVP input a
  panelist link to a PIN. Tally's show name is the platform show's slug, no override (platform spec 9.5).
- **Tally reaches nodes through the Connect Worker**: node WebSocket → Worker `/internal/shows/:id/tally`
  (node secret, placed shows only) → `TALLY` service binding (`TallyInternal.fetch`, WebSocket passed
  through). Local dev and tests use `TALLY_DEV_URL` (honoured only with `ALLOW_TEST_KEY = "1"`).
- **"No signal" is a fourth tally state** on the wire (`NoSignal`), so a dead source is never shown as
  "none" (off air).
- **Feed uplink:** every web client offers two audio m-lines (mid order: voice, feed). The feed track
  is attached only while publishing; browser echo cancellation, noise suppression and AGC are off for
  it; Opus mono 64 kbit/s, 10 ms, FEC on. A publisher never hears its own feed (no loop when program
  audio is captured on the same machine).
- **Reply target is computed on the node** (last talker routed to you on a channel you may talk on, or
  an active call) and pushed as `ReplyTarget`; the panel's reply key sends the ordinary `Key`/`CallKey`
  for the target bound at press time.
- **Mic kill** clears the target's talk, all-talk, IFB and call keys and holds its input muted until it
  presses a key again; the node drops its Downs and Latches for 500 ms after the kill (R28) so a press in flight cannot undo it. Call signal: at most one per 3 s per member (controller ruling R27: keyed by member, so another device of the same member is limited too); flash 3 s; tone played by the
  receiving client.
- **IFB duck** is applied to every feed the talent hears, ramped linearly across one 10 ms frame both
  ways (no clicks).
- **Crew sync:** Manage passes the current crew on every Connect call and calls `syncCrew` after
  membership and show changes (best effort, 3 s timeout, logged); Connect reconciles person members.
- **Archived platform show:** Connect refuses new joins (guest links answer 404); config stays.
- **No production read path besides Manage**; if Manage is down, the runbook uses
  `wrangler d1 execute corevideo-connect --remote` read-only queries (documented in Task 10).

## Dependencies and owner questions

- **Same Cloudflare account: verified.** `corevideo-platform`, `corevideo-tally` and `corevideo-connect`
  are all in account `2ada3c6114b6e32dc14f32affd7afafc`, so both service bindings work. Tally is served
  at `tally.iamfatness.us`; Connect never uses its host (binding only).
- **Tally publish trust (accepted risk until platform 9.5).** Publishing uses the shared `PUBLISH_KEYS`;
  any key holder can publish any show slug, so they could set tally for a Connect show. Accepted because
  only the owner holds keys today; platform spec 9.5 (machine tokens scoped to the show's org) closes it.
- **CVP must publish tally under the platform show's slug.** Until platform phase 3, the CVP operator
  sets Settings > Tally show name to the slug by hand.
- Platform person tokens (phase 3) unblock signed-in joins; Connect's `/api/join` and `ConnectAdmin`
  member model already key person members by platform person id.

## Review Focus

1. **An IFB talker's connection drops while the IFB key is latched.** The talent must stop hearing
   them and the feed duck must release within one tick of session removal. Tests in Tasks 1 and 3.
2. **A feed publisher's tab closes or its uplink stalls mid-show.** The feed goes silent and is marked
   not live for every listener within 3 s; nothing stuck, no buzz. Test in Task 3.
3. **The tally source goes silent** (CVP closed, tally Worker stale, relay dropped). Members bound to a
   PIN show "no signal" within 6 s; a red or green edge is never held from stale data. Tests in Tasks 6
   and 7.
4. **An admin changes a member's role mid-show** (removes IFB talk, controller, all-talk or a feed).
   It applies within one config poll; keys on revoked routes are released. Tests in Tasks 1, 2 and 4.
5. **A person is removed from the org or loses the `connect` product while Connect is unreachable.**
   Manage's change still lands; the next Manage call reconciles the crew and the member disappears from
   the show config. Tests in Tasks 4 and 8.

## File structure

```
crates/connect-proto/src/{config.rs,msg.rs,lib.rs}     v2 types: feeds, IFBs, roles view, tally, new messages
crates/connect-mixer/src/{feeds.rs,ifb.rs,keys.rs}     new routes and keys (state.rs, mix.rs, lib.rs modified)
crates/connect-mixer/tests/{isolation.rs,feeds.rs,ifb.rs,prokeys.rs}
crates/connect-server/src/media/{feed.rs,mod.rs,rtc.rs}  second uplink track, liveness, new commands
crates/connect-server/src/tally.rs                     TallySource (Worker WS) + per-session tally state
crates/connect-server/tests/{e2e.rs,control.rs,tally.rs}
crates/connect-testclient/src/lib.rs                   feed track, tone source
services/connect/migrations/0005_manage.sql            platform-keyed shows, roles, feeds, IFBs, overrides
services/connect/src/adminApi.ts                       ConnectAdmin contract types (copied verbatim into Manage)
services/connect/src/rpc.ts                            ConnectAdmin WorkerEntrypoint
services/connect/src/roles.ts                          templates, crew-role defaults, resolve to MemberConfig
services/connect/src/showAdmin.ts                      show writes (replaces src/admin.ts)
services/connect/src/tally.ts                          /internal/shows/:id/tally relay
tests/dev-harness/                                     dev-only Worker: HTTP → ConnectAdmin, fake tally (never deployed)
web/src/ui/{FeedRow.tsx,IfbRow.tsx,TallyEdge.tsx,ProKeys.tsx}, web/src/state/panel.ts, web/src/net/{session.ts,sdp.ts}
tests/e2e-browser/{feeds,ifb,tally,prokeys}.spec.ts
cvp-platform-core:
  services/tally/{worker.mjs,lib/internal.mjs,worker.test.mjs,README.md}
  services/platform/src/connect/{adminApi.ts,crew.ts,routes.ts,sync.ts}
  services/platform/src/pages/{connectShow.ts,servers.ts}
  services/platform/public/{connect-show.js,connect-show-model.js,servers.js,servers-model.js}
  services/platform/migrations/0011_connect_product.sql (if a CHECK names products)
  docs/reference/platform-api.md, docs/reference/panelist-tally.md
```

## Shared interfaces (referenced by tasks)

**connect-proto v2** (same derives and serde attributes as phase 0; additions only):

```rust
pub const PROTOCOL_VERSION: u32 = 2;
pub type FeedId = u16;  // 1..=64
pub type IfbId = u16;   // 1..=32
pub const MAX_FEEDS: usize = 64; pub const MAX_IFBS: usize = 32;
pub const MIN_DUCK_DB: f32 = -40.0; pub const MAX_DUCK_DB: f32 = 0.0; pub const DEFAULT_DUCK_DB: f32 = -12.0;
pub const MAX_TALLY_PIN: u32 = 99_999_999;

pub struct ShowConfig { /* phase 0 fields */ pub feeds: Vec<Feed>, pub ifbs: Vec<Ifb>, pub ifb_duck_db: f32 }
pub struct Feed { pub id: FeedId, pub name: String, pub color: String, pub publisher: MemberId }
pub struct Ifb { pub id: IfbId, pub name: String, pub talent: MemberId }
pub struct MemberConfig { /* phase 0 fields */ pub role: Option<String>, pub feeds: Vec<FeedAssign>,
                          pub ifb_talk: Vec<IfbId>, pub controller: bool, pub all_talk: bool, pub tally_pin: Option<u32> }
pub struct FeedAssign { pub feed: FeedId, pub level_db: f32, pub pan: f32 }
// ConfigError gains: FeedId, DuplicateFeedId, TooManyFeeds, MissingFeed, IfbId, DuplicateIfbId,
// TooManyIfbs, MissingIfb, MissingMember (feed publisher / IFB talent), Duck, TallyPin.

pub enum ClientMsg { /* phase 0 */,
  FeedListen { feed: FeedId, on: bool, level_db: f32, pan: f32 },
  FeedPublish { feed: FeedId, on: bool },
  IfbKey { ifb: IfbId, action: KeyAction },
  AllTalk { action: KeyAction },
  CallSignal { channel: ChannelId },
  MicKill { session: SessionId },
}
pub struct FeedView { pub id: FeedId, pub name: String, pub color: String, pub listen: bool,
                      pub level_db: f32, pub pan: f32, pub publish: bool /* may publish */ }
pub struct IfbView { pub id: IfbId, pub name: String, pub talent: String /* member name */ }
pub struct ShowView { /* name, channels */ pub feeds: Vec<FeedView>, pub ifbs: Vec<IfbView> /* may key */,
                      pub role: Option<String>, pub controller: bool, pub all_talk: bool, pub tally: bool /* bound */ }
pub enum Reply { Channel { channel: ChannelId, from: SessionId }, Call { call: CallId, from: SessionId } }
pub enum TallyState { Program, Preview, Clear, NoSignal }
pub enum ErrorCode { /* phase 0 */, Busy, RateLimited }
pub enum ServerMsg { /* phase 0, with */
  Talking { channels: Vec<(ChannelId, Vec<SessionId>)>, ifbs: Vec<(IfbId, Vec<SessionId>)> },
  FeedState { live: Vec<FeedId> },              // feeds with a publishing session, on change
  CallSignal { channel: ChannelId, from: SessionId },
  MicKilled { session: SessionId, by: SessionId }, // to every session (roster log)
  ReplyTarget { target: Option<Reply> },        // on change, at most 10 Hz
  Tally { state: Option<TallyState> },          // None = not bound; on change
}
```

**ConnectAdmin RPC** (`services/connect/src/adminApi.ts`, copied verbatim into
`cvp-platform-core/services/platform/src/connect/adminApi.ts` with a header naming the source commit;
re-copy, never edit). The file is **self-contained: it imports nothing**. It declares inline TS mirrors of
`Channel`, `Assign`, `Feed`, `Ifb`, `FeedAssign` and `MemberConfig` (same field names and types as the
proto v2 bindings; a Connect test asserts they stay assignable both ways) and `ServersView`, typed from
`services/connect/src/alloc/servers.ts` `listNodes`: `{ settings: {max_nodes, capacity, spare_per_region};
nodes_counted: number; nodes: NodeView[]; alerts: {region, kind, at, detail}[] }`, with `NodeView` carrying
every field `listNodes` returns (id, region, name, instance_id, state, state_since, keep_on, flag,
public_ip, shows, unplaced_sessions, slots {used, place_limit, cap}, health {last_report_age_s,
overruns_per_min, cpu}, hours_month, cost_month_usd).

```ts
export type CrewRole = "td" | "a1" | "a2" | "gfx" | "producer";
export type Caller = { person_id: string; org_id: string; org_role: "owner" | "admin" | "member";
                       platform_roles: string[]; acting: boolean };
export type PlatformShow = { id: string; org_id: string; name: string; slug: string; archived: boolean };
export type CrewMember = { person_id: string; name: string; crew_role: CrewRole | null };
export type RoleId = "producer" | "director" | "td" | "camera" | "talent" | "a1" | "stage";
export type RoleTemplate = { id: RoleId; assigns: Assign[]; feeds: "all" | FeedAssign[];
                             ifbs: "all" | number[]; controller: boolean; all_talk: boolean };
export type MemberSettings = { member: string; role: RoleId | null; overrides: { assigns: Assign[];
  feeds: FeedAssign[]; ifbs: { ifb: number; allow: boolean }[]; controller: boolean | null; all_talk: boolean | null };
  tally_pin: number | null };
export type ShowSettings = { region: string; guest_slots: number; starts_at: number | null;
                             ends_at: number | null; ifb_duck_db: number };
export type AdminShow = { enabled: boolean; version: number; settings: ShowSettings; channels: Channel[];
  roles: RoleTemplate[]; members: (MemberSettings & { kind: "person" | "guest_link"; person: string | null;
  name: string; effective: MemberConfig })[]; feeds: Feed[]; ifbs: Ifb[];
  links: { id: string; member: string; expires_at: number; max_uses: number; uses: number; revoked: boolean }[];
  live: { state: "idle" | "starting" | "ready" | "at_capacity"; sessions: number } };
export type RpcResult<T> = { ok: true; value: T } | { ok: false; status: 400 | 403 | 404 | 409 | 503; error: string };

// class ConnectAdmin extends WorkerEntrypoint<Env> — every org method first reconciles `show`
// (name, slug, archived) and `crew`, then checks: caller.org_id === show.org_id, org_role is owner or
// admin, and a stored show's org equals show.org_id (a show never changes org) -> else 403.
getShow(c: Caller, show: PlatformShow, crew: CrewMember[]): Promise<RpcResult<AdminShow>>;
enableShow(c, show, crew, s: ShowSettings): Promise<RpcResult<AdminShow>>;   // seeds channels + roles
putSettings(c, show, crew, s: ShowSettings): Promise<RpcResult<AdminShow>>;
putChannels(c, show, crew, channels: Channel[]): Promise<RpcResult<AdminShow>>;
putRole(c, show, crew, role: RoleTemplate): Promise<RpcResult<AdminShow>>;
putMember(c, show, crew, m: MemberSettings): Promise<RpcResult<AdminShow>>;
addGuest(c, show, crew, g: { name: string; role: RoleId | null }): Promise<RpcResult<AdminShow>>;
removeGuest(c, show, crew, member: string): Promise<RpcResult<AdminShow>>;
putFeeds(c, show, crew, feeds: Feed[]): Promise<RpcResult<AdminShow>>;
putIfbs(c, show, crew, ifbs: Ifb[]): Promise<RpcResult<AdminShow>>;
createLink(c, show, crew, l: { member: string; expires_at: number; max_uses: number }): Promise<RpcResult<{ id: string; url: string }>>;
revokeLink(c, show, crew, link: string): Promise<RpcResult<AdminShow>>;
startShow(c, show, crew): Promise<RpcResult<AdminShow>>;
syncCrew(c, show, crew): Promise<RpcResult<null>>;
// platform admin only (caller.platform_roles includes "platform_admin", acting irrelevant) -> else 403
listNodes(c): Promise<RpcResult<ServersView>>;      // the phase 0 GET /api/admin/nodes body, typed
nodeAction(c, node: string, action: "start" | "stop" | "keep_on" | "keep_off" | "forget"): Promise<RpcResult<{ state?: string; keep_on?: boolean }>>;
putFleetSettings(c, s: { max_nodes?: number; capacity?: number; spare_per_region?: number }): Promise<RpcResult<{ max_nodes: number; capacity: number | null; spare_per_region: number }>>;
```

Bindings: Manage `"services": [{ "binding": "CONNECT", "service": "corevideo-connect", "entrypoint": "ConnectAdmin" }]`;
Connect `"services": [{ "binding": "TALLY", "service": "corevideo-tally", "entrypoint": "TallyInternal" }]`.

**Tally internal stream** (tally service, binding-only): `TallyInternal.fetch` serves
`GET /<show>/watch-all` (WebSocket) and `GET /<show>/snapshot` (JSON). Each message / body:
`{"v":1,"status":"live"|"no-core"|"no-meeting"|"off"|"stale"|"no-show","program":number[],"preview":number[],"known":number[],"ageMs":number}`,
sent on connect, on every change and on every heartbeat or stale transition. At most 16 internal
sockets per show (separate from the 200 page sockets; the 17th gets 429). The public default
`fetch` never serves these paths. Connect relays it unchanged at `GET /internal/shows/:id/tally`
(WebSocket, node secret, placed shows only); the fixture `tests/fixtures/tally-watch-all.json` (one
message per status) is committed in both repos.

**Node tally rule:** a session whose member has `tally_pin = p` gets `Tally { state }` where state is
`NoSignal` unless the last message is under 6 s old and `status == "live"` and `p` is in `known`;
then `Program` if `p` in `program`, else `Preview` if in `preview`, else `Clear`. `tally_pin = None`
→ `Tally { state: None }` once at join.

## Execution

Per platform spec 12.1. "Most capable model" = Fable 5.1 today; the executor confirms it is still the
strongest before starting.

| Task | Repo | PR | Method | Builds | Reviews |
|---|---|---|---|---|---|
| 1 Protocol v2, feeds and IFB in the mixer | Connect | A | Subagent (isolation is zero-tolerance) | Opus | per-task Fable |
| 2 Pro keys in the mixer | Connect | A | Subagent | Opus | per-task Fable |
| 3 Node: feed track, new messages, e2e gates | Connect | B | Subagent, concurrency | Opus | per-task Fable |
| 4 Worker: Manage-owned show model, ConnectAdmin, admin key removal, dev harness | Connect | C | Subagent, security-critical | Opus | per-task Fable, briefed to attack |
| 5 Tally internal stream | cvp-platform-core | P1 | Subagent | Opus | per-task Fable (concurrency, tenant data) |
| 6 Tally relay and node tally | Connect | D | Subagent, time-dependent | Opus | per-task Fable |
| 7 Web panel additions | Connect | E | Subagent with impeccable | Opus | impeccable design review + comms-domain check + per-task Sonnet |
| 8 Manage: product, binding, API routes, crew sync | cvp-platform-core | P2 | Subagent, security-critical | Opus | per-task Fable, briefed to attack |
| 9 Manage UI: show Intercom page, Servers page | cvp-platform-core | P3 | Subagent with impeccable | Opus | impeccable design review + comms-domain check + per-task Sonnet |
| 10 Deploy and live proof | all | — | **Native only** | session | **owner yes** for every deploy and AWS change; owner reviews screenshots first |

Run order: A (1, 2) → B (3) → C (4) → D (6) → E (7) → P2 (8) → P3 (9) → 10. P1 (5) may run any
time before D merges (other repo, independent PR). Whole-branch review on the most capable model
before each merge. Each PR updates `CLAUDE.md`/`README.md` (Connect) or the platform docs it touches
in the same change.

---

### Task 1: Protocol v2, feeds and IFB in the mixer

**Files:**
- Modify: `crates/connect-proto/src/{config.rs,msg.rs,lib.rs}`, `crates/connect-proto/tests/roundtrip.rs`
- Create: `crates/connect-mixer/src/{feeds.rs,ifb.rs}`; modify `src/{lib.rs,state.rs,mix.rs}`
- Test: `crates/connect-mixer/tests/{feeds.rs,ifb.rs,isolation.rs,config_change.rs}`
- Generated: `web/src/protocol/*.ts` (`cargo test -p connect-proto --features export-ts`)

**Interfaces:**
- Consumes: phase 0 `Mixer`.
- Produces: every connect-proto v2 item in Shared interfaces; on `Mixer`:

```rust
pub fn mix(&mut self, voice: &HashMap<SessionId, [f32; FRAME]>, feeds: &HashMap<SessionId, [f32; FRAME]>,
           out: &mut HashMap<SessionId, [f32; 2 * FRAME]>);
pub fn feed_publish(&mut self, s: SessionId, feed: FeedId, on: bool) -> Result<(), MixError>; // NotPermitted unless s's member is the feed's publisher; Busy if another session publishes it
pub fn feed_listen(&mut self, s: SessionId, feed: FeedId, on: bool, level_db: f32, pan: f32) -> Result<(), MixError>; // NotPermitted without a FeedAssign; level clamped -60..=6 (NaN = assign), pan clamped -1..=1 (NaN = assign)
pub fn feed_publishers(&self) -> Vec<(FeedId, SessionId)>;   // sorted by feed
pub fn ifb_key(&mut self, s: SessionId, ifb: IfbId, a: KeyAction) -> Result<(), MixError>; // NotPermitted unless ifb in member.ifb_talk
pub fn talking(&self) -> TalkingNow;  // pub struct TalkingNow { pub channels: Vec<(ChannelId, Vec<SessionId>)>, pub ifbs: Vec<(IfbId, Vec<SessionId>)> }
// MixError gains Busy.
```

Rules the tests pin (spec 6-7):

- **Feed route:** listener `L` hears feed `f` iff `L`'s member has a `FeedAssign` for `f`, `L` listens
  to it, a session `P` publishes `f`, and `P` is not self (same session or same person). Gain
  `10^(level/20)`, pan as channels. A feed is summed after voice, before the limiter.
- **IFB route:** `L` hears talker `T` through IFB `i` iff `L`'s member is `i.talent`, `T`'s member has
  `i` in `ifb_talk`, `T`'s IFB key for `i` is down or latched, and `T` is not self. It is a 0 dB,
  centre route under the loudest-route rule (same as a call route).
- **Duck:** while any permitted session keys any IFB whose talent is `L`'s member, every feed `L` hears
  is multiplied by `10^(ifb_duck_db/20)`; the per-listener duck gain moves linearly from its previous
  value to the target across the 480 samples of one tick.
- `apply_config`: IFB keys and feed listens lost with their permission are dropped (not suspended);
  a publisher whose member is no longer the feed's publisher stops publishing; new `FeedAssign`s start
  listening at the assign level, as channels do.
- `remove_session` releases IFB keys and feed publishing.
- `validate` rejects the ConfigError cases in Shared interfaces; a talent or publisher member id that
  is not in `members` is `MissingMember`.

- [ ] **Step 1: Failing proto tests** in `roundtrip.rs`: `v2_messages_roundtrip` (one value of each
  new ClientMsg and ServerMsg variant); `talking_json_shape` (`{"type":"talking","channels":[[1,[2]]],"ifbs":[[1,[3]]]}`);
  `validate_rejects_feed_0_65_and_65_feeds`; `validate_rejects_ifb_0_33_and_33_ifbs`;
  `validate_rejects_missing_feed_ifb_publisher_and_talent`; `validate_rejects_duck_above_0_or_below_minus_40`;
  `validate_rejects_tally_pin_over_99999999`; `protocol_version_is_2`; `ts_bindings_are_current`.
- [ ] **Step 2: Failing isolation proptest** (`isolation.rs`): extend the phase 0 generator with up to 4
  feeds, 3 IFBs, random `FeedAssign`s, `ifb_talk`, IFB keys, feed listens and publishers. For each
  voice talker alone assert `heard == reference_hears(..)` where `reference_hears` now includes the IFB
  rule; then for each publishing session alone (feed input `[0.25; FRAME]`, no voice) assert
  `heard == reference_hears_feed(..)`. Both references are written plainly from the rules above. 10,000
  cases. `reference_hears_feed` returns the expected gain (assign level, times the settled duck gain
  when an IFB to that listener is keyed), and the mixer runs **two** ticks before the comparison so the
  one-tick duck ramp has settled; heard pairs compare the output peak to `0.25 * gain` (±1e-4), others
  must stay below 1e-6.
- [ ] **Step 3: Failing behaviour tests:** `feeds.rs`: `feed_only_assigned_listeners_hear`;
  `publisher_never_hears_own_feed_even_when_assigned`; `second_publisher_gets_busy`;
  `non_publisher_member_not_permitted`; `feed_level_and_pan_per_listener` (L1 -6 dB full left, L2 0 dB
  centre → L1 left = 0.25·0.5012 ±1e-4, right 0; L2 both 0.25); `config_change_revokes_feed_listen_and_publish`.
  `ifb.rs`: `ifb_talent_hears_keyed_talker`; `ifb_without_permission_not_permitted`;
  `ifb_ducks_talent_feeds_by_12_db` (feed 0.25 at 0 dB; after one tick with the IFB keyed, the last
  sample of the next tick = 0.25·10^(-12/20) ±1e-4; first-tick samples are monotone between the two);
  `duck_releases_over_one_tick_after_key_up`; `ifb_does_not_duck_other_listeners`;
  `remove_ifb_talker_releases_duck_next_tick` (Review Focus 1); `ifb_route_counts_once_with_channel_route`
  (T on a 0 dB channel L listens to and on L's IFB → L output = 0.25); `config_change_revokes_ifb_talk_while_keyed`
  (Review Focus 4).
- [ ] **Step 4: Run** `cargo test -p connect-proto -p connect-mixer` — fails.
- [ ] **Step 5: Implement** the proto types and the mixer rules. `Show::build` flattens feeds into a
  `u64` mask per member (bit `id-1`) with level/pan arrays, IFB permissions into a `u32` mask; the
  per-listener duck state lives on `Session`. Keep `mix` allocation-free once warm.
- [ ] **Step 6: Run** — passes, including `tests/alloc.rs` (now with feeds and an IFB keyed) and the
  10,000-case proptest. **Bench** `benches/mix.rs` with 8 feeds and 2 IFBs added: still under 1 ms;
  record the number in the PR.
- [ ] **Step 7: Commit** `feat(mixer): program feeds and IFB with ducking (protocol v2)`.

### Task 2: Pro keys in the mixer (all-talk, mic kill, reply target, call signal)

**Files:**
- Create: `crates/connect-mixer/src/keys.rs`; modify `src/{lib.rs,state.rs,mix.rs}`
- Test: `crates/connect-mixer/tests/prokeys.rs`, `tests/isolation.rs`

**Interfaces:**
- Consumes: Task 1 `Mixer`.
- Produces:

```rust
pub fn all_talk(&mut self, s: SessionId, a: KeyAction) -> Result<(), MixError>;   // NotPermitted unless member.all_talk
pub fn mic_kill(&mut self, by: SessionId, target: SessionId) -> Result<(), MixError>; // NotPermitted unless by's member.controller, and target is not self
pub fn is_killed(&self, s: SessionId) -> bool;
pub fn call_signal(&self, s: SessionId, ch: ChannelId) -> Result<Vec<SessionId>, MixError>; // NotPermitted without talk on ch; recipients sorted
pub fn reply_target(&self, s: SessionId) -> Option<Reply>;
```

Rules (spec 7):

- **All-talk:** while down or latched, the session talks on every channel its member may talk on; it
  appears in `talking().channels` on each. Revoking `all_talk` in config drops it.
- **Mic kill:** clears the target's channel keys (down and latched), all-talk, IFB keys and call keys,
  and sets `killed`; while killed `is_transmitting` is false. Any `Down` or `Latch` from the target
  (channel, all-talk, IFB) or `CallKey { down: true }` clears `killed` and applies. A killed session
  stays connected and keeps listening and publishing feeds.
- **Call signal recipients:** every other session whose member has listen permission on `ch`
  (whether it listens right now or not), excluding the sender's other devices.
- **Reply target:** updated in `mix` each tick for listener `L`: among talkers routed to `L` this
  tick through a channel `L`'s member may talk on, the loudest such route gives
  `Reply::Channel { channel, from }`; an active call carrying the talker's voice gives
  `Reply::Call { call, from }` (call beats channel only when strictly louder, as in phase 0). The target
  persists after the talker stops; a `Call` target is cleared when that call ends; a `Channel` target
  is cleared when `L` loses talk on that channel.

- [ ] **Step 1: Failing tests** (`prokeys.rs`): `all_talk_talks_on_every_talk_channel_only`;
  `all_talk_not_permitted_without_flag`; `mic_kill_drops_latched_and_silences`;
  `mic_kill_by_non_controller_not_permitted`; `mic_kill_self_not_permitted`;
  `killed_session_resumes_on_next_key_down`; `killed_session_not_in_talking`; `killed_session_still_hears_and_publishes_feed`;
  `mic_kill_ends_call_key_not_call`; `call_signal_recipients_have_listen_permission_even_if_off`;
  `call_signal_without_talk_not_permitted`; `reply_target_is_last_talkable_channel`;
  `reply_target_ignores_listen_only_channel`; `reply_target_call_cleared_when_call_ends`;
  `reply_target_cleared_when_talk_revoked`; `config_change_revokes_all_talk_and_controller` (Review
  Focus 4). Extend the isolation proptest with random all-talk keys and kills (reference: all-talk adds
  every permitted talk channel; a killed session never transmits).
- [ ] **Step 2: Run** `cargo test -p connect-mixer` — fails.
- [ ] **Step 3: Implement** in `keys.rs`; reply tracking inside the existing per-listener route loop
  (no extra pass, no allocation).
- [ ] **Step 4: Run** — passes; alloc test and bench unchanged in budget.
- [ ] **Step 5: Commit** `feat(mixer): all-talk, remote mic kill, reply target, call signal`. Open PR A
  (Tasks 1-2), per-task Fable reviews, whole-branch review, merge.

### Task 3: Node: feed track, new messages, liveness and e2e gates

**Files:**
- Create: `crates/connect-server/src/media/feed.rs`
- Modify: `crates/connect-server/src/media/{mod.rs,rtc.rs}`, `src/{control.rs,session.rs}`,
  `crates/connect-testclient/src/lib.rs`
- Test: `crates/connect-server/tests/{control.rs,e2e.rs}`

**Interfaces:**
- Consumes: Tasks 1-2 mixer API; proto v2.
- Produces:
  - `accept_offer` accepts one or two audio m-lines: the first (by SDP order) is voice, the second is
    the feed uplink (answered `recvonly`). Each has its own jitter buffer and decoder, created only while
    needed (decode a feed input only while its session publishes).
  - Control: every new `ClientMsg` maps to its mixer call; errors map `NotPermitted`/`Busy` to
    `Error { code }`; `CallSignal` beyond one per 3 s per member (R27) → `Error { code: RateLimited }`.
    `CallSignal` and `MicKilled` are sent to recipients (MicKilled to every session); `FeedState` and
    `ReplyTarget` on change; `Talking` carries `ifbs`; all rate limits as `Talking` (10 Hz, on change).
  - Liveness: a publishing session with no feed RTP for 3 s stops publishing (`feed_publish(.., false)`,
    `FeedState` to all); the session itself stays.
  - `TestClient` gains `join_with_feed(ws, token)`, `start_feed_probe(p: SignalParams) -> Vec<Instant>`,
    `start_feed_tone(hz: f32, dbfs: f32)`, `stop_feed()`.

- [ ] **Step 1: Failing control tests:** `hello_v1_gets_bad_version`; `offer_with_two_audio_mlines_accepted`;
  `feed_publish_by_non_publisher_not_permitted`; `call_signal_reaches_listen_permitted_only`;
  `call_signal_rate_limited_3s`; `mic_kill_broadcast_and_target_keys_released`;
  `reply_target_sent_on_change`; `feed_state_on_publish_and_stop`;
  `feed_stall_3s_turns_feed_off_session_stays` (Review Focus 2);
  `killed_session_is_not_transmitting_so_liveness_never_removes_it` (killed, no RTP for 5 s, still connected); `ws_close_releases_ifb_key_and_duck`
  (Review Focus 1: talent's `Talking.ifbs` empties within 500 ms).
- [ ] **Step 2: Failing e2e gates** (`e2e.rs`, same zero-tolerance rules as phase 0):
  `feed_isolation_through_codec` (P publishes chirp; B assigned hears ≥ 90%; C unassigned and P
  itself detect 0 and stay below -60 dBFS RMS); `ifb_isolation_through_codec` (producer A keys IFB to
  talent T: T hears ≥ 90%, every other member 0); `ifb_ducks_feed_through_codec` (feed tone 1 kHz at
  -18 dBFS; T's tone RMS falls 12 ± 1.5 dB while A's IFB key is down and recovers within 50 ms of key
  up); `all_talk_heard_on_each_channel`; `mic_kill_silences_latched_talker` (A latched on 1, controller
  kills A → B detects nothing after the kill + 20 ms).
- [ ] **Step 3: Run** `cargo test -p connect-server` — fails.
- [ ] **Step 4: Implement.** Feed decode uses the phase 0 jitter buffer type; the feed input map is
  filled only for publishing sessions; `mix` gets both maps.
- [ ] **Step 5: Run** `cargo test --workspace` — passes on ubuntu and windows CI (macOS advisory).
- [ ] **Step 6: Commit** `feat(server): feed uplink, IFB, pro keys and their e2e gates`; update
  `CLAUDE.md` (layout, new gates). PR B; per-task Fable review; merge.

### Task 4: Worker: Manage-owned show model, ConnectAdmin RPC, admin key removal, dev harness

**Files:**
- Create: `services/connect/migrations/0005_manage.sql`, `services/connect/src/{adminApi.ts,rpc.ts,roles.ts,showAdmin.ts}`,
  `tests/dev-harness/{wrangler.jsonc,src/index.ts,package.json}`
- Modify: `services/connect/src/{index.ts,db.ts,validate.ts,join.ts,guest.ts,internal.ts}`,
  `services/connect/src/alloc/servers.ts` (return typed values for RPC instead of Responses),
  `services/connect/wrangler.jsonc` (remove `ADMIN_KEY` from `secrets.required`; add the `TALLY`
  service binding; var `TALLY_DEV_URL: ""`), `tests/e2e-browser/seed.ts` (seeds through the harness), `.dev.vars.example`,
  `CLAUDE.md`, `README.md`
- Delete: `services/connect/src/admin.ts`, every `/api/admin/*` route, the admin CLI
  (`services/connect/scripts/`; local seeding is the harness, `connect-load setup|teardown` take
  `--harness`)
- Re-copy: `services/connect/src/platform-verify/` from cvp-platform-core after Task 8 changes
  `PERSON_PRODUCTS` (Task 8 Step 6 does the re-copy PR if Task 4 merged first)
- Test: `services/connect/test/{rpc.test.ts,roles.test.ts,showAdmin.test.ts,harness.test.ts}`; update
  `join.test.ts`, `guest.test.ts`, `admin.test.ts` (deleted; its config-write cases move to `showAdmin.test.ts`)

**Interfaces:**
- Consumes: proto v2 TS bindings (Task 1); the phase 0 capacity manager (`placeChecked`, allocator).
- Produces: `ConnectAdmin` exactly as in Shared interfaces; `export function resolveMember(m: MemberRow,
  role: RoleTemplate | null, o: Overrides, show: { feeds: Feed[]; ifbs: Ifb[] }): MemberConfig` in
  `roles.ts`; `export function defaultRole(crew: CrewRole | null): RoleId | null`; `export const
  SEED_CHANNELS`, `export const SEED_ROLES: RoleTemplate[]`; `GET /internal/shows/:id/config` now
  returns the resolved v2 `ShowConfig`.

D1 (`0005_manage.sql`): deletes all phase 0 show data (`guest_rejoins`, `guest_links`, `assigns`,
`members`, `channels`, ended `placements`, `shows`). D1 migrations cannot branch, so the migration does
not check for live placements; Task 10's hard gate guarantees there are none when it runs.
`shows` adds `slug TEXT NOT NULL`, `archived INTEGER NOT NULL DEFAULT 0`, `ifb_duck_db REAL NOT NULL
DEFAULT -12 CHECK (ifb_duck_db BETWEEN -40 AND 0)`. `members` adds `role TEXT`, `tally_pin INTEGER`,
`controller INTEGER` (NULL = role's), `all_talk INTEGER`, `gone_at INTEGER` (crew reconcile, below). New: `roles(show_id, id, controller, all_talk,
feeds_all, ifbs_all)`, `role_assigns`, `role_feeds`, `role_ifbs`, `feeds(show_id, id, name, color,
publisher)`, `member_feeds` (overrides), `member_ifbs(show_id, member_id, ifb_id, allow)`,
`ifbs(show_id, id, name, talent)`. Existing `assigns` become per-member overrides: an override row for
a channel replaces the role's assign on it; `talk = 0, listen = 0` removes it.

Seeds on `enableShow`: channels 1 Production `#e8606f`, 2 Cameras `#d9a326`, 3 Audio `#5bbd6a`,
4 Stage `#1fbf9f`. Roles (TL = talk+listen, L = listen; levels 0 dB, pan 0; `feeds: "all"` unless
noted; seven roles): Producer ch1 TL, 2 L, 3 L, 4 TL, `ifbs: "all"`, controller, all_talk; Director
ch1 TL, 2 TL, 3 L, 4 L, `ifbs: "all"`, controller, all_talk (pick-only: no crew role maps to it); TD ch1 TL, 2 TL, 3 L,
controller; Camera ch2 TL, 1 L, `feeds: []`; Talent no channels; A1 ch1 TL, 3 TL, 2 L; Stage ch1 TL,
4 TL, 2 L.

**Crew reconcile never cuts audio (never on air).** A person missing from `crew` is marked gone
(`gone_at = now`): signed-in joins refuse them (403) and Manage hides them, but while the show has a live
placement they stay in `ShowConfig`, so a connected session is never dropped. They are purged (member,
overrides, assigns) when the show's placement ends, or at once when no placement is live. A person who
returns before the purge has `gone_at` cleared and keeps their settings.

**Tests and local dev without the tally Worker.** `services/connect/vitest.config.ts` defines an
auxiliary worker named `corevideo-tally` exporting a `TallyInternal` stub entrypoint (serves the fixture
messages), so the `TALLY` binding resolves in vitest. Under `wrangler dev` the `TALLY` binding is
expected to stay unresolved; local dev and Playwright use `TALLY_DEV_URL` (the dev harness).

- [ ] **Step 1: Failing tests:**
  - `roles.test.ts`: `default_role_maps_crew_roles` (producer→producer, td→td, a1→a1, a2→a1,
    gfx→camera, null→null); `override_replaces_role_assign_per_channel`; `override_talk_listen_off_removes`;
    `feeds_all_includes_feeds_added_later`; `ifbs_all_includes_ifbs_added_later`;
    `member_override_controller_beats_role`; `resolved_config_passes_validate`.
  - `rpc.test.ts`: `rpc_refuses_member_role_403`; `rpc_refuses_other_org_caller_403`;
    `rpc_refuses_org_change_of_stored_show_403`; `acting_platform_admin_as_admin_allowed`;
    `servers_rpc_requires_platform_admin`; `get_show_disabled_until_enabled`;
    `enable_seeds_channels_and_seven_roles`; `crew_reconcile_adds_with_default_role_and_removes_gone`
    (Review Focus 5: with no live placement a person missing from `crew` is deleted with its overrides;
    a person who returns later gets the default role again); `crew_removal_never_drops_live_session`
    (live placement: the gone member stays in the node config and its session keeps hearing, a signed-in
    join for it gets 403, `getShow` omits it; after the placement ends it is purged);
    `rpc_entrypoint_has_no_fetch` (`ConnectAdmin` defines no `fetch`: no HTTP surface);
    `rpc_other_org_error_body_has_no_show_data` (the 403 is exactly `{ok:false,status:403,error:"forbidden"}`);
    `admin_api_imports_nothing` (the source of `adminApi.ts` has no `import`);
    `admin_api_mirrors_proto_types` (type-level: each mirror assignable to and from the generated binding); `show_meta_follows_platform_name_slug_archived`;
    `archived_show_refuses_guest_join_404`; `put_member_bumps_version_and_config_poll_sees_it`
    (Review Focus 4); `create_link_url_in_fragment_code_hash_only_stored`; `start_show_places`.
  - `harness.test.ts`: `admin_routes_are_gone` (every phase 0 `/api/admin/*` path → 404);
    `admin_key_not_required` (wrangler.jsonc `secrets.required` has no `ADMIN_KEY`);
    `tally_dev_url_empty_in_wrangler_jsonc`; `harness_config_never_deployable` (harness
    `wrangler.jsonc`: no `routes`, `workers_dev: false`, name ends `-dev-harness`).
  - `join.test.ts`: `signed_in_join_requires_connect_product` (fixture token without `connect` → 403).
    Only the negative case here; the positive case and the finished product check land with the Task 8
    Step 6 re-copy, when the vendored `PERSON_PRODUCTS` knows `connect`.
- [ ] **Step 2: Run** `npm test -w services/connect` — fails.
- [ ] **Step 3: Implement.** `rpc.ts` exports `class ConnectAdmin extends WorkerEntrypoint<Env>` from
  `src/index.ts`; each method validates its arguments with the `validate.ts` parsers (RPC arguments are
  untrusted input), then goes through the version-guarded `configWrite` path. The dev harness
  (`corevideo-connect-dev-harness`) binds `{ service: "corevideo-connect", entrypoint: "ConnectAdmin" }`
  and serves `POST /rpc/:method {caller, args}` for an allowlist of method names, plus the fake tally
  (Task 6); the seed runs Connect and the harness as two `wrangler dev` sessions sharing a dev
  registry private to the run (`WRANGLER_REGISTRY_PATH`), so Connect keeps its own port (a single
  multi-config session exposes only its first Worker).
- [ ] **Step 4: Run** — passes; `npm run typecheck`; Playwright suite green through the harness seed.
- [ ] **Step 5: Commit** `feat(worker): Manage-owned show model and ConnectAdmin RPC; delete admin key`.
  PR C with a per-task adversarial review on the most capable model, briefed to reach another org's
  show, change a show's org, or keep any admin path reachable over HTTP.

### Task 5: Tally internal stream (cvp-platform-core `services/tally`)

Branch from fresh `origin/main` in cvp-platform-core; follow its `CLAUDE.md` and `AGENTS.md`.

- [ ] **Step 0 (before any cvp-platform-core PR; its AGENTS.md §1 and §4):** open the GitHub issue
  "Connect phase 1: Manage Intercom page, Servers page, tally internal stream" (label `backlog`) and add
  its row to `docs/BACKLOG.md` (in the P1 PR; the owner ranks it). PRs P1, P2 and P3 each cite the issue.

**Files:**
- Create: `services/tally/lib/internal.mjs`, `services/tally/test-fixtures/tally-watch-all.json`
- Modify: `services/tally/worker.mjs` (export `TallyInternal`; `TallyShow` gains internal sockets),
  `docs/BACKLOG.md` (Step 0 row),
  `services/tally/worker.test.mjs`, `services/tally/README.md`, `docs/reference/panelist-tally.md`
- Test: `services/tally/worker.test.mjs`

**Interfaces:**
- Consumes: the existing `TallyShow` state (last publish, heartbeat, stale alarm).
- Produces: the "Tally internal stream" contract in Shared interfaces:
  `export class TallyInternal extends WorkerEntrypoint { fetch(req) }`.

- [ ] **Step 1: Failing tests:** `internal_watch_all_sends_full_lists_on_connect`;
  `internal_sends_on_change_and_heartbeat`; `internal_sends_stale_after_5s`;
  `internal_off_status_passed_through`; `internal_socket_cap_16_then_429`;
  `internal_cap_separate_from_page_cap`; `public_fetch_404s_watch_all_and_snapshot`;
  `snapshot_matches_fixture_shapes` (each fixture message validates against the same schema the
  Worker emits); `show_name_rule_unchanged` (`[A-Za-z0-9_-]{1,64}`).
- [ ] **Step 2: Run** `npx vitest run services/tally` — fails.
- [ ] **Step 3: Implement.** `wrangler deploy --dry-run --outdir ../../artifacts/tally-dry` must accept
  the named entrypoint export (the file's "only the handler and the DO class" comment is about plain
  exports; update it).
- [ ] **Step 4: Run** — passes; dry run builds.
- [ ] **Step 5: Commit** `feat(tally): binding-only show-wide stream for CoreVideo Connect`; PR P1 in
  cvp-platform-core, per-task Fable review, merge. Copy the fixture to Connect's
  `tests/fixtures/tally-watch-all.json` in Task 6.

### Task 6: Tally relay (Worker) and node tally

**Files:**
- Create: `services/connect/src/tally.ts`, `crates/connect-server/src/tally.rs`,
  `tests/fixtures/tally-watch-all.json` (copied from Task 5)
- Modify: `services/connect/src/index.ts`, `crates/connect-server/src/{lib.rs,main.rs,media/mod.rs}`,
  `crates/connect-server/Cargo.toml` (tokio-tungstenite with rustls from dev- to normal dependency),
  `tests/dev-harness/src/index.ts` (fake tally: `GET /tally/:slug/watch-all`, `POST /tally/:slug/publish`, a Durable Object)
- Test: `services/connect/test/tally.test.ts`, `crates/connect-server/tests/tally.rs`

**Interfaces:**
- Consumes: Task 5 contract and fixture; Task 4 `shows.slug`, `members.tally_pin`; the node secret
  check `requireShowReader`.
- Produces:
  - `GET /internal/shows/:id/tally` (WebSocket upgrade only; node secret for a show placed on that node,
    static secret in static mode; `404` for an unknown show, `409` for an archived show). Relays
    `env.TALLY.fetch("https://tally.internal/<slug>/watch-all")`, or `TALLY_DEV_URL` when it is set and
    `ALLOW_TEST_KEY === "1"` (otherwise a set `TALLY_DEV_URL` answers 500 misconfigured).
  - Rust: `#[async_trait] pub trait TallySource: Send + Sync { async fn watch(&self, show: &ShowId) -> Result<tokio::sync::watch::Receiver<Option<TallyFeed>>>; }`,
    `pub struct TallyFeed { pub status: String, pub program: Vec<u32>, pub preview: Vec<u32>, pub known: Vec<u32>, pub at: Instant }`,
    `HttpTallySource` (WebSocket to the Worker, reconnect backoff 0.5, 1, 2, 4, 5 s) and
    `StaticTallySource` (tests: `publish(show, TallyFeed)`, `silence(show)`).
    `pub fn tally_state(feed: Option<&TallyFeed>, pin: u32, now: Instant) -> TallyState` (the node
    tally rule). The show's media thread re-evaluates every session at most every 100 ms and on each
    feed message, and sends `Tally` only on change. The node subscribes only while a member of the
    show has a `tally_pin`.

- [ ] **Step 1: Failing tests:** Worker: `tally_relay_requires_node_secret_for_placed_show`;
  `tally_relay_unknown_show_404`; `tally_relay_uses_slug`; `tally_dev_url_refused_without_test_key`;
  `tally_relay_passes_fixture_messages_unchanged` (dev harness fake as upstream). Node
  (`tests/tally.rs`): `tally_state_rule` (table over the fixture: live+program → Program, live+preview
  → Preview, live+neither → Clear, unknown pin → NoSignal, stale/off/no-core/no-meeting/no-show →
  NoSignal, message 6 s old → NoSignal); `unbound_member_gets_none_once`;
  `tally_sent_only_on_change`; `source_silent_6s_goes_no_signal` (Review Focus 3);
  `reconnect_after_relay_drop_resumes_states`; `pin_change_in_config_applies_within_poll`;
  `node_subscribes_to_tally_only_with_a_bound_pin` (no relay connection until a member has a PIN; closed
  when the last PIN is removed); `slug_change_moves_tally_subscription` (Worker: the relay for a re-slugged
  show opens the new slug; node: the config version bump reconnects).
- [ ] **Step 2: Run** `npm test -w services/connect` and `cargo test -p connect-server --test tally` — fail.
- [ ] **Step 3: Implement** (`main.rs` builds `HttpTallySource` from `CONNECT_WORKER_URL` and the node secret).
- [ ] **Step 4: Run** — passes; `cargo clippy` clean.
- [ ] **Step 5: Commit** `feat: tally from the CVP tally service to bound members`; PR D, per-task
  Fable review, merge.

### Task 7: Web panel additions

**Files:**
- Create: `web/src/ui/{FeedRow.tsx,IfbRow.tsx,TallyEdge.tsx,ProKeys.tsx}`, `web/src/ui/signal.ts`
  (call-signal tone, `ring.ts` pattern), `tests/e2e-browser/{feeds,ifb,tally,prokeys}.spec.ts`
- Modify: `web/src/state/panel.ts`, `web/src/net/{session.ts,sdp.ts,media.ts}`, `web/src/pages/Panel.tsx`,
  `web/src/ui/{Tile.tsx,styles.css,keys.ts}`, `web/src/testhooks.ts` (feed generator: chirp or tone),
  `tests/e2e-browser/seed.ts` (feeds, IFB, roles, tally PIN through the harness),
  `docs/design/web-panel.md`, `docs/design/mockups/direction-a.html`
- Test: `web/src/state/panel.test.ts` (existing `Talking` cases updated for the new `ifbs` field),
  `web/src/net/sdp.test.ts`

**Interfaces:**
- Consumes: proto v2 TS bindings; Task 3 node behaviour; Task 6 `Tally`; harness fake tally.
- Produces: `ConnectSession` offers two audio transceivers (voice `sendrecv`, feed `sendonly`) and
  `setFeedTrack(track: MediaStreamTrack | null): Promise<void>`; `mungeOffer` sets
  `maxaveragebitrate=32000` on the first audio m-line's Opus fmtp and `64000` on the second, other
  parameters as phase 0; `getFeedInput(deviceId: string): Promise<MicResult>` (echo cancellation, noise
  suppression, AGC all `false`). Reducer events for every new ServerMsg; `outbound` derives every new
  ClientMsg. Gate 1 now also counts all-talk and IFB keys; `MicKilled` for this session runs
  `release_all`.

- [ ] **Step 1: Design pass.** Load the `impeccable` skill. Add to `direction-a.html` (desktop, phone,
  light, dark): the feeds row (feed tile: name, live dot, listen toggle, level, pan; a publisher's
  Publish control with input select), the IFB row (one key per IFB this member may key, talent name),
  the tally edge (red = program, green = preview, the broadcast standard; the tally page's own scheme
  of red / yellow preview / green off air, cvp-platform-core `services/tally/worker.mjs:28-30`, is
  deliberately not copied; 6 px inset frame around the viewport plus a top-bar
  chip "On air" / "Preview"; "No signal" chip in the alert colour; nothing for clear), call signal
  (strip flash 3 s + a "Call" key on each talk-permitted strip), reply key (shows the bound target),
  all-talk key, and the controller's "Mic off" on crew pills plus the target's alert bar. Hotkeys: Reply
  `R`, All-talk `A`, IFB keys chosen in this pass under the rule: never F-keys, never a phase 0 key
  (`1`-`9`, `0`, `-`, `=`, `` ` ``, `Esc`, `Shift`). Write it into `docs/design/web-panel.md` (layout,
  states, copy table, keyboard map). No explanatory copy.
- [ ] **Step 2: Failing unit tests:** `munge_sets_feed_mline_64k_voice_32k`;
  `reducer_tx_enabled_with_all_talk_or_ifb_key`; `reducer_mic_killed_releases_all_and_alerts`;
  `reducer_reply_press_binds_target_at_press`; `reducer_reply_release_releases_bound_target_after_target_change`;
  `reducer_call_signal_flash_expires_3s`; `reducer_tally_no_signal_never_keeps_colour`;
  `reducer_feed_state_marks_feed_not_live`; `reducer_bad_version_shows_reload`;
  `outbound_feed_listen_pan_and_level_clamped`.
- [ ] **Step 3: Run** `npm test -w web` — fails. **Step 4: Implement.** **Step 5: Run** — passes.
- [ ] **Step 6: Failing Playwright specs** (seeded through the harness): `feeds.spec.ts` (D publishes
  the chirp feed; B assigned hears ≥ 90%; C unassigned: zero detections and below -60 dBFS RMS);
  `ifb.spec.ts` (A, Producer, holds the IFB key to talent T: T hears; T's feed tone drops 12 ± 2 dB;
  C hears nothing of A); `tally.spec.ts` (harness publishes `program:[1685]` → T's panel
  `data-tally="program"`; preview → `preview`; publishing stops → `no-signal` within 7 s);
  `prokeys.spec.ts` (call signal flashes B's strip and plays the tone; A as controller kills B's
  latched key → B's live bar clears and B's alert bar shows; reply binds to the last talker; all-talk
  lights every talk strip). Extend `a11y.spec.ts` to the new states (feeds row, IFB row, tally edges,
  mic-killed alert), light and dark: no serious or critical axe violations.
- [ ] **Step 7: Run** `npx playwright test` — passes; screenshots of every new state saved to
  `target/e2e-browser/shots/` and attached to the PR for the owner.
- [ ] **Step 8: Comms-domain check.** Judge the new rows against professional keypanels: can an
  operator find and hit IFB to the right talent in under a second; is a killed mic unmistakable to
  its owner; is tally readable from across a desk and never ambiguous with the green call key; is a
  feed that lost its source obvious. Fix findings or record them in the PR for the owner.
- [ ] **Step 9: Commit** `feat(web): feeds, IFB, tally edge and pro panel keys`; PR E, design review,
  per-task Sonnet spec check, merge.

### Task 8: Manage: `connect` product, ConnectAdmin binding, API routes, crew sync (cvp-platform-core)

Branch from fresh `origin/main` in cvp-platform-core; follow its `CLAUDE.md`, `AGENTS.md` and
platform spec 12.1 (security-critical: subagent-driven, attack-briefed review).

**Files:**
- Create: `services/platform/src/connect/{adminApi.ts,crew.ts,routes.ts,sync.ts}`,
  `services/platform/test/connect.test.ts`, `services/platform/test/fakeConnect.ts` (auxiliary
  Worker exporting a fake `ConnectAdmin` that records calls)
- Modify: `services/platform/src/orgs/orgs.ts` (`ALL_PRODUCTS` adds `connect`; intended: new org
  creators and invite defaults get it, decision 14), `services/platform/test/isolation.test.ts` (one
  Attempt per R52-R66),
  `src/verify/accessToken.ts` (`PERSON_PRODUCTS` adds `connect`), `src/auth/bootstrap.ts`
  (`FOUNDING_PRODUCTS`), `public/org-model.js` (Connect toggle in a person's products; `PRODUCT_NAME` gains `connect: "Connect"`),
  `src/orgs/memberships.ts` and `src/shows/shows.ts` (call `syncConnect` after the write commits),
  `src/index.ts` (register routes), `wrangler.jsonc` (`CONNECT` service binding), `vitest.config.ts`
  (auxiliary fake), `docs/reference/platform-api.md` (R52-R66, contract C8 "Connect binding")

**Interfaces:**
- Consumes: `ConnectAdmin` contract (Task 4; copy `adminApi.ts` verbatim with the source commit in its
  header); `OrgCtx`, `SessionCtx`, router auth kinds, `auditWhen`.
- Produces:
  - `export async function crewFor(db: D1Database, org_id: string, show_id: string): Promise<CrewMember[]>`
    (active memberships in the active org whose `products` include `connect` and whose `shows` is null
    or contains `show_id`; name from `people.name`).
  - `export function callerOf(ctx: Ctx): Caller`; `export async function syncConnect(env: Env, org_id:
    string, show_ids: string[] | "all"): Promise<void>` (3 s timeout per call, errors logged, never thrown).
  - Routes (all org routes resolve the show with `showInOrg(db, org.id, :id)` first, else 404):

| Id | Method | Path | Auth | ConnectAdmin |
|---|---|---|---|---|
| R52 | GET | `/api/org/shows/:id/connect` | org-admin | `getShow` |
| R53 | POST | `/api/org/shows/:id/connect/settings` | org-admin | `enableShow` (body `enable: true`) or `putSettings` |
| R54 | POST | `/api/org/shows/:id/connect/channels` | org-admin | `putChannels` |
| R55 | POST | `/api/org/shows/:id/connect/roles/:role` | org-admin | `putRole` |
| R56 | POST | `/api/org/shows/:id/connect/members/:member` | org-admin | `putMember` |
| R57 | POST | `/api/org/shows/:id/connect/guests` | org-admin | `addGuest` |
| R58 | POST | `/api/org/shows/:id/connect/guests/:member/remove` | org-admin | `removeGuest` |
| R59 | POST | `/api/org/shows/:id/connect/feeds` | org-admin | `putFeeds` |
| R60 | POST | `/api/org/shows/:id/connect/ifbs` | org-admin | `putIfbs` |
| R61 | POST | `/api/org/shows/:id/connect/links` | org-admin | `createLink` (URL in this answer only, never logged or audited) |
| R62 | POST | `/api/org/shows/:id/connect/links/:link/revoke` | org-admin | `revokeLink` |
| R63 | POST | `/api/org/shows/:id/connect/start` | org-admin | `startShow` |
| R64 | GET | `/api/platform/connect/servers` | platform-admin | `listNodes` |
| R65 | POST | `/api/platform/connect/servers/:node/:action` | platform-admin | `nodeAction` |
| R66 | POST | `/api/platform/connect/settings` | platform-admin | `putFleetSettings` |

  `RpcResult` errors map to the same HTTP status with `{error}`; a binding failure answers
  `503 {error: "connect-unavailable"}`. Every POST is audited (`connect.<what>`, target show or node;
  never link URLs or codes).

- [ ] **Step 1: Failing tests** (`connect.test.ts`, fake ConnectAdmin): `routes_registered_with_auth_kinds`
  (R52-R66 as in the table); `member_gets_403_admin_gets_200`; `other_org_show_404_and_never_calls_connect`;
  `caller_context_from_session` (person, org, role, platform roles, acting); `acting_admin_audited_as_platform`;
  `crew_is_connect_product_and_allow_list` (four people: no product, product + allow-list without the
  show, product + null list, product + list with the show → exactly the last two); `crew_excludes_suspended`;
  `binding_down_503_connect_unavailable`; `link_url_not_in_audit_or_logs`;
  `membership_change_syncs_connect_best_effort` (Review Focus 5: fake Connect throws → R16 still 200,
  error logged; next R52 passes the reconciled crew); `show_rename_and_archive_sync`;
  `servers_routes_platform_admin_only`; `person_products_accept_connect`; `founding_products_include_connect`.
  `isolation.test.ts`: one Attempt per new route R52-R66 from a second org's admin and member: org routes
  answer 404, platform routes 403, and `mustNotLeak` the first org's show name and slug.
- [ ] **Step 2: Run** `npm test` in `services/platform` — fails.
- [ ] **Step 3: Implement.** If a SQL CHECK constraint lists membership products, add migration
  `0011_connect_product.sql`; grants, machines and leases keep their product lists (seats are phase 6).
- [ ] **Step 4: Run** — passes; the repo's lint/typecheck and the isolation suite (`test/isolation.test.ts`) green.
- [ ] **Step 5: Commit** `feat(platform): Connect show settings and Servers over the ConnectAdmin binding`;
  PR P2 with a per-task adversarial review on the most capable model (briefed to reach another org's
  Connect show, escalate a member to admin effect, or leak a guest link), whole-branch review, merge.
- [ ] **Step 6: Re-copy** `src/verify/` into Connect's `services/connect/src/platform-verify/` (header
  names the new commit) in a small Connect PR, merged before Task 10. The same PR finishes `join.ts`'s
  product check against the re-copied `PERSON_PRODUCTS` and adds `signed_in_join_with_connect_product_200`
  to `services/connect/test/join.test.ts`.

### Task 9: Manage UI: show Intercom page and Servers page (cvp-platform-core)

**Files:**
- Create: `services/platform/src/pages/{connectShow.ts,servers.ts}`,
  `services/platform/public/{connect-show.js,connect-show-model.js,servers.js,servers-model.js}`
- Modify: `src/pages/routes.ts` (`R3-connect` `GET /org/shows/:id/connect`, `R3-servers` `GET /platform/servers`),
  `public/org.js` (an "Intercom" action on each show row for admins), `src/pages/platform.ts` (link to
  Servers), `public/manage.css` (only what the new pages need, in its existing tokens),
  `test/pages.test.ts`, model tests next to `org-model` tests

**Interfaces:**
- Consumes: R52-R66 (Task 8). Pages render with `textContent` only, like `platform.js`.
- Produces: the two pages.

Intercom page sections (org admin; non-admins get the same 404 page as an unknown path): Settings
(enable, region, schedule, guest slots, IFB duck dB, Start show with live state), Channels (number,
name, colour; add, reorder, remove), Crew (each person: role select, per-channel overrides, feeds,
IFB permissions, controller / all-talk overrides, tally PIN), Guests (name, role, links: create with
expiry and max uses, URL shown once with Copy, revoke), Roles (seven templates incl. Director: channel grid T/L, feeds,
IFBs, controller, all-talk), Feeds (name, colour, publisher member), IFB (name, talent member).
Servers page (platform admin; others 404): per node region, state, shows, slots used / place limit /
cap, health (report age, overruns, CPU), hours and cost this month, flag; actions Start, Stop (refusal
shows the session count), Keep on / off, Forget; fleet settings (max nodes, capacity, spare per region);
alerts.

- [ ] **Step 1: Design pass.** Load `impeccable`. Mock both pages in Manage's visual system (desktop and
  phone), dense enough for a 12-channel × 20-person override grid; no explanatory copy.
- [ ] **Step 2: Failing tests:** `pages.test.ts`: `connect_page_404_for_member_and_unknown_show`;
  `servers_page_404_without_platform_admin`; `pages_escape_names`; `intercom_action_hidden_for_members`
  (the shows list renders no Intercom action for a non-admin member). Model tests:
  `override_grid_derives_effective_from_role_and_overrides` (same answers as Connect's
  `resolveMember` fixtures); `servers_model_formats_slots_and_cost`; `stop_refused_shows_sessions`;
  `link_url_shown_once_then_cleared`.
- [ ] **Step 3: Run** — fails. **Step 4: Implement.** **Step 5: Run** — passes.
- [ ] **Step 6: a11y and screenshots.** Run the repo's page a11y scan (axe) on both pages, light and
  dark, default and phone width; zero serious or critical. Assert key controls are visible, not just
  present, at default and minimum size, and look at the screenshots. Attach them to the PR for the owner.
- [ ] **Step 7: Comms-domain check.** Judge against how a comms engineer builds a show on Unity
  Intercom's or a matrix's config software: can they see who hears what at a glance, set a talent's
  IFB and tally in one place, and spot a member with no role. Fix or record findings.
- [ ] **Step 8: Commit** `feat(manage): Intercom page per show and Connect Servers page`; PR P3, design
  review, per-task Sonnet check, branch review, merge.

### Task 10: Deploy and live proof (native only; owner yes for each deploy and AWS change)

- [ ] **Step 1: Pre-flight (hard gate).** Platform, tally and Connect are in one account
  (`2ada3c6114b6e32dc14f32affd7afafc`, verified). **Connect must have no live placement:**
  `wrangler d1 execute corevideo-connect --remote --command "SELECT count(*) FROM placements WHERE ended_at IS NULL"`
  returns 0, else wait for the show to end (never end it). The protocol v2 rollout happens only inside
  this window. List for the owner what still does not work (signed-in joins, iPhone/Mac/Windows apps,
  box, ATEM/vMix/OBS tally, seats) and send the Task 7 and 9 screenshots. **Wait for the owner's review
  and yes.**
- [ ] **Step 2: Deploy in this order, each with its own yes, inside the no-live-placement window:**
  1. Tally Worker (Task 5); check `https://tally.iamfatness.us/x/api/state?pin=1` is unchanged.
  2. Connect Worker with its web build (`npm run build -w web`; `wrangler d1 migrations apply
     corevideo-connect --remote`; `wrangler deploy`; `wrangler secret delete ADMIN_KEY`); check
     `/api/admin/nodes` → 404; re-run the Step 1 query: still 0.
  3. Node image: `infra/node/build-ami.sh --yes`, a new launch template version, then terminate **all**
     existing nodes (by the gate none has sessions), so every node from here on boots protocol v2.
  4. Manage Worker; check `/platform/servers` loads for the owner, and R52 against a real founding-org
     show returns `enabled: false` before the rehearsal.
- [ ] **Step 3: Rehearse myself end to end** on a test show in the founding org before the owner: enable
  Connect in Manage, guest links for a Producer and a Talent member, IFB to Talent, Talent's tally PIN,
  a feed published from a third browser, Start show from a cold node, and the fake publish replaced by a
  real CVP publishing tally under the show's slug.
- [ ] **Step 4: Owner live proof (phase 1 done-when).** The owner's CVP show (Settings > Tally show name
  = the platform show slug) publishes tally. The producer IFBs the talent while the talent's panel shows
  the red edge with the talent on Program; the talent's program feed ducks; a third member hears neither.
  The owner uses the Servers page: sees the node, its show and slots, presses Stop on a node with
  sessions and sees the refusal, then stops an idle node.
- [ ] **Step 5: Record and close.** Update `docs/latency.md` only if new latency runs were made;
  `CLAUDE.md` and `README.md` in both repos for the final state; the runbook note for the read-only D1
  path. Commit `docs: phase 1 live proof`.

---

## Self-review

- **Spec coverage (phase 1 row and sections 5, 6, 7, 10, 11):** feeds (Tasks 1, 3, 7), IFB with duck
  (1, 3, 7), tally via the tally service (5, 6, 7), admin page → Manage (4, 8, 9), roles (4, 9), call
  signal / reply / mic kill / all-talk (2, 3, 7), Servers page in Manage (8, 9), `connect` product
  (8), tenant isolation and caller re-checks (4, 8), deploy and done-when (10). Out of scope by
  decision: signed-in joins (platform phase 3), seats (phase 6), ATEM/vMix/OBS tally and box/hardware
  (phases 3-5), CVP publishing program audio directly (later spec).
- **Types:** `TalkingNow`, `Reply`, `TallyState`, `FeedView`, `IfbView`, `RoleTemplate`,
  `MemberSettings`, `RpcResult` are each defined once in Shared interfaces or their producing task and
  used under the same names after.
- **Review Focus:** each of the five lines has a named test in its owning task (1/3, 3, 6/7, 1/2/4, 4/8).
