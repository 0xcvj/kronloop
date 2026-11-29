import { useEffect, useState } from "react";
import { EyeIcon, EyeOffIcon, PencilIcon, TrashIcon } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { ipc } from "@/lib/ipc";
import { useDeleteSecret } from "@/lib/queries";

const REVEAL_MS = 10_000;

export function SecretRow({ name, onEdit }: { name: string; onEdit: (name: string) => void }) {
  const [revealed, setRevealed] = useState<string | null>(null);
  const del = useDeleteSecret();

  useEffect(() => {
    if (revealed === null) return;
    const t = setTimeout(() => setRevealed(null), REVEAL_MS);
    return () => clearTimeout(t);
  }, [revealed]);

  async function onToggleReveal() {
    if (revealed !== null) {
      setRevealed(null);
      return;
    }
    try {
      const v = await ipc.getSecret(name);
      setRevealed(v ?? "");
    } catch (e) {
      toast.error(`Reveal failed: ${e}`);
    }
  }

  async function onDelete() {
    if (!confirm(`Delete secret "${name}"? This removes it from your secret store.`)) return;
    try {
      await del.mutateAsync(name);
      toast.success(`Deleted ${name}`);
    } catch (e) {
      toast.error(`Delete failed: ${e}`);
    }
  }

  return (
    <div className="flex items-center gap-3 py-2 border-b last:border-b-0">
      <div className="flex-1 font-mono text-sm">{name}</div>
      <div className="font-mono text-xs text-muted-foreground min-w-[120px]">
        {revealed === null ? "••••••••" : revealed || <em>(empty)</em>}
      </div>
      <Button size="sm" variant="ghost" onClick={onToggleReveal} title={revealed === null ? "Reveal for 10s" : "Hide"}>
        {revealed === null ? <EyeIcon className="size-4" /> : <EyeOffIcon className="size-4" />}
      </Button>
      <Button size="sm" variant="ghost" onClick={() => onEdit(name)} title="Edit">
        <PencilIcon className="size-4" />
      </Button>
      <Button size="sm" variant="ghost" onClick={onDelete} title="Delete">
        <TrashIcon className="size-4" />
      </Button>
    </div>
  );
}
