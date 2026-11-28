/** `gemini` and `unknown` are retired kinds old rows still carry (they load, but never run). */
export type RuntimeKind = "claude" | "codex" | "gemini" | "unknown";
export interface RuntimeSpec {
  kind: RuntimeKind;
  codex_profile?: string | null;
  local_provider?: "ollama" | "lmstudio" | null;
}

export type JobKind = "user" | "consolidation" | "due_check" | "reminder" | "follow_up";
export type MemoryAccess = "write" | "read";
export type EnvMode = "inherit" | "clean";

export interface Job {
  runtime: RuntimeSpec | null;
  kronbot_id: string | null;
  kind: JobKind;
  memory_access: MemoryAccess;
  env_mode: EnvMode;
  id: string;
  name: string;
  cron: string;
  prompt_path: string;
  enabled: boolean;
  model: string | null;
  cwd: string | null;
  allowed_tools: string[] | null;
  mcp: string[] | null;
  env: Record<string, string> | null;
  timeout_sec: number;
  dangerously_skip_permissions: boolean;
  post_run_hook: string | null;
  secret_keys: string[];
  /** "Full access, ask first" (Claude Code only). */
  ask_first: boolean;
  /** "Boxed, ask first": Claude Code's shell writes only in the job's folders (needs `ask_first`; Linux and macOS). */
  boxed: boolean;
  /** Extra folders a boxed job may change, besides its working folder. */
  box_folders: string[];
  deleted_at: number | null;
  created_at: number;
  updated_at: number;
}

export interface NewJob {
  name: string;
  cron: string;
  prompt_body: string;
  enabled: boolean;
  model: string | null;
  cwd: string | null;
  allowed_tools: string[] | null;
  mcp: string[] | null;
  env: Record<string, string> | null;
  timeout_sec: number | null;
  dangerously_skip_permissions: boolean;
  post_run_hook: string | null;
  secret_keys: string[];
  /** Null = the backend default: on for a Kronbot job on Claude Code. */
  ask_first?: boolean | null;
  /** Null = the backend default: on for a Kronbot job on Claude Code that asks first, on Linux and macOS. */
  boxed?: boolean | null;
  box_folders?: string[] | null;
}

export interface JobPatch {
  runtime?: RuntimeSpec | null;
  kronbot_id?: string | null;
  memory_access?: MemoryAccess;
  env_mode?: EnvMode;
  name?: string;
  cron?: string;
  prompt_body?: string;
  enabled?: boolean;
  model?: string | null;
  cwd?: string | null;
  allowed_tools?: string[] | null;
  mcp?: string[] | null;
  env?: Record<string, string> | null;
  timeout_sec?: number;
  dangerously_skip_permissions?: boolean;
  post_run_hook?: string | null;
  secret_keys?: string[];
  ask_first?: boolean;
  boxed?: boolean | null;
  box_folders?: string[] | null;
}

export type Trigger = "scheduled" | "manual" | "consolidation" | "test" | "intention" | "chat" | "task";

export type Disposition =
  | "executed"
  | "deferred_bot_busy"
  | "deferred_host_busy"
  | "deferred_secrets_locked"
  | "skipped_unchanged"
  | "probe_failed"
  | "interrupted";

export interface Run {
  id: string;
  job_id: string | null;
  kronbot_id: string | null;
  disposition: Disposition;
  disposition_detail: string | null;
  trigger: Trigger;
  started_at: number;
  ended_at: number | null;
  exit_code: number | null;
  duration_ms: number | null;
  tokens_in: number | null;
  tokens_out: number | null;
  timed_out: boolean;
  log_path: string;
}

export interface RunFilters {
  job_id: string | null;
  since: number | null;
  until: number | null;
  only_failed: boolean;
  limit: number;
  offset: number;
}

export interface HeatmapDay { day: string; total: number; failures: number; }

export interface InstalledEntry { job_uuid: string; name: string; cron: string; }

export type ApiError =
  | { kind: "validation"; field: string; message: string }
  | { kind: "not_found"; message: string }
  | { kind: "conflict"; message: string }
  | { kind: "internal"; message: string };

export type HealthLevel = "ok" | "warn" | "error";
export interface HealthSegment {
  level: HealthLevel;
  label: string;
  detail: string | null;
}
export interface RuntimeHealth {
  kind: RuntimeKind;
  segment: HealthSegment;
}
export interface HealthReport {
  runtimes: RuntimeHealth[];
  claude: HealthSegment;
  keyring: HealthSegment;
  scheduler: HealthSegment;
  runner: HealthSegment;
  /** Kronbot memory: the worst level across bots; names quarantined bots. Always sent by `health_check`. */
  memory: HealthSegment;
  next_fire_ms: number | null;
  version: string;
  kronbot_ready: boolean;
}

export interface Kronbot {
  default_runtime: RuntimeSpec | null;
  id: string;
  name: string;
  slug: string;
  role: string;
  instructions: string;
  working_style: string;
  avatar_color: string;
  default_model: string | null;
  default_tools: string[] | null;
  default_secret_keys: string[];
  default_cwd: string | null;
  memory_enabled: boolean;
  memory_char_limit: number;
  /** 1 = MEMORY.md, 2 = knowledge files (`kronloopctl memory upgrade`). */
  memory_layout?: number;
  quarantined_at?: number | null;
  quarantine_reason?: string | null;
  deleted_at: number | null;
  created_at: number;
  updated_at: number;
}
export type NewKronbot = Pick<Kronbot, "default_runtime" | "name" | "role" | "instructions" | "working_style" | "default_model" | "default_tools" | "default_secret_keys" | "default_cwd" | "memory_enabled" | "memory_char_limit">;
export type KronbotPatch = Partial<NewKronbot & Pick<Kronbot, "avatar_color">>;

// ---- Layout 2 memory (Tauri commands `memory_*`, `owner_profile_*`) ----

export type MemoryKind = "project" | "decision" | "fact" | "person" | "skill" | "playbook";
export type MemoryStatus = "active" | "dormant" | "superseded" | "retired" | "archived";
export type MemoryAuthor = "owner" | "bot" | "helper" | "sleep";
export type MemoryRank = "helper" | "bot" | "owner";
export type MemoryTrust = "owner" | "clean" | "exposed" | "external";

/** One index entry (`memory_list_entities`, `memory_get_entity`). */
export interface MemoryEntity {
  id: string;
  kind: MemoryKind;
  path: string;
  title: string;
  summary: string;
  status: MemoryStatus;
  importance: number;
  pinned: boolean;
  rank: MemoryRank;
  source_trust: MemoryTrust;
  chars: number;
  score: number;
  last_used_at: number | null;
  created_at: number;
  author: MemoryAuthor | null;
  override: boolean;
  conflict: boolean;
  content_hash: string;
}
export interface MemoryEntityFile { path: string; text: string; entity: MemoryEntity | null }

export interface ContextBlock { name: string; cap: number; chars: number; cut: boolean; text: string }
export interface ContextPrimed { entity_id: string; reason: string; chars: number }
/** What the next run loads (`memory_context_preview`). */
export interface MemoryContextPreview {
  blocks: ContextBlock[];
  primed: ContextPrimed[];
  total_chars: number;
  budget_chars: number;
  cut_blocks: string[];
  loaded_external: boolean;
  rules: string;
  text: string;
}

export interface MemoryRelatedItem {
  id: string;
  direction: "outgoing" | "backlink";
  line: number;
  title: string | null;
  summary: string | null;
  status: MemoryStatus | null;
  dangling: boolean;
}
export interface MemoryRelated { id: string; items: MemoryRelatedItem[]; dangling: string[]; truncated: boolean; text: string }

export type MemoryRevisionSource =
  | "run" | "manual" | "revert" | "consolidation" | "migration" | "manual_external" | "chat" | "task" | "test_revert";
/** One open run manifest after the owner's retry (`memory_recover`). */
export interface PutBackRetry { run_id: string; put_back: string[]; still_failing: string[] }

/** A first-seen host: written by exposed or external content, not cleared yet. */
export interface MemorySeenHost {
  host: string;
  /** File of its first revision, when that revision still exists. */
  file: string | null;
  first_revision: string | null;
  times_seen: number;
}
/** A memory revision as stored (layout 1 and 2). */
export interface MemoryRevisionRow {
  id: string;
  kronbot_id: string;
  run_id: string | null;
  source: MemoryRevisionSource;
  file: string;
  before_hash: string | null;
  after_hash: string | null;
  snapshot_path: string;
  diff: string;
  scope: string;
  author: string;
  rank: string;
  source_trust: string;
  suspect: string[];
  trust_cleared_at: number | null;
  consolidation_id: string | null;
  entity_id: string | null;
  override: boolean;
  orphaned: boolean;
  purged_at: number | null;
  over_limit: boolean;
  created_at: number;
}

export type RunFlag = { flag: string; path?: string };
/** `memory_save_entity`: the file as it is now, read back after the commit. */
export interface MemorySaved {
  path: string;
  text: string;
  revision: MemoryRevisionRow | null;
  flags: RunFlag[];
  held: string[];
}

export type NoteKind =
  | "fact" | "decision" | "preference" | "episode" | "correction" | "question" | "identity_proposal" | "owner_profile_proposal";
export type NoteState =
  | "pending" | "merged" | "dropped" | "conflict" | "expired_unreviewed" | "quarantined" | "forgotten" | "overflow";
export interface MemoryNote {
  id: string;
  bot_id: string | null;
  target_scope: string;
  kind: NoteKind;
  about: string | null;
  text: string;
  author: MemoryAuthor;
  rank: MemoryRank;
  trust: MemoryTrust;
  origin: "run" | "owner" | "migration" | "restore" | "other_bot";
  run_id: string | null;
  state: NoteState;
  created_at: number;
}

export type ProposalKind =
  | "identity" | "owner_profile" | "large_removal" | "run_over_limits" | "held_edit"
  | "shared_change" | "handoff" | "schedule" | "grant";
export type ProposalState = "proposed" | "approved" | "rejected" | "expired" | "superseded";
export interface MemoryProposal {
  id: string;
  kind: ProposalKind;
  bot_id: string | null;
  payload: unknown;
  /** Path under memory/ → file hash when held; null = the file did not exist. */
  base_hashes: Record<string, string | null>;
  state: ProposalState;
  created_at: number;
}
/** `memory_review_list`: labelled revisions and open proposals, newest first. */
export interface MemoryReviewList { revisions: MemoryRevisionRow[]; proposals: MemoryProposal[] }

export interface OwnerProfileRevision {
  id: string;
  before_text: string | null;
  after_text: string;
  before_hash: string | null;
  after_hash: string;
  actor: "gui" | "cli" | "approval";
  proposal_id: string | null;
  created_at: number;
}
export interface OwnerProfile { text: string; chars: number; limit: number; revision: OwnerProfileRevision | null }

export interface UpgradeReport { playbook_seeded: boolean; notes_created: number; legacy_block: boolean; next_steps: string[] }
export interface MemoryUpgradeResult { memory_layout: number; report: UpgradeReport }
export interface MemoryDowngradeResult { memory_layout: number }
export interface LegacyBlockResult { legacy_block: boolean }

export interface RestoreReport {
  at: number;
  revisions: string[];
  restored: string[];
  archived: [string, string][];
  notes_after: string[];
  undo_at: number | null;
}
/** `memory_restore_at`: `undo_at` (RFC 3339) restores what was there before. */
export interface MemoryRestoreResult { at: string; undo_at: string | null; report: RestoreReport }

/** `standard`: skill and playbook edits go live (held when the instruction check fires or the run read web content). `strict`: they wait for review. */
export type TrustPolicyName = "standard" | "strict";
export interface BotMemoryHealth {
  bot_id: string;
  slug: string;
  level: HealthLevel;
  lines: string[];
  pending_notes: number;
  over_limit_files: number;
  review_items: number;
  quarantined: boolean;
  legacy_block: boolean;
  /** "Edits by this bot" (`kronbots.memory_trust_policy`). */
  trust_policy: TrustPolicyName;
  /** A layout 2 bot with no sleep job (or no due-check): it never sleeps on its own. */
  sleep_schedule_missing: boolean;
}
export interface JobCollision { other_job: string; at: number; overlap_sec: number }

// ---- "Ask me first". Shapes as `kronloop-core::ask::store` serializes them; times are epoch ms.
export type AskState = "pending" | "allowed" | "denied" | "timed_out" | "cancelled";
export interface AskRequest {
  id: string;
  run_id: string;
  kronbot_id: string | null;
  chat_turn_id: string | null;
  runtime: string;
  tool: string;
  /** What the card shows (secrets already masked). */
  input: string;
  input_hash: string;
  /** `delete_folders`, `push_git`, `send_messages`, `spend_money`, `run_as_admin`, `install_software`, `custom:<id>`, or for a boxed job `outside_folders` / `outside_box`. */
  rule_key: string;
  cwd: string | null;
  state: AskState;
  created_at: number;
  deadline_at: number | null;
  decided_at: number | null;
  decided_by: string | null;
}
export interface StoredRule {
  key: string;
  enabled: boolean;
  /** Own patterns only. */
  pattern: string | null;
}
export type AskDecision = "allow" | "deny";
export interface AskDecideResult {
  outcome: "decided" | "already_decided" | "not_found";
  request: AskRequest | null;
}
export interface AskRunAgainResult { run_started: boolean }
