import { invalidateAfter } from "./invalidate";
import { toast } from "sonner";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ipc } from "./ipc";
import type { TestQuestionInput, TestQuestionStatus } from "./ipc";
import type { KronbotPatch, NewKronbot, Job, Kronbot, JobPatch, NewJob, RunFilters, NoteState, AskDecision, StoredRule } from "@/types/relay";
import { ruleLabel } from "./ask";

export const qk = {
  jobs: ["jobs"] as const,
  job: (id: string) => ["job", id] as const,
  prompt: (id: string) => ["prompt", id] as const,
  runs: (filters: RunFilters) => ["runs", filters] as const,
  heatmap: (days: number) => ["heatmap", days] as const,
  installed: ["installed"] as const,
  claude: ["claude-binary"] as const,
};

export function useJobs() {
  return useQuery({ queryKey: qk.jobs, queryFn: ipc.listJobs });
}
export function useJob(id: string | undefined) {
  return useQuery({
    queryKey: id ? qk.job(id) : ["job", "none"],
    queryFn: () => ipc.getJob(id!),
    enabled: !!id,
  });
}
export function usePrompt(id: string | undefined) {
  return useQuery({
    queryKey: id ? qk.prompt(id) : ["prompt", "none"],
    queryFn: () => ipc.getPrompt(id!),
    enabled: !!id,
  });
}
export function useCreateJob() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (nj: NewJob) => ipc.createJob(nj),
    onSuccess: () => invalidateAfter(qc, "job-saved"),
  });
}
export function useUpdateJob(id: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (patch: JobPatch) => ipc.updateJob(id, patch),
    onMutate: async (patch) => {
      await Promise.all([qc.cancelQueries({ queryKey: qk.jobs, exact: true }), qc.cancelQueries({ queryKey: qk.job(id) })]);
      const jobs = qc.getQueryData<Job[]>(qk.jobs);
      const job = qc.getQueryData<Job>(qk.job(id));
      if (patch.enabled !== undefined) {
        qc.setQueryData<Job[]>(qk.jobs, old => old?.map(j => j.id === id ? { ...j, enabled: patch.enabled! } : j));
        if (job) qc.setQueryData(qk.job(id), { ...job, enabled: patch.enabled });
      }
      return { jobs, job };
    },
    onError: (error, _patch, context) => {
      const previous = context?.jobs?.find(job => job.id === id);
      if (previous) qc.setQueryData<Job[]>(qk.jobs, jobs => jobs?.map(job => job.id === id ? previous : job));
      if (context?.job) qc.setQueryData(qk.job(id), context.job);
      toast.error("Could not update job. Check the scheduler and try again.", { description: String(error) });
    },
    onSuccess: (_data, patch) => invalidateAfter(qc, patch.enabled !== undefined ? "job-toggled" : "job-saved"),
  });
}
export function useDeleteJob() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => ipc.deleteJob(id),
    onSuccess: () => invalidateAfter(qc, "job-deleted"),
  });
}
export function useRuns(filters: RunFilters) {
  return useQuery({
    queryKey: qk.runs(filters),
    queryFn: () => ipc.listRuns(filters),
    refetchInterval: 10_000,
    refetchOnWindowFocus: true,
  });
}
export function useRunNow() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => ipc.runNow(id),
    onSuccess: () => invalidateAfter(qc, "run-started"),
  });
}
export function useHeatmap(days: number) {
  return useQuery({ queryKey: qk.heatmap(days), queryFn: () => ipc.heatmap(days) });
}
/** Runtime kinds this build runs. Until the answer comes back (or if it fails), only Claude Code. */
export function useSupportedRuntimes() {
  return useQuery({ queryKey: ["supported-runtimes"], queryFn: ipc.supportedRuntimes, staleTime: Infinity });
}
/** Installed Ollama models, asked only while a local model is picked. */
export function useOllamaModels(enabled: boolean) {
  return useQuery({ queryKey: ["ollama-models"], queryFn: ipc.ollamaModels, enabled, retry: false });
}
export function useClaudeBinary() {
  return useQuery({ queryKey: qk.claude, queryFn: ipc.detectClaudeBinary });
}

export function useSecretNames() {
  return useQuery({
    queryKey: ["secret-names"],
    queryFn: () => ipc.listSecretNames(),
    staleTime: 30_000,
  });
}

export function useSetSecret() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ name, value }: { name: string; value: string }) =>
      ipc.setSecret(name, value),
    onSuccess: () => invalidateAfter(qc, "secret-changed"),
  });
}

export function useDeleteSecret() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (name: string) => ipc.deleteSecret(name),
    onSuccess: () => invalidateAfter(qc, "secret-changed"),
  });
}

export function useImportEnvFile() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (path: string) => ipc.importEnvFile(path),
    onSuccess: () => invalidateAfter(qc, "secret-changed"),
  });
}

export function useHealth() {
  return useQuery({
    queryKey: ["health"],
    queryFn: ipc.healthCheck,
    refetchInterval: 60_000,
    refetchOnWindowFocus: true,
  });
}

// Keep Kronbot queries under jobs so the existing jobs_changed listener refreshes
// both CLI edits and Tauri edits without a second event subscription.
export function useKronbots() {
  return useQuery({ queryKey: [...qk.jobs, "kronbots"], queryFn: ipc.listKronbots });
}
export function useKronbot(id: string | undefined) {
  return useQuery({ queryKey: [...qk.jobs, "kronbot", id], queryFn: () => ipc.getKronbot(id!), enabled: !!id });
}
export function useCreateKronbot() {
  const qc = useQueryClient();
  return useMutation({ mutationFn: (newBot: NewKronbot) => ipc.createKronbot(newBot), onSuccess: () => invalidateAfter(qc, "kronbot-saved") });
}
export function useUpdateKronbot(id: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (patch: KronbotPatch) => ipc.updateKronbot(id, patch),
    onMutate: async (patch) => {
      const key = [...qk.jobs, "kronbot", id];
      await qc.cancelQueries({ queryKey: key });
      const previous = qc.getQueryData<Kronbot>(key);
      if (previous && patch.memory_enabled !== undefined) qc.setQueryData(key, { ...previous, memory_enabled: patch.memory_enabled });
      return { previous, key };
    },
    onError: (error, _patch, context) => {
      if (context?.previous) qc.setQueryData(context.key, context.previous);
      toast.error("Could not update Kronbot. Try saving again.", { description: String(error) });
    },
    onSuccess: () => invalidateAfter(qc, "kronbot-saved"),
  });
}
export function useDeleteKronbot() {
  const qc = useQueryClient();
  return useMutation({ mutationFn: ipc.deleteKronbot, onSuccess: () => invalidateAfter(qc, "kronbot-deleted") });
}

// ---- Layout 2 memory. Every key starts with "memory" (or "owner-profile")
// so `invalidateAfter` reaches them all. `bot` is a Kronbot slug or id.
export const memoryKeys = {
  context: (bot: string, job: string | null) => ["memory", "context", bot, job] as const,
  entities: (bot: string) => ["memory", "entities", bot] as const,
  entity: (bot: string, target: string) => ["memory", "entity", bot, target] as const,
  related: (bot: string, id: string) => ["memory", "related", bot, id] as const,
  revisions: (bot: string, overrides: boolean) => ["memory", "revisions", bot, overrides] as const,
  notes: (bot: string, state: NoteState | null) => ["memory", "notes", bot, state] as const,
  review: (bot: string) => ["memory", "review", bot] as const,
  seenHosts: (bot: string) => ["memory", "seen-hosts", bot] as const,
  proposals: (bot: string | null) => ["memory", "proposals", bot] as const,
  health: (bot: string | null) => ["memory", "health", bot] as const,
  collisions: (job: string) => ["memory", "collisions", job] as const,
  sleeps: (bot: string) => ["memory", "sleeps", bot] as const,
  sleep: (id: string) => ["memory", "sleep", id] as const,
  testHistory: (bot: string) => ["memory", "test-history", bot] as const,
  testFailing: (bot: string) => ["memory", "test-failing", bot] as const,
  testQuestions: (bot: string, status: TestQuestionStatus | null) => ["memory", "test-questions", bot, status] as const,
  ownerProfile: ["owner-profile"] as const,
  notifier: ["memory-notifier"] as const,
};

export function useMemoryContext(bot: string | undefined, job: string | null = null) {
  return useQuery({ queryKey: memoryKeys.context(bot ?? "", job), queryFn: () => ipc.memoryContextPreview(bot!, job), enabled: !!bot });
}
export function useMemoryEntities(bot: string | undefined) {
  return useQuery({ queryKey: memoryKeys.entities(bot ?? ""), queryFn: () => ipc.memoryListEntities(bot!), enabled: !!bot });
}
export function useMemoryEntity(bot: string | undefined, target: string | undefined) {
  return useQuery({ queryKey: memoryKeys.entity(bot ?? "", target ?? ""), queryFn: () => ipc.memoryGetEntity(bot!, target!), enabled: !!bot && !!target });
}
export function useMemoryRelated(bot: string | undefined, id: string | undefined) {
  return useQuery({ queryKey: memoryKeys.related(bot ?? "", id ?? ""), queryFn: () => ipc.memoryRelated(bot!, id!), enabled: !!bot && !!id });
}
export function useMemoryRevisions(bot: string | undefined, overrides = false) {
  return useQuery({ queryKey: memoryKeys.revisions(bot ?? "", overrides), queryFn: () => ipc.memoryListRevisions(bot!, overrides), enabled: !!bot });
}
export function useMemoryNotes(bot: string | undefined, state: NoteState | null = null) {
  return useQuery({ queryKey: memoryKeys.notes(bot ?? "", state), queryFn: () => ipc.memoryListNotes(bot!, state), enabled: !!bot });
}
export function useMemoryReview(bot: string | undefined) {
  return useQuery({ queryKey: memoryKeys.review(bot ?? ""), queryFn: () => ipc.memoryReviewList(bot!), enabled: !!bot });
}
export function useMemorySeenHosts(bot: string | undefined) {
  return useQuery({ queryKey: memoryKeys.seenHosts(bot ?? ""), queryFn: () => ipc.memorySeenHosts(bot!), enabled: !!bot });
}
export function useMemoryProposals(bot: string | null = null) {
  return useQuery({ queryKey: memoryKeys.proposals(bot), queryFn: () => ipc.memoryListProposals(bot) });
}
export function useMemoryHealth(bot: string | null = null) {
  return useQuery({ queryKey: memoryKeys.health(bot), queryFn: () => ipc.memoryHealth(bot) });
}
export function useJobCollisions(job: string | undefined) {
  return useQuery({ queryKey: memoryKeys.collisions(job ?? ""), queryFn: () => ipc.memoryJobCollisions(job!), enabled: !!job });
}
export function useOwnerProfile() {
  return useQuery({ queryKey: memoryKeys.ownerProfile, queryFn: ipc.ownerProfileGet });
}
export function useMemoryNotifier() {
  return useQuery({ queryKey: memoryKeys.notifier, queryFn: ipc.memoryGetNotifier });
}
export function useSaveOwnerProfile() {
  const qc = useQueryClient();
  return useMutation({ mutationFn: (text: string) => ipc.ownerProfileSave(text), onSuccess: () => invalidateAfter(qc, "owner-profile-changed") });
}

// ---- Sleep and the memory test. Every write refreshes from the backend on
// success and on failure ("memory-sleep-changed"), so a refusal (e.g. a
// superseded apply) shows the state the backend now holds.
export function useMemorySleeps(bot: string | undefined) {
  return useQuery({ queryKey: memoryKeys.sleeps(bot ?? ""), queryFn: () => ipc.memoryListSleeps(bot!), enabled: !!bot });
}
export function useMemorySleep(id: string | undefined) {
  return useQuery({ queryKey: memoryKeys.sleep(id ?? ""), queryFn: () => ipc.memoryGetSleep(id!), enabled: !!id });
}
export function useMemoryTestHistory(bot: string | undefined) {
  return useQuery({ queryKey: memoryKeys.testHistory(bot ?? ""), queryFn: () => ipc.memoryTestHistory(bot!), enabled: !!bot });
}
export function useMemoryTestFailing(bot: string | undefined) {
  return useQuery({ queryKey: memoryKeys.testFailing(bot ?? ""), queryFn: () => ipc.memoryTestFailing(bot!), enabled: !!bot });
}
export function useMemoryTestQuestions(bot: string | undefined, status: TestQuestionStatus | null = null) {
  return useQuery({ queryKey: memoryKeys.testQuestions(bot ?? "", status), queryFn: () => ipc.memoryTestList(bot!, status), enabled: !!bot });
}

function useSleepMutation<A, R>(fn: (args: A) => Promise<R>) {
  const qc = useQueryClient();
  return useMutation({ mutationFn: fn, onSettled: () => invalidateAfter(qc, "memory-sleep-changed") });
}
export function useMemorySleepNow(bot: string) {
  return useSleepMutation((mechanicalOnly: boolean) => ipc.memorySleepNow(bot, mechanicalOnly));
}
export function useMemorySleepRevert() {
  return useSleepMutation((id: string) => ipc.memorySleepRevert(id));
}
export function useMemorySleepApply() {
  return useSleepMutation((id: string) => ipc.memorySleepApply(id));
}
export function useMemorySleepDiscard() {
  return useSleepMutation((id: string) => ipc.memorySleepDiscard(id));
}
export function useMemorySetSleepTime(bot: string) {
  return useSleepMutation((time: string) => ipc.memorySetSleepTime(bot, time));
}
export function useMemorySleepInstall(bot: string) {
  return useSleepMutation(() => ipc.memorySleepInstall(bot));
}
export function useMemoryTestRun(bot: string) {
  return useSleepMutation((layer2: boolean) => ipc.memoryTestRun(bot, layer2));
}
/** A read: nothing to refresh after it. */
export function useMemorySleepDryRun(bot: string) {
  return useMutation({ mutationFn: () => ipc.memorySleepDryRun(bot) });
}
export function useMemoryTestSaveQuestion(bot: string) {
  return useSleepMutation((args: { question: TestQuestionInput; replace?: string | null }) =>
    ipc.memoryTestSaveQuestion(bot, args.question, args.replace));
}
export function useMemoryTestRetireQuestion(bot: string) {
  return useSleepMutation((id: string) => ipc.memoryTestRetireQuestion(bot, id));
}
export function useMemoryTestImport(bot: string) {
  return useSleepMutation((args: { path: string; dryRun?: boolean }) => ipc.memoryTestImport(bot, args.path, args.dryRun));
}
export function useMemoryTestExport(bot: string) {
  return useSleepMutation((path: string | null) => ipc.memoryTestExport(bot, path));
}

// ---- "Ask me first". Every key starts with "ask" so `invalidateAfter(qc, "ask-changed")`
// reaches them all. Every write refreshes on success and on failure, toasts what
// happened, and leaves the error to the caller's inline line.
export const askKeys = {
  pending: ["ask", "pending"] as const,
  run: (runId: string) => ["ask", "run", runId] as const,
  rules: ["ask", "rules"] as const,
};

/** Polled: the hook in another process writes requests. */
export function useAskPending() {
  return useQuery({ queryKey: askKeys.pending, queryFn: ipc.askListPending, refetchInterval: 2000 });
}
export function useAskForRun(runId: string | undefined) {
  return useQuery({ queryKey: askKeys.run(runId ?? ""), queryFn: () => ipc.askListForRun(runId!), enabled: !!runId });
}
export function useAskRules() {
  return useQuery({ queryKey: askKeys.rules, queryFn: ipc.askRulesList });
}

export function useAskDecide() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, decision }: { id: string; decision: AskDecision }) => ipc.askDecide(id, decision),
    onSuccess: (result, { decision }) => {
      if (result.outcome === "decided") toast.success(decision === "allow" ? "Allowed once." : "Denied. The bot was told.");
      else toast.message(result.outcome === "already_decided" ? "Already answered" : "This request no longer exists");
    },
    onSettled: () => invalidateAfter(qc, "ask-changed"),
  });
}

export function useAskRuleSetEnabled() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ key, enabled }: { key: string; enabled: boolean }) => ipc.askRuleSetEnabled(key, enabled),
    onSuccess: (_result, { key, enabled }) => {
      const label = ruleLabel(key, qc.getQueryData<StoredRule[]>(askKeys.rules));
      toast.success(enabled ? `${label} now asks you first.` : `${label} no longer asks.`);
    },
    onSettled: () => invalidateAfter(qc, "ask-changed"),
  });
}
export function useAskRuleAddPattern() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (pattern: string) => ipc.askRuleAddPattern(pattern),
    onSuccess: rule => { toast.success(`Added your rule: ${rule.pattern ?? ""}`); },
    onSettled: () => invalidateAfter(qc, "ask-changed"),
  });
}
export function useAskRuleRemove() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (key: string) => ipc.askRuleRemove(key),
    onSuccess: (_result, key) => {
      const pattern = qc.getQueryData<StoredRule[]>(askKeys.rules)?.find(rule => rule.key === key)?.pattern;
      toast.success(pattern ? `Removed your rule: ${pattern}` : "Removed your rule.");
    },
    onSettled: () => invalidateAfter(qc, "ask-changed"),
  });
}
/** Starts the job again with this one action allowed once. */
export function useAskRunAgain() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => ipc.askRunAgain(id),
    onSuccess: result => {
      if (result.run_started) toast.success("New run started. It may do this action once.");
      else toast.message("The run did not start. Check the job and try again.");
    },
    onSettled: async () => { await Promise.all([invalidateAfter(qc, "ask-changed"), invalidateAfter(qc, "run-started")]); },
  });
}
