-- Native app sign-in (phase 2 plan Task 5, decision 10). The app opens Connect's own /auth/signin
-- with app=1, its PKCE challenge and its state; Connect runs the same Manage round trip as the web
-- and answers a 60 s single-use app code the app swaps with its verifier for an app session.
--
-- web_logins.app: JSON {challenge, state} of an app sign-in (the app's S256 challenge and the state it
-- will check on return; neither is a secret), NULL for a web sign-in.
--
-- web_sessions.kind: 'web' (the __Host-cc_session cookie) or 'app' (`Authorization: ConnectApp <id>`).
-- Each path loads only its own kind, so a credential never crosses between cookie and header. Same
-- life as a web session: 12 h idle, absolute min(7 days, grant expiry). Existing rows are 'web'.
--
-- app_codes: one issued app code. code_hash = SHA-256 hex of the 256-bit code (which travels only in
-- the /app/signed-in redirect to the app); challenge = the app's S256 challenge it must answer;
-- sealed = the redeemed SSO grant and person tokens, AES-GCM-sealed under HKDF(code) with AAD = hash,
-- challenge and expiry (src/web/seal.ts sealAppCode), so this table alone yields nothing. 60 s,
-- spent by the first exchange (DELETE ... RETURNING), expired rows deleted by the minute cron.
-- Adds columns and a table only; no row is rewritten.

ALTER TABLE web_logins ADD COLUMN app TEXT;
ALTER TABLE web_sessions ADD COLUMN kind TEXT NOT NULL DEFAULT 'web' CHECK (kind IN ('web', 'app'));

CREATE TABLE app_codes (
  code_hash TEXT PRIMARY KEY,
  challenge TEXT NOT NULL,
  sealed TEXT NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX app_codes_expires ON app_codes (expires_at);
