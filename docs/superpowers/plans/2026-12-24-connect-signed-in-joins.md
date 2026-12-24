# Connect Signed-in Joins Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Crew sign in to connect.corevideo.io with their CoreVideo account (Google or Microsoft,
through manage.corevideo.io), land on their assigned shows with live shows first, and join one with
a single click.

**Architecture:** Manage gains a first-party SSO authorize route and a separate `PlatformSso` RPC entrypoint (bound only by SSO clients):
the browser is redirected to Manage, which answers Connect's fixed callback with a one-time code;
Connect's Worker redeems it over a same-account service binding to `PlatformSso` (PKCE, no public token
endpoint) for an opaque SSO grant plus one person access token per organisation (product narrowed
to `connect`). Connect keeps grant and tokens sealed in its own D1 behind an HttpOnly session cookie
on its own origin; "Your shows" and signed-in joins verify those tokens with the vendored platform
verifier and run the existing `personJoin` checks, so the list never offers a show the join would
refuse. Nothing here touches a node or a connected member.

**Tech Stack:** TypeScript on Cloudflare Workers (D1, service bindings / Workers RPC, WebCrypto
AES-GCM and ES256, wrangler 4.176.0, vitest with `@cloudflare/vitest-plugin`), React + Vite (web
client), Playwright (browser e2e). Platform side: cvp-platform-core `services/platform`.

**Spec:** Connect: `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` (sections 10, 11).
Platform: cvp-platform-core `docs/superpowers/specs/2026-12-19-corevideo-platform-design.md` (7.1, 7.3,
7.4, 11, 12, 12.1) and its addendum `docs/superpowers/specs/2026-12-24-platform-sso-connect-addendum.md`
(branch `docs/platform-sso-connect`, merged before Task 1 starts); contract
`docs/reference/platform-api.md` (C1, C5, C7, C8).

## Global Constraints

- Everything in the phase 0 and phase 1 plans' Global Constraints still holds (copied in `CLAUDE.md`).
- **Owner rulings, 2026-12-24 (second set):** (1) Join is offered for live shows, and for scheduled shows
  from 2 h before `starts_at`; an unscheduled show only once started in Manage (live placement); every
  other row shows its next time and no Join. (2) Sign-in is rate limited per person, with a per-IP flood
  guard of 300 a minute, on the whole SSO path including Manage R4/R5 (today `AUTH_LIMITER` 20/min/IP).
  (3) Manage and Connect sign-outs are separate.
- **Owner, 2026-12-24:** sign-in is Google or Microsoft only (what Manage supports); crew without
  them keep guest links. Landing after sign-in = the person's shows, live first (big Join), others
  with their next scheduled time. The crew is the platform's existing assignment (membership
  `products` includes `connect`, `shows` allow-list null or naming the show); nothing per episode.
- **Never on air (Connect spec 10):** sign-out, grant loss, token expiry, Manage outage or removal
  from a show never disconnects a connected member; only new joins (and reconnects, which are new
  joins) are checked.
- No token, code, grant, verifier or session id in a URL fragment, a log, an audit row or a response
  body the browser reads. The only URL-borne secret is the 60 s single-use code on the callback
  query (redacted by both Workers' `observability.redact_query_string`, answered with
  `Referrer-Policy: no-referrer` and `Cache-Control: no-store`).
- Redirect URIs are fixed per client in Manage (`connect` → exactly
  `https://connect.corevideo.io/auth/callback`). Connect's callback always lands on `/` (no `next`),
  so neither side has an open redirect.
- Person tokens from SSO: C1 claims, `product` = membership products ∩ client products (Connect:
  `["connect"]`), no `cnf`, no `aud`, 3600 s, at most 20 organisations per answer.
- SSO grant and Connect web session: 12 h idle, 7 days absolute. Code: 60 s, single use. Login state:
  10 min, single use. Every time in the SSO contract (`exp`, `grant_expires_at`) is Unix **seconds**;
  Manage's own D1 rows stay in ms (as `sessions`) and convert at the boundary.
- No explanatory UI copy (owner rule). UI in Direction A (`docs/design/web-panel.md`); every UI step
  loads `impeccable` and ends with the comms-domain check. Owner reviews screenshots before deploy.
- Cross-repo: platform PRs in `iamfatness/CoreVideoPro` (worktree from cvp-platform-core), each citing
  one GitHub issue with a BACKLOG row (that repo's `AGENTS.md`); Connect PRs in CoreVideo-Connect.
  Merge as we go: each PR branched from fresh `origin/main` and merged before the next starts.
- macOS CI is advisory in both repos; gate on ubuntu, windows, worker and web checks.
- Production deploys need the owner's explicit yes, each time. Commit attribution:
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Decisions written into this plan

| # | Decision | Rejected alternative (why) |
|---|---|---|
| 1 | Authorization code + PKCE to Manage's `/sso/authorize`; code redeemed over `PlatformRpc` (`PlatformSso` service binding, a separate entrypoint from `PlatformRpc`) | Public token endpoint with client secret (same-account Workers; binding is stronger auth). Token in a fragment for the SPA (bearer in page reach) |
| 2 | Manage answers an opaque SSO grant + per-org person tokens; Connect refreshes with `ssoAccess(grant)` | Re-authorise by top-level redirect hourly (a mid-show reconnect would need a navigation) |
| 3 | Connect session: `__Host-cc_session` cookie (256-bit id); D1 keeps SHA-256(id) and a blob AES-GCM-sealed under HKDF(id), holding grant + tokens | Grant in the cookie (4 KB limit with 20 tokens; no server-side end). Plain grant in D1 (a D1 copy would be a credential) |
| 4 | "Your shows" = Connect shows the person could join now: token org + `shows` allow-list + `connect` product (Manage's answer) ∩ Connect person members present, not archived; state from Connect's placements and schedule | A separate Manage "list my shows" RPC (duplicates `crewFor`, could disagree with the join's checks) |
| 5 | Signed-in join = `POST /api/join {show}` with the session cookie (Origin checked): pick the session token whose `org` is the show's org, verify it, run `personJoin` unchanged. Bearer path stays | A new join endpoint (two copies of the checks) |
| 6 | Token refresh: `/api/me` always asks Manage (falls back to the cache when Manage is down); `/api/join` uses a cached token with ≥ 120 s left, else refreshes, else 503 `platform_unavailable` | Refresh on every join (Manage outage would stop reconnects at once) |
| 7 | (owner) Join on live shows (live placement, or `starts_at ≤ now < ends_at`) and on scheduled shows from `starts_at − 7200`; unscheduled shows only with a live placement; live first with the large Join, then scheduled by `starts_at`, then the rest by name; rows without Join show their next time | Join on every listed show (a crew member could start a paid cloud node at any time) |
| 8 | Connect sign-in buttons "Google" / "Microsoft" pass `provider` to Manage, which goes straight to that provider when signed out | One "Sign in" button (extra click on Manage's page) |
| 9 | (owner) Manage and Connect sign-outs are separate: Manage sign-out does not end Connect sessions; Connect sign-out revokes its grant only | Global sign-out |
| 10 | (owner) Sign-in limited per person (R67 key `sso:<person>`; R5 after the IdP answer key `p:<person>`, 20/min) plus a per-IP flood guard of 300/min on R4, R5 and R67 (new `AUTH_IP_LIMITER`); Connect `/auth/*` and `/api/me` in `JOIN_LIMIT` per IP | 20/min per IP (a venue NAT of crew is locked out) |
| 11 | Connect persists the last good platform JWKS in D1 (`platform_jwks`) and verifies on it when the fetch fails | Isolate memory only (a fresh isolate during a Manage outage could verify nothing) |

## Review Focus

1. **Manage unreachable while a signed-in member reconnects mid-show** (even on a fresh isolate).
   Reconnect joins on the cached token, verified with the JWKS last stored in D1, until it expires; then the panel keeps retrying, never a dead end. Tests in Tasks 4, 6.
2. **Person removed from the show, or suspended, while connected.** Connected audio continues.
   Removed from the show: Connect's members drop them on Manage's crew sync, so `/api/me` drops the
   show and the next join is 403 at once. Suspended person: the grant dies at the next `ssoAccess`
   (401, session ended); a cached token can still join for up to its hour (platform 7.4). Tests in Tasks 2, 4.
3. **Callback replayed** (Back button, second tab, double click). The second redemption fails; a
   browser that already has a live session lands on `/` signed in, never on a failure page. Tests in
   Tasks 2, 3.
4. **Person in several orgs, or added to an org after sign-in.** Shows of every org appear with the
   org name; a join to a show whose org has no cached token refreshes first. Tests in Tasks 2, 4.
5. **Two people on one shared venue machine.** Sign-out on Connect ends the Connect session and its
   grant at once; the next person's sign-in replaces any old session cookie, and Manage's
   `prompt=select_account` lets them pick their own account. Tests in Tasks 3, 6.

## File structure

```
cvp-platform-core (services/platform):
  migrations/0011_sso.sql            sso_codes, sso_grants (next free number at execution)
  src/sso/ssoApi.ts                  contract types + constants (copied verbatim into Connect)
  src/sso/clients.ts                 client registry (id, redirect URI, products)
  src/sso/authorize.ts               R67 GET /sso/authorize
  src/sso/grants.ts                  redeem / access / revoke, person-token minting
  src/sso/entrypoint.ts              PlatformSso WorkerEntrypoint: ssoRedeem / ssoAccess / ssoRevoke
  src/auth/routes.ts, wrangler.jsonc per-person sign-in limit, AUTH_IP_LIMITER 300/min
  src/index.ts, src/sweep.ts         register R67; sweep expired codes and grants
  test/sso.test.ts, test/isolation.test.ts
  docs/reference/platform-api.md     R67, C9 "SSO for web surfaces"; docs/BACKLOG.md row
CoreVideo-Connect:
  services/connect/migrations/0006_web_sessions.sql   web_logins, web_sessions
  services/connect/src/ssoApi.ts                      verbatim copy of the platform contract
  services/connect/src/web/seal.ts                    HKDF + AES-GCM seal/unseal
  services/connect/src/web/session.ts                 cookie, create/load/save/end
  services/connect/src/web/platform.ts                PlatformSso from the PLATFORM binding (and, Task 5, PLATFORM_DEV_URL)
  services/connect/src/web/auth.ts                    /auth/signin, /auth/callback, /auth/signout
  services/connect/src/web/me.ts                      GET /api/me, session tokens, myShows
  services/connect/src/join.ts, src/index.ts          session join path; routes; Deps.platform; cron sweep
  services/connect/wrangler.jsonc                     PLATFORM binding, run_worker_first "/auth/*"
  services/connect/test/{auth.test.ts,me.test.ts,seal.test.ts}, test/join.test.ts, test/helpers.ts
  services/connect/test/stubs/platform.js             vitest stub Worker "corevideo-platform" exporting PlatformSso
  services/connect/migrations/0006_web_sessions.sql   also platform_jwks (last good JWKS)
  tests/dev-harness/src/fakePlatform.ts               dev-only fake Manage SSO + JWKS (never deployed)
  tests/fixtures/platform-test-key.jwk.json           test-only platform signing key
  web/src/net/me.ts, web/src/net/join.ts              fetchMe, placeSignedIn
  web/src/pages/Shows.tsx, web/src/App.tsx, web/src/pages/Join.tsx
  tests/e2e-browser/signin.spec.ts, seed.ts
```

## Shared interfaces (referenced by tasks)

**SSO contract** — `services/platform/src/sso/ssoApi.ts`, copied verbatim (header names the source
commit; re-copy, never edit) to `services/connect/src/ssoApi.ts`:

```ts
export type SsoClientId = "connect";
export type SsoOrgToken = { org_id: string; org_name: string; token: string; exp: number };
// All times Unix seconds.
export type SsoAccess = { person: { id: string; name: string }; orgs: SsoOrgToken[] };
export type SsoRedeemArgs = { client: SsoClientId; code: string; verifier: string; redirect_uri: string };
export type SsoGrantArgs = { client: SsoClientId; grant: string };
export type SsoGranted = SsoAccess & { grant: string; grant_expires_at: number };
export type SsoResult<T> = { ok: true; value: T } | { ok: false; error: "invalid_grant" | "invalid_request" };
export const SSO_CODE_TTL_S = 60;
export const SSO_GRANT_IDLE_S = 12 * 3600;
export const SSO_GRANT_ABSOLUTE_S = 7 * 24 * 3600;
export const SSO_MAX_ORGS = 20;
// PlatformSso (src/sso/entrypoint.ts; a WorkerEntrypoint separate from PlatformRpc, bound only by SSO clients):
//   ssoRedeem(a: SsoRedeemArgs): Promise<SsoResult<SsoGranted>>
//   ssoAccess(a: SsoGrantArgs): Promise<SsoResult<SsoAccess>>
//   ssoRevoke(a: SsoGrantArgs): Promise<SsoResult<null>>
// Errors are values; a throw means the platform is unavailable.
```

**Authorize (R67)** `GET /sso/authorize?client_id&redirect_uri&state&code_challenge&code_challenge_method=S256[&provider]`:
`state` `^[A-Za-z0-9_-]{20,128}$`, `code_challenge` `^[A-Za-z0-9_-]{43}$`, method exactly `S256`,
`provider` ∈ `google|microsoft`. Unknown client or mismatched `redirect_uri`: 400 Manage page, no
redirect. Other bad parameters with a valid client: 400 page. Signed out: 303 to
`/auth/<provider>/login?next=<path+query>` or `/?next=<path+query>`. Signed in: 303
`<redirect_uri>?code=<43 chars>&state=<state>`. Rate limits: per person `sso:<person>` 20/min; per IP 300/min.

**Connect web routes** (Worker; `run_worker_first` gains `/auth/*`):
- `GET /auth/signin?provider=google|microsoft` → 302 to Manage authorize; sets `__Host-cc_login`.
- `GET /auth/callback?code&state` → 303 `/` (session cookie set), or 303 `/signin/failed`
  (a live session already present: 303 `/`).
- `POST /auth/signout` → 204, cookie cleared (Origin must be `PUBLIC_ORIGIN`).
- `GET /api/me` (in `JOIN_LIMIT` per IP) → 200 `Me` | 401 `{error:"signed_out"}` | 503 `{error:"platform_unavailable"}`.
- `POST /api/join {show}` with the cookie (no `Authorization`) → as today's `/api/join` answers, plus
  401 `signed_out`, 503 `platform_unavailable`.

```ts
// services/connect/src/web/me.ts (web/src/net/me.ts mirrors it)
export type MeShow = { id: string; name: string; org_name: string; state: "live" | "scheduled" | "idle"; starts_at: number | null; joinable: boolean };
export type Me = { person: { name: string }; multi_org: boolean; shows: MeShow[] };

// services/connect/src/web/platform.ts
export type PlatformSso = {
  redeem(a: SsoRedeemArgs): Promise<SsoResult<SsoGranted>>;
  access(a: SsoGrantArgs): Promise<SsoResult<SsoAccess>>;
  revoke(a: SsoGrantArgs): Promise<SsoResult<null>>;
  /** Where the browser is sent: `${PLATFORM_ISSUER}/sso/authorize` (prod). */
  authorizeUrl: string;
};
// Prod: the PLATFORM_SSO binding (entrypoint PlatformSso). // Deps (src/index.ts) gains `platform: PlatformSso`; each call wrapped in a 5 s timeout (throws on timeout).
```

---

## Execution

Per platform spec 12.1. "Most capable model" = Fable 5.1 today; the executor confirms it is still the
strongest before starting. Everything here except the UI is sign-in and tokens: security-critical.

| Task | Repo | PR | Method | Builds | Reviews |
|---|---|---|---|---|---|
| 1 Manage: SSO authorize and codes | cvp-platform-core | P1 | Subagent, security-critical | Opus | per-task Fable, briefed to attack |
| 2 Manage: PlatformSso redeem/access/revoke, person tokens, sign-in limits | cvp-platform-core | P1 | Subagent, security-critical | Opus | per-task Fable, briefed to attack |
| 3 Connect: web session and auth routes | Connect | C1 | Subagent, security-critical | Opus | per-task Fable, briefed to attack |
| 4 Connect: Your shows and session join | Connect | C1 | Subagent, security-critical, time-dependent | Opus | per-task Fable, briefed to attack |
| 5 Connect: dev fake platform and seed | Connect | C2 | Subagent | Opus | per-task Sonnet (dev-only; the "never deployed" pins checked) |
| 6 Connect web: sign-in, Your shows, signed-in panel | Connect | C2 | Subagent with impeccable | Opus | impeccable design review + comms-domain check + per-task Sonnet |
| 7 Deploy and live proof | both | — | **Native only** | session | **owner yes** for each deploy |

Run order: addendum branch `docs/platform-sso-connect` merged → P1 (1, 2) merged → C1 (3, 4) → C2
(5, 6) → 7. A whole-branch review on the most capable model before each merge. Each PR updates the
docs it touches in the same change (Connect `CLAUDE.md`/`README.md`; platform `platform-api.md`,
`BACKLOG.md`).

---

### Task 1: Manage: SSO authorize and codes (cvp-platform-core)

Before any code: file a GitHub issue in `iamfatness/CoreVideoPro` (label `backlog`) "Platform phase
3 slice 1: SSO for connect.corevideo.io (signed-in Connect joins)", done-when copied from the
addendum, and add its row to `docs/BACKLOG.md` in this PR. PR title names the issue.

**Files:**
- Create: `services/platform/migrations/00NN_sso.sql` (next free migration number at execution), `src/sso/ssoApi.ts`, `src/sso/clients.ts`,
  `src/sso/authorize.ts`, `test/sso.test.ts`
- Modify: `src/index.ts` (register R67), `src/sweep.ts` (delete expired `sso_codes`),
  `test/router.test.ts` (R67 `public`), `test/isolation.test.ts` (`ISOLATION_CASES.R67 = () => "public"`),
  `src/auth/routes.ts` (R4/R5 limits, owner ruling 2), `wrangler.jsonc` (`AUTH_IP_LIMITER` 300/60 s; `AUTH_LIMITER`
  stays 20/60 s, now keyed per person), `docs/reference/platform-api.md` (R67 row; new C9 section), `docs/BACKLOG.md`

**Interfaces:**
- Consumes: `getSession(ctx)`, `safeNext`, `messagePage`, `hmacHex`, `randomToken`, `overLimit`,
  `audit` (existing).
- Produces:
  - Tables: `sso_codes(code_hash TEXT PRIMARY KEY, client TEXT NOT NULL, person_id TEXT NOT NULL,
    challenge TEXT NOT NULL, redirect_uri TEXT NOT NULL, expires_at INTEGER NOT NULL)` and
    `sso_grants(id_hash TEXT PRIMARY KEY, client TEXT NOT NULL, person_id TEXT NOT NULL REFERENCES people(id),
    created_at INTEGER NOT NULL, last_used_at INTEGER NOT NULL, expires_at INTEGER NOT NULL)` (ms, as
    `sessions`), index on `sso_grants(person_id)`.
  - `export const SSO_CLIENTS: Record<SsoClientId, { redirect_uri: string; products: readonly string[] }>`
    = `{ connect: { redirect_uri: "https://connect.corevideo.io/auth/callback", products: ["connect"] } }`;
    `export function ssoClient(id: string): (typeof SSO_CLIENTS)[SsoClientId] | null`.
  - `export async function codeHash(env: Env, code: string): Promise<string>` = `hmacHex(SESSION_KEY, "sso-code:" + code)`.
  - Route R67 (shape in Shared interfaces); audit `sso.authorize` (actor the person, target the client).
  - Sign-in limits (owner ruling 2): R4, R5 and R67 check `AUTH_IP_LIMITER` (`ip:<ip>`, 300/min) first;
    R67 then `AUTH_LIMITER` `sso:<person>`; R5, once the ID token resolves a person, `AUTH_LIMITER`
    `p:<person>` (20/min). R4 has no person yet, so only the IP guard applies there.

- [ ] **Step 1: Failing tests** in `test/sso.test.ts`:
  - `authorize_unknown_client_400_no_redirect` (status 400, no `location` header)
  - `authorize_redirect_uri_mismatch_400` for `https://connect.corevideo.io/auth/callback/x`,
    `https://evil.example/auth/callback`, `http://connect.corevideo.io/auth/callback`, the URI with a
    query or fragment appended: each 400, no `location`
  - `authorize_bad_challenge_or_method_400` (`plain`, 42-char challenge, missing state)
  - `authorize_signed_out_goes_to_sign_in_with_next`: no cookie → 303 `location` = `/?next=` +
    encoded path+query; with `provider=google` → `/auth/google/login?next=…`; `provider=x` → `/?next=…`
  - `authorize_signed_in_issues_code`: 303 to `https://connect.corevideo.io/auth/callback?code=…&state=<same>`,
    code matches `^[A-Za-z0-9_-]{43}$`, one `sso_codes` row whose `code_hash` ≠ code, `expires_at` =
    now + 60 000, challenge stored as sent
  - `authorize_acting_admin_code_is_for_own_person` (row `person_id` = the admin's own id)
  - `authorize_rate_limited_per_person`: 21st call in a minute for one person → 429 page; a second
    person from the same IP still 303
  - `venue_nat_25_people_sign_in_from_one_ip`: 25 distinct persons, one `cf-connecting-ip`, each runs
    R4 → R5 (fake IdP) → R67 within one minute: no 429 anywhere; the 301st request from that IP in the
    minute is 429
  - `r5_next_round_trip_to_authorize`: signed out, R67 with a 128-char `state` → `/?next=…` → R4 →
    R5 → 303 back to the exact `/sso/authorize?…` (`next` ≤ 512 chars, `safeNext` keeps it whole) → 303
    to the callback with the same `state`
  - `r67_is_public_in_isolation_suite` (the `ISOLATION_CASES` entry exists; the suite's
    every-route check passes)
  - `authorize_never_logs_code_or_state` (spy on `console.log`/audit rows: neither value appears)
  - `sweep_deletes_expired_sso_codes`
- [ ] **Step 2: Run** `npm test -- sso` in `services/platform`. Expected: FAIL (route missing).
- [ ] **Step 3: Implement** migration, `ssoApi.ts` (Shared interfaces, verbatim), `clients.ts`,
  `authorize.ts`. Signed-out `next` goes through `safeNext` (it accepts `/sso/authorize?...`; assert
  the URL stays under 512 chars).
- [ ] **Step 4: Run** `npm test` (whole suite incl. `isolation.test.ts`) and `npm run typecheck`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(platform): SSO authorize route and one-time codes (#<issue>)`.

### Task 2: Manage: PlatformSso entrypoint, grants and person tokens (cvp-platform-core)

**Files:**
- Create: `services/platform/src/sso/grants.ts`, `src/sso/entrypoint.ts` (`export class PlatformSso extends WorkerEntrypoint<Env>`)
- Modify: `src/index.ts` (export `PlatformSso`), `src/sweep.ts` (expired grants), `test/sso.test.ts`, `test/isolation.test.ts`,
  `docs/reference/platform-api.md` (C1 note: person tokens first issued here; C9), `services/platform/README` or `CLAUDE.md` where tokens are described

**Interfaces:**
- Consumes: Task 1 tables, `SSO_CLIENTS`, `codeHash`; `issuePersonAccessToken`, `loadSigningKeys`,
  `pkceChallenge`, `constantTimeEquals`.
- Produces:
  - `export async function ssoRedeem(env: Env, a: SsoRedeemArgs, nowMs: number): Promise<SsoResult<SsoGranted>>`
  - `export async function ssoAccess(env: Env, a: SsoGrantArgs, nowMs: number): Promise<SsoResult<SsoAccess>>`
  - `export async function ssoRevoke(env: Env, a: SsoGrantArgs, nowMs: number): Promise<SsoResult<null>>`
  - `export async function personOrgTokens(env: Env, person_id: string, client: SsoClientId, nowMs: number): Promise<SsoOrgToken[]>`:
    active memberships in active orgs whose `products` include every client product, ordered by
    `last_used_at DESC, org_id`, at most `SSO_MAX_ORGS`; each token from `issuePersonAccessToken` with
    `products` = membership products ∩ client products, `roles` = `[org_role]` + `crew_role` when set,
    `shows` = allow-list or `"*"`. A malformed products or shows value skips that membership (logged
    `sso-membership-unreadable`, never ids).
  - `PlatformSso.ssoRedeem/ssoAccess/ssoRevoke` delegate with `Date.now()`. `PlatformSso` is its own
    entrypoint (C9): only SSO clients bind it; `PlatformRpc` (revocations, JWKS) is unchanged. Returned
    `exp` and `grant_expires_at` are seconds (`Math.floor(ms / 1000)`). Redeem: shape checks
    (verifier `^[A-Za-z0-9_-]{43,128}$`, code 43 chars) → `invalid_request`; then
    `DELETE … RETURNING` the code row (single use even on failure) and require: not expired, client
    and `redirect_uri` equal, `pkceChallenge(verifier)` equals the stored challenge (constant time),
    person active → else `invalid_grant`. On success insert the grant (32 random bytes, HMAC
    `"sso-grant:"`), audit `sign-in` detail `sso:connect`. Access: grant row of that client, not past
    idle or absolute, person active (else delete row, `invalid_grant`); touch `last_used_at`.
    Failures audited `sso.redeem` / `sso.access` with the reason only.

- [ ] **Step 1: Failing tests** (`test/sso.test.ts`, calling `exports.PlatformSso.ssoRedeem(…)` etc. as
  `revocations.test.ts` calls `exports.PlatformRpc`):
  - `contract_times_are_seconds`: `grant_expires_at` and every `orgs[].exp` are integers within 10 of
    `Date.now()/1000 + 604800` and `+ 3600`; each `exp` ≤ `grant_expires_at`; `exp` equals the token's
    own `exp` claim
  - `redeem_happy_path`: grant string, `grant_expires_at` = now + 7 d, person id and name, one org
    token whose verified claims are `kind:"person"`, `product:["connect"]`, `org`, `roles`, `shows`,
    `exp − iat = 3600`, no `cnf`, no `aud`
  - `redeem_code_single_use` (second call `invalid_grant`); `redeem_wrong_verifier_burns_code`
    (wrong verifier → `invalid_grant`; then right verifier → `invalid_grant`)
  - `redeem_expired_code` (61 s later); `redeem_wrong_redirect_uri`; `redeem_wrong_client` (a
    second client added in the test registry)
  - `redeem_suspended_person_invalid_grant`
  - `tokens_only_memberships_with_connect` (orgs: A with connect, B without, C suspended membership,
    D suspended org → exactly A)
  - `token_products_narrowed_to_client` (membership `["pro","connect"]` → token `["connect"]`)
  - `token_shows_follow_allow_list` (`null` → `"*"`, `["s_x"]` → `["s_x"]`)
  - `max_20_orgs_most_recent_first`
  - `access_refreshes_and_reflects_new_membership` (join org B after redeem → access lists A and B)
  - `access_idle_12h_and_absolute_7d_expire` (clock-shifted; row deleted)
  - `access_suspended_person_deletes_grant`
  - `revoke_then_access_invalid_grant`; `revoke_other_clients_grant_refused`
  - `cross_client_access_and_redeem_invalid_grant` (a grant or code issued to client A, presented as
    client B → `invalid_grant`; the row is untouched for A)
  - `rpc_never_returns_or_logs_grant_hash` (no grant, code, verifier or token in logs or audit rows;
    D1 rows hold only HMACs)
  - `platform_sso_not_reachable_over_http` (as `revocations.test.ts` line 79)
  - `isolation.test.ts`: a grant of a person in org A never yields a token naming org B; an acting
    platform admin's grant yields only their own memberships.
- [ ] **Step 2: Run** `npm test -- sso`. Expected: FAIL.
- [ ] **Step 3: Implement** `grants.ts`, `entrypoint.ts` and C9 in `platform-api.md`.
- [ ] **Step 4: Run** `npm test` and `npm run typecheck`. Expected: PASS, isolation suite green.
- [ ] **Step 5: Commit** `feat(platform): SSO grants and person access tokens over the PlatformSso entrypoint (#<issue>)`.
  Open PR P1 (Tasks 1-2), per-task attack-briefed reviews (brief: obtain a token for another person
  or org, replay a code, redirect a code elsewhere, keep access after suspension), whole-branch
  review, merge.

### Task 3: Connect: web session and auth routes

**Files:**
- Create: `services/connect/migrations/0006_web_sessions.sql`, `src/ssoApi.ts` (verbatim copy from
  P1's merge commit), `src/web/seal.ts`, `src/web/session.ts`, `src/web/platform.ts`,
  `src/web/auth.ts`, `test/seal.test.ts`, `test/auth.test.ts`, `test/stubs/platform.js` (stub Worker
  named `corevideo-platform` exporting a `PlatformSso` entrypoint whose answers the test sets; added to
  `vitest.config.ts` `miniflare.workers` like `test/stubs/tally.js`, so the real binding path runs)
- Modify: `src/index.ts` (routes; `Deps.platform`; cron sweep of expired `web_logins`/`web_sessions`),
  `vitest.config.ts`, `wrangler.jsonc` (`services` adds `{ "binding": "PLATFORM_SSO", "service": "corevideo-platform", "entrypoint": "PlatformSso" }`;
  `run_worker_first` adds `"/auth/*"`), `worker-configuration.d.ts` (`npm run types`), `test/helpers.ts`
  (`testDeps` gets a `FakePlatform` recording calls, answering per test), `CLAUDE.md` (Worker bullet)

**Interfaces:**
- Consumes: Shared interfaces (SSO contract, `PlatformSso`).
- Produces:
  - Tables: `web_logins(state_hash TEXT PRIMARY KEY, verifier TEXT NOT NULL, expires_at INTEGER NOT NULL) STRICT`;
    `web_sessions(id_hash TEXT PRIMARY KEY, person TEXT NOT NULL, sealed TEXT NOT NULL,
    created_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL, expires_at INTEGER NOT NULL) STRICT` (seconds).
  - `seal.ts`: `export async function seal(id: string, payload: SessionPayload): Promise<string>` and
    `export async function unseal(id: string, sealed: string): Promise<SessionPayload | null>`
    (key = HKDF-SHA256(ikm = id bytes, salt = "connect-web-session", info = "seal") → AES-GCM-256;
    output base64url(12-byte IV ‖ ciphertext); `null` on any failure).
    `type SessionPayload = { grant: string; grant_expires_at: number; person_name: string; orgs: SsoOrgToken[] }` (seconds).
  - `session.ts`: `SESSION_COOKIE = "__Host-cc_session"`, `LOGIN_COOKIE = "__Host-cc_login"`;
    `type WebSession = { id: string; idHash: string; person: string; payload: SessionPayload; expiresAt: number }`;
    `createWebSession(db, g: SsoGranted, nowS): Promise<{ cookie: string }>` (expires = min(now + 7 d,
    `grant_expires_at`)); `loadWebSession(req, db, nowS): Promise<WebSession | null>` (shape-checks the
    cookie `^[A-Za-z0-9_-]{43}$`, deletes and returns null when idle 12 h, past expiry, or unsealable;
    touches `last_seen_at` at most every 5 min); `saveOrgs(db, s, orgs, nowS)`; `endWebSession(db, idHash)`;
    `clearCookie(): string`.
  - `platform.ts`: `export function platformFromEnv(env: Env): PlatformSso` (the `PLATFORM_SSO` binding's methods with a
    5 s timeout; `authorizeUrl` = `${PLATFORM_ISSUER}/sso/authorize`).
  - `auth.ts`: `signIn(req, c)`, `callback(req, c)`, `signOut(req, c)` (routes in Shared interfaces).
    `redirect_uri` is always `${PUBLIC_ORIGIN}/auth/callback`. Callback: state cookie equals query
    `state` (constant time), `DELETE … RETURNING` the login row, `redeem`; on `ok` end any session
    already on the request, create the new one, clear the login cookie. Responses carry
    `cache-control: no-store` and `referrer-policy: no-referrer`. A platform throw → 303 `/signin/failed`.
    Sign-out: Origin must equal `PUBLIC_ORIGIN` (else 403), `revoke` best effort (a throw is logged,
    the session still ends).

- [ ] **Step 1: Failing tests.** `seal.test.ts`: `round_trip`, `wrong_id_null`,
  `tampered_ciphertext_null`, `two_seals_differ` (fresh IV). `auth.test.ts`:
  - `signin_redirects_to_manage_with_pkce`: 302, `location` origin+path = `https://manage.corevideo.io/sso/authorize`,
    `client_id=connect`, `redirect_uri=https://connect.corevideo.io/auth/callback`, `code_challenge_method=S256`,
    challenge = S256(stored verifier), `state` equals the `__Host-cc_login` cookie (HttpOnly, Secure,
    SameSite=Lax, Path=/, Max-Age 600); `provider=google` passed through; `provider=x` dropped
  - `callback_happy_path`: fake redeem `ok` → 303 `/`, `__Host-cc_session` set (HttpOnly, Secure,
    SameSite=Lax, Path=/), one `web_sessions` row whose `id_hash` ≠ cookie and whose `sealed` contains
    neither the grant nor a token as plain text; the fake saw the stored verifier and the fixed redirect URI
  - `callback_state_mismatch_never_redeems` (fake records no call; 303 `/signin/failed`)
  - `callback_login_row_single_use` (replay → `/signin/failed`, one redeem call total)
  - `callback_replay_with_live_session_lands_home` (Review Focus 3)
  - `callback_redeem_invalid_grant_fails`; `callback_platform_throws_fails` (no session created)
  - `callback_replaces_previous_session` (old row deleted; Review Focus 5)
  - `callback_for_other_person_makes_old_session_unreadable` (session of person A on the request,
    callback for B: A's row is gone and A's old cookie loads nothing)
  - `callback_headers_no_store_no_referrer`
  - `signout_revokes_and_clears`: 204, row gone, cookie cleared, fake `revoke` got the grant
  - `signout_cross_origin_403` and `signout_platform_down_still_ends_session`
  - `session_idle_12h_and_absolute_7d` (clock-shifted `loadWebSession` → null, row deleted)
  - `session_cookie_bad_shape_ignored`
  - `auth_routes_rate_limited_per_ip`
  - `no_secret_in_bodies_logs_or_raw_d1` (after sign-in, `/api/me` and sign-out: response bodies,
    captured logs and a raw dump of every D1 table contain no grant, token, code, verifier or session id)
  - `cron_deletes_expired_web_logins_and_web_sessions`
  - `binding_path_through_stub_worker` (one redeem through the real `PLATFORM_SSO` binding to the stub)
  - `wrangler_binds_platform_sso_and_auth_worker_first` (parse `wrangler.jsonc`)
- [ ] **Step 2: Run** `npm test -w services/connect`. Expected: FAIL.
- [ ] **Step 3: Implement** the migration, `ssoApi.ts` copy, `seal.ts`, `session.ts`, `platform.ts`, `auth.ts`, routes.
- [ ] **Step 4: Run** `npm test -w services/connect` and `npm run typecheck -w services/connect`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(connect): web sign-in through Manage SSO and Connect sessions`.

### Task 4: Connect: Your shows and signed-in join

**Files:**
- Create: `services/connect/src/web/me.ts`, `test/me.test.ts`
- Modify: `src/join.ts` (session path), `src/index.ts` (`GET /api/me`; `defaultDeps.platformJwks` falls
  back to D1), `src/jwks.ts` (persist the last good JWKS), `src/db.ts` (`myShowRows`),
  `migrations/0006_web_sessions.sql` (adds `platform_jwks(id INTEGER PRIMARY KEY CHECK (id = 1), jwks TEXT NOT NULL, fetched_at INTEGER NOT NULL) STRICT`),
  `test/join.test.ts`, `CLAUDE.md`

**Interfaces:**
- Consumes: Task 3 session API and `PlatformSso`; `verifyAccessToken`, `personJoin`, `CONNECT_PRODUCT`.
- Produces:
  - `export async function sessionTokens(c: Ctx, s: WebSession, mode: "refresh" | "cached-ok"): Promise<SsoOrgToken[] | "signed_out" | "unavailable">`:
    `refresh` always calls `access` (on `ok` saves orgs; on `invalid_grant` ends the session →
    `"signed_out"`; on throw returns cached tokens with `exp − now ≥ 60`, else `"unavailable"`).
    `cached-ok` returns the cache when its tokens all have ≥ 120 s left, else behaves as `refresh`.
  - `export async function verifiedClaims(c: Ctx, tokens: SsoOrgToken[], person: string): Promise<AccessClaims[]>`
    (each verified with the platform JWKS; a token failing verification or whose `sub` ≠ `person` is dropped and logged).
  - `export function myShowRows(db: D1Database, person: string, orgs: string[]): Promise<ShowRow[]>`
    with `type ShowRow = { id: string; org: string; name: string; starts_at: number | null; ends_at: number | null; live: 0 | 1 }`
    (`members.kind = 'person' AND members.person = ? AND members.gone_at IS NULL`, show not archived,
    `org` in `orgs`; `live` = a live placement).
  - `export async function me(req: Request, c: Ctx): Promise<Response>` → `Me`: rows filtered by each
    org's claims (`connect` product, `shows` allow-list); state `live` (live placement or
    `starts_at ≤ now < ends_at`), `scheduled` (`starts_at > now`), else `idle`; order live by name,
    scheduled by `starts_at`, idle by name; `starts_at` returned only for `scheduled`; `org_name` from
    the token list; `multi_org` = more than one org has a listed show.
    `export function joinable(row: ShowRow, nowS: number): boolean` (owner ruling 1): `live = 1`, or
    `starts_at ≤ now < ends_at`, or `starts_at − 7200 ≤ now` for a show not yet ended; an unscheduled
    show only with `live = 1`. `MeShow.joinable` carries it.
  - `signedInJoin` session path: no `Authorization` header and a session → Origin must equal
    `PUBLIC_ORIGIN` (else 403); read the show's org; take that org's token via
    `sessionTokens(c, s, "cached-ok")` (no token for the org → one `refresh`); verify; `sub` must equal
    the session person; then `personJoin` unchanged. No session → 401 `signed_out`. A show the
    session may join by membership but that is not `joinable` → 409 `not_open` (the bearer path is
    unchanged).
  - `PlatformJwksCache` (src/jwks.ts): every successful fetch upserts `platform_jwks`; when a fetch
    fails and the isolate has no cached set, it loads the D1 row (any age: keys rotate with overlap, and
    the token's own `exp` still bounds use). Only a set that parses is stored.

- [ ] **Step 1: Failing tests.** `me.test.ts`:
  - `me_signed_out_401`
  - `me_orders_live_then_scheduled_then_rest` (four shows: placed; in window unplaced; tomorrow;
    no schedule → live, live, scheduled, idle; scheduled carries `starts_at`, others `null`)
  - `joinable_follows_owner_ruling`: live → true; starts in 2 h 1 s → false, in 2 h → true; unscheduled
    unplaced → false, unscheduled placed → true; ended and unplaced → false
  - `me_only_shows_join_would_accept`: archived, member gone, guest-link member only, other org,
    outside the token's `shows`, token without `connect` → none listed
  - `me_multi_org_names_orgs` (Review Focus 4)
  - `me_refreshes_every_call_and_saves` (new org from `access` appears)
  - `me_platform_down_uses_cache_then_503` (throwing fake: cached tokens valid → 200; expired → 503
    `platform_unavailable`)
  - `me_invalid_grant_ends_session_401` (Review Focus 2)
  - `me_drops_token_for_other_person`
  `join.test.ts` additions:
  - `session_join_ok` (same 200 `{node, token, ice}` as the bearer path; the join token's `sub` is the member)
  - `session_join_cross_origin_403`; `session_join_no_session_401`
  - `session_join_uses_cached_token_when_platform_down` (Review Focus 1)
  - `session_join_503_when_cache_expired_and_platform_down`
  - `session_join_refreshes_when_no_token_for_show_org` (Review Focus 4)
  - `session_join_removed_member_403` and `session_join_after_grant_revoked_401`
  - `session_join_forged_show_of_other_org_403` (body names a real show of an org the session has no
    token for; refresh adds none → 403, no placement asked)
  - `session_join_not_open_409` (scheduled 3 h out; the placer is never called)
  - `fresh_isolate_joins_on_cached_token_with_manage_down` (Review Focus 1: D1 holds the last JWKS and
    the sealed tokens; new isolate caches empty; JWKS fetch and `access` both throw → 200)
  - `jwks_persisted_only_when_valid`
  - `session_end_changes_no_show_config` (sign-out and `invalid_grant` leave `shows.version` and
    members unchanged: never on air)
  - every existing bearer-path test still passes unchanged
- [ ] **Step 2: Run** `npm test -w services/connect`. Expected: FAIL.
- [ ] **Step 3: Implement** `me.ts`, `myShowRows`, the session join path.
- [ ] **Step 4: Run** `npm test -w services/connect` and typecheck. Expected: PASS.
- [ ] **Step 5: Commit** `feat(connect): Your shows and signed-in join from a Connect session`. Open PR
  C1 (Tasks 3-4), per-task attack-briefed reviews (brief: join another person's or org's show, make
  the list leak a show, ride a session cross-site, keep joining after revoke, read a token from D1
  or a log), whole-branch review, merge.

### Task 5: Connect: dev fake platform and seed (dev only, never deployed)

**Files:**
- Create: `tests/dev-harness/src/fakePlatform.ts`, `tests/fixtures/platform-test-key.jwk.json`
  (test-only P-256 key, kid `platform-test-1`)
- Modify: `tests/dev-harness/src/index.ts` (routes), `services/connect/src/web/platform.ts`
  (`PLATFORM_DEV_URL`), `services/connect/src/index.ts` (`defaultDeps`: dev JWKS from the harness),
  `services/connect/wrangler.jsonc` (`PLATFORM_DEV_URL: ""`), `.dev.vars` example,
  `tests/e2e-browser/seed.ts`, `services/connect/test/harness.test.ts`, `CLAUDE.md`

**Interfaces:**
- Consumes: SSO contract, `PlatformSso`.
- Produces:
  - Harness routes (loopback only, like the rest of the harness): `GET /platform/authorize` (validates
    as R67 for client `connect` with `redirect_uri` = the Connect dev origin's callback; signs in as the
    person set by `POST /platform/as {person_id}`, 303 with a code), `POST /platform/rpc/{redeem|access|revoke}`
    (same bodies and answers as the RPC), `GET /platform/jwks.json`; persons, orgs and memberships set
    by `POST /platform/seed {persons, orgs, memberships}`; tokens signed with the fixture key.
  - `PLATFORM_DEV_URL` honoured only with `ALLOW_TEST_KEY = "1"` (else every `/auth/*` and `/api/me`
    answers 500 misconfigured, as `TALLY_DEV_URL`); in that mode the platform JWKS comes from
    `${PLATFORM_DEV_URL}/platform/jwks.json` (loopback http allowed only here).
  - `seed.ts` seeds two crew persons on the e2e show (one also in a second org with its own show) and
    returns `seed.persons`.

- [ ] **Step 1: Failing tests** in `harness.test.ts`: `platform_dev_url_refused_without_test_key`;
  `harness_platform_routes_loopback_only`; `fake_authorize_rejects_other_redirect_uri`;
  `fake_tokens_verify_with_vendored_verifier`; `wrangler_platform_dev_url_empty`.
- [ ] **Step 2: Run** `npm test -w services/connect`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `npm test -w services/connect`. Expected: PASS.
- [ ] **Step 5: Commit** `test(connect): dev fake platform SSO for local dev and e2e`.

### Task 6: Connect web: sign-in, Your shows, signed-in panel

**Files:**
- Create: `web/src/net/me.ts`, `web/src/net/me.test.ts`, `web/src/pages/Shows.tsx`,
  `tests/e2e-browser/signin.spec.ts`
- Modify: `web/src/net/join.ts` (`placeSignedIn`, two new failure reasons), `web/src/net/join.test.ts`,
  `web/src/App.tsx` (routes `/`, `/signin/failed`; signed-in join and reconnect), `web/src/pages/Join.tsx`
  (Sign in action on the guest card), `tests/e2e-browser/a11y.spec.ts`, `docs/design/web-panel.md`, `CLAUDE.md`

**Interfaces:**
- Consumes: `GET /api/me`, `POST /api/join`, `/auth/*` (Tasks 3-4); `PlaceDeps`, `connectGuest`, `ConnectSession`.
- Produces:
  - `export async function fetchMe(fetch: PlaceDeps["fetch"]): Promise<Me | "signed_out" | "unavailable">`
  - `export async function placeSignedIn(show: string, d: PlaceDeps): Promise<Placement>`: `POST /api/join {show}`
    with `credentials: "same-origin"`; 202/503/429 exactly as `placeGuest`; 401 → `JoinFailure("signed_out")`;
    403 → `JoinFailure("not_on_show")`; 503 `platform_unavailable` → `JoinFailure("server_error")`.
  - `export function nextTime(startsAtS: number, locale?: string, timeZone?: string): string`
    (`Intl.DateTimeFormat` weekday short, day numeric, month short, hour and minute, 2-digit).
  - Pages: `/` signed out → card with two buttons "Google" and "Microsoft" (links to
    `/auth/signin?provider=…`); `/signin/failed` → the same card with the two buttons as the retry action (no added copy); `/` signed in →
    Your shows: header with the person's name and "Sign out"; live rows first with the large Join;
    rows with `joinable` get Join (large when live), the rest show `nextTime` or nothing and no Join; org name on each row only when `multi_org`;
    "No shows" when empty; `/j#code` unchanged plus a "Sign in" action. A signed-in join enters the
    same panel; reconnects use `placeSignedIn`; `signed_out` stops with "Signed out" and a Sign in
    action; `not_on_show` stops with "Not on this show".

- [ ] **Step 1: Design pass.** Load `impeccable`. Mock the sign-in card and Your shows (desktop and
  phone, light and dark) in Direction A; live state reads at a glance from across a control room.
- [ ] **Step 2: Failing tests.** `me.test.ts`: `fetch_me_parses_and_maps_401_503`;
  `next_time_formats_in_given_zone` (`1798102800` = 2026-12-24 09:00 UTC, `en-GB`,
  `UTC`: equals `Intl.DateTimeFormat` with the same options and contains `24` and `09:00`); `join_only_on_joinable_rows` (render `ShowsPage`
  with one row of each state: Join buttons exactly on `joinable` rows, the live one large). `join.test.ts`: `place_signed_in_200_202_503_429`
  (same expectations as `placeGuest`'s tests), `place_signed_in_401_signed_out`, `place_signed_in_403_not_on_show`.
  `signin.spec.ts` (Playwright, Task 5 fake platform): `sign_in_lists_live_first_and_joins` (sign in as
  crew 1 → live show is first with the large Join → panel → hears a talker on an assigned channel);
  `other_org_show_never_listed`; `sign_out_returns_to_card_and_panel_audio_stays` (sign out in a
  second tab while the first is in the panel: the first keeps hearing the talker for 10 s: never on
  air); `reconnect_after_signout_stops_signed_out` (drop the node connection after sign-out → "Signed out");
  `shared_machine_second_person_sees_own_shows`. `a11y.spec.ts`: axe on the sign-in card, Your shows
  (with and without live), and "Signed out": zero serious or critical.
- [ ] **Step 3: Run** `npm test -w web` and `npx playwright test signin a11y` in `tests/e2e-browser`. Expected: FAIL.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run** both again. Expected: PASS; also `npm run build -w web`.
- [ ] **Step 6: Visible, not just present.** Screenshots at default and 360 px width, light and dark;
  the Join buttons and Sign out are inside the viewport without scrolling for up to 3 live shows.
  Attach to the PR for the owner.
- [ ] **Step 7: Comms-domain check.** Judge as a comms engineer at call time: can a crew member find
  and join tonight's show in one tap on a phone, tell live from later at a glance, and never mistake
  another org's show for theirs. Fix or record findings in the PR.
- [ ] **Step 8: Commit** `feat(web): sign in and Your shows`. Open PR C2 (Tasks 5-6), design review,
  per-task Sonnet check, whole-branch review, merge.

### Task 7: Deploy and live proof (native only; owner yes for each deploy)

- [ ] **Step 1: Pre-flight.** All three Workers in account `2ada3c6114b6e32dc14f32affd7afafc`
  (verified in phase 1). Connect has no live placement:
  `wrangler d1 execute corevideo-connect --remote --command "SELECT count(*) FROM placements WHERE ended_at IS NULL"` → 0
  (else wait; never end a show). List for the owner what still will not work (seats, iPhone/Mac/Windows
  apps signing in, people without Google or Microsoft: guest links only) and send the Task 6
  screenshots. **Wait for the owner's review and yes.**
- [ ] **Step 2: Deploy Manage first** (its own yes): `wrangler d1 migrations apply corevideo-platform --remote`,
  `wrangler deploy` in `services/platform`. Check: `wrangler.jsonc` deployed with `AUTH_IP_LIMITER` 300/60 s; Check: `https://manage.corevideo.io/sso/authorize?client_id=x`
  → 400 with no `location`; the same with `client_id=connect` and a wrong `redirect_uri` → 400; with
  valid parameters, signed out → 303 to `/?next=/sso/authorize…`; `/healthz` 200; owner's normal
  Manage sign-in still works.
- [ ] **Step 3: Deploy Connect** (its own yes; binding targets `PlatformRpc` methods that now exist):
  `npm run build -w web`, `wrangler d1 migrations apply corevideo-connect --remote`, `wrangler deploy`
  in `services/connect`. Check: `/auth/signin` → 302 to Manage with `redirect_uri=https://connect.corevideo.io/auth/callback`;
  `/api/me` without a cookie → 401; a fresh guest link still joins (guest path unchanged); re-run the
  placement query: still 0.
- [ ] **Step 4: Rehearse myself** on a founding-org test show: Google sign-in → the show listed, live
  first after Start show → Join → panel hears a guest talker; sign out in another tab, the panel keeps
  audio; a second test account in another org sees none of these shows.
- [ ] **Step 5: Owner live proof** (addendum done-when): the owner signs in with Google and a crew
  test account with Microsoft, sees the live show first, joins in one click; signs out of Connect and
  of Manage while joined and keeps audio.
- [ ] **Step 6: Record.** `CLAUDE.md`/`README.md` (Connect), `platform-api.md` status lines, BACKLOG
  issue closed with the evidence. Commit `docs: signed-in joins live`.

---

## Self-review

- **Coverage:** owner rulings (Google/Microsoft only: Tasks 1, 6; landing live-first with next time:
  4, 6; crew = existing assignment: 2, 4); second-set rulings (Join window: 4, 6; per-person limit with
  300/min IP guard on R4/R5/R67 and the venue-NAT test: 1; separate sign-outs: 3, decision 9);
  review fixes (seconds contract test: 2; D1 JWKS for a fresh isolate: 4; `PlatformSso` entrypoint: 2,
  stub Worker: 3; R67 in the isolation suite: 1); SSO flow with PKCE, fixed redirect URI, single-use short
  codes, no tokens in URLs or fragments (1, 2, 3); Connect session, expiry, sign-out (3); "my shows"
  from Manage's answer plus Connect state (2, 4); join reuses `/api/join` checks (4); never on air (4,
  6, 7); tenant isolation (2, 4); deploy order Manage then Connect with checks (7); docs and BACKLOG
  (1, 2, 7). Seats (Connect phase 6) and app sign-in (iPhone/Mac/Windows) are out of scope.
- **Types:** `SsoOrgToken`, `SsoAccess`, `SsoGranted`, `SsoResult`, `PlatformSso`, `WebSession`,
  `SessionPayload`, `Me`, `MeShow`, `ShowRow` are defined once (Shared interfaces or the producing
  task) and used under the same names.
- **Review Focus:** each line has named tests in its owning task (1: Tasks 4, 6; 2: 2, 4; 3: 2, 3;
  4: 2, 4; 5: 3, 6).
