import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useJobs, useRunNow, useUpdateJob, useDeleteJob, qk } from "@/lib/queries";
import { Link } from "react-router-dom";
import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import { Loader2Icon } from "lucide-react";
import { NextFire } from "@/components/NextFire";
import { fireFirstSuccess } from "@/components/Confetti";
import { EmptyState } from "@/components/EmptyState";

export default function Home() {
  const { data: jobs = [], isLoading } = useJobs();
  const runNow = useRunNow();
  const qc = useQueryClient();
  const [running, setRunning] = useState<Set<string>>(new Set());

  useEffect(() => {
    const un = listen<{ job_id?: string; exit_code: number | null }>("run_finished", (ev) => {
      if (ev.payload.exit_code === 0) fireFirstSuccess();
      if (ev.payload.job_id) {
        setRunning((prev) => {
          const next = new Set(prev);
          next.delete(ev.payload.job_id!);
          return next;
        });
      } else {
        setRunning(new Set());
      }
      qc.invalidateQueries({ queryKey: qk.jobs });
      qc.invalidateQueries({ queryKey: ["runs"] });
    });
    return () => { un.then(f => f()); };
  }, [qc]);

  function handleRunNow(id: string) {
    setRunning((prev) => new Set(prev).add(id));
    runNow.mutate(id, {
      onError: () => {
        setRunning((prev) => {
          const next = new Set(prev);
          next.delete(id);
          return next;
        });
      },
    });
  }

  if (isLoading) return <p>Loading…</p>;
  return (
    <div>
      <div className="flex items-end justify-between mb-6">
        <h1 className="font-serif text-4xl">Your jobs</h1>
        <Link to="/editor/new"><Button>New job</Button></Link>
      </div>
      {jobs.length === 0 ? (
        <EmptyState />
      ) : (
        <ul className="space-y-2">
          {jobs.map(j => (
            <JobRow
              key={j.id}
              id={j.id}
              name={j.name}
              cron={j.cron}
              enabled={j.enabled}
              isRunning={running.has(j.id)}
              onRunNow={() => handleRunNow(j.id)}
            />
          ))}
        </ul>
      )}
    </div>
  );
}

function JobRow({ id, name, cron, enabled, isRunning, onRunNow }: { id: string; name: string; cron: string; enabled: boolean; isRunning: boolean; onRunNow: () => void }) {
  const update = useUpdateJob(id);
  const remove = useDeleteJob();
  return (
    <li className="flex items-center gap-4 border rounded-md p-4">
      <span className={`h-2 w-2 rounded-full ${enabled ? "bg-green-500" : "bg-muted-foreground"}`} />
      <div className="flex-1 min-w-0">
        <Link to={`/editor/${id}`} className="font-medium hover:underline">{name}</Link>
        <p className="text-sm text-muted-foreground font-mono">{cron}</p>
        <NextFire cron={cron} enabled={enabled} />
      </div>
      <div className="flex items-center gap-3">
        <div className="flex items-center gap-2">
          <Switch checked={enabled} onCheckedChange={(v) => update.mutate({ enabled: v })} aria-label={enabled ? "Disable job" : "Enable job"} />
          <span className="text-xs text-muted-foreground w-10">{enabled ? "On" : "Off"}</span>
        </div>
        <Button size="sm" variant="outline" onClick={onRunNow} disabled={isRunning}>
          {isRunning && <Loader2Icon className="size-4 animate-spin" />}
          {isRunning ? "Running…" : "Run now"}
        </Button>
        <Link to={`/editor/${id}`}><Button size="sm" variant="outline">Edit</Button></Link>
        <Button
          size="sm"
          variant="outline"
          className="text-destructive hover:bg-destructive/10"
          onClick={() => {
            if (confirm(`Delete job "${name}"? This cannot be undone.`)) remove.mutate(id);
          }}
        >
          Delete
        </Button>
      </div>
    </li>
  );
}
