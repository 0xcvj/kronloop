import { useRuns } from "@/lib/queries";

export default function History() {
  const { data: runs = [] } = useRuns({
    job_id: null, since: null, until: null, only_failed: false, limit: 200, offset: 0,
  });
  return (
    <div>
      <h1 className="font-serif text-4xl mb-6">History</h1>
      <table className="w-full text-sm">
        <thead className="text-muted-foreground text-left">
          <tr><th>When</th><th>Job</th><th>Trigger</th><th>Exit</th><th>Duration</th></tr>
        </thead>
        <tbody>
          {runs.map(r => (
            <tr key={r.id} className="border-t">
              <td className="py-2 font-mono">{new Date(r.started_at).toLocaleString()}</td>
              <td>{r.job_id.slice(0, 8)}…</td>
              <td>{r.trigger}</td>
              <td>{r.exit_code ?? "—"}</td>
              <td>{r.duration_ms ? `${r.duration_ms}ms` : "—"}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
