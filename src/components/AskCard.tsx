import { useState } from "react";
import { CheckIcon, Loader2Icon, ShieldAlertIcon, TerminalIcon, XIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { errorText } from "@/components/memory/shared";
import { clock, ruleLabel, ruleWhy, waitMinutes } from "@/lib/ask";
import { useAskDecide, useAskRules } from "@/lib/queries";
import type { AskDecision, AskRequest } from "@/types/relay";

/**
 * Screens 01 and 03: a bot holds an action until the owner answers. The one
 * place to act, so the only orange: the border and the "Waiting for you" caps.
 * The card goes when the request is no longer pending (the caller's list refetches).
 */
export function AskCard({ request, title }: { request: AskRequest; title: string }) {
  const { data: rules } = useAskRules();
  const decide = useAskDecide();
  const [note, setNote] = useState<string | null>(null);

  function answer(decision: AskDecision) {
    setNote(null);
    decide.mutate({ id: request.id, decision }, {
      onSuccess: result => {
        if (result.outcome === "already_decided") setNote("Already answered");
        else if (result.outcome === "not_found") setNote("This request no longer exists");
      },
    });
  }

  // A boxed job's write outside its folders shows the path it wants to write (the
  // card's input for a file tool); a command leaving the box has no folder.
  const folder = request.rule_key === "outside_folders" ? request.input
    : request.rule_key === "outside_box" ? "outside its box"
    : request.cwd;
  const isJob = request.chat_turn_id === null;
  const footer = isJob && request.deadline_at !== null
    ? `If you don't answer by ${clock(request.deadline_at)} (${waitMinutes(request.created_at, request.deadline_at)} min), it's refused and the job goes on without it.`
    : "The bot waits until you answer.";

  return (
    <article aria-label={title} className="rounded-lg border border-accent bg-card px-5 py-4 space-y-3">
      <header className="flex items-center gap-2.5">
        <ShieldAlertIcon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
        <h3 className="flex-1 min-w-0 truncate text-sm font-semibold">{title}</h3>
        <span className="text-[11px] font-bold uppercase tracking-[0.08em] text-accent">Waiting for you</span>
      </header>
      <div className="flex items-center gap-2.5 rounded-md bg-muted px-3 py-2.5">
        <TerminalIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
        <code className="font-mono text-[13px] break-all">{request.input}</code>
      </div>
      <dl className="space-y-1.5 text-[13px]">
        <div data-testid="ask-why" className="flex flex-wrap gap-x-2">
          <dt className="text-muted-foreground">Why it asks</dt>{" "}
          <dd>{ruleWhy(request.rule_key)} · rule: {ruleLabel(request.rule_key, rules)}</dd>
        </div>
        {folder && <div data-testid="ask-folder" className="flex flex-wrap gap-x-2">
          <dt className="text-muted-foreground">Folder</dt>{" "}
          {request.rule_key === "outside_box" ? <dd>{folder}</dd> : <dd className="font-mono text-xs leading-5">{folder}</dd>}
        </div>}
      </dl>
      <div className="flex flex-wrap items-center gap-3 pt-1">
        <p className="flex-1 min-w-48 text-xs text-muted-foreground">{footer}</p>
        <Button variant="outline" disabled={decide.isPending} onClick={() => answer("deny")}>
          {decide.isPending && decide.variables?.decision === "deny" ? <Loader2Icon className="motion-safe:animate-spin" /> : <XIcon aria-hidden="true" />}Deny
        </Button>
        <Button disabled={decide.isPending} onClick={() => answer("allow")}>
          {decide.isPending && decide.variables?.decision === "allow" ? <Loader2Icon className="motion-safe:animate-spin" /> : <CheckIcon aria-hidden="true" />}Allow once
        </Button>
      </div>
      {note && <p role="status" className="text-sm text-muted-foreground">{note}</p>}
      {decide.isError && <p role="alert" className="text-sm text-destructive">Could not send your answer: {errorText(decide.error)}. Try again.</p>}
    </article>
  );
}
