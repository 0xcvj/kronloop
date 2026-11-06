import { invoke } from "@tauri-apps/api/core";
import type {
  Kronbot, NewKronbot, KronbotPatch, HealthReport, Job, NewJob, JobPatch, Run, RunFilters, HeatmapDay, InstalledEntry,
} from "@/types/relay";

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
};
