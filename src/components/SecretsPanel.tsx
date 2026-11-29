import { Loader2Icon } from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle,
} from "@/components/ui/dialog";
import { ipc } from "@/lib/ipc";
import { useSecretNames, useSetSecret, useImportEnvFile } from "@/lib/queries";
import { SecretRow } from "./SecretRow";

export function SecretsPanel() {
  const { data: names = [], isLoading } = useSecretNames();
  const setSecret = useSetSecret();
  const importEnv = useImportEnvFile();

  const [loadingSecret, setLoadingSecret] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [nameInput, setNameInput] = useState("");
  const [valueInput, setValueInput] = useState("");
  const [importPath, setImportPath] = useState("/home/jace/.config/openclaw/env");
  const [showImport, setShowImport] = useState(false);

  function openAdd() {
    setEditing(null);
    setNameInput("");
    setValueInput("");
    setAdding(true);
  }

  function closeDialog() {
    setEditing(null);
    setAdding(false);
    setNameInput("");
    setValueInput("");
  }

  async function openEdit(name: string) {
    setEditing(name); setNameInput(name); setValueInput(""); setLoadingSecret(true);
    try {
      const current = await ipc.getSecret(name);
      setValueInput(current ?? "");
    } catch (error) {
      closeDialog();
      toast.error(`Could not read secret: ${String(error)}. Unlock the keyring and try again.`);
    } finally { setLoadingSecret(false); }
  }

  async function onSave() {
    if (!nameInput.trim()) {
      toast.error("Name is required");
      return;
    }
    try {
      await setSecret.mutateAsync({ name: nameInput.trim(), value: valueInput });
      toast.success(editing ? `Updated ${editing}` : `Added ${nameInput.trim()}`);
      closeDialog();
    } catch (e) {
      toast.error(`Could not save secret: ${e}. Unlock the keyring and try again.`);
    }
  }

  async function onImport() {
    try {
      const n = await importEnv.mutateAsync(importPath);
      toast.success(`Imported ${n} ${n === 1 ? "secret" : "secrets"} from ${importPath}`);
      setShowImport(false);
    } catch (e) {
      toast.error(`Could not import secrets: ${e}. Check the file path and unlock the keyring, then try again.`);
    }
  }

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="font-semibold">Secrets</h2>
        <div className="flex gap-2">
          <Button size="sm" variant="outline" onClick={() => setShowImport(true)}>
            Import from env file
          </Button>
          <Button size="sm" onClick={openAdd}>+ Add secret</Button>
        </div>
      </div>
      <p className="text-xs text-muted-foreground max-w-md">
        Stored in your secret store (keyring or file, see the status bar). Per-job opt-in via the Editor's Secrets section.
      </p>
      <div className="border rounded-md px-3">
        {isLoading ? (
          <p className="text-sm text-muted-foreground py-4">Loading…</p>
        ) : names.length === 0 ? (
          <p className="text-sm text-muted-foreground py-4">
            No secrets yet. Add one or import from an env file.
          </p>
        ) : (
          names.map((n) => <SecretRow key={n} name={n} onEdit={openEdit} />)
        )}
      </div>

      <Dialog
        open={editing !== null || adding}
        onOpenChange={(open) => {
          if (!open) closeDialog();
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{editing ? `Edit ${editing}` : "Add secret"}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3">
            <div className="space-y-1">
              <Label>Name</Label>
              <Input
                value={nameInput}
                disabled={editing !== null}
                onChange={(e) => setNameInput(e.target.value)}
                placeholder="GITHUB_TOKEN"
              />
            </div>
            <div className="space-y-1">
              <Label>Value</Label>
              <Input
                type="password"
                disabled={loadingSecret}
                value={valueInput}
                onChange={(e) => setValueInput(e.target.value)}
              />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={closeDialog}>
              Cancel
            </Button>
            <Button onClick={onSave} disabled={setSecret.isPending || loadingSecret}>{setSecret.isPending && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{setSecret.isPending ? "Saving…" : "Save"}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={showImport} onOpenChange={setShowImport}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Import from env file</DialogTitle>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">
            Reads <span className="font-mono">KEY=VALUE</span> lines and writes
            each to your secret store. Source file is left untouched.
          </p>
          <div className="space-y-1">
            <Label>Path</Label>
            <Input value={importPath} onChange={(e) => setImportPath(e.target.value)} />
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setShowImport(false)}>Cancel</Button>
            <Button onClick={onImport} disabled={importEnv.isPending}>{importEnv.isPending && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{importEnv.isPending ? "Importing…" : "Import"}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </section>
  );
}
