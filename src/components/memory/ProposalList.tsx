import { useRef, useState } from "react";
import { Loader2Icon } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { relativeTime } from "@/components/MemoryDiff";
import { ipc } from "@/lib/ipc";
import { invalidateAfter } from "@/lib/invalidate";
import type { MemoryProposal, ProposalKind } from "@/types/relay";
import { MessageLine, Tag, useMemoryAction } from "./shared";

const KIND_LABEL: Partial<Record<ProposalKind, string>> = {
  held_edit: "Held edit", large_removal: "Large removal", run_over_limits: "Run over limits", identity: "Identity change",
  owner_profile: "Owner profile", shared_change: "Shared change", handoff: "Handoff", schedule: "Schedule", grant: "Grant",
};

type FileChange = { path: string; after: string | null };
function filesOf(payload: unknown): FileChange[] {
  const files = (payload as { files?: unknown } | null)?.files;
  return Array.isArray(files) ? files.filter((f): f is FileChange => !!f && typeof f === "object" && typeof (f as FileChange).path === "string") : [];
}
function field(payload: unknown, key: string): string | null {
  const value = (payload as Record<string, unknown> | null)?.[key];
  return typeof value === "string" ? value : null;
}

/** What the proposal would change, in plain text. */
function ProposalBody({ proposal }: { proposal: MemoryProposal }) {
  const { payload } = proposal;
  const reason = field(payload, "reason");
  if (proposal.kind === "owner_profile" || proposal.kind === "identity") {
    const text = field(payload, proposal.kind === "identity" ? "instructions" : "text") ?? "";
    const append = field(payload, "mode") === "append";
    return <div className="space-y-1.5"><p className="text-xs text-muted-foreground">{append ? "Adds to the end:" : "Replaces the whole text with:"}</p><pre className="max-h-64 overflow-auto whitespace-pre-wrap break-words rounded-md border bg-card p-3 text-xs font-mono">{text}</pre></div>;
  }
  const files = filesOf(payload);
  return <div className="space-y-2">
    {reason && <p className="text-xs text-muted-foreground">{reason}</p>}
    {files.length === 0 ? <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-words rounded-md border bg-card p-3 text-xs font-mono">{JSON.stringify(payload, null, 2)}</pre>
      : files.map(file => <div key={file.path} className="space-y-1">
        <p className="font-mono text-xs">{file.path}{file.after === null && <span className="text-muted-foreground"> (removed to the archive)</span>}</p>
        {file.after !== null && <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-words rounded-md border bg-card p-3 text-xs font-mono">{file.after}</pre>}
      </div>)}
  </div>;
}

type Current = { label: string; text: string | null };
type Settled = { proposal: MemoryProposal; current: Current[] };

/** The text as it is now, read back from the backend, for a superseded proposal. */
async function currentTexts(proposal: MemoryProposal): Promise<Current[]> {
  if (proposal.kind === "owner_profile") return [{ label: "Owner profile", text: (await ipc.ownerProfileGet()).text }];
  if (proposal.kind === "identity" && proposal.bot_id) return [{ label: "Instructions", text: (await ipc.getKronbot(proposal.bot_id)).instructions }];
  const bot = proposal.bot_id;
  const paths = filesOf(proposal.payload).map(file => file.path);
  return Promise.all(paths.map(async path => ({ label: path, text: bot ? await ipc.memoryGetEntity(bot, path).then(file => file.text, () => null) : null })));
}

/** The backend's refusal of a stale approve: a validation error on field `superseded`. */
function isSuperseded(error: unknown): boolean {
  return !!error && typeof error === "object" && (error as { field?: unknown }).field === "superseded";
}

/**
 * Proposals held for the owner, with Approve and Reject. The row leaves on a
 * decision and the list closes the gap. A stale proposal is refused as
 * `superseded`: nothing was written, and the current text is shown with it.
 */
export function ProposalList({ proposals, emptyText }: { proposals: MemoryProposal[]; emptyText: string }) {
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);
  const action = useMemoryAction(scope, proposals.map(p => p.id).join(","));
  const [settled, setSettled] = useState<Settled[]>([]);

  async function refresh(kind: ProposalKind) {
    await invalidateAfter(qc, "memory-review-changed");
    if (kind === "owner_profile") await invalidateAfter(qc, "owner-profile-changed");
    if (kind === "identity") await invalidateAfter(qc, "kronbot-saved");
  }

  function approve(proposal: MemoryProposal, row: Element | null) {
    void action.run(`approve:${proposal.id}`, async () => {
      let after: MemoryProposal;
      try {
        after = await ipc.memoryApproveProposal(proposal.id);
      } catch (error: unknown) {
        if (!isSuperseded(error)) throw error;
        const current = await currentTexts(proposal);
        await refresh(proposal.kind);
        setSettled(list => [{ proposal, current }, ...list.filter(item => item.proposal.id !== proposal.id)]);
        return "";
      }
      await refresh(after.kind);
      return after.state === "approved" ? "Approved. The change is applied as your edit." : `The proposal is ${after.state}.`;
    }, { failure: "Could not approve", leave: row });
  }

  function reject(proposal: MemoryProposal, row: Element | null) {
    void action.run(`reject:${proposal.id}`, async () => {
      const after = await ipc.memoryRejectProposal(proposal.id);
      await refresh(after.kind);
      return after.state === "rejected" ? "Rejected. Nothing was written." : `The proposal is ${after.state}.`;
    }, { failure: "Could not reject", leave: row });
  }

  return <div ref={scope} className="space-y-3">
    <MessageLine message={action.message} reduced={action.reduced} />
    {settled.map(({ proposal, current }) => <section key={proposal.id} aria-label="Superseded proposal" className="rounded-lg border bg-card p-4 space-y-2">
      <div className="flex items-center gap-2 text-sm"><Tag>superseded</Tag><span>{KIND_LABEL[proposal.kind] ?? proposal.kind}</span></div>
      <p className="text-sm text-muted-foreground">Superseded: this changed since the proposal was made. Nothing was written. The current text:</p>
      {current.map(item => <div key={item.label} className="space-y-1"><p className="font-mono text-xs">{item.label}</p>
        {item.text === null ? <p className="text-sm text-muted-foreground">The file does not exist now.</p> : <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-words rounded-md border p-3 text-xs font-mono">{item.text}</pre>}
      </div>)}
      <Button variant="ghost" size="sm" onClick={() => setSettled(list => list.filter(item => item.proposal.id !== proposal.id))}>Dismiss</Button>
    </section>)}
    {proposals.length === 0 ? <p className="text-sm text-muted-foreground">{emptyText}</p>
      : <ul className="space-y-3">{proposals.map(proposal => <ProposalRow key={proposal.id} proposal={proposal} pending={action.pending} onApprove={approve} onReject={reject} />)}</ul>}
  </div>;
}

function ProposalRow({ proposal, pending, onApprove, onReject }: {
  proposal: MemoryProposal; pending: string | null;
  onApprove: (p: MemoryProposal, row: Element | null) => void; onReject: (p: MemoryProposal, row: Element | null) => void;
}) {
  const row = useRef<HTMLLIElement>(null);
  return <li ref={row} data-flip-row className="rounded-lg border bg-card p-4 space-y-3">
    <div className="flex items-center gap-2 text-sm"><Tag title="Put back and kept for your decision. Nothing is dropped.">held for you</Tag><span className="font-medium">{KIND_LABEL[proposal.kind] ?? proposal.kind}</span>
      <time className="ml-auto text-xs text-muted-foreground" dateTime={new Date(proposal.created_at).toISOString()}>{relativeTime(proposal.created_at)}</time></div>
    <ProposalBody proposal={proposal} />
    <div className="flex gap-2">
      <Button variant="outline" disabled={pending !== null} onClick={() => onApprove(proposal, row.current)}>{pending === `approve:${proposal.id}` && <Loader2Icon className="size-4 motion-safe:animate-spin" />}Approve</Button>
      <Button variant="ghost" disabled={pending !== null} onClick={() => onReject(proposal, row.current)}>{pending === `reject:${proposal.id}` && <Loader2Icon className="size-4 motion-safe:animate-spin" />}Reject</Button>
    </div>
  </li>;
}
