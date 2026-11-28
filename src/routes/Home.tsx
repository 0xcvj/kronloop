import { runtimeDescription, sameRuntime } from "@/components/RuntimeFields";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useJobs, useRunNow, useUpdateJob, useDeleteJob, useKronbots, useRuns, useAskPending } from "@/lib/queries";
import { AskCard } from "@/components/AskCard";
import { clock } from "@/lib/ask";
import { Link } from "react-router-dom";
import { useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Loader2Icon, PencilIcon, Trash2Icon } from "lucide-react";
import { humanize } from "@/lib/cron-humanize";
import { NextFire } from "@/components/NextFire";
import { EmptyState } from "@/components/EmptyState";

import { KronbotAvatar } from "@/components/KronbotAvatar";
import { isDeferred, deferredLabel } from "@/lib/ipc";
import type { AskRequest, Disposition, Job, Kronbot, Run, RuntimeSpec } from "@/types/relay";

type LiveStatus = { ok: boolean; text: string };

function ago(ms: number): string {
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 60) return "just now";
  const m = Math.round(s / 60); if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60); if (h < 24) return `${h} h ago`;
  return `${Math.round(h / 24)} d ago`;
}

/** Design 04: the last run says what happened and when; a missing agent CLI (exit 127) names the binary. */
function lastRunText(run: Run | undefined, runtime: RuntimeSpec | null | undefined, live?: LiveStatus): { text: string; ok: boolean } | null {
  if (live && !run?.ended_at) return live;
  if (!run?.ended_at) return null;
  // A deferral stepped aside: neutral, with the reason, and never a duration.
  if (isDeferred(run)) return { text: run.disposition_detail ? `${deferredLabel(run.disposition)} — ${run.disposition_detail}` : deferredLabel(run.disposition), ok: true };
  if (run.timed_out) return { text: `Timed out ${ago(run.ended_at)}`, ok: false };
  if (run.exit_code === 0) return { text: `Succeeded ${ago(run.ended_at)}`, ok: true };
  if (run.exit_code === 127) return { text: `Failed: \`${runtime?.kind ?? "claude"}\` not found`, ok: false };
  return { text: `Failed (exit ${run.exit_code}) ${ago(run.ended_at)}`, ok: false };
}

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
  const { data: runs = [] } = useRuns({ job_id: null, since: null, until: null, only_failed: false, limit: 1000, offset: 0 });
  const [finished, setFinished] = useState<Record<string, LiveStatus>>({});
  const [runError, setRunError] = useState<string>();
  const [running, setRunning] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState<Filter>(readStoredFilter);
  const { data: pending = [] } = useAskPending();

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
    const started = listen<{ job_id: string }>("run_started", ev => {
      setRunning(prev => new Set(prev).add(ev.payload.job_id));
    });
    const un = listen<{ job_id?: string; exit_code?: number | null; disposition?: Disposition | null }>("run_finished", (ev) => {
      if (ev.payload.job_id) {
        const disposition = ev.payload.disposition ?? undefined;
        const status: LiveStatus = disposition && isDeferred({ disposition })
          ? { ok: true, text: `${deferredLabel(disposition)} just now` }
          : ev.payload.exit_code === 0 ? { ok: true, text: "Succeeded just now" } : { ok: false, text: "Failed just now" };
        setFinished(prev => ({ ...prev, [ev.payload.job_id!]: status }));
        setRunning((prev) => {
          const next = new Set(prev);
          next.delete(ev.payload.job_id!);
          return next;
        });
      } else {
        setRunning(new Set());
      }
    });
    return () => { un.then(f => f()); started.then(f => f()); };
  }, []);

  function handleRunNow(id: string) {
    setRunError(undefined);
    setRunning((prev) => new Set(prev).add(id));
    runNow.mutate(id, {
      onError: (error) => {
        setRunError(`Could not start run: ${String(error)}. Check the runtime and try again.`);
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
      <div className="flex items-start justify-between mb-6">
        <div>
          <h1 className="font-serif text-[32px] font-semibold leading-tight">Jobs</h1>
          <p className="mt-1.5 text-sm text-muted-foreground">{counts.all} {counts.all === 1 ? "job" : "jobs"} · {counts.enabled} enabled</p>
        </div>
        <Link to="/editor/new"><Button>New job</Button></Link>
      </div>
      {pending.length > 0 && <WaitingBlock pending={pending} jobs={jobs} kronbots={kronbots} runs={runs} />}
      {runError && <p role="alert" className="text-destructive">{runError}</p>}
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
            <ul className="divide-y rounded-lg border bg-card">
              {visible.map(j => (
                <JobRow
                  key={j.id}
                  kronbot={kronbots.find(bot => bot.id === j.kronbot_id)}
                  runtime={j.runtime ?? kronbots.find(bot => bot.id === j.kronbot_id)?.default_runtime}
                  model={jobModel(j, kronbots.find(bot => bot.id === j.kronbot_id))}
                  id={j.id}
                  name={j.name}
                  cron={j.cron}
                  enabled={j.enabled}
                  isRunning={running.has(j.id) || runs.find(run => run.job_id === j.id)?.ended_at === null}
                  last={lastRunText(runs.find(run => run.job_id === j.id), j.runtime ?? kronbots.find(bot => bot.id === j.kronbot_id)?.default_runtime, finished[j.id])}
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

/** Screen 03: requests held by "Ask me first", newest last. Only shown while one waits. */
function WaitingBlock({ pending, jobs, kronbots, runs }: { pending: AskRequest[]; jobs: Job[]; kronbots: Kronbot[]; runs: Run[] }) {
  function title(request: AskRequest) {
    const run = runs.find(item => item.id === request.run_id);
    const job = jobs.find(item => item.id === run?.job_id);
    const bot = kronbots.find(item => item.id === (request.kronbot_id ?? job?.kronbot_id));
    const parts = [bot?.name, job ? `job ${job.name}` : null, run ? `started ${clock(run.started_at)}` : null].filter(Boolean);
    return parts.length > 0 ? parts.join(" · ") : "A bot wants to run a command";
  }
  return (
    <section aria-label="Waiting for you" className="mb-8 space-y-2.5">
      <h2 className="flex items-center gap-2 text-[11px] font-bold uppercase tracking-[0.08em]">
        <span>Waiting for you</span>
        <span data-testid="waiting-count" className="inline-flex size-[18px] items-center justify-center rounded-full bg-accent text-[10px] font-bold text-accent-foreground tabular-nums">{pending.length}</span>
      </h2>
      {pending.map(request => <AskCard key={request.id} request={request} title={title(request)} />)}
    </section>
  );
}

function FilterPill({ label, count, active, onClick }: { label: string; count: number; active: boolean; onClick: () => void }) {
  return (
    <Button
      role="tab"
      aria-selected={active}
      size="sm"
      variant="outline"
      className={active ? "bg-foreground text-background hover:bg-foreground hover:text-background" : ""}
      onClick={onClick}
    >
      {label} <span className="ml-1.5 opacity-70 tabular-nums">{count}</span>
    </Button>
  );
}

/** The model a job runs with: its own, else its Kronbot's default when the runtime matches. */
function jobModel(job: Job, bot?: Kronbot) {
  return job.model ?? (bot && sameRuntime(job.runtime ?? bot.default_runtime, bot.default_runtime) ? bot.default_model : null);
}

function JobRow({ last, runtime, model, kronbot, id, name, cron, enabled, isRunning, onRunNow }: { last: { text: string; ok: boolean } | null; runtime?: RuntimeSpec | null; model?: string | null; kronbot?: Kronbot; id: string; name: string; cron: string; enabled: boolean; isRunning: boolean; onRunNow: () => void }) {
  const update = useUpdateJob(id);
  const remove = useDeleteJob();
  let schedule = cron;
  try { schedule = humanize(cron); } catch { /* keep the raw cron */ }
  return (
    <li className="flex min-h-16 items-center gap-3.5 px-5 py-3 motion-reduce:[&_*]:!transition-none motion-reduce:[&_*]:!animate-none motion-reduce:[&_.font-mono]:!transform-none motion-reduce:[&_.font-mono]:!opacity-100">
      {kronbot
        ? <Link to={`/kronbots/${kronbot.id}`} className="shrink-0"><KronbotAvatar name={kronbot.name} color={kronbot.avatar_color} size={30} /></Link>
        : <span aria-hidden="true" className="w-[30px] shrink-0" />}
      <div className="flex-1 min-w-0">
        <div className="flex items-center gap-2">
          <Link to={`/editor/${id}`} className={`font-semibold hover:underline ${enabled ? "" : "text-muted-foreground"}`}>{name}</Link>
          {runtime && (runtime.kind !== "claude" || runtime.local_provider) && <span className="inline-flex h-5 items-center rounded border px-1.5 text-[11px] font-medium text-muted-foreground">{runtimeDescription(runtime, model)}</span>}
        </div>
        <p className="mt-0.5 text-[13px] text-muted-foreground">{schedule} · <NextFire cron={cron} enabled={enabled} /></p>
      </div>
      {isRunning
        ? <span role="status" className="inline-flex items-center gap-1.5 text-[13px]"><span aria-hidden="true" className="size-[7px] rounded-full bg-amber-500 motion-safe:animate-pulse" />Running…</span>
        : last && <span role="status" className={`inline-flex items-center gap-1.5 text-[13px] ${last.ok ? "text-muted-foreground" : "text-destructive"}`}><span aria-hidden="true" className={`size-[7px] rounded-full ${last.ok ? "bg-emerald-500" : "bg-destructive"}`} />{last.text}</span>}
      {(update.isError || remove.isError) && <p role="alert" className="text-xs text-destructive">{String(update.error ?? remove.error)}. Check the scheduler and try again.</p>}
      <div className="flex items-center gap-1.5 pl-2">
        <Switch disabled={update.isPending} checked={enabled} onCheckedChange={(v) => update.mutate({ enabled: v })} aria-label={enabled ? "Disable job" : "Enable job"} className="mr-2" />
        <Button size="sm" variant="outline" onClick={onRunNow} disabled={isRunning}>
          {isRunning && <Loader2Icon aria-hidden="true" className="size-3.5 motion-safe:animate-spin" />}
          {isRunning ? "Running…" : "Run now"}
        </Button>
        <Link to={`/editor/${id}`} aria-label="Edit"><Button size="icon" variant="ghost" className="size-8" tabIndex={-1}><PencilIcon className="size-4" /></Button></Link>
        <Button
          size="icon"
          variant="ghost"
          aria-label={remove.isPending ? "Deleting…" : "Delete"}
          className="size-8 text-muted-foreground hover:text-destructive hover:bg-destructive/10"
          disabled={remove.isPending}
          onClick={() => {
            if (confirm(`Delete job "${name}"? This cannot be undone.`)) remove.mutate(id);
          }}
        >
          {remove.isPending ? <Loader2Icon className="size-4 motion-safe:animate-spin" /> : <Trash2Icon className="size-4" />}
        </Button>
      </div>
    </li>
  );
}
