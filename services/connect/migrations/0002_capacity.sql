-- CoreVideo Connect capacity manager (plan Task 12, spec section 5 "Cloud capacity").
-- Times are Unix seconds. Every placement and node state change is made by the region's Allocator
-- Durable Object (src/alloc/allocator.ts), and the invariants that cost money or cut audio are also
-- enforced by the statements themselves (conditional INSERT/UPDATE), so they hold even if two
-- allocators ever ran at once:
--   * a node never gets a placement that does not fit 70% of its capacity (sessions counted too);
--   * a show has at most one live placement (placements_live);
--   * no node row (and so no EC2 instance) is created once max_nodes non-terminated nodes exist.

-- One row. capacity is the measured members per node (Task 11); NULL until measured, and placement
-- refuses (500, logged) while it is NULL rather than guess.
CREATE TABLE settings (
  id               INTEGER PRIMARY KEY CHECK (id = 1),
  max_nodes        INTEGER NOT NULL CHECK (max_nodes BETWEEN 0 AND 100),
  capacity         INTEGER CHECK (capacity IS NULL OR capacity BETWEEN 1 AND 10000),
  spare_per_region INTEGER NOT NULL CHECK (spare_per_region BETWEEN 0 AND 10)
) STRICT;

INSERT INTO settings (id, max_nodes, capacity, spare_per_region) VALUES (1, 10, NULL, 1);

-- Node states: launching (RunInstances sent, not reported yet), starting (StartInstances sent, not
-- reported since), running, draining (asked to drain), stopping (drained, StopInstances sent),
-- stopped, unhealthy (missed 3 reports, or never booted), terminated.
CREATE TABLE nodes (
  id                 TEXT    PRIMARY KEY,
  region             TEXT    NOT NULL,
  instance_id        TEXT    UNIQUE,
  name               TEXT    NOT NULL UNIQUE,
  state              TEXT    NOT NULL CHECK (state IN ('launching', 'starting', 'running', 'draining', 'stopping', 'stopped', 'unhealthy', 'terminated')),
  capacity           INTEGER NOT NULL CHECK (capacity >= 1),
  -- SHA-256 of the node secret (hex); the secret itself is never stored.
  secret_hash        TEXT    UNIQUE,
  keep_on            INTEGER NOT NULL DEFAULT 0 CHECK (keep_on IN (0, 1)),
  last_report_at     INTEGER,
  -- Sessions per show from the node's last report, {show: count}.
  last_sessions_json TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(last_sessions_json) AND json_type(last_sessions_json) = 'object'),
  last_overruns      REAL,
  last_cpu           REAL,
  -- The address n-<id> points at. Cleared on every start: a node is never handed to clients until
  -- its DNS record has been rewritten for the current boot.
  public_ip          TEXT,
  hours_month        REAL    NOT NULL DEFAULT 0,
  hours_month_key    TEXT    NOT NULL DEFAULT '',
  -- Set while the instance is billed for compute (from launch/start until stopped/terminated).
  billed_since       INTEGER,
  state_since        INTEGER NOT NULL,
  created_at         INTEGER NOT NULL,
  -- Why an operator should look (boot_timeout, missed_reports, launch_failed, start_failed, ...).
  flag               TEXT,
  -- Lease of the one drain/undrain/stop flow allowed on this node at a time ({op id, since}).
  op                 TEXT,
  op_at              INTEGER
) STRICT;

CREATE INDEX nodes_region ON nodes (region, state);

-- Bootstrap codes: single use, 10-minute life, only the SHA-256 is stored.
CREATE TABLE node_bootstrap (
  code_hash  TEXT    PRIMARY KEY,
  node_id    TEXT    NOT NULL REFERENCES nodes (id),
  expires_at INTEGER NOT NULL,
  used       INTEGER NOT NULL DEFAULT 0 CHECK (used IN (0, 1))
) STRICT;

CREATE TABLE placements (
  id             INTEGER PRIMARY KEY,
  show_id        TEXT    NOT NULL REFERENCES shows (id),
  node_id        TEXT    NOT NULL REFERENCES nodes (id),
  reserved       INTEGER NOT NULL CHECK (reserved >= 0),
  placed_at      INTEGER NOT NULL,
  last_member_at INTEGER,
  ended_at       INTEGER
) STRICT;

-- A show lives on exactly one node: at most one live placement per show.
CREATE UNIQUE INDEX placements_live ON placements (show_id) WHERE ended_at IS NULL;
CREATE INDEX placements_node ON placements (node_id) WHERE ended_at IS NULL;

-- Conditions an operator should see on the Servers page (at_capacity, launch_failed, boot_timeout).
CREATE TABLE alerts (
  region TEXT    NOT NULL,
  kind   TEXT    NOT NULL,
  at     INTEGER NOT NULL,
  detail TEXT    NOT NULL DEFAULT '',
  PRIMARY KEY (region, kind)
) STRICT;
