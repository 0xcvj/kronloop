import { invalidateAfter } from "@/lib/invalidate";
import { BellOffIcon, Loader2Icon, XIcon } from "lucide-react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { useEffect, useRef, useState, useCallback } from "react";
import { useGSAP } from "@gsap/react";
import { gsap, withMotion, DUR } from "@/lib/motion";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Switch } from "@/components/ui/switch";
import { useCreateJob, useJob, usePrompt, useUpdateJob, useDeleteJob, useSecretNames, useKronbots, useJobCollisions, useJobs, useMemoryNotifier } from "@/lib/queries";
import { ipc } from "@/lib/ipc";
import { isWindows } from "@/lib/platform";
import { useQueryClient } from "@tanstack/react-query";
import { useHealth, useOllamaModels, useSupportedRuntimes } from "@/lib/queries";
import { LOCAL_NEEDS_MODEL, RuntimeFields, Segmented, isLocal, modelPlaceholder, runtimeLabel, runtimeSupported, sameRuntime } from "@/components/RuntimeFields";
import type { EnvMode, MemoryAccess, RuntimeSpec } from "@/types/relay";
import type { NewJob } from "@/types/relay";
import { SchedulePicker } from "@/components/SchedulePicker";

const DRAFT_KEY = "relay:draft:new";

const defaultForm: NewJob = {
  name: "",
  cron: "0 9 * * *",
  prompt_body: "",
  enabled: true,
  model: null,
  cwd: null,
  allowed_tools: null,
  mcp: null,
  env: null,
  timeout_sec: 600,
  dangerously_skip_permissions: false,
  post_run_hook: null,
  secret_keys: [],
  ask_first: null,
  boxed: null,
  box_folders: null,
};

/**
 * The job's "Permissions" (Boxed spec §5). "boxed" and "full" ask first; "skip"
 * is the old `dangerously_skip_permissions`.
 */
type Permission = "boxed" | "full" | "tools" | "skip";

/** The text of a save refusal on one field, or null. */
function fieldError(error: unknown, field: string): string | null {
  if (!error || typeof error !== "object") return null;
  const e = error as { field?: unknown; message?: unknown };
  return e.field === field ? String(e.message) : null;
}

export default function Editor() {
  const { id } = useParams();
  const isNew = id === "new";
  const [searchParams] = useSearchParams();
  const { data: kronbots = [] } = useKronbots();
  const [kronbotId, setKronbotId] = useState(searchParams.get("kronbot") ?? "");
  const selectedKronbot = kronbots.find(bot => bot.id === kronbotId);
  const [runtime, setRuntime] = useState<RuntimeSpec | null>(null);
  const { data: health } = useHealth();
  const effectiveRuntime = runtime ?? selectedKronbot?.default_runtime ?? null;
  const { data: supported = ["claude"] } = useSupportedRuntimes();
  const supportsCodex = supported.includes("codex");
  const { data: ollamaModels = [] } = useOllamaModels(isLocal(effectiveRuntime));
  const [createdId, setCreatedId] = useState<string>();
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string>();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const { data: job } = useJob(isNew ? undefined : id);
  const { data: savedPrompt } = usePrompt(isNew ? undefined : id);

  const [form, setForm] = useState<NewJob>(() => {
    if (!isNew) return defaultForm;
    try {
      const raw = sessionStorage.getItem(DRAFT_KEY);
      if (raw) return JSON.parse(raw) as NewJob;
    } catch {
      // fall through to defaults silently
    }
    return defaultForm;
  });

  useEffect(() => {
    if (!isNew) return;
    try {
      sessionStorage.setItem(DRAFT_KEY, JSON.stringify(form));
    } catch {
      // ignore storage failures (e.g. quota)
    }
  }, [isNew, form]);

  useEffect(() => {
    if (!job) return;
    setKronbotId(job.kronbot_id ?? "");
    setRuntime(job.runtime ?? null);
    setForm({
      name: job.name,
      cron: job.cron,
      prompt_body: "",
      enabled: job.enabled,
      model: job.model,
      cwd: job.cwd,
      allowed_tools: job.allowed_tools,
      mcp: job.mcp,
      env: job.env,
      timeout_sec: job.timeout_sec,
      dangerously_skip_permissions: job.dangerously_skip_permissions,
      post_run_hook: job.post_run_hook,
      secret_keys: job.secret_keys,
      ask_first: job.ask_first ?? false,
      boxed: job.boxed ?? false,
      box_folders: job.box_folders ?? [],
    });
  }, [job?.id]);

  useEffect(() => {
    if (savedPrompt === undefined) return;
    setForm((prev) => ({ ...prev, prompt_body: savedPrompt }));
  }, [savedPrompt]);

  // Both "ask first" choices need Claude Code; Boxed also needs Linux or macOS.
  // A new Kronbot job starts Boxed (Full on Windows); an unanswered choice on
  // another runtime falls back to the tool list.
  const isClaude = (effectiveRuntime?.kind ?? "claude") === "claude";
  const isCodex = effectiveRuntime?.kind === "codex" && supportsCodex;
  // A Kronbot's default model applies only when the runtime kind and local provider match.
  const botModel = selectedKronbot && sameRuntime(effectiveRuntime, selectedKronbot.default_runtime) ? selectedKronbot.default_model : null;
  const needsModel = isLocal(effectiveRuntime) && !form.model && !botModel;
  // An old Gemini/Codex row opens with a notice and no choice; saving waits for one.
  const canSave = runtimeSupported(effectiveRuntime, supported) && !needsModel;
  const onWindows = isWindows();
  const askFirst = !form.dangerously_skip_permissions && isClaude && (form.ask_first ?? (isNew && !!kronbotId));
  const permission: Permission = form.dangerously_skip_permissions ? "skip"
    : !askFirst ? "tools"
    : !onWindows && (form.boxed ?? isNew) ? "boxed" : "full";
  const boxFolders = form.box_folders ?? [];
  const [folderDraft, setFolderDraft] = useState("");
  const [folderHint, setFolderHint] = useState<string>();
  const [folderError, setFolderError] = useState<string>();
  const [cwdError, setCwdError] = useState<string>();
  const { data: notifier } = useMemoryNotifier();
  function choosePermission(next: Permission) {
    setForm(prev => ({ ...prev, ask_first: next === "boxed" || next === "full", boxed: next === "boxed", dangerously_skip_permissions: next === "skip" }));
  }
  function addFolder() {
    const folder = folderDraft.trim();
    if (!folder) return;
    if (!folder.startsWith("/")) { setFolderHint("Use a full path, like /home/you/project"); return; }
    if (!boxFolders.includes(folder)) setForm(prev => ({ ...prev, box_folders: [...(prev.box_folders ?? []), folder] }));
    setFolderDraft(""); setFolderHint(undefined);
  }
  function removeFolder(folder: string) {
    setForm(prev => ({ ...prev, box_folders: (prev.box_folders ?? []).filter(other => other !== folder) }));
  }
  // What a save sends for "Permissions"; the folders only while Boxed.
  const permissionPatch = {
    ask_first: permission === "boxed" || permission === "full",
    boxed: permission === "boxed",
    ...(permission === "boxed" ? { box_folders: boxFolders } : {}),
  };

  const create = useCreateJob();
  const update = useUpdateJob(id || "");
  const remove = useDeleteJob();

  async function onSave() {
    setSaving(true); setSaveError(undefined); setFolderError(undefined); setCwdError(undefined);
    try {
      if (isNew) {
        // Retain the created id if assignment fails, so retry never creates a duplicate.
        const newId = createdId ?? (await create.mutateAsync({ ...form, ask_first: null, boxed: null, box_folders: null })).id;
        setCreatedId(newId);
        await ipc.updateJob(newId, { ...form, timeout_sec: form.timeout_sec ?? undefined, kronbot_id: kronbotId || null, runtime, ...permissionPatch });
      } else {
        await update.mutateAsync({
          name: form.name, cron: form.cron,
          ...(form.prompt_body ? { prompt_body: form.prompt_body } : {}),
          enabled: form.enabled, model: form.model, cwd: form.cwd,
          allowed_tools: form.allowed_tools, mcp: form.mcp, env: form.env,
          timeout_sec: form.timeout_sec ?? undefined,
          dangerously_skip_permissions: form.dangerously_skip_permissions,
          post_run_hook: form.post_run_hook,
          secret_keys: form.secret_keys,
          kronbot_id: kronbotId || null, runtime,
          ...permissionPatch,
        });
      }
      sessionStorage.removeItem(DRAFT_KEY);
      await invalidateAfter(qc, "job-saved");
      // A new schedule or Kronbot can change which runs overlap.
      await qc.invalidateQueries({ queryKey: ["memory", "collisions"] });
      navigate("/");
    } catch (error) {
      const folders = fieldError(error, "box_folders");
      if (folders) { setFolderError(folders); return; }
      const cwd = fieldError(error, "cwd");
      if (cwd) { setCwdError(cwd); return; }
      setSaveError(`${error && typeof error === "object" && "message" in error ? String(error.message) : String(error)}. Check the fields and try saving again.`);
    } finally { setSaving(false); }
  }

  function onCancel() {
    sessionStorage.removeItem(DRAFT_KEY);
    navigate("/");
  }

  const handleCronChange = useCallback((c: string) => setForm(prev => ({ ...prev, cron: c })), []);

  return (
    <div className="max-w-2xl space-y-6 motion-reduce:[&_*]:!transition-none motion-reduce:[&_*]:!animate-none motion-reduce:[&_.font-mono]:!transform-none motion-reduce:[&_.font-mono]:!opacity-100">
      <div>
        <h1 className="font-serif text-[32px] font-semibold leading-tight">{isNew ? "New job" : "Edit job"}</h1>
        {!isNew && form.name && <p className="mt-1.5 text-sm text-muted-foreground">{form.name}</p>}
      </div>

      <div className="space-y-2">
        <Label>Name</Label>
        <Input value={form.name} onChange={e => setForm({ ...form, name: e.target.value })} />
      </div>

      <div className="space-y-2">
        <Label htmlFor="job-kronbot">Kronbot</Label>
        <select id="job-kronbot" className="h-[42px] w-full rounded-md border bg-card px-3 text-sm" value={kronbotId} onChange={e => setKronbotId(e.target.value)}>
          <option value="">None</option>
          {kronbotId && !selectedKronbot && <option value={kronbotId}>Unavailable Kronbot (runs as a plain job)</option>}
          {kronbots.map(bot => <option key={bot.id} value={bot.id}>{bot.name}</option>)}
        </select>
      </div>
      <RuntimeFields
        ollamaDown={(health?.runtimes ?? []).some(r => r.segment.level !== "ok" && r.segment.label.toLowerCase().includes("ollama"))}
        supported={supported} ollamaModels={ollamaModels}
        inherited={selectedKronbot ? selectedKronbot.default_runtime ?? null : undefined} inheritedModel={selectedKronbot?.default_model}
        modelField={({ list }) => <div className="space-y-2">
          <Label htmlFor="job-model">Model</Label>
          <Input id="job-model" className="font-mono" list={list} required={needsModel} aria-invalid={needsModel || undefined} aria-describedby={needsModel ? "job-model-needed" : undefined}
            value={form.model ?? ""} placeholder={botModel ?? modelPlaceholder(effectiveRuntime, ollamaModels)} onChange={e => setForm({ ...form, model: e.target.value || null })} />
          {needsModel && <p id="job-model-needed" className="text-[12.5px] font-medium text-destructive">{LOCAL_NEEDS_MODEL}</p>}
        </div>}
        toolsField={permission === "tools" && <div className="space-y-2"><Label htmlFor="job-tools">Tools (comma separated)</Label><Input id="job-tools" value={form.allowed_tools?.join(", ") ?? ""} placeholder={selectedKronbot?.default_tools?.join(", ") ?? "Claude Code default"} onChange={e => setForm({ ...form, allowed_tools: e.target.value ? e.target.value.split(",").map(tool => tool.trim()) : null })} /></div>}
        value={runtime} onChange={next => {
          // Leaving an old Gemini/Codex runtime: its model name means nothing to Claude Code.
          if (!runtimeSupported(effectiveRuntime, supported)) setForm(prev => ({ ...prev, model: null }));
          setRuntime(next);
        }} />
        {isCodex && (form.allowed_tools?.length ?? 0) > 0 && (
          <div role="note" className="flex items-center gap-3 rounded-md border-l-[3px] border-amber-500 bg-amber-100 px-3 py-2 text-sm font-medium text-amber-800">
            <span className="flex-1">This job has a Claude Code tool list, which {runtimeLabel(effectiveRuntime)} can't enforce, so it runs read-only. Clear the list to let it edit files.</span>
            <button type="button" className="shrink-0 underline" onClick={() => setForm({ ...form, allowed_tools: null })}>Clear tool list</button>
          </div>
        )}
      <div className="space-y-2">
        <Label htmlFor="job-cwd">Working folder</Label>
        <Input id="job-cwd" className="font-mono" placeholder="/home/you/project" aria-invalid={cwdError ? true : undefined} aria-describedby="job-cwd-help"
               value={form.cwd ?? ""} onChange={e => { setForm({ ...form, cwd: e.target.value.trim() ? e.target.value : null }); setCwdError(undefined); }} />
        <p id="job-cwd-help" className="text-[12.5px] text-muted-foreground max-w-md">
          {kronbotId ? "Leave empty to use its Kronbot's folder." : "Use a full path, like /home/you/project."}
        </p>
        {cwdError && <p role="alert" data-testid="cwd-error" className="text-sm text-destructive">{cwdError}</p>}
      </div>
      <div className="space-y-2">
        <Label>Schedule</Label>
        <SchedulePicker value={form.cron} onChange={handleCronChange} />
      </div>

      <div className="space-y-2">
        <Label>Prompt</Label>
        <Textarea rows={10} className="font-mono text-sm" value={form.prompt_body}
                  onChange={e => setForm({ ...form, prompt_body: e.target.value })} />
      </div>

      <div className="flex items-center gap-3">
        <Switch checked={form.enabled} onCheckedChange={v => setForm({ ...form, enabled: v })} />
        <Label className="text-sm font-semibold normal-case tracking-normal text-foreground">Enabled</Label>
      </div>

      <div className="space-y-2">
        <Label asChild><span>Permissions</span></Label>
        <Segmented label="Permissions" value={permission} onSelect={choosePermission} options={[
          { value: "boxed", label: "Boxed, ask first", disabled: !isClaude || onWindows },
          { value: "full", label: "Full access, ask first", disabled: !isClaude },
          { value: "tools", label: "Tool list" },
          { value: "skip", label: "Skip all checks" },
        ]} />
        {!isClaude && <p className="text-[12.5px] font-medium text-muted-foreground">Needs Claude Code</p>}
        {onWindows && <p className="text-[12.5px] font-medium text-muted-foreground">On Windows, bots aren't boxed. Set up WSL to box them.</p>}
        <p className="text-[12.5px] text-muted-foreground max-w-md">
          {permission === "boxed" ? "Claude Code works in a box: its commands change only the folders below. Actions on your Ask me first list (Settings) wait for your OK."
            : permission === "full" ? "Claude Code can do anything you can. Actions on your Ask me first list (Settings) wait for your OK."
            : permission === "skip" ? (isCodex ? "Codex runs without approvals or file limits." : "Claude Code runs with --dangerously-skip-permissions: every tool is allowed, nothing asks.")
            : isCodex ? "Workspace writes only." : "Only the tools in the list. Empty: Claude Code's default."}
        </p>
        {(permission === "boxed" || permission === "full") && notifier?.notifier === "none" && (
          <div role="note" aria-label="No alerts" className="flex items-center gap-2.5 rounded-md border-l-[3px] border-amber-500 bg-amber-100 px-3.5 py-2.5 text-[13px] font-medium text-amber-800">
            <BellOffIcon aria-hidden="true" className="size-4 shrink-0 text-amber-500" />
            <span>You won't be told when a job asks — turn on desktop alerts in <Link to="/owner" className="underline">Owner → Alerts</Link>.</span>
          </div>
        )}
      </div>

      {permission === "boxed" && (
        <div className="space-y-2">
          <Label asChild><span id="box-folders-label">Folders it may change</span></Label>
          <ul aria-labelledby="box-folders-label" className="divide-y rounded-md border bg-card">
            <li className="flex items-center gap-3 px-3 py-2">
              <span className="flex-1 min-w-0 truncate font-mono text-[13px]">{form.cwd ?? (kronbotId ? "Its Kronbot's folder" : "Its working folder")}</span>
              <span className="shrink-0 text-xs text-muted-foreground">Always included</span>
            </li>
            {boxFolders.map(folder => (
              <li key={folder} className="flex items-center gap-3 px-3 py-1.5">
                <span className="flex-1 min-w-0 truncate font-mono text-[13px]">{folder}</span>
                <Button size="icon" variant="ghost" aria-label={`Remove ${folder}`} className="size-8 text-muted-foreground hover:text-destructive hover:bg-destructive/10" onClick={() => removeFolder(folder)}>
                  <XIcon aria-hidden="true" />
                </Button>
              </li>
            ))}
          </ul>
          {folderError && <p role="alert" data-testid="box-folders-error" className="text-sm text-destructive">{folderError}</p>}
          <form className="flex items-start gap-2" onSubmit={event => { event.preventDefault(); addFolder(); }}>
            <div className="flex-1 space-y-1.5">
              <Input aria-label="Folder to add" className="font-mono" placeholder="/home/you/project" value={folderDraft}
                     onChange={event => { setFolderDraft(event.target.value); setFolderHint(undefined); }} />
              {folderHint && <p className="text-[12.5px] font-medium text-destructive">{folderHint}</p>}
            </div>
            <Button type="submit" variant="outline" disabled={!folderDraft.trim()}>Add</Button>
          </form>
        </div>
      )}

      {kronbotId && (isNew ? createdId : id) && <CollisionWarning jobId={(isNew ? createdId : id)!} />}

      {!isNew && job && (
        <JobBackendFields
          jobId={job.id}
          envMode={job.env_mode}
          memoryAccess={job.memory_access}
          showMemoryAccess={job.kronbot_id != null}
        />
      )}

      <div className="space-y-2">
        <Label>Post-run hook (optional)</Label>
        <Input
          placeholder="/home/jace/.local/bin/notify-cron"
          value={form.post_run_hook ?? ""}
          onChange={e => {
            const trimmed = e.target.value.trim();
            setForm({
              ...form,
              post_run_hook: trimmed === "" ? null : trimmed,
            });
          }}
        />
        <p className="text-xs text-muted-foreground max-w-md">
          Path to a binary called after each run with{" "}
          <span className="font-mono">name rc log_path duration_sec</span>. Inherits
          the job's env (e.g. <span className="font-mono">NTFY_TOPIC</span>). Failures
          don't affect the run's exit code.
        </p>
      </div>

      <SecretsSection
        selected={form.secret_keys}
        onChange={(secret_keys) => setForm({ ...form, secret_keys })}
      />

      {saveError && <p role="alert" className="text-destructive">{saveError}</p>}
      <div className="flex gap-2">
        <Button onClick={onSave} disabled={saving || !canSave}>{saving && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{saving ? "Saving…" : "Save"}</Button>
        <Button variant="outline" onClick={onCancel}>Cancel</Button>
        {!isNew && (
          <Button variant="destructive" className="ml-auto" disabled={remove.isPending}
                  onClick={async () => {
                    if (confirm("Delete this job?")) {
                      try { await remove.mutateAsync(id!); } catch (error) { setSaveError(`Could not delete job: ${String(error)}. Check the scheduler and try again.`); return; }
                      sessionStorage.removeItem(DRAFT_KEY);
                      navigate("/");
                    }
                  }}>
            {remove.isPending && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{remove.isPending ? "Deleting…" : "Delete"}
          </Button>
        )}
      </div>
    </div>
  );
}

// Environment mode and (for Kronbot jobs) memory access. These save on change
// against the live job and confirm with the value the backend returns; a reject
// restores the previous value and shows why (D23 failure path). Motion is GSAP
// only, disabled under reduced motion (D24).
export function JobBackendFields({
  jobId,
  envMode,
  memoryAccess,
  showMemoryAccess,
}: {
  jobId: string;
  envMode: EnvMode;
  memoryAccess: MemoryAccess;
  showMemoryAccess: boolean;
}) {
  const [env, setEnv] = useState<EnvMode>(envMode);
  const [access, setAccess] = useState<MemoryAccess>(memoryAccess);
  const [error, setError] = useState<string>();
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);

  // Re-sync when the saved job changes underneath us.
  useEffect(() => { setEnv(envMode); }, [envMode]);
  useEffect(() => { setAccess(memoryAccess); }, [memoryAccess]);

  useGSAP(() => {
    if (!error || !scope.current) return;
    withMotion(scope.current, (reduced) => {
      gsap.from(".job-backend-error", { autoAlpha: 0, y: reduced ? 0 : 4, duration: reduced ? 0 : DUR.fast, ease: "power2.out" });
    });
  }, { scope, dependencies: [error] });

  function message(e: unknown) {
    return e && typeof e === "object" && "message" in e ? String(e.message) : String(e);
  }

  async function saveEnv(next: EnvMode) {
    const prev = env;
    setEnv(next); setError(undefined);
    try {
      const updated = await ipc.updateJob(jobId, { env_mode: next });
      setEnv(updated.env_mode);
      await invalidateAfter(qc, "job-saved");
    } catch (e) {
      setEnv(prev);
      setError(`Could not change the environment: ${message(e)}. The old value is kept.`);
    }
  }

  async function saveAccess(next: MemoryAccess) {
    const prev = access;
    setAccess(next); setError(undefined);
    try {
      const updated = await ipc.updateJob(jobId, { memory_access: next });
      setAccess(updated.memory_access);
      await invalidateAfter(qc, "job-saved");
    } catch (e) {
      setAccess(prev);
      setError(`Could not change memory access: ${message(e)}. The old value is kept.`);
    }
  }

  return (
    <div ref={scope} className="space-y-4">
      <div className="space-y-2">
        <Label htmlFor="job-env-mode">Environment</Label>
        <select id="job-env-mode" className="h-[42px] w-full rounded-md border bg-card px-3 text-sm" value={env} onChange={e => saveEnv(e.target.value as EnvMode)}>
          <option value="clean">Clean</option>
          <option value="inherit">Inherit</option>
        </select>
        <p className="text-xs text-muted-foreground max-w-md">
          Clean starts the job with a minimal allowlisted environment; Inherit passes the host's full environment.
        </p>
      </div>
      {showMemoryAccess && (
        <div className="space-y-2">
          <Label htmlFor="job-memory-access">Memory access</Label>
          <select id="job-memory-access" className="h-[42px] w-full rounded-md border bg-card px-3 text-sm" value={access} onChange={e => saveAccess(e.target.value as MemoryAccess)}>
            <option value="write">Read and write</option>
            <option value="read">Read only</option>
          </select>
          <p className="text-xs text-muted-foreground max-w-md">
            Read only lets the run read the Kronbot's memory without changing it, and takes a shared lock so it can run beside other read-only jobs.
          </p>
        </div>
      )}
      {error && <p role="alert" className="job-backend-error text-sm text-destructive">{error}</p>}
    </div>
  );
}

// Advice only (C69): runs of two jobs of the same Kronbot that would overlap.
// The backend computes it from the saved schedules and timeouts; saving is never
// blocked. One of the two runs is deferred while the other holds the Kronbot.
export function CollisionWarning({ jobId }: { jobId: string }) {
  const collisions = useJobCollisions(jobId);
  const { data: jobs = [] } = useJobs();
  if (collisions.isError) {
    const error = collisions.error;
    return <p className="text-xs text-muted-foreground">Could not check for overlapping runs: {error && typeof error === "object" && "message" in error ? String(error.message) : String(error)}</p>;
  }
  const list = collisions.data ?? [];
  if (list.length === 0) return null;
  return (
    <div role="note" aria-label="Overlapping runs" className="space-y-1 rounded-md border-l-[3px] border-amber-500 bg-amber-100 px-3 py-2 text-sm font-medium text-amber-800">
      {list.map(item => {
        const name = jobs.find(other => other.id === item.other_job)?.name ?? item.other_job;
        const minutes = Math.max(1, Math.round(item.overlap_sec / 60));
        return <p key={item.other_job}>Runs can overlap with "{name}" on the same Kronbot, first at {new Date(item.at).toLocaleString()} (up to {minutes} min). One of them waits and is deferred.</p>;
      })}
      <p className="font-normal">You can still save; change a schedule or a timeout to avoid it.</p>
    </div>
  );
}

function SecretsSection({
  selected,
  onChange,
}: {
  selected: string[];
  onChange: (next: string[]) => void;
}) {
  const { data: names = [], isLoading } = useSecretNames();

  function toggle(name: string) {
    if (selected.includes(name)) {
      onChange(selected.filter((n) => n !== name));
    } else {
      onChange([...selected, name]);
    }
  }

  return (
    <div className="space-y-2">
      <Label>Secrets</Label>
      <div className="border rounded-md px-3 py-2 space-y-1">
        {isLoading ? (
          <p className="text-sm text-muted-foreground">Loading…</p>
        ) : names.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            No secrets configured. Add some in Settings to make them available here.
          </p>
        ) : (
          names.map((n) => (
            <label key={n} className="flex items-center gap-2 text-sm font-mono cursor-pointer">
              <input
                type="checkbox"
                checked={selected.includes(n)}
                onChange={() => toggle(n)}
              />
              {n}
            </label>
          ))
        )}
      </div>
      <p className="text-xs text-muted-foreground max-w-md">
        Selected secrets are injected as environment variables when this job runs.
      </p>
    </div>
  );
}
