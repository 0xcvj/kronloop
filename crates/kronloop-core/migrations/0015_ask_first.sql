-- "Full access, ask first": the rules the hook checks and every held request.
-- 0014 is taken by another change; sqlx applies the gap without trouble.

CREATE TABLE ask_rules (
  key          TEXT PRIMARY KEY,     -- 'delete_folders', … or 'custom:<id>'
  enabled      INTEGER NOT NULL DEFAULT 1,
  pattern      TEXT,                 -- custom rules only: the command prefix
  created_at   INTEGER NOT NULL,
  updated_at   INTEGER NOT NULL
);

CREATE TABLE ask_requests (
  id           TEXT PRIMARY KEY,
  run_id       TEXT NOT NULL REFERENCES runs(id),
  kronbot_id   TEXT,
  chat_turn_id TEXT,
  runtime      TEXT NOT NULL,
  tool         TEXT NOT NULL,        -- 'Bash', 'mcp__gmail__send', 'apply_patch', …
  input        TEXT NOT NULL,        -- what is shown on the card, secrets masked
  input_hash   TEXT NOT NULL,        -- normalised tool + input, for "allow this once"
  rule_key     TEXT NOT NULL,
  cwd          TEXT,
  state        TEXT NOT NULL CHECK (state IN ('pending','allowed','denied','timed_out','cancelled')),
  created_at   INTEGER NOT NULL,
  deadline_at  INTEGER,              -- NULL in chat
  decided_at   INTEGER,
  decided_by   TEXT                  -- 'app', 'cli', 'timeout', 'stop', 'preallowed'
);
CREATE INDEX idx_ask_pending ON ask_requests(state, created_at);

INSERT INTO ask_rules (key, enabled, pattern, created_at, updated_at) VALUES
  ('delete_folders',   1, NULL, CAST(strftime('%s','now') AS INTEGER) * 1000, CAST(strftime('%s','now') AS INTEGER) * 1000),
  ('push_git',         1, NULL, CAST(strftime('%s','now') AS INTEGER) * 1000, CAST(strftime('%s','now') AS INTEGER) * 1000),
  ('send_messages',    1, NULL, CAST(strftime('%s','now') AS INTEGER) * 1000, CAST(strftime('%s','now') AS INTEGER) * 1000),
  ('spend_money',      1, NULL, CAST(strftime('%s','now') AS INTEGER) * 1000, CAST(strftime('%s','now') AS INTEGER) * 1000),
  ('run_as_admin',     1, NULL, CAST(strftime('%s','now') AS INTEGER) * 1000, CAST(strftime('%s','now') AS INTEGER) * 1000),
  ('install_software', 1, NULL, CAST(strftime('%s','now') AS INTEGER) * 1000, CAST(strftime('%s','now') AS INTEGER) * 1000);

ALTER TABLE jobs ADD COLUMN ask_first INTEGER NOT NULL DEFAULT 0;
ALTER TABLE runs ADD COLUMN preallowed_ask_id TEXT;

UPDATE settings SET value = '15' WHERE key = 'schema_version';
