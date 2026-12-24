-- Connect's own web sessions (signed-in joins plan, Task 3). Sign-in goes through Manage's
-- /sso/authorize (authorization code + PKCE S256); the callback redeems the one-time code over the
-- PLATFORM_SSO service binding for an SSO grant and per-org person tokens.
--
-- web_logins: one pending sign-in. state_hash = SHA-256 hex of the `state` (which lives only in the
-- browser's __Host-cc_login cookie and the authorize round trip); verifier = the PKCE verifier
-- AES-GCM-sealed under a key derived from that state (src/web/seal.ts sealLogin), so this table alone
-- yields neither. 10 minutes, deleted by the callback that uses it (DELETE ... RETURNING: single use).
--
-- web_sessions: one signed-in browser. id_hash = SHA-256 hex of the 256-bit session id (which lives
-- only in the __Host-cc_session cookie); sealed = grant, grant expiry, person name and org tokens,
-- AES-GCM-sealed under HKDF(id), so a copy of this table is no credential. 12 h idle (last_seen_at,
-- touched at most every 5 minutes), absolute expires_at = min(created + 7 days, grant expiry).
--
-- All times Unix seconds. The cron sweep deletes expired rows of both tables.

CREATE TABLE web_logins (
  state_hash TEXT PRIMARY KEY,
  verifier TEXT NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX web_logins_expires ON web_logins (expires_at);

CREATE TABLE web_sessions (
  id_hash TEXT PRIMARY KEY,
  person TEXT NOT NULL,
  sealed TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  last_seen_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  -- When the sealed tokens last came from Manage (sign-in or ssoAccess): /api/me skips Manage
  -- within 60 s of it while every token has >= 120 s left.
  refreshed_at INTEGER NOT NULL
) STRICT;
CREATE INDEX web_sessions_expires ON web_sessions (expires_at);
CREATE INDEX web_sessions_last_seen ON web_sessions (last_seen_at);
CREATE INDEX web_sessions_person ON web_sessions (person);

-- The last platform JWKS that fetched and parsed (one row). When Manage is unreachable and an isolate
-- has no keys cached, signed-in joins verify on this set (any age: keys rotate with overlap, and each
-- token's own exp still bounds its use). Public keys only: a set with a private member is never stored.
CREATE TABLE platform_jwks (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  jwks TEXT NOT NULL,
  fetched_at INTEGER NOT NULL
) STRICT;
