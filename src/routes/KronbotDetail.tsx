import { invalidateAfter } from "@/lib/invalidate";
import { Loader2Icon } from "lucide-react";
import { runtimeDescription } from "@/components/RuntimeFields";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { MemoryDiff, memoryApi, diffCounts, relativeTime } from "@/components/MemoryDiff";
import { Textarea } from "@/components/ui/textarea";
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
  const [tab, setTab] = useState<"jobs" | "memory" | "profile">("jobs");
  if (isLoading) return <p>Loading…</p>;
  if (error || !bot) return <p role="alert">Could not load Kronbot. <Link to="/kronbots" className="underline">Back to Kronbots</Link></p>;
  const owned = jobs.filter(job => job.kronbot_id === bot.id);
  return <div className="space-y-6 max-w-3xl motion-reduce:[&_*]:!transition-none motion-reduce:[&_*]:!animate-none motion-reduce:[&_.font-mono]:!transform-none motion-reduce:[&_.font-mono]:!opacity-100">
    <Link to="/kronbots" className="text-sm text-muted-foreground hover:underline">← Kronbots</Link>
    <header className="flex gap-4 items-center"><KronbotAvatar name={bot.name} color={bot.avatar_color} size={56} /><div><h1 className="font-serif text-4xl">{bot.name}</h1><p className="text-muted-foreground mt-1">{bot.role}</p></div></header>
    <span className="inline-flex rounded border px-2 py-0.5 text-xs">{runtimeDescription(bot.default_runtime)}</span>
    <div role="tablist" aria-label="Kronbot sections" className="flex gap-2 border-b pb-3">{(["jobs", "memory", "profile"] as const).map(value => <Button key={value} id={`tab-${value}`} role="tab" aria-controls={`panel-${value}`} aria-selected={tab === value} variant="outline" className={tab === value ? "bg-foreground text-background hover:bg-foreground hover:text-background" : ""} onClick={() => setTab(value)}>{value === "jobs" ? "Jobs" : value === "memory" ? "Memory" : "Profile"}</Button>)}</div>
    <section role="tabpanel" id={`panel-${tab}`} aria-labelledby={`tab-${tab}`}>
      {tab === "memory" ? <MemoryTab key={bot.id} id={bot.id} /> : tab === "jobs" ? <div className="space-y-4"><div className="flex items-center justify-between"><h2 className="font-serif text-2xl">Jobs</h2><Link to={`/editor/new?kronbot=${encodeURIComponent(bot.id)}`}><Button>New job for this Kronbot</Button></Link></div>{jobsLoading ? <p>Loading…</p> : jobsError ? <p role="alert">Could not load jobs.</p> : owned.length === 0 ? <p className="text-muted-foreground">No jobs assigned yet.</p> : <ul className="space-y-2">{owned.map(job => <li key={job.id} className="border rounded-md p-4 flex justify-between items-center"><div><Link className="font-medium hover:underline" to={`/editor/${job.id}`}>{job.name}</Link><p className="font-mono text-sm text-muted-foreground">{job.cron}</p><NextFire cron={job.cron} enabled={job.enabled} /></div><span className="text-xs text-muted-foreground">{job.enabled ? "Enabled" : "Disabled"}</span></li>)}</ul>}</div> : <div className="space-y-6"><KronbotForm key={bot.id} bot={bot} /><div className="border-t pt-6"><Button variant="destructive" disabled={remove.isPending} onClick={async () => {
        if (!confirm(`Delete Kronbot "${bot.name}"? Its jobs will remain and run without it.`)) return;
        try { await remove.mutateAsync(bot.id); navigate("/kronbots"); } catch { /* mutation error rendered below */ }
      }}>{remove.isPending && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{remove.isPending ? "Deleting…" : "Delete Kronbot"}</Button>{remove.isError && <p role="alert" className="text-destructive mt-2">Could not delete Kronbot. Check the database and try again.</p>}</div></div>}
    </section>
  </div>;
}


// Render the headings, lists, paragraphs, emphasis and code commonly used in notes.
// React escapes all text, including raw HTML in bot-written memory.
function MemoryMarkdown({ text }: { text: string }) {
  function inline(line: string) {
    return line.split(/(\*\*[^*]+\*\*|`[^`]+`|\*[^*]+\*)/g).map((part, i) =>
      part.startsWith("**") ? <strong key={i}>{part.slice(2, -2)}</strong> :
      part.startsWith("`") ? <code key={i} className="bg-muted rounded px-1 font-mono text-sm">{part.slice(1, -1)}</code> :
      part.startsWith("*") && part.endsWith("*") ? <em key={i}>{part.slice(1, -1)}</em> : part);
  }
  const lines = text.split("\n");
  const blocks: React.ReactNode[] = [];
  for (let i = 0; i < lines.length;) {
    const key = i;
    const line = lines[i];
    if (!line.trim()) { i++; continue; }
    if (line.startsWith("```")) {
      const code: string[] = [];
      i++;
      while (i < lines.length && !lines[i].startsWith("```")) code.push(lines[i++]);
      i++;
      blocks.push(<pre key={key} className="overflow-x-auto rounded bg-muted p-3 text-xs"><code>{code.join("\n")}</code></pre>);
      continue;
    }
    const heading = /^(#{1,6}) (.*)$/.exec(line);
    if (heading) { blocks.push(<h3 key={key} className="font-serif text-xl">{inline(heading[2])}</h3>); i++; continue; }
    if (/^[-*] /.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^[-*] /.test(lines[i])) items.push(lines[i++].slice(2));
      blocks.push(<ul key={key} className="list-disc pl-5 space-y-1">{items.map((item, j) => <li key={j}>{inline(item)}</li>)}</ul>);
      continue;
    }
    if (/^\d+\. /.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^\d+\. /.test(lines[i])) items.push(lines[i++].replace(/^\d+\. /, ""));
      blocks.push(<ol key={key} className="list-decimal pl-5 space-y-1">{items.map((item, j) => <li key={j}>{inline(item)}</li>)}</ol>);
      continue;
    }
    const paragraph = [lines[i++]];
    while (i < lines.length && lines[i].trim() && !/^(#{1,6} |[-*] |\d+\. |```)/.test(lines[i])) paragraph.push(lines[i++]);
    blocks.push(<p key={key} className="whitespace-pre-wrap">{inline(paragraph.join("\n"))}</p>);
  }
  return <div className="space-y-3 break-words text-sm leading-relaxed">{blocks}</div>;
}

export function MemoryTab({ id }: { id: string }) {
  const qc = useQueryClient();
  const content = useQuery({ queryKey: ["jobs", "memory", id], queryFn: () => memoryApi.getMemory(id), refetchInterval: 10_000 });
  const revisions = useQuery({ queryKey: ["jobs", "memory-revisions", id], queryFn: () => memoryApi.listMemoryRevisions(id), refetchInterval: 10_000 });
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [selected, setSelected] = useState<string>();
  async function refresh() { await invalidateAfter(qc, "memory-changed"); }
  const save = useMutation({ mutationFn: () => memoryApi.saveMemory(id, draft), onSuccess: async () => { setEditing(false); await refresh(); } });
  const revert = useMutation({ mutationFn: memoryApi.revertMemory, onSuccess: refresh });
  if (content.isPending) return <p>Loading memory…</p>;
  if (content.isError) return <p role="alert">Could not load memory.</p>;
  const { memory, history, char_limit } = content.data;
  const count = Array.from(editing ? draft : memory).length;
  const revision = revisions.data?.find(item => item.id === selected);
  return <div className="space-y-8">
    <section className="space-y-4">
      <div className="flex items-center justify-between gap-4"><h2 className="font-serif text-2xl">Memory</h2><span className={`text-xs font-mono ${count > char_limit ? "text-destructive" : "text-muted-foreground"}`}>{count} / {char_limit}</span></div>
      {editing ? <><Textarea aria-label="Memory" rows={14} className="font-mono" value={draft} onChange={event => setDraft(event.target.value)} /><div className="flex gap-2"><Button disabled={save.isPending} onClick={() => save.mutate()}>{save.isPending && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{save.isPending ? "Saving…" : "Save"}</Button><Button variant="outline" disabled={save.isPending} onClick={() => setEditing(false)}>Cancel</Button></div></> : <><div className="border rounded-md p-5">{memory ? <MemoryMarkdown text={memory} /> : <p className="text-sm text-muted-foreground">No memories yet.</p>}</div><Button variant="outline" onClick={() => { setDraft(memory); save.reset(); setEditing(true); }}>Edit</Button></>}
      {count > char_limit && <p className="text-sm text-destructive">Memory over budget. Merge or remove stale notes to bring it under the limit.</p>}
      {save.isError && <p role="alert" className="text-destructive text-sm">Could not save memory. Your edit is still here.</p>}
    </section>
    <section className="space-y-4"><h2 className="font-serif text-2xl">Revisions</h2>
      {revisions.isError ? <p role="alert">Could not load revisions.</p> : revisions.isPending ? <p>Loading revisions…</p> : revisions.data.length === 0 ? <p className="text-sm text-muted-foreground">No revisions yet.</p> : <ul className="divide-y rounded-md border">{revisions.data.map(item => {
        const counts = diffCounts(item.diff);
        return <li key={item.id} className="p-3 space-y-2"><button className="flex w-full items-center gap-3 text-sm text-left rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-primary" aria-expanded={selected === item.id} onClick={() => { setSelected(item.id); revert.reset(); }}><span className="rounded border px-2 py-0.5 text-xs">{item.source}</span><time className="text-muted-foreground" dateTime={new Date(item.created_at).toISOString()}>{relativeTime(item.created_at)}</time><span className="ml-auto font-mono text-xs">+{counts.added} −{counts.removed}</span>{item.over_budget && <span className="text-destructive text-xs">over budget</span>}</button>{item.run_id && <Link className="text-xs underline" to={`/runs/${item.run_id}`}>View run</Link>}</li>;
      })}</ul>}
      {revision && <div className="space-y-3"><MemoryDiff diff={revision.diff} /><Button variant="outline" disabled={revert.isPending || save.isPending} onClick={() => {
        if (confirm("Restore the whole memory file to before this revision? Later edits will be replaced and a revert revision will be recorded.")) revert.mutate(revision.id);
      }}>{revert.isPending && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{revert.isPending ? "Restoring…" : "Revert to before this"}</Button>{revert.isError && <p role="alert" className="text-destructive text-sm">Could not revert memory. Check that the revision still exists and try again.</p>}{revert.isSuccess && <p role="status" className="text-sm text-muted-foreground">Memory restored.</p>}</div>}
    </section>
    <section className="space-y-4"><h2 className="font-serif text-2xl">History</h2><pre className="whitespace-pre-wrap break-words rounded-md border p-4 text-xs font-mono text-muted-foreground">{history || "No runs yet."}</pre></section>
  </div>;
}
