-- Cold-start DNS race (Task 11 proof, controller ruling 2026-12-23). A stopped node usually comes
-- back on a new public IP; its record (TTL 60) is rewritten, but resolvers and browsers that cached
-- the old address keep using it for up to one TTL. A node is handed to clients (`ready`) only when
-- its record has been written for this boot (public_ip set) and, if that write changed the address,
-- at least DNS_TTL_S have passed since.
--   dns_ip         the address the record holds (kept across stop/start, unlike public_ip).
--   dns_changed_at when the record last changed to a different address; NULL when it never did
--                  (or only the first record of a never-reported node was created: nobody could
--                  have cached it).
ALTER TABLE nodes ADD COLUMN dns_ip TEXT;
ALTER TABLE nodes ADD COLUMN dns_changed_at INTEGER;

-- Nodes running now: the record holds their current address. Stopped nodes keep dns_ip NULL, so
-- their next start waits one TTL (the old address is unknown, so it is assumed different).
UPDATE nodes SET dns_ip = public_ip WHERE public_ip IS NOT NULL;
