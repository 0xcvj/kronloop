import { useNavigate, useParams } from "react-router-dom";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Switch } from "@/components/ui/switch";
import { useCreateJob, useJob, useUpdateJob, useDeleteJob } from "@/lib/queries";
import type { NewJob } from "@/types/relay";

export default function Editor() {
  const { id } = useParams();
  const isNew = id === "new";
  const navigate = useNavigate();
  const { data: job } = useJob(isNew ? undefined : id);

  const [form, setForm] = useState<NewJob>({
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
  });

  useEffect(() => {
    if (job) {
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
      });
    }
  }, [job]);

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
      });
    }
    navigate("/");
  }

  return (
    <div className="max-w-2xl space-y-6">
      <h1 className="font-serif text-4xl">{isNew ? "New job" : "Edit job"}</h1>

      <div className="space-y-2">
        <Label>Name</Label>
        <Input value={form.name} onChange={e => setForm({ ...form, name: e.target.value })} />
      </div>

      <div className="space-y-2">
        <Label>Schedule (cron)</Label>
        <Input className="font-mono" value={form.cron} onChange={e => setForm({ ...form, cron: e.target.value })} />
        <p className="text-xs text-muted-foreground">5-field cron. e.g. <code className="font-mono">0 9 * * *</code> for every day at 9:00.</p>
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

      <div className="flex gap-2">
        <Button onClick={onSave}>Save</Button>
        <Button variant="outline" onClick={() => navigate("/")}>Cancel</Button>
        {!isNew && (
          <Button variant="destructive" className="ml-auto"
                  onClick={async () => {
                    if (confirm("Delete this job?")) { await remove.mutateAsync(id!); navigate("/"); }
                  }}>
            Delete
          </Button>
        )}
      </div>
    </div>
  );
}
