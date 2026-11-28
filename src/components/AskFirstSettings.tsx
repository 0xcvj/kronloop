import { useState, type FormEvent } from "react";
import { BoxIcon, CpuIcon, CreditCardIcon, FolderPenIcon, GitBranchIcon, Loader2Icon, MailIcon, ShieldCheckIcon, Trash2Icon, XIcon, type LucideIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { errorText } from "@/components/memory/shared";
import { BOX_RULES, BUILT_IN_RULES, isCustomRule, ruleLabel } from "@/lib/ask";
import { useAskRuleAddPattern, useAskRuleRemove, useAskRuleSetEnabled, useAskRules } from "@/lib/queries";

const ICONS: Record<string, LucideIcon> = {
  delete_folders: Trash2Icon,
  push_git: GitBranchIcon,
  send_messages: MailIcon,
  spend_money: CreditCardIcon,
  run_as_admin: ShieldCheckIcon,
  install_software: CpuIcon,
  outside_folders: FolderPenIcon,
  outside_box: BoxIcon,
};

/** Screen 05, Settings → "Ask me first": the six built-in rules, the two box rules (no switch), own patterns, and how long a bot waits. */
export function AskFirstSettings() {
  const rules = useAskRules();
  const setEnabled = useAskRuleSetEnabled();
  const addPattern = useAskRuleAddPattern();
  const remove = useAskRuleRemove();
  const [pattern, setPattern] = useState("");
  const [error, setError] = useState<string | null>(null);
  const list = rules.data ?? [];
  const custom = list.filter(rule => isCustomRule(rule.key));

  function toggle(key: string, enabled: boolean) {
    setError(null);
    setEnabled.mutate({ key, enabled }, { onError: e => setError(`Could not change ${ruleLabel(key, list)}: ${errorText(e)}`) });
  }

  function add(event: FormEvent) {
    event.preventDefault();
    const text = pattern.trim();
    if (!text) return;
    setError(null);
    addPattern.mutate(text, {
      onSuccess: () => setPattern(""),
      onError: e => setError(`Could not add your rule: ${errorText(e)}`),
    });
  }

  function removeRule(key: string) {
    setError(null);
    remove.mutate(key, { onError: e => setError(`Could not remove your rule: ${errorText(e)}`) });
  }

  const busy = (key: string) => (setEnabled.isPending && setEnabled.variables?.key === key) || (remove.isPending && remove.variables === key);

  return (
    <section aria-labelledby="ask-first-head" className="space-y-4">
      <div>
        <h2 id="ask-first-head" className="font-semibold">Ask me first</h2>
        <p className="text-sm text-muted-foreground">Bots can do anything you can. These actions stop and wait for your OK.</p>
      </div>
      {rules.isError ? <p role="alert" className="text-sm text-destructive">Could not load the rules: {errorText(rules.error)}</p>
        : !rules.data ? <p className="text-sm text-muted-foreground">Loading…</p>
        : <>
          <ul className="divide-y rounded-lg border bg-card">
            {BUILT_IN_RULES.map(builtIn => {
              const stored = list.find(rule => rule.key === builtIn.key);
              const Icon = ICONS[builtIn.key];
              return <li key={builtIn.key} className="flex items-center gap-3.5 px-4 py-3">
                <Icon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
                <div className="flex-1 min-w-0">
                  <p className="text-sm font-semibold">{builtIn.label}</p>
                  <p className="text-xs text-muted-foreground">{builtIn.example}</p>
                </div>
                <Switch aria-label={builtIn.label} checked={stored?.enabled ?? false} disabled={!stored || busy(builtIn.key)}
                  onCheckedChange={next => toggle(builtIn.key, next)} />
              </li>;
            })}
          </ul>
          <ul aria-label="While a job is boxed" className="divide-y rounded-lg border bg-card">
            {BOX_RULES.map(rule => {
              const Icon = ICONS[rule.key];
              return <li key={rule.key} className="flex items-center gap-3.5 px-4 py-3">
                <Icon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
                <div className="flex-1 min-w-0">
                  <p className="text-sm font-semibold">{rule.label}</p>
                  <p className="text-xs text-muted-foreground">Always on while a job is boxed.</p>
                </div>
              </li>;
            })}
          </ul>
          <div className="space-y-2">
            <h3 className="text-[11px] font-bold uppercase tracking-[0.08em] text-muted-foreground">Your own patterns</h3>
            <p className="text-xs text-muted-foreground">A command start, such as <code className="font-mono">terraform destroy</code>. A command that begins with it waits for your OK.</p>
            {custom.length > 0 && <ul className="divide-y rounded-lg border bg-card">
              {custom.map(rule => <li key={rule.key} className="flex items-center gap-3 px-4 py-2.5">
                <code className="flex-1 min-w-0 truncate font-mono text-sm">{rule.pattern}</code>
                <Switch aria-label={`Own pattern ${rule.pattern ?? ""}`} checked={rule.enabled} disabled={busy(rule.key)}
                  onCheckedChange={next => toggle(rule.key, next)} />
                <Button size="icon" variant="ghost" aria-label={`Remove ${rule.pattern ?? "pattern"}`} disabled={busy(rule.key)}
                  className="size-8 text-muted-foreground hover:text-destructive hover:bg-destructive/10" onClick={() => removeRule(rule.key)}>
                  {remove.isPending && remove.variables === rule.key ? <Loader2Icon className="motion-safe:animate-spin" /> : <XIcon aria-hidden="true" />}
                </Button>
              </li>)}
            </ul>}
            <form onSubmit={add} className="flex items-end gap-2">
              <div className="flex-1 space-y-1.5">
                <Label htmlFor="ask-new-pattern">New pattern</Label>
                <Input id="ask-new-pattern" className="font-mono" placeholder="kubectl delete" value={pattern} onChange={event => setPattern(event.target.value)} />
              </div>
              <Button type="submit" variant="outline" disabled={addPattern.isPending || !pattern.trim()}>
                {addPattern.isPending && <Loader2Icon className="motion-safe:animate-spin" />}Add pattern
              </Button>
            </form>
          </div>
        </>}
      {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
      <section aria-label="How long a bot waits" className="space-y-1.5 rounded-lg border bg-card px-4 py-3 text-sm">
        <h3 className="text-[11px] font-bold uppercase tracking-[0.08em] text-muted-foreground">How long a bot waits</h3>
        <p data-testid="wait-chat"><span className="text-muted-foreground">In chat</span> — until you answer <span className="text-muted-foreground">(comes with chat)</span></p>
        <p data-testid="wait-jobs"><span className="text-muted-foreground">Jobs and night runs</span> — 15 min, then refused</p>
      </section>
    </section>
  );
}
