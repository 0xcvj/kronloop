export type RuntimeKind = "claude" | "codex" | "gemini";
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
  kind: "claude" | "codex" | "gemini";
  segment: HealthSegment;
}
export interface HealthReport {
  runtimes: RuntimeHealth[];
  claude: HealthSegment;
  keyring: HealthSegment;
  scheduler: HealthSegment;
  runner: HealthSegment;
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
  deleted_at: number | null;
  created_at: number;
  updated_at: number;
}
export type NewKronbot = Pick<Kronbot, "default_runtime" | "name" | "role" | "instructions" | "working_style" | "default_model" | "default_tools" | "default_secret_keys" | "default_cwd" | "memory_enabled" | "memory_char_limit">;
export type KronbotPatch = Partial<NewKronbot & Pick<Kronbot, "avatar_color">>;
