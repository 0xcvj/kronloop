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
        await ipc.updateJob(newId, { ...form, timeout_sec: form.timeout_sec ?? undefined, kronbot_id: kronbotId || null });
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
          kronbot_id: kronbotId || null,
        });
      }
      sessionStorage.removeItem(DRAFT_KEY);
      await qc.invalidateQueries({ queryKey: ["jobs"] });
      navigate("/");
    } catch (error) {
      setSaveError(error && typeof error === "object" && "message" in error ? String(error.message) : String(error));
    } finally { setSaving(false); }
  }

  function onCancel() {
    sessionStorage.removeItem(DRAFT_KEY);
    navigate("/");
  }

  const handleCronChange = useCallback((c: string) => setForm(prev => ({ ...prev, cron: c })), []);

  return (
    <div className="max-w-2xl space-y-6">
      <h1 className="font-serif text-4xl">{isNew ? "New job" : "Edit job"}</h1>

      <div className="space-y-2">
        <Label>Name</Label>
        <Input value={form.name} onChange={e => setForm({ ...form, name: e.target.value })} />
      </div>

      <div className="space-y-2">
        <Label htmlFor="job-kronbot">Kronbot</Label>
        <select id="job-kronbot" className="w-full rounded-md border bg-background px-3 py-2 text-sm" value={kronbotId} onChange={e => setKronbotId(e.target.value)}>
          <option value="">None</option>
          {kronbotId && !selectedKronbot && <option value={kronbotId}>Unavailable Kronbot (runs as a plain job)</option>}
          {kronbots.map(bot => <option key={bot.id} value={bot.id}>{bot.name}</option>)}
        </select>
      </div>
      <div className="grid grid-cols-2 gap-4">
        <div className="space-y-2"><Label htmlFor="job-model">Model</Label><Input id="job-model" value={form.model ?? ""} placeholder={selectedKronbot?.default_model ?? "Claude Code default"} onChange={e => setForm({ ...form, model: e.target.value || null })} /></div>
        <div className="space-y-2"><Label htmlFor="job-tools">Tools (comma separated)</Label><Input id="job-tools" value={form.allowed_tools?.join(", ") ?? ""} placeholder={selectedKronbot?.default_tools?.join(", ") ?? "Claude Code default"} onChange={e => setForm({ ...form, allowed_tools: e.target.value ? e.target.value.split(",").map(tool => tool.trim()) : null })} /></div>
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
        <Label>Enabled</Label>
      </div>

      <div className="flex items-start gap-3">
        <Switch
          checked={form.dangerously_skip_permissions}
          onCheckedChange={v => setForm({ ...form, dangerously_skip_permissions: v })}
        />
        <div>
          <Label>Skip permission prompts</Label>
          <p className="text-xs text-muted-foreground mt-1 max-w-md">
            Runs <span className="font-mono">claude --dangerously-skip-permissions</span> so scheduled jobs can use tools without human approval. Relay has no TTY to respond to prompts, so unattended jobs that use tools need this on.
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

      {saveError && <p role="alert" className="text-destructive">{saveError}</p>}
      <div className="flex gap-2">
        <Button onClick={onSave} disabled={saving}>{saving ? "Saving…" : "Save"}</Button>
        <Button variant="outline" onClick={onCancel}>Cancel</Button>
        {!isNew && (
          <Button variant="destructive" className="ml-auto"
                  onClick={async () => {
                    if (confirm("Delete this job?")) {
                      await remove.mutateAsync(id!);
                      sessionStorage.removeItem(DRAFT_KEY);
                      navigate("/");
                    }
                  }}>
            Delete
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
