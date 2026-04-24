import { Button } from "@/components/ui/button";
import { useClaudeBinary } from "@/lib/queries";
import { ipc } from "@/lib/ipc";

export default function Settings() {
  const { data: claudePath } = useClaudeBinary();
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
        <Button onClick={() => ipc.repairEntries().then(n => alert(`Repaired ${n} entries`))}>
          Repair scheduler entries
        </Button>
      </section>
      <section className="space-y-2">
        <h2 className="font-semibold">Uninstall</h2>
        <Button variant="outline"
                onClick={async () => {
                  const n = await ipc.prepareForUninstall();
                  alert(`Removed ${n} scheduler entries. You can now uninstall Relay.`);
                }}>
          Prepare for uninstall
        </Button>
      </section>
    </div>
  );
}
