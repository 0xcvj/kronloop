import { Button } from "@/components/ui/button";
import { useJobs, useRunNow, qk } from "@/lib/queries";
import { Link } from "react-router-dom";
import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import { NextFire } from "@/components/NextFire";
import { fireFirstSuccess } from "@/components/Confetti";

export default function Home() {
  const { data: jobs = [], isLoading } = useJobs();
  const runNow = useRunNow();
  const qc = useQueryClient();

  useEffect(() => {
    const un = listen<{ exit_code: number | null }>("run_finished", (ev) => {
      if (ev.payload.exit_code === 0) fireFirstSuccess();
      qc.invalidateQueries({ queryKey: qk.jobs });
      qc.invalidateQueries({ queryKey: ["runs"] });
    });
    return () => { un.then(f => f()); };
  }, [qc]);

  if (isLoading) return <p>Loading…</p>;
  return (
    <div>
      <div className="flex items-end justify-between mb-6">
        <h1 className="font-serif text-4xl">Your jobs</h1>
        <Link to="/editor/new"><Button>New job</Button></Link>
      </div>
      {jobs.length === 0 ? (
        <p className="text-muted-foreground">No jobs yet. Create one to get started.</p>
      ) : (
        <ul className="space-y-2">
          {jobs.map(j => (
            <li key={j.id} className="flex items-center gap-4 border rounded-md p-4">
              <span className={`h-2 w-2 rounded-full ${j.enabled ? "bg-green-500" : "bg-muted-foreground"}`} />
              <div className="flex-1">
                <Link to={`/editor/${j.id}`} className="font-medium hover:underline">{j.name}</Link>
                <p className="text-sm text-muted-foreground font-mono">{j.cron}</p>
                <NextFire cron={j.cron} enabled={j.enabled} />
              </div>
              <Button size="sm" variant="outline" onClick={() => runNow.mutate(j.id)}>Run now</Button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
