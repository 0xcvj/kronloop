import { invalidateAfter } from "./invalidate";
import { toast } from "sonner";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ipc } from "./ipc";
import type { KronbotPatch, NewKronbot, Job, Kronbot, JobPatch, NewJob, RunFilters } from "@/types/relay";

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
