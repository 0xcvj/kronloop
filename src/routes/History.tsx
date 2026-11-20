import { Heatmap } from "@/components/Heatmap";
import { useRuns } from "@/lib/queries";
import { isDeferred, deferredLabel } from "@/lib/ipc";
import { Badge } from "@/components/ui/badge";
import { Link } from "react-router-dom";

export default function History() {
  const { data: runs = [] } = useRuns({
    job_id: null, since: null, until: null, only_failed: false, limit: 200, offset: 0,
  });

  return (
    <div className="space-y-10">
      <div>
        <h1 className="font-serif text-4xl mb-4">History</h1>
        <Heatmap />
      </div>

      {runs.length === 0 ? (
        <div className="rounded-md border border-dashed py-16 text-center">
          <p className="font-serif text-2xl mb-2">No runs yet</p>
          <p className="text-sm text-muted-foreground">
            Once a job fires — on schedule or via <span className="font-mono">Run now</span> — its history will show up here.
          </p>
        </div>
      ) : (
        <table className="w-full text-sm">
          <thead className="text-muted-foreground text-left">
            <tr className="border-b"><th className="py-2">When</th><th>Job</th><th>Trigger</th><th>Status</th><th>Duration</th></tr>
          </thead>
          <tbody>
            {runs.map(r => (
              <tr key={r.id} className="border-b hover:bg-muted/30">
                <td className="py-2 font-mono">{new Date(r.started_at).toLocaleString()}</td>
                <td><Link to={`/runs/${r.id}`} className="hover:underline">{r.job_id ? `${r.job_id.slice(0, 8)}…` : "—"}</Link></td>
                <td>{r.trigger}</td>
                <td>
                  {isDeferred(r) ? <span className="inline-flex items-center gap-2"><Badge variant="secondary" title={r.disposition_detail ?? undefined}>{deferredLabel(r.disposition)}</Badge>{r.disposition_detail && <span className="text-xs text-muted-foreground">{r.disposition_detail}</span>}</span>
                    : r.ended_at === null ? <Badge variant="secondary">running</Badge>
                    : r.exit_code === 0 ? <Badge className="bg-emerald-600">ok</Badge>
                    : <Badge variant="destructive">exit {r.exit_code}</Badge>}
                </td>
                <td>{isDeferred(r) ? "—" : r.duration_ms ? `${(r.duration_ms / 1000).toFixed(1)}s` : "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}
