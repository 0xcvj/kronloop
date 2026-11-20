import { useRef, useState } from "react";
import { Loader2Icon } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { ipc } from "@/lib/ipc";
import { invalidateAfter } from "@/lib/invalidate";
import { memoryKeys, useMemoryEntities, useMemoryEntity, useMemoryRelated } from "@/lib/queries";
import type { Kronbot, MemoryEntity, MemoryKind } from "@/types/relay";
import { MessageLine, SectionHead, Tag, TrustLabel, errorText, useMemoryAction } from "./shared";

const KINDS: [MemoryKind, string][] = [
  ["project", "Projects"], ["decision", "Decisions"], ["fact", "Facts"], ["person", "People"], ["skill", "Skills"], ["playbook", "Playbook"],
];

/** Files by kind with status, score, links and backlinks; open one, edit and save it as the owner. */
export function KnowsPart({ bot }: { bot: Kronbot }) {
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);
  const action = useMemoryAction(scope);
  const entities = useMemoryEntities(bot.id);
  const [open, setOpen] = useState<string>();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const file = useMemoryEntity(bot.id, open);
  const openEntity = entities.data?.find(item => item.path === open) ?? file.data?.entity ?? undefined;
  const related = useMemoryRelated(bot.id, openEntity?.id);

  function openFile(item: MemoryEntity) {
    void action.run(`open:${item.path}`, async () => {
      await qc.fetchQuery({ queryKey: memoryKeys.entity(bot.id, item.path), queryFn: () => ipc.memoryGetEntity(bot.id, item.path) });
      setOpen(item.path);
      setEditing(false);
      return "";
    }, { failure: "Could not open the file" });
  }

  function save() {
    if (!open) return;
    void action.run("save", async () => {
      const saved = await ipc.memorySaveEntity(bot.id, open, draft);
      await invalidateAfter(qc, "memory-changed");
      setEditing(false);
      const parts = ["Saved as your edit."];
      if (saved.held.length) parts.push(`Held for you: ${saved.held.join(", ")}.`);
      if (saved.flags.length) parts.push(`Flags: ${saved.flags.map(flag => flag.path ? `${flag.flag} (${flag.path})` : flag.flag).join(", ")}.`);
      return parts.join(" ");
    }, { failure: "Could not save" });
  }

  if (entities.isError) return <p role="alert" className="text-sm text-destructive">Could not load the files: {errorText(entities.error)}</p>;
  if (!entities.data) return <p className="text-sm text-muted-foreground">Loading files…</p>;
  const outgoing = related.data?.items.filter(item => item.direction === "outgoing") ?? [];
  const backlinks = related.data?.items.filter(item => item.direction === "backlink") ?? [];

  return <div ref={scope} className="grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)]">
    <section className="space-y-4">
      {entities.data.length === 0 && <p className="text-sm text-muted-foreground">No knowledge files yet.</p>}
      {KINDS.map(([kind, label]) => {
        const items = entities.data.filter(item => item.kind === kind);
        if (!items.length) return null;
        return <div key={kind} className="space-y-2"><SectionHead>{label}</SectionHead>
          <ul className="divide-y rounded-lg border bg-card">{items.map(item => <li key={item.id} className={`px-4 py-3 space-y-1 ${item.path === open ? "bg-muted/60" : ""}`}>
            <button type="button" aria-label={`Open ${item.title}`} className="flex w-full items-center gap-3 text-left text-sm rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-primary" disabled={action.pending !== null} onClick={() => openFile(item)}>
              <span className="font-medium">{item.title}</span>
              <span className="text-xs text-muted-foreground">{item.status}</span>
              <span className="ml-auto font-mono text-xs text-muted-foreground" title="Score">{item.score.toFixed(2)}</span>
            </button>
            <div className="flex flex-wrap items-center gap-2"><span className="font-mono text-xs text-muted-foreground">{item.path}</span><TrustLabel trust={item.source_trust} />{item.pinned && <Tag>pinned</Tag>}{item.override && <Tag title="Changed an owner rule or an owner-written line.">override</Tag>}{item.conflict && <Tag tone="error" title="Two edits disagree; see Notes.">conflict</Tag>}</div>
          </li>)}</ul>
        </div>;
      })}
    </section>
    <section className="space-y-3">
      <MessageLine message={action.message} reduced={action.reduced} />
      {open && file.data && <>
        <p className="font-mono text-xs text-muted-foreground">{file.data.path}</p>
        {editing ? <>
          <Textarea aria-label="File text" rows={16} className="font-mono" value={draft} onChange={event => setDraft(event.target.value)} />
          <div className="flex gap-2">
            <Button disabled={action.pending !== null} onClick={save}>{action.pending === "save" && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{action.pending === "save" ? "Saving…" : "Save"}</Button>
            <Button variant="outline" disabled={action.pending !== null} onClick={() => { setEditing(false); action.clear(); }}>Cancel</Button>
          </div>
        </> : <>
          <pre className="whitespace-pre-wrap break-words rounded-md border bg-card p-4 text-xs font-mono">{file.data.text}</pre>
          <Button variant="outline" onClick={() => { setDraft(file.data!.text); action.clear(); setEditing(true); }}>Edit</Button>
        </>}
        {related.isError && <p className="text-sm text-muted-foreground">Links could not be loaded: {errorText(related.error)}</p>}
        {related.data && <div className="grid grid-cols-2 gap-4">
          <LinkList title="Links" items={outgoing.map(item => ({ id: item.id, title: item.title, dangling: item.dangling }))} />
          <LinkList title="Backlinks" items={backlinks.map(item => ({ id: item.id, title: item.title, dangling: item.dangling }))} />
        </div>}
      </>}
    </section>
  </div>;
}

function LinkList({ title, items }: { title: string; items: { id: string; title: string | null; dangling: boolean }[] }) {
  return <div className="space-y-1.5"><SectionHead>{title}</SectionHead>
    {items.length === 0 ? <p className="text-sm text-muted-foreground">None.</p>
      : <ul className="space-y-1 text-sm">{items.map(item => <li key={item.id}>{item.title ?? item.id}{item.dangling && <span className="text-muted-foreground"> (missing)</span>}</li>)}</ul>}
  </div>;
}
