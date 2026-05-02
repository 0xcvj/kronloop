import { useNavigate, useParams } from "react-router-dom";
import { useEffect, useState, useCallback } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Switch } from "@/components/ui/switch";
import { useCreateJob, useJob, usePrompt, useUpdateJob, useDeleteJob, useSecretNames } from "@/lib/queries";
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
    if (isNew) {
      await create.mutateAsync(form);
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
      });
    }
    sessionStorage.removeItem(DRAFT_KEY);
    navigate("/");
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

      <div className="flex gap-2">
        <Button onClick={onSave}>Save</Button>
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
