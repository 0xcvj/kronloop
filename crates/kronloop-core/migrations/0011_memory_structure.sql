-- 0011: layout 2 memory structure (spec Appendix B, M1).
--
-- `scope` in the memory tables is the owning scope key: 'bot:<kronbot id>',
-- 'space:<space id>' or 'owner'. Entity and fact ids are unique per scope.
-- Derived tables (entities, facts, links, memory_fts) are rebuilt from the
-- files and carry no foreign keys to each other. `run_id` columns are plain
-- TEXT: run rows may be removed with their job, the memory rows stay.

ALTER TABLE kronbots ADD COLUMN memory_budget_chars INTEGER NOT NULL DEFAULT 16000;
ALTER TABLE kronbots ADD COLUMN memory_trust_policy TEXT NOT NULL DEFAULT 'standard'
  CHECK (memory_trust_policy IN ('standard','strict'));
ALTER TABLE kronbots ADD COLUMN legacy_block INTEGER NOT NULL DEFAULT 0;
ALTER TABLE kronbots ADD COLUMN auto_quarantine_strikes TEXT;

ALTER TABLE jobs ADD COLUMN project_id TEXT;
ALTER TABLE jobs ADD COLUMN pinned_ids TEXT;

INSERT OR IGNORE INTO settings(key, value) VALUES ('notifier', 'none');

CREATE TABLE memory_known_hosts (
  kronbot_id TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  host TEXT NOT NULL,
  origin TEXT NOT NULL CHECK (origin IN ('owner_content','job_settings','clean_revision','owner_cleared')),
  revision TEXT,
  added_at INTEGER NOT NULL,
  PRIMARY KEY (kronbot_id, host)
);

CREATE TABLE memory_seen_hosts (
  kronbot_id TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  host TEXT NOT NULL,
  first_revision TEXT,
  times_seen INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (kronbot_id, host)
);

CREATE TABLE memory_check_stats (
  kronbot_id TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  rule_id TEXT NOT NULL,
  hits INTEGER NOT NULL DEFAULT 0,
  cleared_harmless INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (kronbot_id, rule_id)
);

CREATE TABLE memory_entities (
  scope TEXT NOT NULL,
  id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('project','decision','fact','person','skill','playbook')),
  path TEXT NOT NULL,
  title TEXT,
  summary TEXT,
  status TEXT NOT NULL DEFAULT 'active'
    CHECK (status IN ('active','dormant','superseded','retired','archived')),
  importance TEXT NOT NULL DEFAULT 'normal' CHECK (importance IN ('normal','high')),
  pinned INTEGER NOT NULL DEFAULT 0,
  author TEXT CHECK (author IN ('owner','bot','helper','other_bot','sleep')),
  rank TEXT CHECK (rank IN ('owner','bot','helper','other_bot')),
  valid_from TEXT,
  valid_until TEXT,
  recorded_at INTEGER,
  updated_at INTEGER,
  supersedes TEXT,
  superseded_by TEXT,
  "override" INTEGER NOT NULL DEFAULT 0,
  conflict INTEGER NOT NULL DEFAULT 0,
  content_hash TEXT NOT NULL,
  chars INTEGER NOT NULL DEFAULT 0,
  score REAL NOT NULL DEFAULT 0,
  last_used_at INTEGER,
  source_trust TEXT CHECK (source_trust IN ('owner','clean','exposed','external')),
  aliases TEXT NOT NULL DEFAULT '[]',
  applies_to TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER,
  PRIMARY KEY (scope, id)
);
CREATE INDEX idx_memory_entities_path ON memory_entities(scope, path);
CREATE INDEX idx_memory_entities_kind ON memory_entities(scope, kind, status);

CREATE TABLE memory_facts (
  scope TEXT NOT NULL,
  id TEXT NOT NULL,
  entity_id TEXT NOT NULL,
  text_hash TEXT NOT NULL,
  valid_from TEXT,
  valid_until TEXT,
  recorded_at INTEGER,
  retired_at INTEGER,
  replaced_by TEXT,
  rank TEXT CHECK (rank IN ('owner','bot','helper','other_bot')),
  PRIMARY KEY (scope, id)
);
CREATE INDEX idx_memory_facts_entity ON memory_facts(scope, entity_id);

CREATE TABLE memory_links (
  scope TEXT NOT NULL,
  from_id TEXT NOT NULL,
  to_id TEXT NOT NULL,
  line INTEGER NOT NULL
);
CREATE INDEX idx_memory_links_from ON memory_links(scope, from_id);
CREATE INDEX idx_memory_links_to ON memory_links(scope, to_id);

CREATE TABLE memory_use_events (
  scope TEXT NOT NULL,
  entity_id TEXT NOT NULL,
  run_id TEXT,
  kind TEXT NOT NULL CHECK (kind IN ('primed','read','edited','cited')),
  at INTEGER NOT NULL
);
CREATE INDEX idx_memory_use_events_entity ON memory_use_events(scope, entity_id, at DESC);
CREATE INDEX idx_memory_use_events_at ON memory_use_events(at);

CREATE TABLE memory_skill_outcomes (
  scope TEXT NOT NULL,
  skill_id TEXT NOT NULL,
  run_id TEXT,
  outcome TEXT NOT NULL CHECK (outcome IN ('good','weak_good','bad')),
  at INTEGER NOT NULL
);
CREATE INDEX idx_memory_skill_outcomes_skill ON memory_skill_outcomes(scope, skill_id, at DESC);

CREATE TABLE memory_notes (
  id TEXT PRIMARY KEY,
  author_bot TEXT REFERENCES kronbots(id) ON DELETE SET NULL,
  target_scope TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN (
    'fact','decision','preference','episode','correction','question',
    'identity_proposal','owner_profile_proposal'
  )),
  about TEXT,
  text TEXT NOT NULL,
  valid_from TEXT,
  author TEXT NOT NULL CHECK (author IN ('owner','bot','helper','other_bot','sleep')),
  rank TEXT NOT NULL CHECK (rank IN ('owner','bot','helper','other_bot')),
  source_trust TEXT NOT NULL CHECK (source_trust IN ('owner','clean','exposed','external')),
  origin TEXT NOT NULL CHECK (origin IN ('run','owner','migration','restore','other_bot')),
  run_id TEXT,
  source_message_id TEXT,
  state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN (
    'pending','merged','dropped','conflict','expired_unreviewed','quarantined','forgotten','overflow'
  )),
  passes_seen INTEGER NOT NULL DEFAULT 0,
  resolved_by TEXT,
  resolved_into TEXT,
  created_at INTEGER NOT NULL,
  resolved_at INTEGER
);
CREATE INDEX idx_memory_notes_scope_state ON memory_notes(target_scope, state, created_at DESC);
CREATE INDEX idx_memory_notes_run ON memory_notes(run_id);

CREATE TABLE memory_proposals (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL CHECK (kind IN (
    'identity','owner_profile','large_removal','run_over_limits','held_edit',
    'shared_change','handoff','schedule','grant','embeddings','unattended'
  )),
  kronbot_id TEXT REFERENCES kronbots(id) ON DELETE CASCADE,
  payload TEXT NOT NULL,
  digest TEXT NOT NULL,
  base_hashes TEXT NOT NULL DEFAULT '{}',
  state TEXT NOT NULL DEFAULT 'proposed'
    CHECK (state IN ('proposed','approved','rejected','expired','superseded')),
  created_at INTEGER NOT NULL,
  decided_at INTEGER,
  decided_by TEXT
);
CREATE INDEX idx_memory_proposals_state ON memory_proposals(state, created_at DESC);
CREATE INDEX idx_memory_proposals_bot ON memory_proposals(kronbot_id, state);

CREATE TABLE context_references (
  run_id TEXT NOT NULL,
  ref_id TEXT NOT NULL,
  revision_hash TEXT,
  reason TEXT NOT NULL,
  chars INTEGER NOT NULL,
  ord INTEGER NOT NULL,
  PRIMARY KEY (run_id, ord)
);
CREATE INDEX idx_context_references_ref ON context_references(ref_id);

-- Knowledge files only, one row per heading section; aliases searchable.
CREATE VIRTUAL TABLE memory_fts USING fts5(
  scope UNINDEXED,
  entity_id UNINDEXED,
  path UNINDEXED,
  heading,
  title,
  aliases,
  text,
  tokenize = 'unicode61 remove_diacritics 2'
);

-- The shared owner profile's revisions (it has no bot, so not in
-- kronbot_memory_revisions). The newest row's after_text is the last
-- approved copy; settings.owner_profile_hash is its pin.
CREATE TABLE owner_profile_revisions (
  id TEXT PRIMARY KEY,
  before_text TEXT,
  after_text TEXT NOT NULL,
  before_hash TEXT,
  after_hash TEXT NOT NULL,
  actor TEXT NOT NULL CHECK (actor IN ('gui','cli','approval')),
  proposal_id TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX idx_owner_profile_revisions_created ON owner_profile_revisions(created_at DESC);

UPDATE settings SET value = '11' WHERE key = 'schema_version';
