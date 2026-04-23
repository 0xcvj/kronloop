CREATE TABLE jobs (
  id            TEXT PRIMARY KEY,
  name          TEXT NOT NULL UNIQUE,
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
  updated_at    INTEGER NOT NULL
);
CREATE INDEX idx_jobs_enabled ON jobs(enabled) WHERE deleted_at IS NULL;

CREATE TABLE runs (
  id          TEXT PRIMARY KEY,
  job_id      TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
  trigger     TEXT NOT NULL CHECK (trigger IN ('scheduled','manual')),
  started_at  INTEGER NOT NULL,
  ended_at    INTEGER,
  exit_code   INTEGER,
  duration_ms INTEGER,
  tokens_in   INTEGER,
  tokens_out  INTEGER,
  timed_out   INTEGER NOT NULL DEFAULT 0,
  log_path    TEXT NOT NULL
);
CREATE INDEX idx_runs_job_started ON runs(job_id, started_at DESC);
CREATE INDEX idx_runs_inflight ON runs(exit_code) WHERE exit_code IS NULL;

CREATE TABLE settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

INSERT INTO settings(key, value) VALUES ('schema_version', '1');
