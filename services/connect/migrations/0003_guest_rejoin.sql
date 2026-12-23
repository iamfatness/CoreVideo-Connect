-- Guest rejoin credentials (Task 10 fix round 1, controller ruling). A 200 from POST /api/guest
-- returns a 128-bit random `rejoin` credential; only its SHA-256 is stored, bound to the link, the
-- member and the normalized guest name, for 12 hours. POST /api/guest {code, rejoin} re-mints a
-- join token without consuming a use. It is honoured only while the link is unrevoked and unexpired
-- and its member is still the same guest_link member: every revocation path (link revoked, member
-- deleted, member leaves guest_link kind) sets guest_links.revoked = 1, which never resets, so a
-- credential can never come back to life.
CREATE TABLE guest_rejoins (
  hash       TEXT    PRIMARY KEY,
  link_id    TEXT    NOT NULL REFERENCES guest_links (id),
  member_id  TEXT    NOT NULL,
  name       TEXT    NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT;

CREATE INDEX guest_rejoins_expiry ON guest_rejoins (expires_at);
