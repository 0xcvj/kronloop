import { useState } from "react";
import { Link } from "react-router-dom";
import { Loader2Icon } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { SecretsPanel } from "@/components/SecretsPanel";
import { useClaudeBinary } from "@/lib/queries";
import { ipc } from "@/lib/ipc";

export default function Settings() {
  const { data: claudePath } = useClaudeBinary();
  const [repairing, setRepairing] = useState(false);
  const [uninstalling, setUninstalling] = useState(false);

  async function onRepair() {
    setRepairing(true);
    try {
      const n = await ipc.repairEntries();
      toast.success(`Repaired ${n} scheduler ${n === 1 ? "entry" : "entries"}`);
    } catch (e) {
      toast.error("Repair failed", { description: String(e) });
    } finally {
      setRepairing(false);
    }
  }

  async function onPrepareUninstall() {
    setUninstalling(true);
    try {
      const n = await ipc.prepareForUninstall();
      toast.success(`Removed ${n} scheduler ${n === 1 ? "entry" : "entries"}`, {
        description: "You can now uninstall Relay.",
      });
    } catch (e) {
      toast.error("Cleanup failed", { description: String(e) });
    } finally {
      setUninstalling(false);
    }
  }

  return (
    <div className="space-y-6 max-w-xl">
      <h1 className="font-serif text-4xl">Settings</h1>
      <section className="space-y-2">
        <h2 className="font-semibold">Claude binary</h2>
        {claudePath ? (
          <p className="font-mono text-sm">{claudePath}</p>
        ) : (
          <p className="text-destructive text-sm">Claude not detected on PATH.</p>
        )}
      </section>
      <section className="space-y-2">
        <h2 className="font-semibold">Scheduler</h2>
        <Button onClick={onRepair} disabled={repairing}>
          {repairing && <Loader2Icon className="size-4 animate-spin" />}
          {repairing ? "Repairing…" : "Repair scheduler entries"}
        </Button>
      </section>
      <SecretsPanel />
      <section className="space-y-2">
        <h2 className="font-semibold">Audit Log</h2>
        <p className="text-sm text-muted-foreground">
          View a record of every secret read, write, delete, and allow-list change.
        </p>
        <Button variant="outline" asChild>
          <Link to="/settings/audit-log">Open Audit Log →</Link>
        </Button>
      </section>
      <section className="space-y-2">
        <h2 className="font-semibold">Uninstall</h2>
        <Button variant="outline" onClick={onPrepareUninstall} disabled={uninstalling}>
          {uninstalling && <Loader2Icon className="size-4 animate-spin" />}
          {uninstalling ? "Removing…" : "Prepare for uninstall"}
        </Button>
      </section>
    </div>
  );
}
