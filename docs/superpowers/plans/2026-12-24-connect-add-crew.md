# Connect Add Crew Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An org admin adds a person to a show's Intercom crew from the Crew tab in Manage by email,
and a person who has not joined the organisation yet appears at once as an "Invited" row whose
settings carry over to them when they accept.

**Architecture:** Manage adds one route, R68 `POST /api/org/shows/:id/connect/crew`. For a member
already in the organisation it adds the show and the `connect` product to their membership. For
anyone else it makes (or extends) an org invite preset to `connect` and this show, and returns the
link once. Manage's crew list (sent to Connect on every call) gains one entry per open invite that
would make its holder crew of the show (`{invite_id, name, crew_role}`). Each person entry also
names the invite that person accepted (`from_invite`). Connect stores an invite entry as a member of
kind `invited`. That row is never in the node config and nobody can join as it. When the person's
entry arrives with `from_invite` equal to the row's invite, Connect turns the row into the person's
member row in place, in the reconcile's single version-guarded write. The member id, role, overrides
and tally pin carry over.

**Tech Stack:** TypeScript on Cloudflare Workers (D1, Workers RPC service binding `CONNECT` →
`ConnectAdmin`), vitest with `@cloudflare/vitest-plugin`, plain ES modules for Manage pages
(`public/connect-show*.js`, `public/org.js`), Playwright screenshots.

**Spec:** Connect: `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` §7 (members,
admin page amended 2026-12-24) and §10 (accounts). Platform: CoreVideoPro
`docs/superpowers/specs/2026-12-19-corevideo-platform-design.md` (5 onboarding, 7 invites, Q4
"only Google-verified emails are matched") plus the addendum
`docs/superpowers/specs/2026-12-24-platform-add-crew-addendum.md` (branch `docs/platform-add-crew`,
merged before Task 4). Contract: CoreVideoPro `docs/reference/platform-api.md` C7, C8. Owner
decisions 2026-12-24 (quoted under Global Constraints).

## Global Constraints

- Everything in the phase 1 and signed-in joins plans' Global Constraints still holds (Connect
  `CLAUDE.md`; platform `AGENTS.md`).
- **Owner, 2026-12-24 (binding):** (1) **Add crew** on the show's Intercom → Crew tab
  (`manage.corevideo.io/org/shows/:id/connect`): email plus crew role. The Manage org role defaults
  to member. An existing org member gets this show on their allow-list (unless they have every show)
  and the `connect` product, with no invite. A new person gets an invite with products including
  `connect`, shows = [this show] and the chosen crew role. (2) Manage sends no email. Add crew shows
  the invite link to copy. The email-verified auto-accept at sign-in stays. (3) Invited people appear
  in the Crew grid at once as "Invited" rows. Producers set role, channels, feeds, IFB and talk
  overrides in advance, and those carry over to the real member on acceptance. Revoking the invite
  removes the row. Invited rows cannot join and get no link. (4) Recurring shows keep assignments as
  today. (5) No explanatory UI copy: labels, values, actions and status only.
- **Owner answers, 2026-12-24 (binding):** (A) Add crew is one control: type an email (a new person
  gets an invite) or pick an existing org member from a searchable list (name and email), so
  Microsoft members are found. Picking a member takes the existing-member path. A typed email finds an
  existing member only through a verified email. (B) When an invite expires or is revoked, its
  prepared settings are **kept**. Re-inviting the same email for the same show restores them. They are
  keyed safely, never applied to a different person without an invite that person accepted, kept for
  a defined time and audited on restore. (C) Invites for every show appear as Invited on every show's
  Crew grid.
- **Never on air:** nothing here disconnects or re-routes a connected member. Invited rows are not
  in the node config. A carry-over adds a member to the node config and touches no other member's
  rows. Guarded saves on live shows work as today (`liveConfirm`).
- **Carry-over key:** only the invite → membership link Manage records (`invites.used_by`) decides
  which invited row becomes which person. Names and emails are never matched for carry-over.
- **Owner-only rule:** only an owner invites an owner (R19 `createInvite`) or changes an owner's
  membership (R16). R68 enforces both through the same functions.
- Invite token: shown once, in the R68 answer only, as today's R19 `url`. It is never stored,
  logged or audited, and never sent to Connect.
- Limits unchanged: Connect `MAX_MEMBERS` 100 per show and `MAX_CREW` 1000 entries (invites count
  toward both); allow-list `MAX_SHOWS` 200; invite TTL 14 days.
- No node protocol change: `MemberKind` (`web/src/protocol/`) stays `person | guest_link`. No AMI roll
  is needed (memory "Connect deploy order" applies only to protocol bumps).
- UI: Direction A (`docs/design/web-panel.md`, Manage console styles). Every UI step loads
  `impeccable` and ends with the comms-domain check. The owner reviews screenshots before deploy.
- Cross-repo: platform PRs in `iamfatness/CoreVideoPro` (worktree from cvp-platform-core), each
  citing one GitHub issue with a `docs/BACKLOG.md` row (`AGENTS.md`). Connect PRs in
  CoreVideo-Connect. Merge as we go: each PR is branched from fresh `origin/main` and merged before
  the next starts. macOS CI is advisory.

## Decisions written into this plan

1. **An invited person in Connect** is a member row `kind = 'invited'`, `invite = <Manage invite id
   i_…>`, `person = NULL`, keyed by a normal `mb_…` member id, so R56 `putMember` edits it unchanged.
   **`invite` stays on the row after carry-over as provenance** (review 2). `members_invite` is UNIQUE
   on `(show_id, invite)` across all kinds. Because of this, a stale or overlapping Manage call that
   still lists the invite entry finds the person row it already became. That call keeps the row and
   adds nothing, and it never drops or duplicates the person.
   Rejected: a crew entry keyed `inv_<id>` posing as a person id (`PERSON_ID` shape, join lookups and
   the unique person index would all have to special-case it). Rejected: a separate table (every
   model write and the overrides tables would need a second owner).
2. **Contract:** crew entries become `CrewMember | CrewInvite`. `CrewMember` gains optional
   `from_invite` (absent means null, so Connect accepts today's Manage during the rollout).
   Rejected: a separate `invited` argument on all 14 org methods (it doubles every signature for one
   list).
3. **Carry-over runs in `reconcile`**, inside the one version-guarded `configWrite` that every
   Manage call already does, so it is atomic and needs no new RPC. Rejected: an explicit
   `acceptInvite` RPC from Manage (a second path that could disagree with the crew list).
4. **The person already has a member row** (present, or `gone_at` while live): their row wins and
   keeps its settings. The invited row's settings are **parked** under (show, email), as in decision
   5, not lost. The behaviour is the same whether the show is live or not (review 7). A member who may
   be on air is never re-keyed.
4a. **Whoever accepts the link inherits the prepared settings** (review 5, accepted). The invite is
   already a bearer credential for the whole membership, and gating on email would break Microsoft
   accounts and copy-link. The row is renamed to the accepter's name. This is documented in addendum
   rule 7 and Connect spec §7.
5. **Expired, revoked or lapsed invite** (creator lost standing, `orgInviteOk`): it leaves the crew
   list. Connect removes the Invited row from the grid (it does not show it as Expired) and **parks**
   its settings (role, overrides, tally pin) in `parked_invited`, keyed by **(show, normalised invite
   email)**. An invite without an email is not parked.
   - **Restore:** a later invite entry for the same show with the same email that has no row yet gets
     a new Invited row with the parked settings. References to channels, feeds or IFBs that no longer
     exist are stripped. The parked entry is deleted, and the row carries `restored_at`. It is still
     only an Invited row: it becomes a person's member row only through `from_invite`, that is, an
     invite that person accepted (decision 3). Parked settings are never applied straight to a person.
   - **Retention:** a parked entry is kept until it is restored, the show is archived (reconcile
     clears it), 90 days pass after parking (`PARK_TTL_S = 7_776_000`, purged by the existing cron),
     or a newer park for the same key replaces it.
   - **Audit:** Connect logs every restore (`invited settings restored`, show and member id, never
     the email). Manage audits `connect.crew.restore` (target the show, detail the invite id) when
     R68's post-commit view shows the new row with `restored_at`. A restore made through an Org →
     Invites link is recorded by the Connect log line only.
   - Rejected: keeping the row as "Expired" with Re-invite (that would put a second state in the
     grid). Rejected: keying by invite id (a re-invite is a new invite id). Rejected: keying by person
     (an invitee has no person yet).
   - A used invite is never sent as an invite entry, and it is never parked.
6. **Which invites appear:** every open org invite whose `products` include `connect` and whose
   `shows` is null or names the show (all-shows invites appear on every show: owner answer C). Org →
   Invites links count as well as Add crew ones, the same rule as members. Name = the invite email,
   else `Invite link`.
7. **Invited rows in the node config:** excluded (`resolveConfig`). They are validated as
   prospective people (`prospectiveConfig`), so a carry-over can never produce an invalid config. An
   invited row cannot publish a feed or be IFB talent (`missing_member`, as for any absent member).
8. **R68 matching (owner answer A):** one control. A member picked from the searchable org list
   (R15, name and email, Microsoft members included) sends `person_id` and takes the
   existing-member path. A typed `email` selects an existing member only through a **verified** email
   (platform Q4); otherwise it makes an invite. Two verified members with that email give 409
   `ambiguous`.
9. **Existing member path:** one guarded `UPDATE`: `products` ∪ `connect`, `shows` ∪ show (null
   stays null), `crew_role` set only when it was null (an org-wide role is never overwritten).
   Audited `membership.update` (detail the changed keys) plus `connect.crew.add` (detail
   `member:<person_id>`). Already crew → 409 `already-crew`. Suspended → 409 `suspended`. An owner
   target needs an owner (403 `owner-only`). An acting admin on themselves → 409 `self`.
10. **New person path:** an open invite in the org for that email → it is **extended** in place
    (`connect` and the show added, `crew_role` set when null; audited `invite.update`; no new token,
    `url: null`). Otherwise a new invite through `createInvite` with `{org_role (default member),
    crew_role, products: ["connect"], shows: [show]}`. Audited `invite.create` plus
    `connect.crew.add` (detail `invite:<id>`).
    **One open invite per email** (review 11): R19 also calls `openInviteFor`. An email that already
    has an open org invite answers R19 with 409 `invite-open` (Org → Invites shows `Invite open`).
    So one email and show never has two open `connect` invites, and parking and restoring stay
    unambiguous.
11. **Who may Add crew:** `org-admin` (owners and admins), the same as the Intercom page. A platform
    admin acting for the org may, audited as `platform`, the same as R16 and R19 today. Another org's
    show is 404. **Email lookup is strictly org-scoped** (review 4): only memberships of the guarded
    org are searched. A verified email that belongs to a member of another org gives a plain 201
    invite in this org. The answer, timing and audit rows are the same as for an unknown email, so
    there is no existence oracle.
12. **Capacity first:** R68 reads the show (`getShow`) before committing. A show whose
    `members_total` (new `AdminShow` field: every stored member row, gone rows included, so it counts
    exactly as `reconcile`'s cap check) is already 100 answers 409 `crew_too_large` and changes
    nothing (review 12).
13. **Sync after acceptance:** R11 and the sign-in email accept now sync the invite's shows. The
    caller is the invite's creator while they are still an active owner or admin. Otherwise it is the
    org's oldest active owner (by membership `created_at`), which covers invites made by support
    acting. The sync is skipped (`connect-sync-skipped`) only when the org has no active owner
    (review 3). This Caller exists only to authorise the call in Connect; it is not an audit actor
    (stated in C8). Without this sync a person who just accepted cannot join until an admin opens the
    show.
15. **Liveness:** edits to invited rows never fire `liveConfirm` (they are not in any node config;
    review 10). A carry-over adds one member to the node config and changes nobody else's audio.
16. **PII:** Connect now holds invite emails (`members.email`, `parked_invited.email`). They are never
    logged, appear only in the admin view, and are kept as decision 5 says (documented in Connect
    `CLAUDE.md`; review 8).
14. **Copy removed:** both explanatory hints on Org → Invites ("Whoever opens the link…" and "A
    Google account with this verified address…").

## Review Focus

1. **The invite is accepted while the show is live.** The carry-over must leave every other member's
   rows and effective config byte-identical, with no `gone_at` touched. Test
   `carry_over_while_live_touches_no_other_member` (Task 3).
2. **The accepting person already has a member row** (rejoined org, `gone_at` set). The person row
   wins, the invited row goes, and there is never a duplicate person. Tests
   `person_row_wins_over_invited_row` (Task 3) and `stale_from_invite_converts_nothing` (Task 3).
3. **The same email is added twice, or differs only in case or spaces.** That gives one invite (the
   second extends it) and one Invited row. Test `add_crew_twice_extends_one_invite` (Task 5).
4. **An unverified (Microsoft) member owns the typed email.** No membership changes; an invite is
   made. Test `add_crew_unverified_email_makes_invite` (Task 5).
5. **An invite expires, then the same email is re-invited after the producer has deleted a channel the
   parked overrides named.** The settings are restored without the dangling reference, and the write
   validates. Test `restore_strips_removed_channels` (Task 3).
6. **Two Manage calls overlap around an acceptance** (one has the old crew with the invite entry,
   one the new crew with the person). The person row survives with its carried-over settings, and
   there is never a second row. Tests `stale_crew_after_carry_over_keeps_person_settings` and
   `two_overlapping_syncs_never_duplicate_or_lose_the_person` (Task 3). Manage's crew snapshot must
   read `invites.used_by` and memberships in one D1 batch (Task 4), so one call never lists both the
   invite entry and a person without its `from_invite`.
7. **Add crew on a show at 100 members.** It is refused before anything commits, so the show's
   Manage calls keep working. Test `add_crew_refused_at_capacity_commits_nothing` (Task 5).

## File structure

Connect (`D:/dev/CoreVideo-Connect`, `services/connect`):
- `src/adminApi.ts`: contract. `CrewInvite`, `CrewEntry`, `from_invite`, `AdminShow` member
  `kind | invite`.
- `src/validate.ts`: `parseCrew` accepts both entry shapes; `INVITE_ID`.
- `migrations/0007_invited_members.sql`: members table rebuilt with kind `invited` and columns
  `invite`, `email` and `restored_at`; new table `parked_invited`.
- `src/db.ts`: `MemberRec.invite/email/restored_at`, `Model.parked`, read and write of both,
  `resolveConfig` excludes invited, `prospectiveConfig`, `purgeParked`.
- `src/roles.ts`: `MemberRow.kind` widened.
- `src/showAdmin.ts`: `reconcile` (carry-over, invited rows), `configWrite` and `enableShow`
  validate `prospectiveConfig`, `view` (invited rows, `invite`).
- Tests: `test/validate.test.ts` (or the existing parse tests in `test/rpc.test.ts`),
  `test/showAdmin.test.ts`, `test/join.test.ts`.
- Docs: `CLAUDE.md` members paragraph; spec §7 "Member" line amended (invited).

Manage (CoreVideoPro worktree, `services/platform`):
- `src/connect/adminApi.ts`: re-copied verbatim from the Connect C1 merge commit.
- `src/connect/crew.ts`: snapshot reads open invites and `from_invite`; `crewOf` returns
  `CrewEntry[]`; `now` parameter.
- `src/connect/sync.ts`: `syncConnect(env, caller, show_ids, now)`; `syncAfterAccept`.
- `migrations/0012_invites_used_by.sql`: index for the `from_invite` lookup.
- `src/orgs/invites.ts`: `acceptInvite` and `applyEmailInvites` also return the invite id;
  `extendInvite`.
- `src/orgs/memberships.ts`: `addShowToMembership`.
- `src/connect/addCrew.ts` (new): R68 logic. `src/connect/routes.ts`: R68 registration.
- `src/orgs/routes.ts`, `src/auth/routes.ts`: sync after accept.
- `public/connect-show.js`, `public/connect-show-model.js`: Add crew form, Invited rows, Revoke.
- `src/pages/org.ts`: two hints removed.
- Tests: `test/connect.test.ts`, `test/fakeConnect.ts`, `test/isolation.test.ts`,
  `test/orgs.test.ts`, `test/pages.test.ts`.
- Docs: `docs/reference/platform-api.md` (C7 R68, C8 crew and sync), `docs/BACKLOG.md` row.

## Shared interfaces (referenced by tasks)

```ts
// services/connect/src/adminApi.ts (Manage copies it verbatim)
export type CrewMember = {
  person_id: string; name: string; crew_role: CrewRole | null;
  /** The org invite this person accepted (the newest, if several); absent = null. */
  from_invite?: string | null;
};
/** An open org invite that would make its holder crew of the show. */
export type CrewInvite = { invite_id: string; name: string; email: string | null; crew_role: CrewRole | null };
// email: the invite's email, lower-cased and trimmed by Manage (the park/restore key); null when the invite has none.
export type CrewEntry = CrewMember | CrewInvite;
// Every ConnectAdminApi org method: `crew: CrewEntry[]` (was CrewMember[]).
// AdminShow.members[i]: kind "person" | "guest_link" | "invited"; invite: string | null (the i_ id, invited only);
//   restored_at: number | null (Unix s; invited rows restored from parked settings).
// AdminShow.members_total: number (every stored member row, gone included; R68's capacity check).
// A person row keeps `invite` (the invite it was carried over from) as provenance; null for people never invited.
// For an invited row, `effective` is the config they would get as a person, with person: null.
```

- Ids: `INVITE_ID = /^i_[A-Za-z0-9_-]{16}$/` (Manage `newId("i")`), the same as Manage `ID_RE.i`.
- Connect `parseCrew` keys: `{person_id, name, crew_role}`, `{person_id, name, crew_role,
  from_invite}` or `{invite_id, name, email, crew_role}` (email: null or lower-case, at most 320, one `@`). Any other key set, a duplicate person or invite
  id, or a `from_invite` equal to an `invite_id` in the same list → 400 `crew`.
- Manage R68 request: `{email?: string, person_id?: string, crew_role: "td"|"a1"|"a2"|"gfx"|"producer"|null,
  org_role?: "member"|"admin"|"owner"}`, exactly one of `email` and `person_id` (else 400 `bad-target`).
  `org_role` applies to a new invite only (default `member`).
- R68 answer: `200 {added: "member", person: PersonView, connect: AdminShow | null}` or
  `201 {added: "invite", invite: InviteView, url: string | null, connect: AdminShow | null}`.
  `url` is null when an open invite was extended. `connect` is null when Connect was unavailable
  after the commit (the change stands).
- R68 errors: 400 `bad-target` `bad-email` `bad-crew-role` `bad-org-role` `bad-shows`; 403
  `owner-only`; 404 `not-found` (show, or `person_id` not in the org); 409 `already-crew`
  `suspended` `ambiguous` `self` `conflict` `crew_too_large`; 503 `connect-unavailable` (capacity
  read failed, nothing committed).

## Execution

Per platform spec 12.1. "Most capable model" = Fable 5.1 today; confirm before starting.

| Task | Repo | PR | Method | Builds | Reviews |
|---|---|---|---|---|---|
| 1 Connect: crew contract and parsing | Connect | C1 | Subagent | Opus | per-task Sonnet |
| 2 Connect: invited member storage | Connect | C1 | Subagent, data migration | Opus | per-task Fable (migration keeps every row) |
| 3 Connect: reconcile carry-over and view | Connect | C1 | Subagent, on-air critical | Opus | per-task Fable, briefed to attack carry-over and joinability |
| 4 Manage: crew snapshot with invites, sync after accept | CoreVideoPro | P1 | Subagent | Opus | per-task Fable |
| 5 Manage: R68 Add crew | CoreVideoPro | P1 | Subagent, security-critical | Opus | per-task Fable, briefed to attack (isolation, owner-only, email matching) |
| 6 Manage UI: Add crew, Invited rows, hints removed | CoreVideoPro | P2 | Subagent with impeccable | Opus | impeccable review + comms-domain check + per-task Sonnet |
| 7 Deploy and live proof | both | none | **Native only** | session | **owner yes** for each deploy |

Run order: addendum `docs/platform-add-crew` merged → **C1 (1-3) merged** → **Connect deployed** (owner
yes; it accepts the old and new crew shapes) → P1 (4-5) re-copies `adminApi.ts` from C1's merge
commit, merged → P2 (6) merged → Manage deployed (owner yes) → live proof. Before each merge, run a
whole-branch review on the most capable model. Each PR updates the docs it touches in the same
change.

---

### Task 1: Connect: crew contract and parsing

**Files:**
- Modify: `services/connect/src/adminApi.ts` (types under "caller context", `AdminShow.members`, every org method's `crew` parameter)
- Modify: `services/connect/src/validate.ts` (`parseCrew`, new `INVITE_ID`)
- Modify: `services/connect/src/showAdmin.ts`, `src/rpc.ts` (types only: `CrewEntry[]`)
- Test: `services/connect/test/rpc.test.ts` (the parse tests sit there with `admin_api_mirrors_proto_types`)

**Interfaces:**
- Produces: `CrewMember`, `CrewInvite`, `CrewEntry` (Shared interfaces); `parseCrew(v: unknown): CrewEntry[]`, with `from_invite` normalised to `string | null`; `export const INVITE_ID`; `isInvite(c: CrewEntry): c is CrewInvite` (in `validate.ts`, `"invite_id" in c`); `AdminShow` gains `members_total: number` and member `invite`, `restored_at` (Shared interfaces).

- [ ] **Step 1: Write the failing tests**

```ts
it("parse_crew_accepts_people_invites_and_from_invite", () => {
  const p = personId(), q = personId(), inv = "i_" + "A".repeat(16);
  const crew = parseCrew([
    { person_id: p, name: "Ann", crew_role: "td" },
    { person_id: q, name: "Bo", crew_role: null, from_invite: "i_" + "B".repeat(16) },
    { invite_id: inv, name: "cy@example.com", email: "cy@example.com", crew_role: "a1" },
  ]);
  expect(crew[0]).toEqual({ person_id: p, name: "Ann", crew_role: "td", from_invite: null });
  expect(crew[1]).toMatchObject({ from_invite: "i_" + "B".repeat(16) });
  expect(crew[2]).toEqual({ invite_id: inv, name: "cy@example.com", email: "cy@example.com", crew_role: "a1" });
});
it("parse_crew_refuses_bad_invite_entries", () => {
  const inv = "i_" + "A".repeat(16);
  for (const bad of [
    [{ invite_id: "inv_x", name: "a", email: null, crew_role: null }],
    [{ invite_id: inv, name: "a", email: "Upper@Example.com", crew_role: null }],
    [{ invite_id: inv, name: "a", crew_role: null }],
    [{ invite_id: inv, name: "a", email: null, crew_role: null }, { invite_id: inv, name: "b", email: null, crew_role: null }],
    [{ invite_id: inv, person_id: personId(), name: "a", email: null, crew_role: null }],
    [{ person_id: personId(), name: "a", crew_role: null, from_invite: inv }, { invite_id: inv, name: "b", email: null, crew_role: null }],
    [{ person_id: personId(), name: "a", crew_role: null, from_invite: "x" }],
  ]) expect(() => parseCrew(bad)).toThrow(/crew/);
});
it("invite_entry_without_name_is_named_invite_link", () => {
  expect(parseCrew([{ invite_id: "i_" + "A".repeat(16), name: "", email: null, crew_role: null }])[0]).toMatchObject({ name: "Invite link" });
});
```

- [ ] **Step 2: Run it to make sure it fails**

Run: `cd services/connect && npx vitest run test/rpc.test.ts -t parse_crew`
Expected: FAIL (`invite_id` refused as an unknown key).

- [ ] **Step 3: Implement the types and `parseCrew`**

`from_invite` may be absent (treated as null) or `null` or `INVITE_ID`. One `seen` set holds person
ids and another holds invite ids. The `from_invite` versus `invite_id` collision is checked after the
loop. `adminApi.ts` stays self-contained (no imports). `admin_api_mirrors_proto_types` must stay
green.

- [ ] **Step 4: Run the tests**

Run: `cd services/connect && npm run typecheck && npx vitest run`
Expected: PASS. The existing crew tests are unchanged.

- [ ] **Step 5: Commit**

```bash
git add services/connect/src services/connect/test
git commit -m "Connect contract: invite crew entries and from_invite"
```

### Task 2: Connect: invited member storage

**Files:**
- Create: `services/connect/migrations/0007_invited_members.sql`
- Modify: `services/connect/src/db.ts` (`MemberRec`, `loadShow` member select, `inserts`, `resolveConfig`, new `prospectiveConfig`), `src/roles.ts` (`MemberRow.kind`)
- Test: `services/connect/test/showAdmin.test.ts` (new `describe("invited members")`), `services/connect/test/migrations.test.ts` (new)
- Modify: the test pool config (`vitest.config.ts` / test wrangler config): a second, empty D1 binding `MIGRATE_DB` for the migration test only

**Interfaces:**
- Consumes: Task 1 types.
- Produces: `MemberRec = MemberRow & { invite: string | null; email: string | null; restored_at: number | null; overrides; gone_at }`;
  `Model.parked: ParkedRec[]` with `ParkedRec = { email: string; role: RoleId | null; tally_pin: number | null; overrides: Overrides; parked_at: number }`
  (loaded in `loadShow`'s batch, rewritten by `writeModel` under the same version guard, never in any config);
  `purgeParked(db: D1Database, now: number): Promise<number>` (deletes entries with `parked_at <= now - PARK_TTL_S`; wired into the existing cron beside `purgeGoneMembers`); with `MemberRow.kind: "person" | "guest_link" | "invited"`; `resolveConfig(m: Model): ShowConfig` (invited excluded, the node's config); `prospectiveConfig(m: Model): ShowConfig` (every member; each invited row resolved as kind `person` with placeholder person `p_` + the 16 characters after `mb_`, for validation only).

Migration, in this order (review 1: the child tables `assigns`, `member_feeds` and `member_ifbs`
reference `members` with no ON DELETE. Under `defer_foreign_keys` a `DROP` counts deferred
violations, and only re-inserting rows into a table **named `members`** clears them. So the old table
is never renamed into place):
1. `PRAGMA defer_foreign_keys = true;`
2. `CREATE TABLE members_old AS SELECT * FROM members;` (holding copy, no constraints).
3. `DROP TABLE members;`
4. `CREATE TABLE members (...)` with the 0005 columns plus `invite TEXT`, `email TEXT` and
   `restored_at INTEGER`. CHECKs: `kind IN ('person','guest_link','invited')`; `(kind = 'person') =
   (person IS NOT NULL)`; `kind <> 'invited' OR invite IS NOT NULL`; `kind <> 'guest_link' OR invite
   IS NULL`; `gone_at IS NULL OR kind = 'person'`; `(email IS NULL AND restored_at IS NULL) OR kind =
   'invited'`. `STRICT`.
5. `INSERT INTO members (<0005 columns>) SELECT <0005 columns> FROM members_old;` (the new columns
   are NULL).
6. `DROP TABLE members_old;`
7. Recreate the indexes: `members_person` as in 0005, plus `CREATE UNIQUE INDEX members_invite ON
   members (show_id, invite) WHERE invite IS NOT NULL` (across kinds).
8. `CREATE TABLE parked_invited (show_id TEXT NOT NULL REFERENCES shows (id), email TEXT NOT NULL, role
   TEXT, tally_pin INTEGER, controller INTEGER, all_talk INTEGER, overrides TEXT NOT NULL, parked_at
   INTEGER NOT NULL, PRIMARY KEY (show_id, email)) STRICT;` (`overrides` is JSON: assigns, feeds and
   IFBs).

The header comment says what happens to existing rows: every member row is kept and child rows are
untouched. Nothing else in this plan rebuilds a table; any later rebuild follows the same
holding-table recipe.

- [ ] **Step 1: Write the failing tests**

```ts
it("invited_row_round_trips_and_is_not_in_node_config", async () => {
  const s = await seedShow(deps);                       // existing helper
  const snap = (await loadShow(env.DB, s.show))!;
  const m = structuredClone(snap.model);
  m.members.push({ id: memberId(), kind: "invited", person: null, invite: "i_" + "A".repeat(16), name: "cy@example.com",
    role: "talent", tally_pin: null, overrides: NO_OVERRIDES, gone_at: null });
  expect(await writeModel(env.DB, snap.model.row.version, m)).toBe(true);
  const back = (await loadShow(env.DB, s.show))!.model;
  expect(back.members.find((x) => x.kind === "invited")?.invite).toBe("i_" + "A".repeat(16));
  expect(resolveConfig(back).members.some((x) => x.name === "cy@example.com")).toBe(false);
  expect(validateShowConfig(prospectiveConfig(back))).toBeNull();
});
it("parked_settings_round_trip_and_purge_after_90_days", async () => {
  // writeModel with model.parked [{email: "cy@example.com", role: "talent", overrides, tally_pin: 7, parked_at: T0}] → loadShow returns it;
  // purgeParked(env.DB, T0 + 7_776_000 - 1) keeps it; purgeParked(env.DB, T0 + 7_776_000) deletes it
});
it("members_table_refuses_inconsistent_invited_rows", async () => {
  // direct INSERTs that each throw: kind 'invited' with person set; kind 'invited' without invite; kind 'guest_link' with invite;
  // invited with gone_at; a person with email or restored_at; two rows with the same (show_id, invite) of
  // different kinds (person + invited). A person row WITH invite (provenance) is accepted.
});
// test/migrations.test.ts
it("migration_0007_keeps_every_row_on_a_populated_db", async () => {
  // applyD1Migrations(env.MIGRATE_DB, migrations.slice(0, 6)); seed by SQL one show with person, guest_link and
  // gone members, assigns, member_feeds, member_ifbs, feeds (publisher = a member), ifbs (talent = a member),
  // guest_links; record count(*) of each; applyD1Migrations(env.MIGRATE_DB, [migrations[6]]) resolves (COMMIT ok);
  // every count is equal, every member row is unchanged column for column, PRAGMA foreign_key_check returns no rows,
  // members_old does not exist, and parked_invited exists and is empty
});
```

- [ ] **Step 2: Run them to make sure they fail**

Run: `cd services/connect && npx vitest run test/showAdmin.test.ts test/migrations.test.ts -t "invited|migration_0007|parked"`
Expected: FAIL (CHECK constraint on `kind`; no migration 0007).

- [ ] **Step 3: Write the migration, widen the types, implement `prospectiveConfig`, and filter invited rows in `resolveConfig`**

- [ ] **Step 4: Run every test**

Run: `cd services/connect && npm run typecheck && npx vitest run`
Expected: PASS, with every existing test unchanged (no invited rows exist yet).

- [ ] **Step 5: Commit**

```bash
git add services/connect/migrations/0007_invited_members.sql services/connect/src services/connect/test
git commit -m "Connect: invited members stored, never in node config"
```

### Task 3: Connect: reconcile carry-over and view

**Files:**
- Modify: `services/connect/src/showAdmin.ts` (`reconcile`; `configWrite` and `enableShow` validate both `resolveConfig(next)` (the node's config: an invited publisher or talent is `missing_member` there) and `prospectiveConfig(next)` (the carry-over can never be invalid), first failure wins; `view`)
- Modify: `services/connect/CLAUDE.md` (members model; invite emails are PII held by Connect, never logged, retained per decision 5), `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` §7 Member line ("Amended 2026-12-24: an invited person is a member before they accept; settings carry over to whoever accepts the invite (the link is a bearer credential), the row taking their name; expired or revoked invites park settings for 90 days")
- Test: `services/connect/test/showAdmin.test.ts`, `services/connect/test/join.test.ts`

**Interfaces:**
- Consumes: Tasks 1-2.
- Produces: `reconcile(model: Model, show: PlatformShow, crew: CrewEntry[], live: boolean, now: number): Model | Fail`. `AdminShow` members include invited rows with `invite` set. Every other method is unchanged.

`reconcile` order (one pure pass; the caller's `configWrite` makes it atomic):
0. **Already accepted:** an invite entry whose `invite_id` equals a person row's `invite` (provenance)
   means that person row is kept as it is (no `gone_at`, no drop, even if this call's person entries
   lack the person) and nothing is added for the entry. This is how a stale or overlapping call
   behaves.
1. For each person entry with no person row (present or gone), whose `from_invite` names an invited
   row: change that row in place to `kind 'person'`, `person`, `email = restored_at = null`, `name`
   (the accepter's). Keep `id`, `invite` (provenance), `role`, `overrides` and `tally_pin`.
2. For each person entry that has a person row (present or gone, live or not) and whose `from_invite`
   names an invited row: park that invited row's settings (when it has an email), then drop it.
3. Person rows: today's rule (rename, `gone_at`, drop).
4. Invited rows whose invite is not an invite entry (and was not converted): drop at once (never
   live). When the row has an `email`, park its role, overrides and tally pin under (show, email),
   replacing any older park. Rows still listed: `name` follows the entry.
5. New invite entries: when a park exists for (show, `email`), push an Invited row with the parked
   settings (refs stripped), `restored_at = now`, and delete the park. Otherwise push `{kind:
   "invited", invite, email, name, role: defaultRole(crew_role)}`. When `show.archived`, set
   `parked = []`.
6. New person entries: today's rule. Then the cap check over all rows (`CREW_TOO_LARGE`).

- [ ] **Step 1: Write the failing tests**

```ts
it("invite_entry_adds_invited_row_editable_by_putMember", async () => {
  // getShow with crew [{invite_id: I, name: "cy@example.com", crew_role: "a1"}]
  // → members has {kind: "invited", invite: I, person: null, role: "a1"}
  // putMember on that member id with overrides.assigns [{channel: 1, talk: true, listen: true, level_db: 0, pan: 0}] → ok
});
it("carry_over_keeps_member_id_role_overrides_and_pin", async () => {
  // after the above plus tally_pin 4321: getShow with crew [{person_id: P, name: "Cy", crew_role: "a1", from_invite: I}]
  // → one member with the same id, kind "person", person P, invite I (provenance), email null, name "Cy", role and overrides and tally_pin as set
  // → resolveConfig(model).members contains it with those assigns
});
it("carry_over_while_live_touches_no_other_member", async () => {
  // a live placement (existing helper), members A (person) and invited I; snapshot every other member's
  // resolveConfig entry and gone_at; carry over I → those are deepEqual, and no gone_at was set
});
it("person_row_wins_over_invited_row", async () => {
  // a person row for P with its own overrides (cases: present; gone_at set while live; gone_at while not live) plus invited row I (email cy@);
  // crew [{person_id: P, ..., from_invite: I}] → exactly one row for P with P's overrides, gone_at null; no invited row;
  // I's settings are in model.parked under cy@ in every case
});
it("stale_crew_after_carry_over_keeps_person_settings", async () => {
  // carry over I to P; then reconcile with the pre-accept crew [{invite_id: I, ...}] (P absent) →
  // P's row unchanged (id, invite I, overrides, no gone_at); no invited row added
});
it("two_overlapping_syncs_never_duplicate_or_lose_the_person", async () => {
  // two configWrite calls from the same snapshot, one with the old crew and one with the new, in both orders →
  // the final model has exactly one row with invite I, kind person, person P, with the prepared settings
});
it("invite_entry_for_an_existing_crew_member_email", async () => {
  // person P named "cy@example.com" is crew; invite entry I with email cy@example.com → a separate Invited row; P untouched
});
it("stale_from_invite_converts_nothing", async () => {
  // invited row I2; crew [{person_id: P, from_invite: I1}, {invite_id: I2}] → P gets a fresh row, I2 stays invited
});
it("revoked_or_expired_invite_drops_row_and_its_overrides", async () => {
  // invited row I with overrides; crew without I (live and not live) → no row, no assigns/member_feeds/member_ifbs rows for its id
});
it("expired_invite_parks_and_reinvite_restores", async () => {
  // invited row I (email cy@example.com) with role talent, overrides, tally_pin 7 → crew without I → no row, model.parked has it;
  // crew with new invite I2 for cy@example.com → Invited row with those settings, restored_at set, parked empty
});
it("restore_strips_removed_channels", async () => {
  // park with an override on channel 5; putChannels removes 5; re-invite → restored overrides lack channel 5; write validates
});
it("parked_settings_never_reach_a_person_without_from_invite", async () => {
  // park for cy@example.com; crew [{person_id: P, name: "cy@example.com", from_invite: null}] → P gets a fresh row with default role; park kept
});
it("other_show_or_other_email_never_restores", async () => {
  // park on show S for cy@; invite cy@ on show T → fresh row on T; invite dee@ on S → fresh row; S park kept
});
it("invite_without_email_is_not_parked", async () => {});
it("archiving_the_show_clears_parked_settings", async () => {});
it("invites_count_toward_100_members", async () => {
  // 99 people + 2 invite entries → 409 crew_too_large; getShow still answers (overCap)
});
it("invited_row_cannot_publish_feed_or_be_ifb_talent", async () => {
  // putFeeds with publisher = invited id → 400 missing_member; putIfbs with talent = invited id → 400 missing_member
});
it("prospective_config_blocks_writes_that_would_break_carry_over", async () => {
  // putMember on an invited row with an override naming channel 999 → 400 missing_channel (checkRefs)
  // and a model whose invited row would fail validateShowConfig is refused by configWrite with that code
});
// test/join.test.ts
it("invited_row_is_never_joinable", async () => {
  // createLink for the invited member id → 404 not_found; findJoinTarget(show, any person) never returns it;
  // myShowRows excludes the show for a person with no person row; CREW_COUNT in a reservation excludes invited rows
});
```

- [ ] **Step 2: Run them to make sure they fail**

Run: `cd services/connect && npx vitest run test/showAdmin.test.ts test/join.test.ts -t "invite|carry_over|person_row_wins|stale_from|prospective"`
Expected: FAIL.

- [ ] **Step 3: Implement the `reconcile` steps above, the validation switch and the view**

`view`: the members filter stays `gone_at === null`. For invited rows `effective` is taken from
`prospectiveConfig(m)` with `person: null`. `invite` is set on invited rows and on carried-over person
rows. `restored_at` is set on invited rows only. `members_total = m.members.length`.
A restore logs `{"msg":"invited settings restored", show, member}` (no email).

- [ ] **Step 4: Run every test**

Run: `cd services/connect && npm run typecheck && npx vitest run && cd ../.. && npm test --workspaces --if-present`
Expected: PASS.

- [ ] **Step 5: Commit, then open PR C1** (Tasks 1-3; body lists the deploy step: migration 0007 then Worker; no AMI)

```bash
git add services/connect docs/superpowers/specs/2026-12-19-corevideo-connect-design.md
git commit -m "Connect: invited crew rows carry over to the person on acceptance"
```

### Task 4: Manage: crew snapshot with invites, sync after accept (CoreVideoPro)

Before any code: file the issue in `iamfatness/CoreVideoPro` (label `backlog`) "Connect Add crew:
assign people to a show's Intercom by email (invited rows carry over)", with done-when taken from the
addendum, and add its `docs/BACKLOG.md` row in this PR.

**Files:**
- Modify: `services/platform/src/connect/adminApi.ts` (re-copied verbatim from C1's merge commit; header names it)
- Modify: `services/platform/src/connect/crew.ts`, `src/connect/sync.ts`, `src/connect/routes.ts` (`crewFor(..., ctx.now)`), `src/shows/routes.ts`, `src/orgs/routes.ts` (`syncConnect` gains `now`)
- Modify: `services/platform/src/orgs/invites.ts` (`acceptInvite`, `applyEmailInvites` return the invite id; `openInviteFor`, used by R19's 409 `invite-open` and by Task 5), `src/orgs/routes.ts` R11 and R19, `src/auth/routes.ts` sign-in, `public/org.js` (`Invite open` status)
- Create: `services/platform/migrations/0012_invites_used_by.sql` (`CREATE INDEX invites_used_by ON invites (org_id, used_by) WHERE used_by IS NOT NULL`; next free number at execution)
- Modify: `services/platform/test/fakeConnect.ts` (keeps the crew entries as sent; reconciles invited rows with Connect's rule for the R68 tests)
- Test: `services/platform/test/connect.test.ts`, `test/orgs.test.ts`
- Docs: `docs/reference/platform-api.md` C8 (Crew, Crew sync bullets)

**Interfaces:**
- Consumes: the C1 contract.
- Produces: `openInviteFor(db, org: OrgCtx, email: string, now: number): Promise<InviteView | null>` (the newest open org invite with that email, org-scoped); `crewSnapshot(db, org_id, now: number): Promise<CrewSnapshot>`; `crewOf(snap, show_id): CrewEntry[]`; `crewFor(db, org_id, show_id, now): Promise<CrewEntry[]>`; `syncConnect(env, caller, show_ids, now): Promise<void>`; `acceptInvite(...): Promise<{ org_id: string; invite_id: string } | null>`; `applyEmailInvites(...): Promise<{ org_id: string; invite_id: string }[]>`; `syncAfterAccept(env: Env, accepted: { org_id: string; invite_id: string }, now: number): Promise<void>`.

Snapshot additions, in the same `db.batch`:
- Members select gains `(SELECT i.id FROM invites i WHERE i.org_id = m.org_id AND i.used_by =
  m.person_id ORDER BY i.used_at DESC, i.id LIMIT 1) AS from_invite`.
- A fourth statement: `SELECT id, email, crew_role, shows FROM invites i WHERE i.org_id = ? AND
  i.used_at IS NULL AND i.revoked_at IS NULL AND i.expires_at > ? AND ${orgInviteOk("i")} AND
  json_type(i.products) = 'array' AND EXISTS (SELECT 1 FROM json_each(i.products) WHERE value =
  'connect') ORDER BY i.created_at, i.id`.

Each invite entry sends `email` lower-cased and trimmed (as `parseInviteEmail` stores it), or null.
Shows parse fails closed (`CrewUnavailable`), as for members. `crewOf` filters invites like members
and lists people first, then invites, with `MAX_CREW` over the total.

`syncAfterAccept`: reads the invite's `created_by` and its `shows`. The caller is `{person_id,
org_id, org_role, platform_roles: [], acting: false}` for the creator when their membership is an
active `owner` or `admin`. Otherwise it is the org's oldest active owner (`ORDER BY created_at,
person_id LIMIT 1`). With neither, it logs `connect-sync-skipped` and returns. It syncs the invite's
shows (or `"all"` when null). R11 and the sign-in run it through `defer`. C8 says this Caller is for
Connect's authorisation only (audit rows name the accepting person, as today).

- [ ] **Step 1: Write the failing tests**

```ts
it("crew_lists_open_connect_invites_for_the_show", async () => {
  // invites: open connect [S] (email), open connect null (no email), open pro-only, revoked, expired, used,
  // owner invite whose creator was demoted → crewFor(S) invite entries exactly the first two,
  // names "x@example.com" and "Invite link", email "x@example.com" and null, crew_role as stored
});
it("crew_names_the_accepted_invite_as_from_invite", async () => {
  // accept invite I (connect, [S]) as P → crewFor(S) has {person_id: P, ..., from_invite: I} and no {invite_id: I}
});
it("crew_unreadable_invite_shows_fails_closed", async () => {
  // invites.shows = "not json" → crewFor rejects with CrewUnavailable; getShow route answers 500, Connect not called
});
it("accept_syncs_invite_shows_as_its_creator", async () => {
  // admin A invites (connect, [S]); P accepts via R11 → fakeConnect recorded syncCrew for S with caller.person_id A,
  // org_role "admin", crew containing P with from_invite
});
it("accept_syncs_as_oldest_owner_when_creator_lost_standing", async () => {
  // creator demoted to member → syncCrew recorded with caller = the oldest active owner
});
it("accept_syncs_when_creator_is_support", async () => {
  // invite created by a platform admin acting (no membership) → syncCrew with caller = the oldest active owner
});
it("accept_skips_sync_only_without_an_active_owner", async () => {
  // no active owner (fixture) → no syncCrew; log "connect-sync-skipped"
});
it("from_invite_is_newest_used_invite", async () => {
  // P accepted I1, was removed, re-invited, accepted I2 → crewFor has from_invite I2
});
it("concurrent_accept_and_revoke_only_one_wins", async () => {
  // Promise.all([R11 accept I, R20 revoke I]) → either (membership, invite used, crew has P from_invite I, no invite entry)
  // or (no membership, invite revoked, no invite entry): never both, never neither
});
it("r19_refuses_a_second_open_invite_for_an_email", async () => {
  // open invite for x@ → R19 {email: "X@example.com", ...} → 409 invite-open; one open invite
});
it("email_invite_at_sign_in_syncs_too", async () => { /* Google verified sign-in path → syncCrew recorded */ });
```

- [ ] **Step 2: Run them to make sure they fail**

Run: `cd services/platform && npx vitest run test/connect.test.ts test/orgs.test.ts -t "crew_|accept_|email_invite_at"`
Expected: FAIL.

- [ ] **Step 3: Implement (as above), re-copy `adminApi.ts`, add the migration, update C8**

- [ ] **Step 4: Run the gate**

Run: `cd services/platform && npm run typecheck && npx vitest run`
Expected: PASS, including `test/isolation.test.ts` unchanged.

- [ ] **Step 5: Commit**

```bash
git add services/platform docs/reference/platform-api.md docs/BACKLOG.md
git commit -m "Manage: send open Connect invites and from_invite in the crew; sync after accept"
```

### Task 5: Manage: R68 Add crew (CoreVideoPro)

**Files:**
- Create: `services/platform/src/connect/addCrew.ts`
- Modify: `services/platform/src/orgs/memberships.ts` (`addShowToMembership`), `src/orgs/invites.ts` (`extendInvite`, `openInviteFor`)
- Modify: `services/platform/src/connect/routes.ts` (R68 registered; header list)
- Test: `services/platform/test/connect.test.ts` (`describe("R68 add crew")`), `test/isolation.test.ts` (R68 case)
- Docs: `docs/reference/platform-api.md` C7 (R68 row and rules), C8 audit list (`connect.crew.add`)

**Interfaces:**
- Consumes: Task 4 `crewFor`, `connectCall`, `callerOf`; `createInvite`, `parseInviteEmail`, `parseCrewRole`, `parseOrgRole`.
- Produces:
  - `addShowToMembership(db, org: OrgCtx, actor: AuditActor, person_id: string, show_id: string, crew_role: string | null, now: number): Promise<PersonView>`: one guarded `UPDATE ... WHERE org_id = ? AND person_id = ? AND status = 'active' AND products = ? AND shows IS ? AND crew_role IS ?` (the values just read). No row changed → 409 `conflict`. Throws 409 `already-crew`, `suspended`, `self` and 403 `owner-only` before writing.
  - `openInviteFor` (from Task 4).
  - `extendInvite(db, org, actor, id: string, show_id: string, crew_role: string | null, now): Promise<InviteView>`: guarded on the invite still being open and on its current `products`, `shows` and `crew_role`. An owner invite edited by an admin → 403 `owner-only`. Audited `invite.update`.
  - `addCrewRoute(ctx: Ctx): Promise<Response>`: R68, `auth: "org-admin"`, pattern `${SHOW}/crew`.

Route order: show (`onShow`, 404) → body (exactly one target; `email` through `parseInviteEmail`
with null refused as `bad-target`; `person_id` against `ID_RE.p`) → `getShow` (unavailable → 503;
`members_total >= 100` → 409 `crew_too_large`) → target resolution (`person_id`: the org's member or
404; `email`: verified members of the org with `lower(people.email) = email`, LIMIT 2, two → 409
`ambiguous`) → member path or invite path → one `connect.crew.add` audit row → a fresh `getShow` for
`connect`; when its new invited row has `restored_at`, a `connect.crew.restore` audit row too.

- [ ] **Step 1: Write the failing tests**

```ts
describe("R68 add crew", () => {
  it("existing_member_gets_show_and_connect_without_invite", async () => {
    // member M products ["pro"], shows [S2], crew_role null → R68 {person_id: M, crew_role: "a1"} → 200 added "member";
    // membership products ["pro","connect"], shows [S2, S], crew_role "a1"; no invites row; audit membership.update
    // detail "crew_role,products,shows" and connect.crew.add detail "member:M"; connect.members has M as kind person
  });
  it("member_with_every_show_keeps_null_and_role_is_not_overwritten", async () => {
    // shows null, crew_role "td", no connect → products + connect, shows still null, crew_role still "td"
  });
  it("already_crew_is_409", async () => { /* connect + S already → 409 already-crew; nothing written, no audit */ });
  it("suspended_member_is_409", async () => {});
  it("admin_cannot_change_an_owner_and_cannot_invite_an_owner", async () => {
    // target owner without connect, caller admin → 403 owner-only; {email, org_role: "owner"} by admin → 403 owner-only
  });
  it("new_email_makes_preset_invite_and_returns_link_once", async () => {
    // {email: " New@Example.com ", crew_role: "gfx"} → 201 added "invite", invite.email "new@example.com",
    // org_role "member", products ["connect"], shows [S], url matches /\/invite#[A-Za-z0-9_-]{32}$/;
    // connect.members has {kind: "invited", invite: invite.id, name: "new@example.com"}; the token is in no audit row or log
  });
  it("add_crew_twice_extends_one_invite", async () => {
    // same email twice (second "NEW@example.com") → one open invite; second answer url null, audit invite.update
  });
  it("open_pro_invite_is_extended_with_connect_and_show", async () => {});
  it("add_crew_unverified_email_makes_invite", async () => {
    // member with Microsoft (unverified) email x@y → {email: "x@y"} → added "invite"; membership unchanged
  });
  it("two_verified_members_with_the_email_is_ambiguous", async () => {});
  it("add_crew_refused_at_capacity_commits_nothing", async () => {
    // fakeConnect show with 100 members → 409 crew_too_large; no invites, memberships or audit rows changed
  });
  it("connect_down_before_commit_is_503_and_commits_nothing", async () => {});
  it("connect_down_after_commit_answers_with_connect_null", async () => {});
  it("acting_platform_admin_is_audited_as_platform", async () => {
    // acting for the org: membership.update / invite.create and connect.crew.add rows have actor_kind "platform"
  });
  it("capacity_counts_gone_rows_like_reconcile", async () => {
    // fakeConnect: 99 visible members + 1 gone (members_total 100) → 409 crew_too_large; nothing committed
  });
  it("reinvite_after_revoke_audits_restore", async () => {
    // R68 invite → R20 revoke → R68 same email → answer connect member has restored_at; audit connect.crew.restore detail the new invite id
  });
  it("picked_microsoft_member_takes_member_path", async () => {
    // member with unverified Microsoft email → R68 {person_id} → 200 added "member"; no invite
  });
  it("revoked_invite_row_leaves_the_grid", async () => {
    // R68 invite → R20 revoke → R52 getShow: no invited row
  });
});
// test/isolation.test.ts: org B's admin → R68 on A's show 404; on B's show with {person_id: A's person} 404;
// on B's show with {email: <A-member's verified email>} → 201 invite in B, answer shape identical to an unknown email,
// A's membership, invites and audit untouched; acting platform admin on A's show (acting for B) 404;
// acting for A → audited actor_kind "platform"; nothing written in A by any B call
```

- [ ] **Step 2: Run them to make sure they fail**

Run: `cd services/platform && npx vitest run test/connect.test.ts test/isolation.test.ts -t "R68|add_crew|isolation"`
Expected: FAIL (no route R68).

- [ ] **Step 3: Implement `addShowToMembership`, `openInviteFor`, `extendInvite` and `addCrewRoute`, and register R68**

- [ ] **Step 4: Run the gate**

Run: `cd services/platform && npm run typecheck && npx vitest run`
Expected: PASS.

- [ ] **Step 5: Commit, then open PR P1** (Tasks 4-5, `Fixes #<issue>` only if Task 6 is not needed for done-when; otherwise `Part of #<issue>`)

```bash
git add services/platform docs/reference/platform-api.md
git commit -m "Manage R68: Add crew to a show's Intercom (member or preset invite)"
```

### Task 6: Manage UI: Add crew, Invited rows, hints removed (CoreVideoPro)

Load `impeccable` before the first edit. The design follows the Crew tab's existing look (split
matrix, `pill`, `field`, `linkOnce`).

**Files:**
- Modify: `services/platform/public/connect-show.js` (`renderCrew`, `memberEditor`, a new `addCrewForm`)
- Modify: `services/platform/public/connect-show-model.js` (`gridView` row `invited` flag; `connectError` codes for R68)
- Modify: `services/platform/src/pages/org.ts` (both invite hints and their `aria-describedby` references removed)
- Test: `services/platform/test/pages.test.ts`; `test/e2e.test.ts` or the existing page-model unit tests for `gridView`

**Interfaces:**
- Consumes: R68 (Task 5), R15 people (the datalist), R20 revoke, R52 view (`kind "invited"`, `invite`).
- Produces: UI only.

UI (labels, values, actions and status only; no sentences):
- Crew tab, above the counts: a form **Add crew** with one control, **Email or member**: an ARIA
  combobox that filters R15 people by name or email as you type (every member, Microsoft included;
  each option shows name and email, plus `Crew` when already crew of this show). Picking an option
  sends `person_id`; anything else typed is sent as `email`. Then **Crew role** (None, TD, A1, A2,
  GFX, Producer) and **Org role** (Member default, Admin, plus Owner only for owners; hidden while a
  member is picked). Button **Add**.
- Result flash: `Added: <name>`, `Invite updated`, `Settings restored` (beside the link when new), or the invite URL through `linkOnce` with
  **Copy link** (shown once, like guest links). Errors are short status labels through
  `connectError`: `Already crew`, `Suspended`, `Owner only`, `Show full`, `Two people have this
  email`, `Intercom unavailable`.
- Counts: `Crew N`, `Invited N` (only when N > 0), `Guests N`.
- Invited rows sit in the Crew part of the grid in the same columns with an `Invited` pill beside
  the name. The member editor heading shows the `Invited` tag. The editor has **Revoke invite**
  (R20, then reload R52) and no link controls. Edits to invited rows never call `liveConfirm`. Invited rows are left out of the feed publisher and
  IFB talent pickers (`memberOptions`).
- Org → Invites: remove `Whoever opens the link while it's open joins with this membership. Links
  last 14 days and work once.` and `A Google account with this verified address joins when it signs
  in. Anyone else needs the link.`

- [ ] **Step 1: Write the failing tests**

```ts
it("org_invites_have_no_explanatory_hints", async () => {
  const html = await page("/org");                      // existing pages helper
  expect(html).not.toContain("verified address joins");
  expect(html).not.toContain("Whoever opens the link");
  expect(html).not.toContain("invite-email-hint");
});
it("add_crew_combobox_filters_members_by_name_or_email", () => {
  // model helper crewCandidates(people, show, "ann") → matches name "Ann Lee" and email "x.ann@y"; picked → {person_id}
});
it("invited_editor_hides_link_controls_and_never_live_confirms", () => {
  // memberEditor for an invited row on a live show (sessions 3): no link create/revoke controls; liveConfirm(show, ...) for an
  // invited member's crosspoint returns no confirmation (model helper)
});
it("grid_view_marks_invited_rows_and_counts_them", () => {
  const g = gridView(showWith([{ kind: "invited", invite: "i_" + "A".repeat(16), name: "cy@example.com" }]));
  expect(g.rows[0]).toMatchObject({ invited: true, guest: false });
});
```

- [ ] **Step 2: Run them to make sure they fail**

Run: `cd services/platform && npx vitest run test/pages.test.ts -t "explanatory|invited"`
Expected: FAIL.

- [ ] **Step 3: Implement the UI above**

- [ ] **Step 4: Run the tests, then take screenshots**

Run: `cd services/platform && npm run typecheck && npx vitest run`
Expected: PASS. Then, on the local dev stand-in (`wrangler dev` with fakeConnect seed), take
Playwright screenshots at 1440 and 390 wide, light and dark: the Crew tab with 3 crew, 2 invited and
1 guest; the Add crew form open; the invite link shown; an invited member's editor. Run the
`impeccable` critique and the comms-domain check (a comms operator reads who is invited versus on
the crew at a glance, and an invited row's crosspoints look the same as a person's). Check the
UIA/axe scan for the new form. Attach to P2 for the owner.

- [ ] **Step 5: Commit, then open PR P2** (`Fixes #<issue>`)

```bash
git add services/platform
git commit -m "Manage Crew tab: Add crew, Invited rows, Revoke invite; drop invite hints"
```

### Task 7: Deploy and live proof (native only; owner yes for each deploy)

- [ ] **Step 1: Connect deploy (after C1 merges, owner yes).** Record `SELECT count(*)` of `members`,
  `assigns`, `member_feeds`, `member_ifbs` and `guest_links` on the remote D1. Apply migration
  `0007` (`wrangler d1 migrations apply --remote`), run the counts again (they must be equal), then
  deploy the Worker. No AMI or launch template change (no protocol change). Check:
  `manage.corevideo.io` Crew tab still loads (old Manage, old crew shape).
- [ ] **Step 2: Manage deploy (after P1 and P2 merge, owner yes).** Apply migration `0012`, then
  deploy.
- [ ] **Step 3: Live proof on the owner's test show** (`connect.corevideo.io`, nobody on air, or the
  owner says yes): Add crew a fresh Google address → Invited row → set role Talent plus one channel
  override plus IFB → open the link in a private window, sign in with that Google account and
  accept → the row is now the person with the same settings (screenshot before and after) → sign in
  at `connect.corevideo.io` and join → the panel shows those channels. Add crew an existing member →
  no invite and the row appears. Revoke a second invite → its row goes. Report the evidence on the
  issue. The stability claim is bounded by the test window.

## Self-review

- **Owner decisions:** (1) Task 5 (both paths, org role default member) and Task 6 (form). (2) Task 5
  `url` once, Task 6 Copy link, no email sent anywhere. Owner answers: (A) Task 6 combobox and Task 5
  `picked_microsoft_member_takes_member_path`; (B) decision 5, the Tasks 2-3 park, restore and
  retention tests, and the Task 5 restore audit; (C) decision 6. Auto-accept untouched and synced (Task 4).
  (3) Tasks 2-3 (invited rows, carry-over, revoke removes), Task 6 (rows, editor, Revoke), Task 3
  `invited_row_is_never_joinable`. (4) No per-episode state is added: assignments live on membership
  and show as today. (5) Task 6 copy list and hint removal test.
- **Carry-over authority:** only `invites.used_by` → `from_invite` (Task 4), matched to `members.invite`
  (Task 3). No name or email match anywhere. The email in R68 resolves an existing member only through
  a verified email (decision 8), and that is not carry-over.
- **Types:** `CrewEntry` / `CrewInvite` / `from_invite` / `invite_id` / `invite` are used with the
  same names in Tasks 1, 3, 4 and 6. `crewFor(db, org_id, show_id, now)` and `syncConnect(..., now)`
  are the same in Tasks 4 and 5.
- **Review Focus:** each line has its named test in Task 3 or 5.
- **Independent review 2026-12-24:** (1) migration recipe and populated-DB test, Task 2; (2)
  provenance `invite` and step 0, decision 1 and Task 3; (3) owner fallback, decision 13 and Task 4;
  (4) org-scoped email and isolation, decision 11 and Task 5; (5) bearer ruling, decision 4a; minors
  6, 7, 8, 10, 11 and 12 are in Task 2 columns, decision 4, decision 16, decision 15, decision 10 and
  decision 12.
- **Proportion:** the code blocks are test names and assertions. Bodies are left to the signatures,
  except the reconcile order and the SQL that the tests do not determine.
