import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useJobs, useRunNow, useUpdateJob, useDeleteJob, useKronbots } from "@/lib/queries";
import { Link } from "react-router-dom";
import { useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Loader2Icon } from "lucide-react";
import { NextFire } from "@/components/NextFire";
import { EmptyState } from "@/components/EmptyState";

import { KronbotAvatar } from "@/components/KronbotAvatar";
import type { Kronbot } from "@/types/relay";

type Filter = "all" | "enabled" | "disabled";
const FILTER_STORAGE_KEY = "kronloop.home.filter";

function readStoredFilter(): Filter {
  if (typeof window === "undefined") return "enabled";
  const raw = window.localStorage.getItem(FILTER_STORAGE_KEY);
  return raw === "all" || raw === "disabled" ? raw : "enabled";
}

export default function Home() {
  const { data: jobs = [], isLoading } = useJobs();
  const { data: kronbots = [] } = useKronbots();
  const runNow = useRunNow();
  const [running, setRunning] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState<Filter>(readStoredFilter);

  useEffect(() => {
    window.localStorage.setItem(FILTER_STORAGE_KEY, filter);
  }, [filter]);

  const counts = useMemo(() => {
    const enabled = jobs.filter((j) => j.enabled).length;
    return { all: jobs.length, enabled, disabled: jobs.length - enabled };
  }, [jobs]);

  const visible = useMemo(() => {
    if (filter === "enabled") return jobs.filter((j) => j.enabled);
    if (filter === "disabled") return jobs.filter((j) => !j.enabled);
    return jobs;
  }, [jobs, filter]);

  useEffect(() => {
    const un = listen<{ job_id?: string }>("run_finished", (ev) => {
      if (ev.payload.job_id) {
        setRunning((prev) => {
          const next = new Set(prev);
          next.delete(ev.payload.job_id!);
          return next;
        });
      } else {
        setRunning(new Set());
      }
    });
    return () => { un.then(f => f()); };
  }, []);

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
        <>
          <div role="tablist" aria-label="Filter jobs" className="flex items-center gap-2 mb-4">
            <FilterPill label="All" count={counts.all} active={filter === "all"} onClick={() => setFilter("all")} />
            <FilterPill label="Enabled" count={counts.enabled} active={filter === "enabled"} onClick={() => setFilter("enabled")} />
            <FilterPill label="Disabled" count={counts.disabled} active={filter === "disabled"} onClick={() => setFilter("disabled")} />
          </div>
          {visible.length === 0 ? (
            <p className="text-sm text-muted-foreground">No {filter} jobs.</p>
          ) : (
            <ul className="space-y-2">
              {visible.map(j => (
                <JobRow
                  key={j.id}
                  kronbot={kronbots.find(bot => bot.id === j.kronbot_id)}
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
        </>
      )}
    </div>
  );
}

function FilterPill({ label, count, active, onClick }: { label: string; count: number; active: boolean; onClick: () => void }) {
  return (
    <Button
      role="tab"
      aria-selected={active}
      size="sm"
      variant={active ? "default" : "outline"}
      onClick={onClick}
    >
      {label} <span className="ml-1.5 opacity-70 tabular-nums">{count}</span>
    </Button>
  );
}

function JobRow({ kronbot, id, name, cron, enabled, isRunning, onRunNow }: { kronbot?: Kronbot; id: string; name: string; cron: string; enabled: boolean; isRunning: boolean; onRunNow: () => void }) {
  const update = useUpdateJob(id);
  const remove = useDeleteJob();
  return (
    <li className="flex items-center gap-4 border rounded-md p-4">
      {kronbot && <Link to={`/kronbots/${kronbot.id}`}><KronbotAvatar name={kronbot.name} color={kronbot.avatar_color} size={32} /></Link>}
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
