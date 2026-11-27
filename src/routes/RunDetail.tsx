import { runtimeDescription } from "@/components/RuntimeFields";
import { useAskForRun, useAskRules, useAskRunAgain, useJobs, useKronbots, useRuns } from "@/lib/queries";
import { useState } from "react";
import { Loader2Icon, RefreshCwIcon, TriangleAlertIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { errorText } from "@/components/memory/shared";
import { ruleLabel, waitMinutes } from "@/lib/ask";
import type { AskRequest, StoredRule } from "@/types/relay";
import { MemoryDiff, memoryApi, diffCounts } from "@/components/MemoryDiff";
import { Link, useParams } from "react-router-dom";
import { ipc, isDeferred, deferredLabel } from "@/lib/ipc";
import { useQuery } from "@tanstack/react-query";
import { LogViewer } from "@/components/LogViewer";

export default function RunDetail() {
  const { id } = useParams();
  const { data: runs = [] } = useRuns({ job_id: null, since: null, until: null, only_failed: false, limit: 1000, offset: 0 });
  const { data: jobs = [] } = useJobs();
  const { data: bots = [] } = useKronbots();
  const run = runs.find(run => run.id === id);
  const job = jobs.find(job => job.id === run?.job_id);
  const bot = bots.find(bot => bot.id === job?.kronbot_id);
  const runtime = job?.runtime ?? bot?.default_runtime;
  const model = job?.model ?? ((runtime?.kind ?? "claude") === (bot?.default_runtime?.kind ?? "claude") ? bot?.default_model : null);
  const { data: log = "" } = useQuery({
    queryKey: ["log", id],
    queryFn: () => ipc.tailLog(id!),
    refetchInterval: 1000,
  });
  const { data: asks = [] } = useAskForRun(id);
  const refused = asks.filter(ask => ask.state === "timed_out" || ask.state === "denied");
  const finishedClean = !!run && run.ended_at !== null && !isDeferred(run) && run.exit_code === 0 && !run.timed_out;
  const { data: revisions = [], error: memoryError } = useQuery({
    queryKey: ["jobs", "run-memory", id], queryFn: () => memoryApi.listRunMemoryRevisions(id!), enabled: !!id, refetchInterval: 10_000,
  });
  return (
    <div className="space-y-6 motion-reduce:[&_*]:!transition-none motion-reduce:[&_*]:!animate-none motion-reduce:[&_.font-mono]:!transform-none motion-reduce:[&_.font-mono]:!opacity-100">
      <div>
        <h1 className="font-serif text-[32px] font-semibold leading-tight">{job?.name ?? `Run ${id?.slice(0, 8)}…`}</h1>
        {run && <p className="mt-1.5 text-sm text-muted-foreground">Run · {new Date(run.started_at).toLocaleString([], { weekday: "short", hour: "2-digit", minute: "2-digit" })}{run.duration_ms != null && ` · ${Math.floor(run.duration_ms / 60000) ? `${Math.floor(run.duration_ms / 60000)} m ` : ""}${Math.round((run.duration_ms % 60000) / 1000)} s`}</p>}
      </div>
      <dl className="flex flex-wrap gap-x-8 gap-y-3">
        <div><dt className="text-[11px] font-bold uppercase tracking-[0.08em] text-muted-foreground">Status</dt><dd className="mt-1 inline-flex items-center gap-1.5 text-sm font-medium"><span aria-hidden="true" className={`size-[7px] rounded-full ${!run || run.ended_at === null || (finishedClean && refused.length > 0) ? "bg-amber-500" : isDeferred(run) ? "bg-muted-foreground" : run.exit_code === 0 && !run.timed_out ? "bg-emerald-500" : "bg-destructive"}`} />{!run ? "Unknown" : run.ended_at === null ? "Running…" : isDeferred(run) ? deferredLabel(run.disposition) : run.timed_out ? "Timed out" : run.exit_code === 0 ? (refused.length > 0 ? `Finished, ${refused.length} ${refused.length === 1 ? "action" : "actions"} refused` : "Succeeded") : "Failed"}{run && isDeferred(run) && run.disposition_detail && <span className="font-normal text-muted-foreground">· {run.disposition_detail}</span>}</dd></div>
        <div><dt className="text-[11px] font-bold uppercase tracking-[0.08em] text-muted-foreground">Runs on</dt><dd className="mt-1 text-sm font-medium">{job ? [runtimeDescription(runtime), model].filter(Boolean).join(" · ") : "Unknown"} <span className="font-normal text-muted-foreground">(current job settings)</span></dd></div>
        {bot && <div><dt className="text-[11px] font-bold uppercase tracking-[0.08em] text-muted-foreground">Kronbot</dt><dd className="mt-1 text-sm font-medium"><Link className="hover:underline" to={`/kronbots/${bot.id}`}>{bot.name}</Link></dd></div>}
        {run?.exit_code != null && <div><dt className="text-[11px] font-bold uppercase tracking-[0.08em] text-muted-foreground">Exit</dt><dd className="mt-1 text-sm font-medium">{run.exit_code}</dd></div>}
      </dl>
      {refused.length > 0 && <RefusedActions refused={refused} />}
      <LogViewer text={log} />
      {memoryError && <p role="alert" className="text-sm text-destructive">Could not load memory changes.</p>}
      {revisions.length > 0 && <section className="space-y-4"><h2 className="font-serif text-2xl">Memory changes</h2>{revisions.map(revision => {
        const counts = diffCounts(revision.diff);
        return <div key={revision.id} className="space-y-3"><div className="flex gap-3 items-center text-sm"><Link className="underline" to={`/kronbots/${revision.kronbot_id}`}>Kronbot memory</Link><span className="font-mono text-xs">+{counts.added} −{counts.removed}</span>{revision.over_limit && <span className="text-xs text-destructive">memory over budget</span>}</div><MemoryDiff diff={revision.diff} /></div>;
      })}</section>}
    </div>
  );
}

/** Screen 04: what "Ask me first" refused in this run, and a way to redo it once. */
function RefusedActions({ refused }: { refused: AskRequest[] }) {
  const { data: rules } = useAskRules();
  const runAgain = useAskRunAgain();
  const [dismissed, setDismissed] = useState(false);
  if (dismissed) return null;
  // "Run again" allows one action: the first one refused in this run.
  const first = refused[0];
  return (
    <div className="space-y-3">
      <div role="note" aria-label="Refused actions" className="flex gap-2.5 rounded-md border-l-[3px] border-amber-500 bg-amber-100 px-3.5 py-2.5 text-[13px] font-medium text-amber-800">
        <TriangleAlertIcon aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-amber-500" />
        {refused.length === 1
          ? <p>{reasonLine(first, rules, true)}</p>
          : <div className="space-y-1"><p>{refused.length} actions were refused.</p>{refused.map(ask => <p key={ask.id}>{reasonLine(ask, rules, false)}</p>)}</div>}
      </div>
      <div className="flex items-center gap-2">
        <Button disabled={runAgain.isPending} onClick={() => runAgain.mutate(first.id)}>
          {runAgain.isPending ? <Loader2Icon className="motion-safe:animate-spin" /> : <RefreshCwIcon aria-hidden="true" />}Run again, allow this once
        </Button>
        <Button variant="ghost" onClick={() => setDismissed(true)}>Dismiss</Button>
      </div>
      {runAgain.isError && <p role="alert" className="text-sm text-destructive">Could not start the run: {errorText(runAgain.error)}. Try again.</p>}
    </div>
  );
}

function reasonLine(ask: AskRequest, rules: StoredRule[] | undefined, single: boolean) {
  const what = <><code className="font-mono">{ask.input}</code> (rule: {ruleLabel(ask.rule_key, rules)})</>;
  const why = ask.state === "denied" ? "you denied it"
    : ask.deadline_at !== null ? `nobody answered within ${waitMinutes(ask.created_at, ask.deadline_at)} minutes` : "nobody answered in time";
  return single
    ? <>One action was refused because {why}: {what}.</>
    : <>{what}: {why}.</>;
}
