import { runtimeDescription } from "@/components/RuntimeFields";
import { useJobs, useKronbots, useRuns } from "@/lib/queries";
import { MemoryDiff, memoryApi, diffCounts } from "@/components/MemoryDiff";
import { Link, useParams } from "react-router-dom";
import { ipc } from "@/lib/ipc";
import { useQuery } from "@tanstack/react-query";
import { LogViewer } from "@/components/LogViewer";

export default function RunDetail() {
  const { id } = useParams();
  const { data: runs = [] } = useRuns({ job_id: null, since: null, until: null, only_failed: false, limit: 1000, offset: 0 });
  const { data: jobs = [] } = useJobs();
  const { data: bots = [] } = useKronbots();
  const job = jobs.find(job => job.id === runs.find(run => run.id === id)?.job_id);
  const bot = bots.find(bot => bot.id === job?.kronbot_id);
  const runtime = job?.runtime ?? bot?.default_runtime;
  const model = job?.model ?? ((runtime?.kind ?? "claude") === (bot?.default_runtime?.kind ?? "claude") ? bot?.default_model : null);
  const { data: log = "" } = useQuery({
    queryKey: ["log", id],
    queryFn: () => ipc.tailLog(id!),
    refetchInterval: 1000,
  });
  const { data: revisions = [], error: memoryError } = useQuery({
    queryKey: ["jobs", "run-memory", id], queryFn: () => memoryApi.listRunMemoryRevisions(id!), enabled: !!id, refetchInterval: 10_000,
  });
  return (
    <div className="space-y-6 motion-reduce:[&_*]:!transition-none motion-reduce:[&_*]:!animate-none motion-reduce:[&_.font-mono]:!transform-none motion-reduce:[&_.font-mono]:!opacity-100">
      <h1 className="font-serif text-4xl">Run {id?.slice(0, 8)}…</h1>
      <dl className="flex gap-4 text-sm"><dt className="text-muted-foreground">Runs on</dt><dd>{job ? [runtimeDescription(runtime), model].filter(Boolean).join(" · ") : "Unknown"} <span className="text-muted-foreground">(current job settings)</span></dd></dl>
      <LogViewer text={log} />
      {memoryError && <p role="alert" className="text-sm text-destructive">Could not load memory changes.</p>}
      {revisions.length > 0 && <section className="space-y-4"><h2 className="font-serif text-2xl">Memory changes</h2>{revisions.map(revision => {
        const counts = diffCounts(revision.diff);
        return <div key={revision.id} className="space-y-3"><div className="flex gap-3 items-center text-sm"><Link className="underline" to={`/kronbots/${revision.kronbot_id}`}>Kronbot memory</Link><span className="font-mono text-xs">+{counts.added} −{counts.removed}</span>{revision.over_budget && <span className="text-xs text-destructive">memory over budget</span>}</div><MemoryDiff diff={revision.diff} /></div>;
      })}</section>}
    </div>
  );
}
