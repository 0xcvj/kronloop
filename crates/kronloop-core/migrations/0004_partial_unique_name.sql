-- The original schema declared `name TEXT NOT NULL UNIQUE`, which counts
-- soft-deleted rows toward the uniqueness check. That meant deleting a job
-- and recreating one with the same name was rejected as a duplicate.
--
-- SQLite cannot drop a column-level constraint in place, so we rebuild the
-- table without the UNIQUE on `name` and add a partial UNIQUE INDEX that
-- only covers live rows.

PRAGMA foreign_keys=OFF;

CREATE TABLE jobs_new (
  id            TEXT PRIMARY KEY,
  name          TEXT NOT NULL,
  cron          TEXT NOT NULL,
  prompt_path   TEXT NOT NULL,
  enabled       INTEGER NOT NULL DEFAULT 1,
  model         TEXT,
  cwd           TEXT,
  allowed_tools TEXT,
  mcp           TEXT,
  env           TEXT,
  timeout_sec   INTEGER NOT NULL DEFAULT 600,
  deleted_at    INTEGER,
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL,
  dangerously_skip_permissions INTEGER NOT NULL DEFAULT 0,
  post_run_hook TEXT
);

INSERT INTO jobs_new (
  id, name, cron, prompt_path, enabled, model, cwd, allowed_tools, mcp,
  env, timeout_sec, deleted_at, created_at, updated_at,
  dangerously_skip_permissions, post_run_hook
)
SELECT
  id, name, cron, prompt_path, enabled, model, cwd, allowed_tools, mcp,
  env, timeout_sec, deleted_at, created_at, updated_at,
  dangerously_skip_permissions, post_run_hook
FROM jobs;

DROP TABLE jobs;
ALTER TABLE jobs_new RENAME TO jobs;

CREATE UNIQUE INDEX idx_jobs_name_active ON jobs(name) WHERE deleted_at IS NULL;
CREATE INDEX idx_jobs_enabled ON jobs(enabled) WHERE deleted_at IS NULL;

PRAGMA foreign_keys=ON;

UPDATE settings SET value = '4' WHERE key = 'schema_version';
