import { invoke } from "@tauri-apps/api/core";
import type {
  Kronbot, NewKronbot, KronbotPatch, HealthReport, Job, NewJob, JobPatch, Run, RunFilters, HeatmapDay, InstalledEntry, Disposition,
  MemoryContextPreview, MemoryEntity, MemoryEntityFile, MemorySaved, MemoryRelated, MemoryRevisionRow, MemoryNote, NoteState,
  MemoryReviewList, MemoryProposal, OwnerProfile, OwnerProfileRevision, MemoryUpgradeResult, MemoryDowngradeResult,
  LegacyBlockResult, MemoryRestoreResult, BotMemoryHealth, JobCollision,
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

export const ipc = {
  listKronbots: () => invoke<Kronbot[]>("list_kronbots"),
  getKronbot: (id: string) => invoke<Kronbot>("get_kronbot", { id }),
  createKronbot: (newKronbot: NewKronbot) => invoke<Kronbot>("create_kronbot", { new: newKronbot }),
  updateKronbot: (id: string, patch: KronbotPatch) => invoke<Kronbot>("update_kronbot", { id, patch }),
  deleteKronbot: (id: string) => invoke<void>("delete_kronbot", { id }),
  healthCheck: () => invoke<HealthReport>("health_check"),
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
  memoryQuarantine: (bot: string, reason?: string | null, stopJobs = false) =>
    invoke<Kronbot>("memory_quarantine", { bot, reason: reason ?? null, stopJobs }),
  memoryRelease: (bot: string) => invoke<Kronbot>("memory_release", { bot }),
  /** `at`: RFC 3339. The result's `undo_at` undoes the restore. */
  memoryRestoreAt: (bot: string, at: string) => invoke<MemoryRestoreResult>("memory_restore_at", { bot, at }),
  memoryHealth: (bot?: string | null) => invoke<BotMemoryHealth[]>("memory_health", { bot: bot ?? null }),
  memoryJobCollisions: (job: string) => invoke<JobCollision[]>("memory_job_collisions", { job }),
};
