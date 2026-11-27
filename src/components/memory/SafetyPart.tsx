import { useRef, useState } from "react";
import { Loader2Icon } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Segmented } from "@/components/RuntimeFields";
import { ipc } from "@/lib/ipc";
import { invalidateAfter } from "@/lib/invalidate";
import { useKronbot, useMemoryHealth } from "@/lib/queries";
import type { Kronbot, MemoryRestoreResult, TrustPolicyName } from "@/types/relay";
import { MessageLine, SectionHead, dateTime, errorText, useMemoryAction } from "./shared";

/** Start of the health line of a put-back whose retries stopped (core `PUT_BACK_FAILED_PREFIX`). */
const PUT_BACK_FAILED = "put-back failed";

const TRUST_OPTIONS: { value: TrustPolicyName; label: string; detail: string }[] = [
  { value: "standard", label: "Standard", detail: "Skill and playbook edits go live; held when the instruction check fires or the run read web content" },
  { value: "strict", label: "Strict", detail: "Skill, playbook and instruction edits wait for your review" },
];

/** "Edits by this bot" (trust policy), put-backs that stopped retrying, quarantine and release, restore to a time (with undo), the legacy block, downgrade. */
export function SafetyPart({ bot: initial, onNotice }: { bot: Kronbot; onNotice?: (text: string) => void }) {
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);
  const action = useMemoryAction(scope);
  // The bot as stored: the quarantine state is read back after every action.
  const bot = useKronbot(initial.id).data ?? initial;
  const health = useMemoryHealth(bot.id);
  const mine = health.data?.find(item => item.bot_id === bot.id);
  const [reason, setReason] = useState("");
  const [stopJobs, setStopJobs] = useState(false);
  const [restoreTo, setRestoreTo] = useState("");
  const [undoAt, setUndoAt] = useState<string | null>(null);

  async function refresh() {
    await Promise.all([invalidateAfter(qc, "kronbot-saved"), invalidateAfter(qc, "memory-changed")]);
  }

  function quarantine() {
    if (!confirm(`Quarantine ${bot.name}'s memory? Runs stop loading and writing it until you release it.${stopJobs ? " Its jobs are stopped too." : ""}`)) return;
    void action.run("quarantine", async () => {
      const after = await ipc.memoryQuarantine(bot.id, reason.trim() || null, stopJobs);
      await refresh();
      setReason(""); setStopJobs(false);
      return `Quarantined. Reason: ${after.quarantine_reason ?? "none given"}.`;
    }, { failure: "Could not quarantine" });
  }

  function release() {
    void action.run("release", async () => {
      const after = await ipc.memoryRelease(bot.id);
      await refresh();
      return after.quarantined_at == null ? `Released. ${after.name} loads and writes its memory again.` : `${after.name} is still quarantined.`;
    }, { failure: "Could not release" });
  }

  function restore(at: string, undo: boolean) {
    const when = new Date(at).toLocaleString();
    if (!confirm(undo ? `Undo the restore? Memory goes back to how it was at ${when}.` : `Restore ${bot.name}'s memory to ${when}? Later changes are archived, not deleted, and you can undo this.`)) return;
    void action.run(undo ? "undo" : "restore", async () => {
      const result: MemoryRestoreResult = await ipc.memoryRestoreAt(bot.id, at);
      await refresh();
      setUndoAt(result.undo_at);
      const count = result.report.restored.length;
      return `${undo ? "Restore undone." : `Restored to ${new Date(result.at).toLocaleString()}.`} ${count} ${count === 1 ? "file" : "files"} restored.`;
    }, { failure: undo ? "Could not undo the restore" : "Could not restore" });
  }

  function setTrustPolicy(policy: TrustPolicyName) {
    if (action.pending !== null) return;
    void action.run("trust", async () => {
      const after = await ipc.memorySetTrustPolicy(bot.id, policy);
      await invalidateAfter(qc, "memory-changed");
      toast.success(after.trust_policy === "strict" ? `${bot.name}'s edits now wait for your review.` : `${bot.name}'s skill and playbook edits now go live.`);
      return "";
    }, { failure: "Could not change the setting" });
  }

  function dismissLegacy() {
    void action.run("legacy", async () => {
      const after = await ipc.memoryDismissLegacy(bot.id);
      await refresh();
      return after.legacy_block ? "The legacy block is still loaded." : "Legacy block dismissed. Runs no longer load the old MEMORY.md.";
    }, { failure: "Could not dismiss the legacy block" });
  }

  function downgrade() {
    if (!confirm(`Downgrade ${bot.name} to a single MEMORY.md? The knowledge files are kept in an archive and you can upgrade again.`)) return;
    void action.run("downgrade", async () => {
      const after = await ipc.memoryDowngrade(bot.id);
      const text = `Memory downgraded to layout ${after.memory_layout}.`;
      onNotice?.(text);
      await refresh();
      return text;
    }, { failure: "Could not downgrade" });
  }

  // Put-backs whose retries stopped (health lines from the backend).
  const putBackLines = (mine?.lines ?? []).filter(line => line.startsWith(PUT_BACK_FAILED));

  function tryPutBackAgain() {
    void action.run("recover", async () => {
      const out = await ipc.memoryRecover(bot.id);
      await refresh();
      const files = out.flatMap(row => row.put_back);
      return files.length ? `Put back: ${files.join(", ")}.` : "Nothing was waiting to be put back.";
    }, { failure: "Could not put back" });
  }

  const busy = action.pending !== null;
  const spin = (key: string) => action.pending === key && <Loader2Icon className="size-4 motion-safe:animate-spin" />;
  return <div ref={scope} className="space-y-8 max-w-2xl">
    <MessageLine message={action.message} reduced={action.reduced} />
    {putBackLines.length > 0 && <section className="space-y-3">
      <SectionHead>Put back</SectionHead>
      {putBackLines.map(line => <p key={line} className="text-sm text-destructive">{line}</p>)}
      <Button variant="outline" disabled={busy} onClick={tryPutBackAgain}>{spin("recover")}Try again</Button>
    </section>}
    <section className="space-y-3">
      <SectionHead>Edits by this bot</SectionHead>
      {health.isError ? <p className="text-sm text-destructive">Could not read the setting: {errorText(health.error)}</p>
        : !mine ? <p className="text-sm text-muted-foreground">Loading…</p>
        : <div className="space-y-2">
          <Segmented label="Edits by this bot" value={mine.trust_policy} options={TRUST_OPTIONS} onSelect={setTrustPolicy} />
          <p className="text-[12.5px] text-muted-foreground">{TRUST_OPTIONS.find(option => option.value === mine.trust_policy)?.detail}</p>
        </div>}
    </section>
    <section className="space-y-3">
      <SectionHead>Quarantine</SectionHead>
      {bot.quarantined_at != null ? <>
        <p className="text-sm">Quarantined since {dateTime(bot.quarantined_at)}. Reason: {bot.quarantine_reason ?? "none given"}.</p>
        <p className="text-sm text-muted-foreground">Runs do not load or write this memory until you release it.</p>
        <Button variant="outline" disabled={busy} onClick={release}>{spin("release")}Release</Button>
      </> : <>
        <p className="text-sm text-muted-foreground">Stops runs from loading or writing this memory until you release it.</p>
        <div className="space-y-2"><Label htmlFor="safety-reason">Reason</Label><Input id="safety-reason" value={reason} onChange={event => setReason(event.target.value)} placeholder="Optional" /></div>
        <label className="flex items-center gap-2 text-sm"><input type="checkbox" checked={stopJobs} onChange={event => setStopJobs(event.target.checked)} />Also stop this bot's jobs</label>
        <Button variant="destructive" disabled={busy} onClick={quarantine}>{spin("quarantine")}Quarantine</Button>
      </>}
    </section>
    <section className="space-y-3">
      <SectionHead>Restore to a time</SectionHead>
      <p className="text-sm text-muted-foreground">Puts every file back as it was at that time. Later changes are archived, not deleted.</p>
      <div className="flex items-end gap-2">
        <div className="space-y-2"><Label htmlFor="safety-restore">Restore to</Label><Input id="safety-restore" type="datetime-local" value={restoreTo} onChange={event => setRestoreTo(event.target.value)} /></div>
        <Button variant="outline" disabled={busy || !restoreTo} onClick={() => restore(new Date(restoreTo).toISOString(), false)}>{spin("restore")}Restore</Button>
      </div>
      {undoAt && <div className="flex items-center gap-3"><span className="text-sm text-muted-foreground">Undo point: {new Date(undoAt).toLocaleString()}</span>
        <Button variant="ghost" disabled={busy} onClick={() => restore(undoAt, true)}>{spin("undo")}Undo this restore</Button></div>}
    </section>
    <section className="space-y-3">
      <SectionHead>Legacy block</SectionHead>
      {health.isError ? <p className="text-sm text-destructive">Could not read the memory health: {errorText(health.error)}</p>
        : !mine ? <p className="text-sm text-muted-foreground">Loading…</p>
        : mine.legacy_block ? <>
          <p className="text-sm">Runs still load the old MEMORY.md as a legacy block, next to the knowledge files.</p>
          <Button variant="outline" disabled={busy} onClick={dismissLegacy}>{spin("legacy")}Dismiss legacy block</Button>
        </> : <p className="text-sm text-muted-foreground">No legacy block is loaded.</p>}
    </section>
    <section className="space-y-3">
      <SectionHead>Downgrade</SectionHead>
      <p className="text-sm text-muted-foreground">Goes back to a single MEMORY.md. The knowledge files are archived.</p>
      <Button variant="outline" disabled={busy} onClick={downgrade}>{spin("downgrade")}Downgrade</Button>
    </section>
  </div>;
}
