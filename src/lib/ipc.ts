import { invoke } from "@tauri-apps/api/core";
import type {
  Kronbot, NewKronbot, KronbotPatch, HealthReport, Job, NewJob, JobPatch, Run, RunFilters, HeatmapDay, InstalledEntry, Disposition,
  MemoryContextPreview, MemoryEntity, MemoryEntityFile, MemorySaved, MemoryRelated, MemoryRevisionRow, MemorySeenHost, PutBackRetry, MemoryNote, NoteState,
  MemoryReviewList, MemoryProposal, OwnerProfile, OwnerProfileRevision, MemoryUpgradeResult, MemoryDowngradeResult,
  LegacyBlockResult, MemoryRestoreResult, BotMemoryHealth, JobCollision, TrustPolicyName,
  AskRequest, StoredRule, AskDecision, AskDecideResult, AskRunAgainResult,
} from "@/types/relay";

// A deferred run never executed the CLI: it has an end time but no exit code.
// Its disposition says why it stepped aside. The UI shows this as a neutral
// badge, never "running", never "failed", and never a duration.
const DEFERRED_LABELS: Partial<Record<Disposition, string>> = {
  deferred_bot_busy: "Deferred: bot busy",
  deferred_host_busy: "Deferred: host busy",
  deferred_secrets_locked: "Deferred: secrets locked",
};
export function isDeferred(run: Pick<Run, "disposition">): boolean {
  return run.disposition in DEFERRED_LABELS;
}
export function deferredLabel(disposition: Disposition): string {
  return DEFERRED_LABELS[disposition] ?? "Deferred";
}

// ---- Sleep and the memory test (layout 2). Shapes as the backend sends them.
export type SleepTrigger = "schedule" | "due_check" | "size" | "manual";
export type SleepState =
  | "running" | "completed" | "completed_mechanical" | "failed_model" | "failed" | "held"
  | "superseded" | "discarded" | "reverted" | "reverted_by_test" | "deferred";
/** One `memory_consolidations` row (`revisions` only from `memoryGetSleep`). */
export interface SleepRow {
  id: string;
  bot_id: string;
  trigger: SleepTrigger;
  state: SleepState;
  /** Epoch ms. */
  started_at: number;
  ended_at: number | null;
  invocations_used: number;
  retry_at: number | null;
  /** Held sleeps: file → base hash (null = the file did not exist). */
  base_hashes: Record<string, string | null>;
  figures: {
    run_id: string | null;
    notes_in: number;
    notes_resolved: number;
    candidates_in: number;
    candidates_resolved: number;
    files_changed: number;
    files_rejected: number;
    chars_before: number | null;
    chars_after: number | null;
    test_score_before: number | null;
    test_score_after: number | null;
    duration_ms: number | null;
    tokens_in: number | null;
    tokens_out: number | null;
    guard_reason: string | null;
    error: string | null;
    retry_at: number | null;
    work_dir: string | null;
  };
  revisions?: MemoryRevisionRow[];
}
export interface SleepRevertResult {
  restored: string[];
  /** Files changed after the sleep: left as they are, for the owner. */
  conflicts: string[];
  revision_ids: string[];
  notes_reopened: number;
}
export interface SleepStateResult { id: string; state: SleepState }
export interface SleepTimeResult {
  cron: string;
  /** "HH:MM". */
  time: string;
  job: string;
  /** False when the bot has no sleep schedule installed. */
  installed: boolean;
}
/** `memory_sleep_install`: what was installed now, or that both were there. */
export interface SleepInstallResult {
  /** Job names installed now (sleep job first); empty when already installed. */
  installed: string[];
  already_installed: boolean;
  job: string;
  cron: string;
  /** "HH:MM". */
  time: string;
}
export type TestCategory = "single_fact" | "multi_source" | "temporal" | "update" | "abstention";
export interface TestQuestion {
  id: string;
  category: TestCategory;
  tags: string[];
  lang: "en" | "nl";
  text: string;
  answer: string;
  key_terms: string[];
  /** [entity id, its content hash when stored]. */
  evidence: [string, string][];
  origin: "owner" | "seeded" | "sleep";
  weight: number;
  split: "dev" | "holdout";
  status: "active" | "stale" | "needs_confirm" | "retired";
  seeded_kind: string | null;
  paraphrase_of: string | null;
  created_at: number;
}
export type TestQuestionStatus = TestQuestion["status"];
/** The owner's question form; fields of the import format. */
export interface TestQuestionInput {
  category: TestCategory;
  lang?: "en" | "nl";
  question: string;
  answer: string;
  /** `;`-separated terms; empty = taken from the answer. */
  must_contain?: string | null;
  /** Memory ids that hold the answer; empty for abstention. */
  sources: string[];
}
/** One `memory_test_runs` row. Layer 1 rows: `per_category` is {category: [passed, total]}. */
/** `memory_test_run`: layer 1 now with its summary, or layer 2 (the model) started as its own unit. */
export type TestRunResult =
  | { layer: 1; started: false; run_id: string; weighted_score: number; revert_score: number; per_category: Record<string, [number, number]>; owner_evidence_lost: number }
  | { layer: 2; started: true; unit: string };
/** `memory_sleep_dry_run`: the work a sleep would hand to the model now. Nothing was started or changed. */
export interface SleepDryRun {
  needs_model: boolean;
  pending_notes: { id: string; text: string }[];
  candidates: { id: string; text: string; similar: number }[];
  /** Pairs of skill files that look alike. */
  duplicate_skills: [string, string][];
  over_limit: string[];
  overrides: string[];
  review_skills: string[];
  digests_to_polish: string[];
}
export interface TestRunRow {
  id: string;
  consolidation_id: string | null;
  phase: "before" | "after" | "weekly_priming";
  per_category: Record<string, unknown>;
  weighted_score: number | null;
  revert_score: number | null;
  evidence_intact: number | null;
  on_read_path: number | null;
  priming_recall: number | null;
  fts_recall_at_5: number | null;
  duration_ms: number | null;
  created_at: number;
}
export interface TestImportBlock {
  block: string;
  line: number;
  result: "new" | "already_there" | "skipped" | "rejected";
  reason: string | null;
}
export interface TestImportResult { dry_run: boolean; rejected: number; blocks: TestImportBlock[] }
export interface TestExportResult { path: string; questions: number }
/** A question that failed in the newest test run with results. No answer or evidence. */
export interface FailingQuestion {
  question_id: string;
  text: string;
  category: TestCategory;
  /** 1 = the evidence could not be reached; 2 = the bot could not answer. */
  layer: 1 | 2;
  run_id: string;
  /** Epoch ms. */
  run_at: number;
}

export const ipc = {
  listKronbots: () => invoke<Kronbot[]>("list_kronbots"),
  getKronbot: (id: string) => invoke<Kronbot>("get_kronbot", { id }),
  createKronbot: (newKronbot: NewKronbot) => invoke<Kronbot>("create_kronbot", { new: newKronbot }),
  updateKronbot: (id: string, patch: KronbotPatch) => invoke<Kronbot>("update_kronbot", { id, patch }),
  deleteKronbot: (id: string) => invoke<void>("delete_kronbot", { id }),
  healthCheck: () => invoke<HealthReport>("health_check"),
  /** The runtime kinds this build can save and run (`["claude"]`, plus `"codex"` with the feature). */
  supportedRuntimes: () => invoke<string[]>("supported_runtimes"),
  /** Installed Ollama models; rejects with "Ollama is not running" when it isn't. */
  ollamaModels: () => invoke<string[]>("ollama_models"),
  listJobs: () => invoke<Job[]>("list_jobs"),
  getJob: (id: string) => invoke<Job>("get_job", { id }),
  getPrompt: (id: string) => invoke<string>("get_prompt", { id }),
  createJob: (newJob: NewJob) => invoke<Job>("create_job", { new: newJob }),
  updateJob: (id: string, patch: JobPatch) => invoke<Job>("update_job", { id, patch }),
  deleteJob: (id: string) => invoke<void>("delete_job", { id }),
  listRuns: (filters: RunFilters) => invoke<Run[]>("list_runs", { filters }),
  runNow: (id: string) => invoke<void>("run_now", { id }),
  tailLog: (runId: string) => invoke<string>("tail_log", { runId }),
  heatmap: (days: number) => invoke<HeatmapDay[]>("heatmap", { days }),
  installJob: (id: string) => invoke<void>("install_job", { id }),
  uninstallJob: (id: string) => invoke<void>("uninstall_job", { id }),
  listInstalled: () => invoke<InstalledEntry[]>("list_installed"),
  repairEntries: () => invoke<number>("repair_entries"),
  detectClaudeBinary: () => invoke<string | null>("detect_claude_binary"),
  prepareForUninstall: () => invoke<number>("prepare_for_uninstall"),
  listSecretNames: () => invoke<string[]>("list_secret_names"),
  getSecret: (name: string) => invoke<string | null>("get_secret", { name }),
  setSecret: (name: string, value: string) =>
    invoke<void>("set_secret", { args: { name, value } }),
  deleteSecret: (name: string) => invoke<void>("delete_secret", { name }),
  importEnvFile: (path: string) =>
    invoke<number>("import_env_file", { args: { path } }),

  // Layout 2 memory. `bot` is a Kronbot slug or id. Writes are refused while a
  // run holds the bot's lock (they do not wait) and from inside a run.
  memoryContextPreview: (bot: string, job?: string | null) =>
    invoke<MemoryContextPreview>("memory_context_preview", { bot, job: job ?? null }),
  memoryListEntities: (bot: string) => invoke<MemoryEntity[]>("memory_list_entities", { bot }),
  /** `target`: an entry id or a path under memory/ (e.g. skills/hooks.md). */
  memoryGetEntity: (bot: string, target: string) => invoke<MemoryEntityFile>("memory_get_entity", { bot, target }),
  memorySaveEntity: (bot: string, target: string, text: string) =>
    invoke<MemorySaved>("memory_save_entity", { bot, target, text }),
  memoryRelated: (bot: string, id: string) => invoke<MemoryRelated>("memory_related", { bot, id }),
  memoryListRevisions: (bot: string, overrides = false) =>
    invoke<MemoryRevisionRow[]>("memory_list_revisions", { bot, overrides }),
  memoryRevertRevision: (bot: string, revision: string) =>
    invoke<MemoryRevisionRow>("memory_revert_revision", { bot, revision }),
  memoryTrustRevision: (bot: string, revision: string) =>
    invoke<MemoryRevisionRow>("memory_trust_revision", { bot, revision }),
  /** Resolves to whether the host is now known for the bot. */
  memoryClearHost: (bot: string, host: string) => invoke<boolean>("memory_clear_host", { bot, host }),
  memorySeenHosts: (bot: string) => invoke<MemorySeenHost[]>("memory_seen_hosts", { bot }),
  memoryRecover: (bot: string) => invoke<PutBackRetry[]>("memory_recover", { bot }),
  memoryListNotes: (bot: string, noteState?: NoteState | null) =>
    invoke<MemoryNote[]>("memory_list_notes", { bot, noteState: noteState ?? null }),
  memoryAddNote: (bot: string, text: string) => invoke<MemoryNote>("memory_add_note", { bot, text }),
  memoryReviewList: (bot: string) => invoke<MemoryReviewList>("memory_review_list", { bot }),
  memoryListProposals: (bot?: string | null) => invoke<MemoryProposal[]>("memory_list_proposals", { bot: bot ?? null }),
  /** A stale proposal resolves with state "superseded" (nothing was written). */
  memoryApproveProposal: (id: string) => invoke<MemoryProposal>("memory_approve_proposal", { id }),
  memoryRejectProposal: (id: string) => invoke<MemoryProposal>("memory_reject_proposal", { id }),
  ownerProfileGet: () => invoke<OwnerProfile>("owner_profile_get"),
  ownerProfileSave: (text: string) => invoke<OwnerProfileRevision>("owner_profile_save", { text }),
  memoryUpgrade: (bot: string) => invoke<MemoryUpgradeResult>("memory_upgrade", { bot }),
  memoryDowngrade: (bot: string) => invoke<MemoryDowngradeResult>("memory_downgrade", { bot }),
  memoryDismissLegacy: (bot: string) => invoke<LegacyBlockResult>("memory_dismiss_legacy", { bot }),
  memorySetTrustPolicy: (botId: string, policy: TrustPolicyName) => invoke<{ trust_policy: TrustPolicyName }>("memory_set_trust_policy", { botId, policy }),
  memoryQuarantine: (bot: string, reason?: string | null, stopJobs = false) =>
    invoke<Kronbot>("memory_quarantine", { bot, reason: reason ?? null, stopJobs }),
  memoryRelease: (bot: string) => invoke<Kronbot>("memory_release", { bot }),
  /** `at`: RFC 3339. The result's `undo_at` undoes the restore. */
  memoryRestoreAt: (bot: string, at: string) => invoke<MemoryRestoreResult>("memory_restore_at", { bot, at }),
  memoryHealth: (bot?: string | null) => invoke<BotMemoryHealth[]>("memory_health", { bot: bot ?? null }),
  memoryJobCollisions: (job: string) => invoke<JobCollision[]>("memory_job_collisions", { job }),

  // Sleep. A refusal (sleep running, quarantined, layout 1, stale apply =
  // "superseded", installer failure) rejects with the reason.
  /** Starts a sleep as its own unit; resolves to the unit name. */
  memorySleepNow: (bot: string, mechanicalOnly = false) =>
    invoke<string>("memory_sleep_now", { bot, mechanicalOnly }),
  memoryListSleeps: (bot: string, limit?: number | null) =>
    invoke<SleepRow[]>("memory_list_sleeps", { bot, limit: limit ?? null }),
  memoryGetSleep: (id: string) => invoke<SleepRow>("memory_get_sleep", { id }),
  memorySleepRevert: (id: string) => invoke<SleepRevertResult>("memory_sleep_revert", { id }),
  memorySleepApply: (id: string) => invoke<SleepStateResult>("memory_sleep_apply", { id }),
  memorySleepDiscard: (id: string) => invoke<SleepStateResult>("memory_sleep_discard", { id }),
  /** `time`: "HH:MM", 24 hours. */
  memorySetSleepTime: (bot: string, time: string) =>
    invoke<SleepTimeResult>("memory_set_sleep_time", { bot, time }),
  /** Installs the bot's missing sleep job (and the due-check); a no-op when both exist. */
  memorySleepInstall: (bot: string) => invoke<SleepInstallResult>("memory_sleep_install", { bot }),
  /** The work tonight's sleep would do; starts and changes nothing. */
  memorySleepDryRun: (bot: string) => invoke<SleepDryRun>("memory_sleep_dry_run", { bot }),

  // The memory test.
  memoryTestHistory: (bot: string, limit?: number | null) =>
    invoke<TestRunRow[]>("memory_test_history", { bot, limit: limit ?? null }),
  memoryTestFailing: (bot: string) => invoke<FailingQuestion[]>("memory_test_failing", { bot }),
  /** Layer 1 now; with `layer2` the model test starts as its own unit and this resolves at once.
   *  Refused (inside a run, layout 1, upkeep budget used up, …) with the reason. */
  memoryTestRun: (bot: string, layer2 = false) => invoke<TestRunResult>("memory_test_run", { bot, layer2 }),
  memoryTestList: (bot: string, status?: TestQuestionStatus | null) =>
    invoke<TestQuestion[]>("memory_test_list", { bot, status: status ?? null }),
  /** `replace`: the id of the question this one replaces (it is retired); null adds. */
  memoryTestSaveQuestion: (bot: string, question: TestQuestionInput, replace?: string | null) =>
    invoke<TestQuestion>("memory_test_save_question", { bot, question, replace: replace ?? null }),
  memoryTestRetireQuestion: (bot: string, id: string) =>
    invoke<TestQuestion>("memory_test_retire_question", { bot, id }),
  /** `path` from the file dialog; per-block result, `rejected` = blocks refused. */
  memoryTestImport: (bot: string, path: string, dryRun = false) =>
    invoke<TestImportResult>("memory_test_import", { bot, path, dryRun }),
  /** `path` from a save dialog, or null for <data dir>/owner/test-drafts/. */
  memoryTestExport: (bot: string, path?: string | null) =>
    invoke<TestExportResult>("memory_test_export", { bot, path: path ?? null }),

  // Owner alerts. A refusal (unknown channel, inside a run, alerts off, the
  // OS tool missing or failing) rejects with the reason.
  memoryGetNotifier: () => invoke<NotifierSetting>("memory_get_notifier"),
  memorySetNotifier: (notifier: NotifierChannel) => invoke<NotifierSetting>("memory_set_notifier", { notifier }),
  memoryNotifyTest: () => invoke<NotifyTestResult>("memory_notify_test"),

  // "Ask me first". Requests are written by the hook in another process, so
  // the pending list is polled. Rule changes are refused inside a run.
  askListPending: () => invoke<AskRequest[]>("ask_list_pending"),
  askListForRun: (runId: string) => invoke<AskRequest[]>("ask_list_for_run", { runId }),
  askDecide: (id: string, decision: AskDecision) => invoke<AskDecideResult>("ask_decide", { id, decision }),
  askRulesList: () => invoke<StoredRule[]>("ask_rules_list"),
  askRuleSetEnabled: (key: string, enabled: boolean) => invoke<void>("ask_rule_set_enabled", { key, enabled }),
  askRuleAddPattern: (pattern: string) => invoke<StoredRule>("ask_rule_add_pattern", { pattern }),
  askRuleRemove: (key: string) => invoke<void>("ask_rule_remove", { key }),
  /** Starts the request's job now, allowing that one action once (timed out or denied requests only). */
  askRunAgain: (id: string) => invoke<AskRunAgainResult>("ask_run_again", { id }),
};

/** Where owner alerts go: nowhere but the status bar, or a desktop notification. */
export type NotifierChannel = "none" | "desktop";
export interface NotifierSetting { notifier: NotifierChannel }
export interface NotifyTestResult { sent: boolean; notifier: NotifierChannel }
