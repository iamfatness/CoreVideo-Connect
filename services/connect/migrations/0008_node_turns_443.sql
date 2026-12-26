-- TURN over TLS on 443 (plan Task 3b, owner 2026-12-25). A node whose image serves TURN over TLS on
-- its 443 front says so once, in its bootstrap request (`caps: ["turns_443"]`, infra/node/boot.sh);
-- only those nodes get `turns:<host>:443?transport=tcp` in a join answer's `ice` (src/turn.ts).
-- An instance never changes image, so the flag holds for the node's life. Existing rows (images
-- before the 443 front) get 0. Adds a column only; no row is rewritten.

ALTER TABLE nodes ADD COLUMN turns_443 INTEGER NOT NULL DEFAULT 0 CHECK (turns_443 IN (0, 1));
