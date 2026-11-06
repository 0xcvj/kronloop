import { MemoryDiff, memoryApi, diffCounts } from "@/components/MemoryDiff";
import { Link, useParams } from "react-router-dom";
import { ipc } from "@/lib/ipc";
import { useQuery } from "@tanstack/react-query";
import { LogViewer } from "@/components/LogViewer";

export default function RunDetail() {
  const { id } = useParams();
  const { data: log = "" } = useQuery({
    queryKey: ["log", id],
    queryFn: () => ipc.tailLog(id!),
    refetchInterval: 1000,
  });
  const { data: revisions = [], error: memoryError } = useQuery({
    queryKey: ["jobs", "run-memory", id], queryFn: () => memoryApi.listRunMemoryRevisions(id!), enabled: !!id, refetchInterval: 10_000,
  });
  return (
    <div className="space-y-6">
      <h1 className="font-serif text-4xl">Run {id?.slice(0, 8)}…</h1>
      <LogViewer text={log} />
      {memoryError && <p role="alert" className="text-sm text-destructive">Could not load memory changes.</p>}
      {revisions.length > 0 && <section className="space-y-4"><h2 className="font-serif text-2xl">Memory changes</h2>{revisions.map(revision => {
        const counts = diffCounts(revision.diff);
        return <div key={revision.id} className="space-y-3"><div className="flex gap-3 items-center text-sm"><Link className="underline" to={`/kronbots/${revision.kronbot_id}`}>Kronbot memory</Link><span className="font-mono text-xs">+{counts.added} −{counts.removed}</span>{revision.over_budget && <span className="text-xs text-destructive">memory over budget</span>}</div><MemoryDiff diff={revision.diff} /></div>;
      })}</section>}
    </div>
  );
}
