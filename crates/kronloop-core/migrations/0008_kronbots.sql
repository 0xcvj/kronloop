CREATE TABLE kronbots (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  slug TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT '',
  instructions TEXT NOT NULL DEFAULT '',
  working_style TEXT NOT NULL DEFAULT '',
  avatar_color TEXT NOT NULL,
  default_model TEXT,
  default_tools TEXT,
  default_secret_keys TEXT NOT NULL DEFAULT '[]',
  default_cwd TEXT,
  memory_enabled INTEGER NOT NULL DEFAULT 1,
  memory_char_limit INTEGER NOT NULL DEFAULT 4000,
  deleted_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX idx_kronbots_slug_live ON kronbots(slug) WHERE deleted_at IS NULL;

ALTER TABLE jobs ADD COLUMN kronbot_id TEXT REFERENCES kronbots(id);

CREATE TABLE kronbot_memory_revisions (
  id TEXT PRIMARY KEY,
  kronbot_id TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  run_id TEXT REFERENCES runs(id) ON DELETE SET NULL,
  source TEXT NOT NULL CHECK (source IN ('run','manual','revert')),
  file TEXT NOT NULL,
  before_hash TEXT,
  after_hash TEXT,
  snapshot_path TEXT NOT NULL,
  diff TEXT NOT NULL,
  over_budget INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL
);
CREATE INDEX idx_kronbot_mem_rev ON kronbot_memory_revisions(kronbot_id, created_at DESC);

UPDATE settings SET value = '8' WHERE key = 'schema_version';
