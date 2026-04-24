import { useJobs } from "@/lib/queries";
export default function Home() {
  const { data: jobs = [], isLoading } = useJobs();
  if (isLoading) return <p>Loading…</p>;
  return (
    <div>
      <h1 className="font-serif text-4xl mb-6">Your jobs</h1>
      {jobs.length === 0 ? (
        <p className="text-muted-foreground">No jobs yet. Create one to get started.</p>
      ) : (
        <ul className="space-y-2">
          {jobs.map(j => (
            <li key={j.id} className="flex items-center justify-between border rounded-md p-4">
              <div>
                <p className="font-medium">{j.name}</p>
                <p className="text-sm text-muted-foreground font-mono">{j.cron}</p>
              </div>
              <span className={`h-2 w-2 rounded-full ${j.enabled ? "bg-green-500" : "bg-muted-foreground"}`} />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
