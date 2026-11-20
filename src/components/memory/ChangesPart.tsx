import { useRef, useState } from "react";
import { Link } from "react-router-dom";
import { Loader2Icon } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { MemoryDiff, diffCounts, relativeTime } from "@/components/MemoryDiff";
import { ipc } from "@/lib/ipc";
import { invalidateAfter } from "@/lib/invalidate";
import { useMemoryRevisions } from "@/lib/queries";
import type { Kronbot, MemoryRevisionRow } from "@/types/relay";
import { MessageLine, Tag, TrustLabel, errorText, useMemoryAction } from "./shared";

/** A revision still carries a label the owner can clear. */
export function needsTrust(row: MemoryRevisionRow): boolean {
  return row.trust_cleared_at === null && (row.suspect.length > 0 || row.source_trust === "exposed" || row.source_trust === "external");
}

/** The flags of a revision, as tags: suspect (with rule ids), override, over limit, orphaned, trusted. */
export function RevisionFlags({ row }: { row: MemoryRevisionRow }) {
  return <div className="flex flex-wrap items-center gap-2">
    <TrustLabel trust={row.source_trust} />
    {row.suspect.length > 0 && <Tag tone={row.trust_cleared_at ? "muted" : "error"} title="A rule fired on this text. It is listed for you and never dropped.">{`suspect: ${row.suspect.join(", ")}`}</Tag>}
    {row.override && <Tag title="Changed an owner rule or an owner-written line.">override</Tag>}
    {row.over_limit && <Tag tone="error">over limit</Tag>}
    {row.orphaned && <Tag>orphaned</Tag>}
    {row.trust_cleared_at !== null && <Tag title="You cleared the label.">trusted</Tag>}
  </div>;
}

/** Revisions with author, trust label and flags; Revert and Trust this. */
export function ChangesPart({ bot }: { bot: Kronbot }) {
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);
  const revisions = useMemoryRevisions(bot.id);
  const action = useMemoryAction(scope, (revisions.data ?? []).map(row => row.id).join(","));
  const [selected, setSelected] = useState<string>();
  const rows = revisions.data ?? [];
  const current = rows.find(row => row.id === selected);

  function revert(row: MemoryRevisionRow) {
    if (!confirm(`Revert ${row.file} to before this revision? Later edits to this file are replaced and a revert revision is recorded.`)) return;
    void action.run("revert", async () => {
      const made = await ipc.memoryRevertRevision(bot.id, row.id);
      await invalidateAfter(qc, "memory-review-changed");
      return `Reverted ${made.file}. A new revision was recorded.`;
    }, { failure: "Could not revert", flip: true });
  }

  function trust(row: MemoryRevisionRow) {
    void action.run("trust", async () => {
      const after = await ipc.memoryTrustRevision(bot.id, row.id);
      await invalidateAfter(qc, "memory-review-changed");
      return after.trust_cleared_at !== null ? `Trusted. The label on ${after.file} is cleared.` : `The label on ${after.file} is still set.`;
    }, { failure: "Could not trust this revision" });
  }

  if (revisions.isError) return <p role="alert" className="text-sm text-destructive">Could not load revisions: {errorText(revisions.error)}</p>;
  if (!revisions.data) return <p className="text-sm text-muted-foreground">Loading revisions…</p>;
  return <div ref={scope} className="grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1.15fr)_minmax(0,1fr)]">
    <section>
      {rows.length === 0 ? <p className="text-sm text-muted-foreground">No revisions yet.</p>
        : <ul className="divide-y rounded-lg border bg-card">{rows.map(row => {
          const counts = diffCounts(row.diff);
          return <li key={row.id} data-flip-row className={`px-4 py-3 space-y-1.5 ${row.id === selected ? "bg-muted/60" : ""}`}>
            <button type="button" className="flex w-full items-center gap-3 text-left text-sm rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-primary" aria-expanded={row.id === selected} onClick={() => { setSelected(row.id); action.clear(); }}>
              <span className="inline-flex h-5 items-center rounded border px-1.5 text-[11px] font-semibold uppercase tracking-wide text-muted-foreground">{row.source}</span>
              <span className="font-mono text-xs">{row.file}</span>
              <span className="text-xs text-muted-foreground">by {row.author}</span>
              <time className="text-xs text-muted-foreground" dateTime={new Date(row.created_at).toISOString()}>{relativeTime(row.created_at)}</time>
              <span className="ml-auto font-mono text-xs">+{counts.added} −{counts.removed}</span>
            </button>
            <RevisionFlags row={row} />
            {row.run_id && <Link className="text-xs underline" to={`/runs/${row.run_id}`}>View run</Link>}
          </li>;
        })}</ul>}
    </section>
    <section className="space-y-3">
      {current && <>
        <MemoryDiff diff={current.diff} />
        <div className="flex gap-2">
          <Button variant="outline" disabled={action.pending !== null} onClick={() => revert(current)}>{action.pending === "revert" && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{action.pending === "revert" ? "Reverting…" : "Revert"}</Button>
          {needsTrust(current) && <Button variant="outline" disabled={action.pending !== null} onClick={() => trust(current)}>{action.pending === "trust" && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{action.pending === "trust" ? "Trusting…" : "Trust this"}</Button>}
        </div>
      </>}
      <MessageLine message={action.message} reduced={action.reduced} />
    </section>
  </div>;
}
