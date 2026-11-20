import { useRef, useState } from "react";
import { Loader2Icon } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { MemoryDiff, relativeTime } from "@/components/MemoryDiff";
import { ipc } from "@/lib/ipc";
import { invalidateAfter } from "@/lib/invalidate";
import { useMemoryReview } from "@/lib/queries";
import type { Kronbot, MemoryRevisionRow } from "@/types/relay";
import { RevisionFlags } from "./ChangesPart";
import { ProposalList } from "./ProposalList";
import { MessageLine, SectionHead, errorText, useMemoryAction } from "./shared";

/**
 * Hosts in the added lines of a diff, read the way the `new-host` rule reads
 * them (crates/kronloop-core/src/memory/shape.rs `hosts_in`): every part of a
 * URL's authority split at `@` and `\`, port removed, lower case, no trailing dot.
 * The backend has no list of first-seen hosts, so the Review part reads them
 * from the flagged revisions; `memory_clear_host` says whether one is now known.
 */
export function hostsInDiff(diff: string): string[] {
  const out: string[] = [];
  for (const line of diff.split("\n")) {
    if (!line.startsWith("+") || line.startsWith("+++")) continue;
    for (const token of line.slice(1).toLowerCase().split(/[\s<>"'`()[\]{},;|]+/)) {
      const at = token.indexOf("://");
      if (at < 0) continue;
      const authority = token.slice(at + 3).split(/[/?#]/)[0] ?? "";
      for (const part of authority.split(/[@\\]/).filter(Boolean)) {
        const host = (part.split(":")[0] ?? "").replace(/\.+$/, "");
        if (host && !out.includes(host)) out.push(host);
      }
    }
  }
  return out;
}

/** Everything waiting for the owner: proposals (held edits included), suspect and external revisions, first-seen hosts. */
export function ReviewPart({ bot }: { bot: Kronbot }) {
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);
  const review = useMemoryReview(bot.id);
  const revisions = review.data?.revisions ?? [];
  const action = useMemoryAction(scope, revisions.map(row => row.id).join(","));
  // Hosts the backend confirmed as known; the flagged revision still shows them in its diff.
  const [known, setKnown] = useState<string[]>([]);

  function trust(row: MemoryRevisionRow, el: Element | null) {
    void action.run(`trust:${row.id}`, async () => {
      const after = await ipc.memoryTrustRevision(bot.id, row.id);
      await invalidateAfter(qc, "memory-review-changed");
      return after.trust_cleared_at !== null ? `Trusted. The label on ${after.file} is cleared.` : `The label on ${after.file} is still set.`;
    }, { failure: "Could not trust", leave: el });
  }

  function clearHost(host: string) {
    void action.run(`host:${host}`, async () => {
      const isKnown = await ipc.memoryClearHost(bot.id, host);
      await invalidateAfter(qc, "memory-review-changed");
      if (!isKnown) throw { message: `${host} is still not a known host` };
      setKnown(list => [...list, host]);
      return `${host} is now a known host for ${bot.name}.`;
    }, { failure: "Could not clear the host" });
  }

  if (review.isError) return <p role="alert" className="text-sm text-destructive">Could not load the review list: {errorText(review.error)}</p>;
  if (!review.data) return <p className="text-sm text-muted-foreground">Loading review…</p>;
  const hosts = Array.from(new Map(revisions.filter(row => row.suspect.includes("new-host"))
    .flatMap(row => hostsInDiff(row.diff).map(host => [host, row.file] as const))).entries())
    .filter(([host]) => !known.includes(host));

  return <div ref={scope} className="space-y-8">
    <section className="space-y-3">
      <SectionHead>Held for you</SectionHead>
      <ProposalList proposals={review.data.proposals} emptyText="Nothing is held for you." />
    </section>
    <section className="space-y-3">
      <SectionHead>Suspect and external</SectionHead>
      <MessageLine message={action.message} reduced={action.reduced} />
      {revisions.length === 0 ? <p className="text-sm text-muted-foreground">No labelled changes wait for you.</p>
        : <ul className="space-y-3">{revisions.map(row => <RevisionRow key={row.id} row={row} pending={action.pending} onTrust={trust} />)}</ul>}
    </section>
    {hosts.length > 0 && <section className="space-y-3">
      <SectionHead>First-seen hosts</SectionHead>
      <ul className="divide-y rounded-lg border bg-card">{hosts.map(([host, file]) => <li key={host} className="px-4 py-3 flex items-center gap-3 text-sm">
        <span className="font-mono">{host}</span><span className="text-xs text-muted-foreground">in {file}</span>
        <Button className="ml-auto" variant="outline" size="sm" aria-label={`Clear host ${host}`} disabled={action.pending !== null} onClick={() => clearHost(host)}>{action.pending === `host:${host}` && <Loader2Icon className="size-4 motion-safe:animate-spin" />}Clear host</Button>
      </li>)}</ul>
      <p className="text-xs text-muted-foreground">Clearing a host makes it known for this Kronbot, so the new-host rule stops flagging it.</p>
    </section>}
  </div>;
}

function RevisionRow({ row, pending, onTrust }: { row: MemoryRevisionRow; pending: string | null; onTrust: (row: MemoryRevisionRow, el: Element | null) => void }) {
  const el = useRef<HTMLLIElement>(null);
  return <li ref={el} data-flip-row className="rounded-lg border bg-card p-4 space-y-2">
    <div className="flex items-center gap-3 text-sm"><span className="font-mono text-xs">{row.file}</span><span className="text-xs text-muted-foreground">by {row.author}</span>
      <time className="ml-auto text-xs text-muted-foreground" dateTime={new Date(row.created_at).toISOString()}>{relativeTime(row.created_at)}</time></div>
    <RevisionFlags row={row} />
    <MemoryDiff diff={row.diff} />
    <Button variant="outline" disabled={pending !== null} onClick={() => onTrust(row, el.current)}>{pending === `trust:${row.id}` && <Loader2Icon className="size-4 motion-safe:animate-spin" />}Trust</Button>
  </li>;
}
