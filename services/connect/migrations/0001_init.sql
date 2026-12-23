-- CoreVideo Connect show config and guest links (plan Task 8).
-- Times are Unix seconds. Config writes are guarded by shows.version (src/db.ts): every statement of a
-- write runs only while the version is the one the write validated against, and the version bump is
-- the last statement of the same batch, so concurrent writes can never combine into an invalid config.

CREATE TABLE shows (
  id          TEXT    PRIMARY KEY,
  org         TEXT    NOT NULL,
  name        TEXT    NOT NULL,
  region      TEXT    NOT NULL,
  starts_at   INTEGER,
  ends_at     INTEGER,
  guest_slots INTEGER NOT NULL CHECK (guest_slots BETWEEN 0 AND 100),
  version     INTEGER NOT NULL CHECK (version >= 1)
) STRICT;

CREATE TABLE channels (
  show_id TEXT    NOT NULL REFERENCES shows (id),
  id      INTEGER NOT NULL CHECK (id BETWEEN 1 AND 128),
  name    TEXT    NOT NULL,
  color   TEXT    NOT NULL,
  PRIMARY KEY (show_id, id)
) STRICT;

CREATE TABLE members (
  show_id TEXT NOT NULL REFERENCES shows (id),
  id      TEXT NOT NULL,
  kind    TEXT NOT NULL CHECK (kind IN ('person', 'guest_link')),
  person  TEXT,
  name    TEXT NOT NULL,
  PRIMARY KEY (show_id, id),
  CHECK ((kind = 'person') = (person IS NOT NULL))
) STRICT;

-- One member per platform person per show: a signed-in join must resolve to exactly one member.
CREATE UNIQUE INDEX members_person ON members (show_id, person) WHERE person IS NOT NULL;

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

-- Only the SHA-256 of a guest code is stored. Rows are kept after revocation; a deleted member's
-- links are revoked in the same batch.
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
