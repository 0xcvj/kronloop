import { useRef, useState } from "react";
import { Loader2Icon } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { relativeTime } from "@/components/MemoryDiff";
import { ipc } from "@/lib/ipc";
import { invalidateAfter } from "@/lib/invalidate";
import { useMemoryNotes } from "@/lib/queries";
import type { Kronbot, MemoryNote, NoteState } from "@/types/relay";
import { MessageLine, SectionHead, TrustLabel, charCount, errorText, useMemoryAction } from "./shared";

/** Mirrors `limits::NOTE_CHARS`; the backend is the one that refuses. */
const NOTE_LIMIT = 500;
const GROUPS: [NoteState, string, string][] = [
  ["pending", "Pending", "No pending notes."],
  ["conflict", "Conflicts", "No conflicts."],
  ["quarantined", "Quarantined", "No quarantined notes."],
];

/** Pending notes, conflicts and quarantined notes; add an owner note. */
export function NotesPart({ bot }: { bot: Kronbot }) {
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);
  const notes = useMemoryNotes(bot.id);
  const action = useMemoryAction(scope, (notes.data ?? []).map(n => n.id).join(","));
  const [draft, setDraft] = useState("");
  const count = charCount(draft);

  function add() {
    void action.run("add", async () => {
      const made = await ipc.memoryAddNote(bot.id, draft);
      await invalidateAfter(qc, "memory-changed");
      setDraft("");
      return `Note added with rank ${made.rank}. State: ${made.state}.`;
    }, { failure: "Could not add the note", flip: true });
  }

  return <div ref={scope} className="space-y-6">
    <section className="space-y-2 max-w-2xl">
      <SectionHead>Add owner note</SectionHead>
      <Textarea aria-label="Owner note" rows={3} value={draft} onChange={event => setDraft(event.target.value)} placeholder="A fact or preference this Kronbot should keep." />
      <div className="flex items-center gap-3">
        <Button disabled={action.pending !== null || !draft.trim()} onClick={add}>{action.pending === "add" && <Loader2Icon className="size-4 motion-safe:animate-spin" />}Add owner note</Button>
        <span className={`text-xs ${count > NOTE_LIMIT ? "text-destructive" : "text-muted-foreground"}`}>{count} / {NOTE_LIMIT}</span>
      </div>
      <MessageLine message={action.message} reduced={action.reduced} />
    </section>
    {notes.isError ? <p role="alert" className="text-sm text-destructive">Could not load notes: {errorText(notes.error)}</p>
      : !notes.data ? <p className="text-sm text-muted-foreground">Loading notes…</p>
      : GROUPS.map(([state, title, empty]) => {
        const items = notes.data.filter(item => item.state === state);
        return <section key={state} className="space-y-2"><SectionHead>{title}</SectionHead>
          {items.length === 0 ? <p className="text-sm text-muted-foreground">{empty}</p>
            : <ul className="divide-y rounded-lg border bg-card">{items.map(item => <NoteRow key={item.id} note={item} />)}</ul>}
        </section>;
      })}
  </div>;
}

function NoteRow({ note }: { note: MemoryNote }) {
  return <li data-flip-row className="px-4 py-3 space-y-1.5">
    <p className="text-sm whitespace-pre-wrap break-words">{note.text}</p>
    <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
      <span>{note.kind}</span><span>by {note.author}</span><TrustLabel trust={note.trust} />
      {note.about && <span className="font-mono">{note.about}</span>}
      <time className="ml-auto" dateTime={new Date(note.created_at).toISOString()}>{relativeTime(note.created_at)}</time>
    </div>
  </li>;
}
