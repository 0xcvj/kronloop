import { useRef, useState } from "react";
import { Loader2Icon } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { ipc, type NotifierChannel } from "@/lib/ipc";
import { invalidateAfter } from "@/lib/invalidate";
import { useMemoryNotifier, useMemoryProposals, useOwnerProfile } from "@/lib/queries";
import { Segmented } from "@/components/RuntimeFields";
import { ProposalList } from "@/components/memory/ProposalList";
import { MessageLine, SectionHead, charCount, errorText, useMemoryAction } from "@/components/memory/shared";

/** The owner profile every Kronbot loads, and the bots' proposals for it. */
export default function Owner() {
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);
  const action = useMemoryAction(scope);
  const profile = useOwnerProfile();
  const proposals = useMemoryProposals(null);
  // null = show the stored text; a string = the owner's unsaved draft.
  const [draft, setDraft] = useState<string | null>(null);
  const value = draft ?? profile.data?.text ?? "";
  const limit = profile.data?.limit ?? 1500;
  const count = charCount(value);

  function save() {
    void action.run("save", async () => {
      await ipc.ownerProfileSave(value);
      await invalidateAfter(qc, "owner-profile-changed");
      setDraft(null);
      return "Saved. Every Kronbot loads it from its next run.";
    }, { failure: "Could not save the profile" });
  }

  return <div ref={scope} className="max-w-3xl space-y-8">
    <div>
      <h1 className="font-serif text-[32px] font-semibold leading-tight">Owner</h1>
      <p className="mt-1.5 text-sm text-muted-foreground">Every Kronbot loads this profile at the start of every run.</p>
    </div>
    <section className="space-y-3">
      <Label htmlFor="owner-profile">Owner profile</Label>
      {profile.isError ? <p role="alert" className="text-sm text-destructive">Could not load the profile: {errorText(profile.error)}</p>
        : !profile.data ? <p className="text-sm text-muted-foreground">Loading…</p>
        : <>
          <Textarea id="owner-profile" aria-label="Owner profile" rows={12} value={value} onChange={event => setDraft(event.target.value)} placeholder="Who you are, how you work, what every Kronbot should know about you." />
          <p className={`text-xs ${count > limit ? "text-destructive" : "text-muted-foreground"}`}>{count} / {limit} characters</p>
          <div className="flex gap-2">
            <Button disabled={action.pending !== null || draft === null} onClick={save}>{action.pending === "save" && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{action.pending === "save" ? "Saving…" : "Save profile"}</Button>
            {draft !== null && <Button variant="outline" disabled={action.pending !== null} onClick={() => { setDraft(null); action.clear(); }}>Discard changes</Button>}
          </div>
          <MessageLine message={action.message} reduced={action.reduced} />
        </>}
    </section>
    <AlertsSection />
    <section className="space-y-3">
      <SectionHead>Proposals for the profile</SectionHead>
      {proposals.isError ? <p role="alert" className="text-sm text-destructive">Could not load proposals: {errorText(proposals.error)}</p>
        : !proposals.data ? <p className="text-sm text-muted-foreground">Loading…</p>
        : <ProposalList proposals={proposals.data.filter(item => item.kind === "owner_profile")} emptyText="No Kronbot has proposed a change to your profile." />}
    </section>
  </div>;
}

/** Where memory alerts go (three failed sleeps, a quarantine, an overdue sleep), and a test. */
function AlertsSection() {
  const qc = useQueryClient();
  const scope = useRef<HTMLElement>(null);
  const action = useMemoryAction(scope);
  const notifier = useMemoryNotifier();
  const channel = notifier.data?.notifier;

  function choose(next: NotifierChannel) {
    void action.run("notifier", async () => {
      await ipc.memorySetNotifier(next);
      await invalidateAfter(qc, "notifier-changed");
      return next === "desktop" ? "Alerts now show as a desktop notification." : "Alerts are off. The status bar still shows them.";
    }, { failure: "Could not change alerts" });
  }

  function sendTest() {
    void action.run("notify-test", async () => {
      await ipc.memoryNotifyTest();
      return "Test alert sent. If you did not see it, check your system's notification settings.";
    }, { failure: "Could not send the test alert" });
  }

  return <section ref={scope} className="space-y-3">
    <SectionHead>Alerts</SectionHead>
    <p className="text-sm text-muted-foreground">When a Kronbot's memory needs you, at most once a day per bot. The status bar shows it either way.</p>
    {notifier.isError ? <p role="alert" className="text-sm text-destructive">Could not load the alert setting: {errorText(notifier.error)}</p>
      : !channel ? <p className="text-sm text-muted-foreground">Loading…</p>
      : <>
        <div className="max-w-sm">
          <Segmented label="Alerts" value={channel} onSelect={choose}
            options={[{ value: "none", label: "Off" }, { value: "desktop", label: "Desktop notification" }]} />
        </div>
        <Button variant="outline" disabled={action.pending !== null || channel === "none"} onClick={sendTest}>{action.pending === "notify-test" && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{action.pending === "notify-test" ? "Sending…" : "Send test alert"}</Button>
        <MessageLine message={action.message} reduced={action.reduced} />
      </>}
  </section>;
}
