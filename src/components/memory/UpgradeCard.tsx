import { useRef } from "react";
import { Loader2Icon } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { ipc } from "@/lib/ipc";
import { invalidateAfter } from "@/lib/invalidate";
import type { Kronbot } from "@/types/relay";
import { MessageLine, useMemoryAction } from "./shared";

/** Layout 1 bots: what an upgrade does, and the Upgrade button (confirmed). */
export function UpgradeCard({ bot, onUpgraded }: { bot: Kronbot; onUpgraded?: (text: string) => void }) {
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);
  const action = useMemoryAction(scope);

  function upgrade() {
    if (!confirm(`Upgrade ${bot.name}'s memory to knowledge files? MEMORY.md is split into files with revisions, and changes from outside content wait for your review. You can downgrade later.`)) return;
    void action.run("upgrade", async () => {
      const result = await ipc.memoryUpgrade(bot.id);
      await Promise.all([invalidateAfter(qc, "kronbot-saved"), invalidateAfter(qc, "memory-changed")]);
      const { report } = result;
      const text = [
        `Memory upgraded to layout ${result.memory_layout}.`,
        `${report.notes_created} notes created from MEMORY.md${report.playbook_seeded ? ", playbook started" : ""}.`,
        ...report.next_steps,
      ].join(" ");
      onUpgraded?.(text);
      return text;
    }, { failure: "Could not upgrade" });
  }

  return <div ref={scope} className="rounded-lg border bg-card p-5 space-y-3">
    <p className="text-[11px] font-bold uppercase tracking-[0.08em] text-muted-foreground">Upgrade memory</p>
    <ul className="list-disc pl-5 space-y-1 text-sm">
      <li>MEMORY.md becomes knowledge files by kind (projects, decisions, facts, skills), each with its own revisions.</li>
      <li>Each run loads only what fits its budget, and you can see exactly what it loads.</li>
      <li>Edits that came from outside content are held for your review instead of going live.</li>
    </ul>
    <Button variant="outline" disabled={action.pending !== null} onClick={upgrade}>
      {action.pending && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{action.pending ? "Upgrading…" : "Upgrade memory"}
    </Button>
    <MessageLine message={action.message} reduced={action.reduced} />
  </div>;
}
