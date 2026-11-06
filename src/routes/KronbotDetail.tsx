import { useState } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import { KronbotAvatar } from "@/components/KronbotAvatar";
import { Button } from "@/components/ui/button";
import { NextFire } from "@/components/NextFire";
import { useDeleteKronbot, useJobs, useKronbot } from "@/lib/queries";
import { KronbotForm } from "./Kronbots";

export default function KronbotDetail() {
  const { id } = useParams();
  const navigate = useNavigate();
  const { data: bot, isLoading, error } = useKronbot(id);
  const { data: jobs = [], isLoading: jobsLoading, error: jobsError } = useJobs();
  const remove = useDeleteKronbot();
  const [tab, setTab] = useState<"jobs" | "profile">("jobs");
  if (isLoading) return <p>Loading…</p>;
  if (error || !bot) return <p role="alert">Could not load Kronbot. <Link to="/kronbots" className="underline">Back to Kronbots</Link></p>;
  const owned = jobs.filter(job => job.kronbot_id === bot.id);
  return <div className="space-y-6 max-w-3xl">
    <Link to="/kronbots" className="text-sm text-muted-foreground hover:underline">← Kronbots</Link>
    <header className="flex gap-4 items-center"><KronbotAvatar name={bot.name} color={bot.avatar_color} size={56} /><div><h1 className="font-serif text-4xl">{bot.name}</h1><p className="text-muted-foreground mt-1">{bot.role}</p></div></header>
    <div role="tablist" aria-label="Kronbot sections" className="flex gap-2 border-b pb-3">{(["jobs", "profile"] as const).map(value => <Button key={value} id={`tab-${value}`} role="tab" aria-controls={`panel-${value}`} aria-selected={tab === value} variant={tab === value ? "default" : "outline"} onClick={() => setTab(value)}>{value === "jobs" ? "Jobs" : "Profile"}</Button>)}</div>
    <section role="tabpanel" id={`panel-${tab}`} aria-labelledby={`tab-${tab}`}>
      {tab === "jobs" ? <div className="space-y-4"><div className="flex items-center justify-between"><h2 className="font-serif text-2xl">Jobs</h2><Link to={`/editor/new?kronbot=${encodeURIComponent(bot.id)}`}><Button>New job for this Kronbot</Button></Link></div>{jobsLoading ? <p>Loading…</p> : jobsError ? <p role="alert">Could not load jobs.</p> : owned.length === 0 ? <p className="text-muted-foreground">No jobs assigned yet.</p> : <ul className="space-y-2">{owned.map(job => <li key={job.id} className="border rounded-md p-4 flex justify-between items-center"><div><Link className="font-medium hover:underline" to={`/editor/${job.id}`}>{job.name}</Link><p className="font-mono text-sm text-muted-foreground">{job.cron}</p><NextFire cron={job.cron} enabled={job.enabled} /></div><span className="text-xs text-muted-foreground">{job.enabled ? "Enabled" : "Disabled"}</span></li>)}</ul>}</div> : <div className="space-y-6"><KronbotForm key={bot.updated_at} bot={bot} /><div className="border-t pt-6"><Button variant="destructive" disabled={remove.isPending} onClick={async () => {
        if (!confirm(`Delete Kronbot "${bot.name}"? Its jobs will remain and run without it.`)) return;
        try { await remove.mutateAsync(bot.id); navigate("/kronbots"); } catch { /* mutation error rendered below */ }
      }}>Delete Kronbot</Button>{remove.isError && <p role="alert" className="text-destructive mt-2">Could not delete Kronbot.</p>}</div></div>}
    </section>
  </div>;
}
