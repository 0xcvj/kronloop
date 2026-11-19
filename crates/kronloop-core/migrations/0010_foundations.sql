-- Keep foreign keys enabled. Copy the referencing revisions before dropping
-- runs, otherwise ON DELETE SET NULL would silently sever their run links.
CREATE TABLE runs_new (
  id TEXT PRIMARY KEY,
  job_id TEXT REFERENCES jobs(id) ON DELETE CASCADE,
  kronbot_id TEXT REFERENCES kronbots(id),
  trigger TEXT NOT NULL CHECK (trigger IN ('scheduled','manual','consolidation','test','intention','chat','task')),
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  exit_code INTEGER,
  duration_ms INTEGER,
  tokens_in INTEGER,
  tokens_out INTEGER,
  timed_out INTEGER NOT NULL DEFAULT 0,
  log_path TEXT NOT NULL,
  source_trust TEXT,
  disposition TEXT NOT NULL DEFAULT 'executed' CHECK (disposition IN (
    'executed','deferred_bot_busy','deferred_host_busy','deferred_secrets_locked',
    'skipped_unchanged','probe_failed','interrupted'
  )),
  disposition_detail TEXT,
  consolidation_id TEXT,
  test_run_id TEXT,
  intention_id TEXT,
  chat_turn_id TEXT,
  task_attempt_id TEXT,
  CHECK (
    (trigger IN ('scheduled','manual') AND job_id IS NOT NULL
      AND consolidation_id IS NULL AND test_run_id IS NULL AND intention_id IS NULL
      AND chat_turn_id IS NULL AND task_attempt_id IS NULL)
    OR (trigger = 'consolidation' AND consolidation_id IS NOT NULL
      AND test_run_id IS NULL AND intention_id IS NULL
      AND chat_turn_id IS NULL AND task_attempt_id IS NULL)
    OR (trigger = 'test' AND test_run_id IS NOT NULL AND job_id IS NULL
      AND consolidation_id IS NULL AND intention_id IS NULL
      AND chat_turn_id IS NULL AND task_attempt_id IS NULL)
    OR (trigger = 'intention' AND intention_id IS NOT NULL
      AND consolidation_id IS NULL AND test_run_id IS NULL
      AND chat_turn_id IS NULL AND task_attempt_id IS NULL)
    OR (trigger = 'chat' AND chat_turn_id IS NOT NULL AND job_id IS NULL
      AND consolidation_id IS NULL AND test_run_id IS NULL
      AND intention_id IS NULL AND task_attempt_id IS NULL)
    OR (trigger = 'task' AND task_attempt_id IS NOT NULL AND job_id IS NULL
      AND consolidation_id IS NULL AND test_run_id IS NULL
      AND intention_id IS NULL AND chat_turn_id IS NULL)
  )
);

INSERT INTO runs_new (
  id,job_id,kronbot_id,trigger,started_at,ended_at,exit_code,duration_ms,
  tokens_in,tokens_out,timed_out,log_path,disposition
)
SELECT r.id,r.job_id,j.kronbot_id,r.trigger,r.started_at,r.ended_at,r.exit_code,
  r.duration_ms,r.tokens_in,r.tokens_out,r.timed_out,r.log_path,'executed'
FROM runs r LEFT JOIN jobs j ON j.id = r.job_id;

CREATE TABLE kronbot_memory_revisions_new (
  id TEXT PRIMARY KEY,
  kronbot_id TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  run_id TEXT REFERENCES runs_new(id) ON DELETE SET NULL,
  source TEXT NOT NULL CHECK (source IN (
    'run','manual','revert','consolidation','migration','manual_external','chat','task','test_revert'
  )),
  file TEXT NOT NULL,
  before_hash TEXT,
  after_hash TEXT,
  snapshot_path TEXT NOT NULL,
  diff TEXT NOT NULL,
  over_limit INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  scope TEXT NOT NULL DEFAULT 'bot' CHECK (scope IN ('bot','space','owner')),
  author TEXT NOT NULL DEFAULT 'bot',
  rank TEXT NOT NULL DEFAULT 'bot',
  source_trust TEXT NOT NULL DEFAULT 'exposed',
  suspect TEXT NOT NULL DEFAULT '[]',
  trust_cleared_at INTEGER,
  consolidation_id TEXT,
  entity_id TEXT,
  "override" INTEGER NOT NULL DEFAULT 0,
  orphaned INTEGER NOT NULL DEFAULT 0,
  purged_at INTEGER
);

INSERT INTO kronbot_memory_revisions_new (
  id,kronbot_id,run_id,source,file,before_hash,after_hash,snapshot_path,diff,
  over_limit,created_at,scope,author,rank,source_trust
)
SELECT id,kronbot_id,run_id,source,file,before_hash,after_hash,snapshot_path,diff,
  over_budget,created_at,'bot',
  CASE WHEN source = 'manual' THEN 'owner' ELSE 'bot' END,
  CASE WHEN source = 'manual' THEN 'owner' ELSE 'bot' END,
  CASE WHEN source = 'manual' THEN 'owner' ELSE 'exposed' END
FROM kronbot_memory_revisions;

DROP TABLE kronbot_memory_revisions;
DROP TABLE runs;
ALTER TABLE runs_new RENAME TO runs;
ALTER TABLE kronbot_memory_revisions_new RENAME TO kronbot_memory_revisions;
CREATE INDEX idx_runs_job_started ON runs(job_id, started_at DESC);
CREATE INDEX idx_runs_inflight ON runs(started_at) WHERE ended_at IS NULL;
CREATE INDEX idx_kronbot_mem_rev ON kronbot_memory_revisions(kronbot_id, created_at DESC);

CREATE TABLE kronbot_identity_revisions (
  id TEXT PRIMARY KEY,
  kronbot_id TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  before_json TEXT NOT NULL,
  after_json TEXT NOT NULL,
  actor TEXT NOT NULL CHECK (actor IN ('gui','cli','approval','template')),
  created_at INTEGER NOT NULL
);

ALTER TABLE kronbots ADD COLUMN memory_layout INTEGER NOT NULL DEFAULT 1;
ALTER TABLE kronbots ADD COLUMN quarantined_at INTEGER;
ALTER TABLE kronbots ADD COLUMN quarantine_reason TEXT;
ALTER TABLE kronbots ADD COLUMN identity_hash TEXT;
ALTER TABLE jobs ADD COLUMN kind TEXT NOT NULL DEFAULT 'user'
  CHECK (kind IN ('user','consolidation','due_check','reminder','follow_up'));
ALTER TABLE jobs ADD COLUMN memory_access TEXT NOT NULL DEFAULT 'write'
  CHECK (memory_access IN ('write','read'));
ALTER TABLE jobs ADD COLUMN env_mode TEXT NOT NULL DEFAULT 'inherit'
  CHECK (env_mode IN ('inherit','clean'));

UPDATE settings SET value = '10' WHERE key = 'schema_version';
