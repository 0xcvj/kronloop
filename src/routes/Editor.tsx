import { invalidateAfter } from "@/lib/invalidate";
import { Loader2Icon } from "lucide-react";
import { useNavigate, useParams, useSearchParams } from "react-router-dom";
import { useEffect, useState, useCallback } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Switch } from "@/components/ui/switch";
import { useCreateJob, useJob, usePrompt, useUpdateJob, useDeleteJob, useSecretNames, useKronbots } from "@/lib/queries";
import { ipc } from "@/lib/ipc";
import { useQueryClient } from "@tanstack/react-query";
import { useHealth } from "@/lib/queries";
import { RuntimeFields, modelPlaceholder, runtimeLabel } from "@/components/RuntimeFields";
import type { RuntimeSpec } from "@/types/relay";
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
};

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
  const [createdId, setCreatedId] = useState<string>();
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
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
    });
  }, [job?.id]);

  useEffect(() => {
    if (savedPrompt === undefined) return;
    setForm((prev) => ({ ...prev, prompt_body: savedPrompt }));
  }, [savedPrompt]);

  const create = useCreateJob();
  const update = useUpdateJob(id || "");
  const remove = useDeleteJob();

  async function onSave() {
    setSaving(true); setSaveError(undefined);
    try {
      if (isNew) {
        // Retain the created id if assignment fails, so retry never creates a duplicate.
        const newId = createdId ?? (await create.mutateAsync(form)).id;
        setCreatedId(newId);
        await ipc.updateJob(newId, { ...form, timeout_sec: form.timeout_sec ?? undefined, kronbot_id: kronbotId || null, runtime });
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
        });
      }
      sessionStorage.removeItem(DRAFT_KEY);
      await invalidateAfter(qc, "job-saved");
      setSaved(true);
    } catch (error) {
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
        modelField={<div className="space-y-2"><Label htmlFor="job-model">Model</Label><Input id="job-model" className="font-mono" value={form.model ?? ""} placeholder={((effectiveRuntime?.kind ?? "claude") === (selectedKronbot?.default_runtime?.kind ?? "claude") ? selectedKronbot?.default_model : null) ?? modelPlaceholder(effectiveRuntime)} onChange={e => setForm({ ...form, model: e.target.value || null })} /></div>}
        toolsField={<div className="space-y-2"><Label htmlFor="job-tools">Tools (comma separated)</Label><Input id="job-tools" value={form.allowed_tools?.join(", ") ?? ""} placeholder={selectedKronbot?.default_tools?.join(", ") ?? "Claude Code default"} onChange={e => setForm({ ...form, allowed_tools: e.target.value ? e.target.value.split(",").map(tool => tool.trim()) : null })} /></div>}
        value={effectiveRuntime} onChange={next => setRuntime(next ?? (selectedKronbot?.default_runtime && selectedKronbot.default_runtime.kind !== "claude" ? { kind: "claude" } : null))} />
      {runtime && selectedKronbot && <button type="button" className="text-xs underline text-muted-foreground" onClick={() => setRuntime(null)}>Use Kronbot runtime ({runtimeLabel(selectedKronbot.default_runtime)})</button>}
        {effectiveRuntime && effectiveRuntime.kind !== "claude" && (form.allowed_tools?.length ?? 0) > 0 && (
          <div role="note" className="flex items-center gap-3 rounded-md border-l-[3px] border-amber-500 bg-amber-100 px-3 py-2 text-sm font-medium text-amber-800">
            <span className="flex-1">This job has a Claude Code tool list, which {runtimeLabel(effectiveRuntime)} can't enforce, so it runs read-only. Clear the list to let it edit files.</span>
            <button type="button" className="shrink-0 underline" onClick={() => setForm({ ...form, allowed_tools: null })}>Clear tool list</button>
          </div>
        )}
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

      <div className="flex items-start gap-3">
        <Switch
          checked={form.dangerously_skip_permissions}
          onCheckedChange={v => setForm({ ...form, dangerously_skip_permissions: v })}
        />
        <div>
          <Label className="text-sm font-semibold normal-case tracking-normal text-foreground">Skip permission prompts</Label>
          <p className="text-xs text-muted-foreground mt-1 max-w-md">
            {effectiveRuntime?.kind === "gemini" ? "Gemini runs with --yolo: every tool and shell command is allowed. Off: file edits only." : effectiveRuntime?.kind === "codex" ? "Codex bypasses approvals and its sandbox. Off: workspace writes only." : "Claude Code runs with --dangerously-skip-permissions so scheduled jobs can use tools without human approval."}
          </p>
        </div>
      </div>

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

      {saved && <p role="status" className="text-sm text-muted-foreground">Saved</p>}
      {saveError && <p role="alert" className="text-destructive">{saveError}</p>}
      <div className="flex gap-2">
        <Button onClick={onSave} disabled={saving}>{saving && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{saving ? "Saving…" : "Save"}</Button>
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
