ALTER TABLE kronbots ADD COLUMN consolidation_cron TEXT NOT NULL DEFAULT '0 22 * * *';
ALTER TABLE kronbots ADD COLUMN consolidation_mode TEXT NOT NULL DEFAULT 'full'
  CHECK (consolidation_mode IN ('full','mechanical'));
ALTER TABLE kronbots ADD COLUMN consolidation_runtime TEXT;
ALTER TABLE kronbots ADD COLUMN consolidation_model TEXT;
ALTER TABLE kronbots ADD COLUMN upkeep_invocations_per_day INTEGER NOT NULL DEFAULT 4
  CHECK (upkeep_invocations_per_day BETWEEN 0 AND 4);
ALTER TABLE kronbots ADD COLUMN upkeep_seconds_per_day INTEGER NOT NULL DEFAULT 1320
  CHECK (upkeep_seconds_per_day BETWEEN 0 AND 1320);
ALTER TABLE kronbots ADD COLUMN priming_check_cron TEXT NOT NULL DEFAULT '0 14 * * 0';

CREATE TABLE memory_snapshots (
  scope TEXT NOT NULL,
  date TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('daily','monthly')),
  path TEXT NOT NULL,
  size INTEGER NOT NULL,
  PRIMARY KEY (scope, date, kind)
);

CREATE TABLE memory_consolidations (
  id TEXT PRIMARY KEY,
  scope TEXT NOT NULL,
  bot_id TEXT REFERENCES kronbots(id) ON DELETE CASCADE,
  trigger TEXT NOT NULL CHECK (trigger IN ('schedule','due_check','size','manual')),
  state TEXT NOT NULL CHECK (state IN (
    'running','completed','completed_mechanical','failed_model','failed','held',
    'superseded','discarded','reverted','reverted_by_test','deferred'
  )),
  run_id TEXT REFERENCES runs(id) ON DELETE SET NULL,
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  notes_in INTEGER NOT NULL DEFAULT 0,
  notes_resolved INTEGER NOT NULL DEFAULT 0,
  candidates_in INTEGER NOT NULL DEFAULT 0,
  candidates_resolved INTEGER NOT NULL DEFAULT 0,
  files_changed INTEGER NOT NULL DEFAULT 0,
  files_rejected INTEGER NOT NULL DEFAULT 0,
  chars_before INTEGER,
  chars_after INTEGER,
  test_score_before REAL,
  test_score_after REAL,
  duration_ms INTEGER,
  tokens_in INTEGER,
  tokens_out INTEGER,
  base_hashes TEXT NOT NULL DEFAULT '{}',
  invocations_used INTEGER NOT NULL DEFAULT 0,
  guard_reason TEXT,
  error TEXT,
  retry_at INTEGER,
  work_dir TEXT,
  runner_pid INTEGER,
  runner_identity TEXT,
  lease_until INTEGER
);
CREATE UNIQUE INDEX idx_memory_consolidations_running ON memory_consolidations(scope)
  WHERE state = 'running';
CREATE INDEX idx_memory_consolidations_bot ON memory_consolidations(bot_id, started_at DESC);

CREATE TABLE memory_conflicts (
  id TEXT PRIMARY KEY,
  bot_id TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  note_id TEXT REFERENCES memory_notes(id) ON DELETE SET NULL,
  revision_id TEXT REFERENCES kronbot_memory_revisions(id) ON DELETE SET NULL,
  entity_id TEXT,
  question TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open','resolved','dismissed')),
  created_at INTEGER NOT NULL,
  resolved_at INTEGER
);
CREATE INDEX idx_memory_conflicts_bot ON memory_conflicts(bot_id, state);

CREATE TABLE memory_test_questions (
  id TEXT PRIMARY KEY,
  scope TEXT NOT NULL,
  category TEXT NOT NULL CHECK (category IN ('single_fact','multi_source','temporal','update','abstention')),
  tags TEXT NOT NULL DEFAULT '[]',
  lang TEXT NOT NULL CHECK (lang IN ('en','nl')),
  text TEXT NOT NULL,
  answer TEXT NOT NULL,
  key_terms TEXT NOT NULL DEFAULT '[]',
  evidence TEXT NOT NULL DEFAULT '[]',
  origin TEXT NOT NULL CHECK (origin IN ('owner','seeded','sleep')),
  weight INTEGER NOT NULL CHECK (weight IN (1,3)),
  split TEXT NOT NULL CHECK (split IN ('dev','holdout')),
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','stale','needs_confirm','retired')),
  paraphrase_of TEXT REFERENCES memory_test_questions(id) ON DELETE SET NULL,
  seeded_kind TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX idx_memory_test_questions_scope ON memory_test_questions(scope, status, created_at);

CREATE TABLE memory_test_runs (
  id TEXT PRIMARY KEY,
  bot_id TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  consolidation_id TEXT REFERENCES memory_consolidations(id) ON DELETE SET NULL,
  phase TEXT NOT NULL CHECK (phase IN ('before','after','weekly_priming')),
  per_category TEXT NOT NULL DEFAULT '{}',
  weighted_score REAL,
  revert_score REAL,
  evidence_intact REAL,
  on_read_path REAL,
  priming_recall REAL,
  fts_recall_at_5 REAL,
  hybrid_recall_at_5 REAL,
  tokens_in INTEGER,
  tokens_out INTEGER,
  duration_ms INTEGER,
  created_at INTEGER NOT NULL
);
CREATE INDEX idx_memory_test_runs_bot ON memory_test_runs(bot_id, created_at DESC);

CREATE TABLE memory_test_results (
  test_run_id TEXT NOT NULL REFERENCES memory_test_runs(id) ON DELETE CASCADE,
  question_id TEXT NOT NULL REFERENCES memory_test_questions(id) ON DELETE CASCADE,
  layer INTEGER NOT NULL CHECK (layer IN (1,2)),
  pass INTEGER CHECK (pass IN (0,1)),
  evidence_hit INTEGER CHECK (evidence_hit IN (0,1)),
  graded_on TEXT NOT NULL CHECK (graded_on IN ('evidence_and_answer','answer_only')),
  grader TEXT NOT NULL CHECK (grader IN ('rule','model')),
  in_revert_score INTEGER NOT NULL DEFAULT 0 CHECK (in_revert_score IN (0,1)),
  attributable INTEGER NOT NULL DEFAULT 0 CHECK (attributable IN (0,1)),
  PRIMARY KEY (test_run_id, question_id, layer)
);

-- One reservation per model invocation. A single consolidation or test run
-- can record several invocations or none, so counting run rows is insufficient.
CREATE TABLE memory_upkeep_invocations (
  id INTEGER PRIMARY KEY,
  bot_id TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  consolidation_id TEXT REFERENCES memory_consolidations(id) ON DELETE SET NULL,
  kind TEXT NOT NULL CHECK (kind IN ('sleep','fix_pass','test_answer','judge','draft','weekly_priming')),
  reserved_seconds INTEGER NOT NULL CHECK (reserved_seconds > 0),
  started_at INTEGER NOT NULL
);
CREATE INDEX idx_memory_upkeep_invocations_bot ON memory_upkeep_invocations(bot_id, started_at);

UPDATE settings SET value = '12' WHERE key = 'schema_version';
