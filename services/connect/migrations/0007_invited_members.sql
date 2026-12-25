-- Invited crew (Add crew plan, Task 2). An open Manage org invite that would make its holder crew of
-- the show is a member row kind 'invited' (invite = the Manage invite id i_..., person NULL), so
-- producers can prepare its role, overrides and tally PIN before acceptance. Invited rows are never
-- in the node config (src/db.ts resolveConfig). A person row carried over from an invite keeps
-- `invite` as provenance. email: the invite's email (lower-cased, trimmed by Manage), invited rows
-- only. restored_at: an invited row whose settings were restored from parked_invited.
--
-- What this does to existing rows: every member row is kept, column for column (the new columns are
-- NULL), and no child row (assigns, member_feeds, member_ifbs, feeds, ifbs, guest_links) is touched.
--
-- members is rebuilt to widen its CHECKs. The child tables reference members with no ON DELETE.
-- Under defer_foreign_keys a DROP counts deferred violations, and only re-inserting the rows into a
-- table named `members` clears them before COMMIT. So the rows go to a holding copy and back; the
-- old table is never renamed into place (any later rebuild follows the same recipe).

PRAGMA defer_foreign_keys = true;

CREATE TABLE members_old AS SELECT * FROM members;

DROP TABLE members;

CREATE TABLE members (
  show_id     TEXT    NOT NULL REFERENCES shows (id),
  id          TEXT    NOT NULL,
  kind        TEXT    NOT NULL CHECK (kind IN ('person', 'guest_link', 'invited')),
  person      TEXT,
  name        TEXT    NOT NULL,
  role        TEXT    CHECK (role IS NULL OR role IN ('producer', 'director', 'td', 'camera', 'talent', 'a1', 'stage')),
  tally_pin   INTEGER CHECK (tally_pin IS NULL OR tally_pin BETWEEN 0 AND 99999999),
  controller  INTEGER CHECK (controller IS NULL OR controller IN (0, 1)),
  all_talk    INTEGER CHECK (all_talk IS NULL OR all_talk IN (0, 1)),
  gone_at     INTEGER,
  invite      TEXT,
  email       TEXT,
  restored_at INTEGER,
  PRIMARY KEY (show_id, id),
  CHECK ((kind = 'person') = (person IS NOT NULL)),
  CHECK (kind <> 'invited' OR invite IS NOT NULL),
  CHECK (kind <> 'guest_link' OR invite IS NULL),
  CHECK (gone_at IS NULL OR kind = 'person'),
  CHECK ((email IS NULL AND restored_at IS NULL) OR kind = 'invited')
) STRICT;

INSERT INTO members (show_id, id, kind, person, name, role, tally_pin, controller, all_talk, gone_at)
  SELECT show_id, id, kind, person, name, role, tally_pin, controller, all_talk, gone_at FROM members_old;

DROP TABLE members_old;

-- As in 0005.
CREATE UNIQUE INDEX members_person ON members (show_id, person) WHERE person IS NOT NULL;
CREATE INDEX members_gone ON members (show_id) WHERE gone_at IS NOT NULL;
-- One row per invite per show, across kinds: a stale Manage call still listing an accepted invite
-- finds the person row it became.
CREATE UNIQUE INDEX members_invite ON members (show_id, invite) WHERE invite IS NOT NULL;

-- Settings of an invited row whose invite expired, was revoked or lapsed, kept for a re-invite of
-- the same email to the same show (restored once, then deleted; purged 90 days after parking by the
-- cron, src/db.ts purgeParked). overrides: JSON {assigns, feeds, ifbs}; controller / all_talk as in
-- members. Never in any config.
CREATE TABLE parked_invited (
  show_id    TEXT    NOT NULL REFERENCES shows (id),
  email      TEXT    NOT NULL,
  role       TEXT    CHECK (role IS NULL OR role IN ('producer', 'director', 'td', 'camera', 'talent', 'a1', 'stage')),
  tally_pin  INTEGER CHECK (tally_pin IS NULL OR tally_pin BETWEEN 0 AND 99999999),
  controller INTEGER CHECK (controller IS NULL OR controller IN (0, 1)),
  all_talk   INTEGER CHECK (all_talk IS NULL OR all_talk IN (0, 1)),
  overrides  TEXT    NOT NULL CHECK (json_valid(overrides) AND json_type(overrides) = 'object'),
  parked_at  INTEGER NOT NULL,
  PRIMARY KEY (show_id, email)
) STRICT;
