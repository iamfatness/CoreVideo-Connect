-- Manage-owned show model (phase 1 Task 4, spec 5 and 7). A Connect show is the platform show: keyed
-- by its id, with org, name, slug and archived copied from the platform show on every Manage call
-- (ConnectAdmin, src/rpc.ts). Member settings resolve from seven role templates plus per-member
-- overrides into the v2 ShowConfig nodes read (src/roles.ts resolveMember).
--
-- What this does to existing rows: every phase 0 show and everything under it is deleted (the
-- owner's test show s_ownertest0000000 and anything else: its channels, members, assigns, guest
-- links, guest rejoin credentials, and its ENDED placements). Capacity data stays as it is: the
-- settings row (max_nodes, capacity, spare_per_region), nodes, node_bootstrap and alerts are not
-- touched. The plan drops the phase 0 test show (controller decision 3); Manage re-creates it with
-- enableShow.
--
-- D1 migrations cannot branch, so nothing here checks for a live placement. Task 10's deploy gate
-- guarantees there is none; and if one did exist, its row still references the show, so DROP TABLE
-- shows (an implicit DELETE under foreign_keys) fails and the whole migration rolls back without
-- changing anything.

DELETE FROM guest_rejoins;
DELETE FROM guest_links;
DELETE FROM assigns;
DELETE FROM members;
DELETE FROM channels;
DELETE FROM placements WHERE ended_at IS NOT NULL;

DROP TABLE guest_rejoins;
DROP TABLE guest_links;
DROP TABLE assigns;
DROP TABLE members;
DROP TABLE channels;
DROP TABLE shows;

-- Times are Unix seconds. Every config write still lands as one batch guarded by shows.version
-- (src/db.ts), now rewriting the show's whole model (channels, roles, members, overrides, feeds,
-- IFBs) at once, so a concurrent write can never combine into an invalid config.
CREATE TABLE shows (
  id          TEXT    PRIMARY KEY,
  org         TEXT    NOT NULL,
  name        TEXT    NOT NULL,
  slug        TEXT    NOT NULL,
  archived    INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
  region      TEXT    NOT NULL,
  starts_at   INTEGER,
  ends_at     INTEGER,
  guest_slots INTEGER NOT NULL CHECK (guest_slots BETWEEN 0 AND 100),
  ifb_duck_db REAL    NOT NULL DEFAULT -12 CHECK (ifb_duck_db BETWEEN -40 AND 0),
  version     INTEGER NOT NULL CHECK (version >= 1)
) STRICT;

CREATE TABLE channels (
  show_id TEXT    NOT NULL REFERENCES shows (id),
  id      INTEGER NOT NULL CHECK (id BETWEEN 1 AND 128),
  name    TEXT    NOT NULL,
  color   TEXT    NOT NULL,
  PRIMARY KEY (show_id, id)
) STRICT;

-- The seven role templates of a show (names fixed, contents editable). feeds_all / ifbs_all: every
-- feed / IFB of the show, including ones added later; otherwise role_feeds / role_ifbs list them.
CREATE TABLE roles (
  show_id    TEXT    NOT NULL REFERENCES shows (id),
  id         TEXT    NOT NULL CHECK (id IN ('producer', 'director', 'td', 'camera', 'talent', 'a1', 'stage')),
  controller INTEGER NOT NULL CHECK (controller IN (0, 1)),
  all_talk   INTEGER NOT NULL CHECK (all_talk IN (0, 1)),
  feeds_all  INTEGER NOT NULL CHECK (feeds_all IN (0, 1)),
  ifbs_all   INTEGER NOT NULL CHECK (ifbs_all IN (0, 1)),
  PRIMARY KEY (show_id, id)
) STRICT;

-- Members: platform people (the show's crew, reconciled from Manage on every call) and guest-link
-- members. role NULL = no template. controller / all_talk NULL = the role's. gone_at: the person
-- left the crew while the show had a live placement; they stay in the node config (a connected
-- session is never dropped) but are refused new joins and hidden from Manage, and are purged when
-- the placement ends (src/showAdmin.ts purgeGoneMembers).
CREATE TABLE members (
  show_id    TEXT    NOT NULL REFERENCES shows (id),
  id         TEXT    NOT NULL,
  kind       TEXT    NOT NULL CHECK (kind IN ('person', 'guest_link')),
  person     TEXT,
  name       TEXT    NOT NULL,
  role       TEXT    CHECK (role IS NULL OR role IN ('producer', 'director', 'td', 'camera', 'talent', 'a1', 'stage')),
  tally_pin  INTEGER CHECK (tally_pin IS NULL OR tally_pin BETWEEN 0 AND 99999999),
  controller INTEGER CHECK (controller IS NULL OR controller IN (0, 1)),
  all_talk   INTEGER CHECK (all_talk IS NULL OR all_talk IN (0, 1)),
  gone_at    INTEGER,
  PRIMARY KEY (show_id, id),
  CHECK ((kind = 'person') = (person IS NOT NULL)),
  CHECK (gone_at IS NULL OR kind = 'person')
) STRICT;

-- One member per platform person per show: a signed-in join must resolve to exactly one member.
CREATE UNIQUE INDEX members_person ON members (show_id, person) WHERE person IS NOT NULL;

CREATE TABLE feeds (
  show_id   TEXT    NOT NULL REFERENCES shows (id),
  id        INTEGER NOT NULL CHECK (id BETWEEN 1 AND 64),
  name      TEXT    NOT NULL,
  color     TEXT    NOT NULL,
  publisher TEXT    NOT NULL,
  PRIMARY KEY (show_id, id),
  FOREIGN KEY (show_id, publisher) REFERENCES members (show_id, id)
) STRICT;

CREATE TABLE ifbs (
  show_id TEXT    NOT NULL REFERENCES shows (id),
  id      INTEGER NOT NULL CHECK (id BETWEEN 1 AND 32),
  name    TEXT    NOT NULL,
  talent  TEXT    NOT NULL,
  PRIMARY KEY (show_id, id),
  FOREIGN KEY (show_id, talent) REFERENCES members (show_id, id)
) STRICT;

CREATE TABLE role_assigns (
  show_id    TEXT    NOT NULL,
  role_id    TEXT    NOT NULL,
  channel_id INTEGER NOT NULL,
  talk       INTEGER NOT NULL CHECK (talk IN (0, 1)),
  listen     INTEGER NOT NULL CHECK (listen IN (0, 1)),
  level_db   REAL    NOT NULL CHECK (level_db BETWEEN -60.0 AND 6.0),
  pan        REAL    NOT NULL CHECK (pan BETWEEN -1.0 AND 1.0),
  PRIMARY KEY (show_id, role_id, channel_id),
  FOREIGN KEY (show_id, role_id) REFERENCES roles (show_id, id),
  FOREIGN KEY (show_id, channel_id) REFERENCES channels (show_id, id)
) STRICT;

CREATE TABLE role_feeds (
  show_id  TEXT    NOT NULL,
  role_id  TEXT    NOT NULL,
  feed_id  INTEGER NOT NULL,
  level_db REAL    NOT NULL CHECK (level_db BETWEEN -60.0 AND 6.0),
  pan      REAL    NOT NULL CHECK (pan BETWEEN -1.0 AND 1.0),
  PRIMARY KEY (show_id, role_id, feed_id),
  FOREIGN KEY (show_id, role_id) REFERENCES roles (show_id, id),
  FOREIGN KEY (show_id, feed_id) REFERENCES feeds (show_id, id)
) STRICT;

CREATE TABLE role_ifbs (
  show_id TEXT    NOT NULL,
  role_id TEXT    NOT NULL,
  ifb_id  INTEGER NOT NULL,
  PRIMARY KEY (show_id, role_id, ifb_id),
  FOREIGN KEY (show_id, role_id) REFERENCES roles (show_id, id),
  FOREIGN KEY (show_id, ifb_id) REFERENCES ifbs (show_id, id)
) STRICT;

-- Per-member overrides. assigns: a row replaces the role's assign on that channel; talk = 0 and
-- listen = 0 removes it. member_feeds: adds the feed or replaces the role's level/pan for it.
-- member_ifbs: allow 1 adds the IFB, 0 removes the role's.
CREATE TABLE assigns (
  show_id    TEXT    NOT NULL,
  member_id  TEXT    NOT NULL,
  channel_id INTEGER NOT NULL,
  talk       INTEGER NOT NULL CHECK (talk IN (0, 1)),
  listen     INTEGER NOT NULL CHECK (listen IN (0, 1)),
  level_db   REAL    NOT NULL CHECK (level_db BETWEEN -60.0 AND 6.0),
  pan        REAL    NOT NULL CHECK (pan BETWEEN -1.0 AND 1.0),
  PRIMARY KEY (show_id, member_id, channel_id),
  FOREIGN KEY (show_id, member_id) REFERENCES members (show_id, id),
  FOREIGN KEY (show_id, channel_id) REFERENCES channels (show_id, id)
) STRICT;

CREATE TABLE member_feeds (
  show_id   TEXT    NOT NULL,
  member_id TEXT    NOT NULL,
  feed_id   INTEGER NOT NULL,
  level_db  REAL    NOT NULL CHECK (level_db BETWEEN -60.0 AND 6.0),
  pan       REAL    NOT NULL CHECK (pan BETWEEN -1.0 AND 1.0),
  PRIMARY KEY (show_id, member_id, feed_id),
  FOREIGN KEY (show_id, member_id) REFERENCES members (show_id, id),
  FOREIGN KEY (show_id, feed_id) REFERENCES feeds (show_id, id)
) STRICT;

CREATE TABLE member_ifbs (
  show_id   TEXT    NOT NULL,
  member_id TEXT    NOT NULL,
  ifb_id    INTEGER NOT NULL,
  allow     INTEGER NOT NULL CHECK (allow IN (0, 1)),
  PRIMARY KEY (show_id, member_id, ifb_id),
  FOREIGN KEY (show_id, member_id) REFERENCES members (show_id, id),
  FOREIGN KEY (show_id, ifb_id) REFERENCES ifbs (show_id, id)
) STRICT;

-- Guest links, as in 0001 (only the SHA-256 of a code is stored; rows are kept after revocation;
-- a removed member's links are revoked in the same batch).
CREATE TABLE guest_links (
  id         TEXT    PRIMARY KEY,
  code_hash  TEXT    NOT NULL UNIQUE,
  show_id    TEXT    NOT NULL REFERENCES shows (id),
  member_id  TEXT    NOT NULL,
  expires_at INTEGER NOT NULL,
  max_uses   INTEGER NOT NULL CHECK (max_uses >= 1),
  uses       INTEGER NOT NULL DEFAULT 0 CHECK (uses BETWEEN 0 AND max_uses),
  revoked    INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1))
) STRICT;

CREATE INDEX guest_links_member ON guest_links (show_id, member_id);

-- Guest rejoin credentials, as in 0003.
CREATE TABLE guest_rejoins (
  hash       TEXT    PRIMARY KEY,
  link_id    TEXT    NOT NULL REFERENCES guest_links (id),
  member_id  TEXT    NOT NULL,
  name       TEXT    NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT;

CREATE INDEX guest_rejoins_expiry ON guest_rejoins (expires_at);

-- Shows with people waiting to be purged (crew reconcile, src/showAdmin.ts).
CREATE INDEX members_gone ON members (show_id) WHERE gone_at IS NOT NULL;
