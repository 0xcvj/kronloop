import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ipc } from "./ipc";
import type { KronbotPatch, NewKronbot, JobPatch, NewJob, RunFilters } from "@/types/relay";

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
    onSuccess: () => qc.invalidateQueries({ queryKey: qk.jobs }),
  });
}
export function useUpdateJob(id: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (patch: JobPatch) => ipc.updateJob(id, patch),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: qk.jobs });
      qc.invalidateQueries({ queryKey: qk.job(id) });
      qc.invalidateQueries({ queryKey: qk.prompt(id) });
    },
  });
}
export function useDeleteJob() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => ipc.deleteJob(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: qk.jobs }),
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
    onSuccess: (_d, id) => {
      qc.invalidateQueries({ queryKey: qk.jobs });
      qc.invalidateQueries({ queryKey: qk.job(id) });
    },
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
    onSuccess: () => qc.invalidateQueries({ queryKey: ["secret-names"] }),
  });
}

export function useDeleteSecret() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (name: string) => ipc.deleteSecret(name),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["secret-names"] }),
  });
}

export function useImportEnvFile() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (path: string) => ipc.importEnvFile(path),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["secret-names"] }),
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
  return useMutation({ mutationFn: (newBot: NewKronbot) => ipc.createKronbot(newBot), onSuccess: () => qc.invalidateQueries({ queryKey: qk.jobs }) });
}
export function useUpdateKronbot(id: string) {
  const qc = useQueryClient();
  return useMutation({ mutationFn: (patch: KronbotPatch) => ipc.updateKronbot(id, patch), onSuccess: () => qc.invalidateQueries({ queryKey: qk.jobs }) });
}
export function useDeleteKronbot() {
  const qc = useQueryClient();
  return useMutation({ mutationFn: ipc.deleteKronbot, onSuccess: () => qc.invalidateQueries({ queryKey: qk.jobs }) });
}
