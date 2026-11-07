import { useId } from "react";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import type { RuntimeSpec } from "@/types/relay";

export function runtimeLabel(value?: RuntimeSpec | null) {
  return value?.kind === "codex" ? "Codex" : value?.kind === "gemini" ? "Gemini" : "Claude Code";
}
export function runtimeDescription(value?: RuntimeSpec | null) {
  return [runtimeLabel(value), value?.local_provider === "ollama" ? "Ollama" : value?.local_provider === "lmstudio" ? "LM Studio" : null].filter(Boolean).join(" · ");
}
export function modelPlaceholder(value?: RuntimeSpec | null) {
  return value?.kind === "codex" ? value.local_provider ? "qwen3:4b" : "gpt-6.1-sol" : value?.kind === "gemini" ? "gemini-2.5-pro" : "sonnet";
}
export function RuntimeFields({ value, onChange }: { value: RuntimeSpec | null; onChange: (next: RuntimeSpec | null) => void }) {
  const id = useId();
  const kind = value?.kind ?? "claude";
  return <div className="space-y-3">
    <fieldset className="space-y-2"><legend className="text-xs font-medium uppercase tracking-wide">Runs on</legend>
      <div role="radiogroup" aria-label="Runs on" className="flex rounded-md border p-1 gap-1">
        {(["claude", "codex", "gemini"] as const).map((option, index) => <button type="button" role="radio" tabIndex={kind === option ? 0 : -1} onKeyDown={event => {
          if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
          event.preventDefault();
          const next = event.key === "Home" ? 0 : event.key === "End" ? 2 : (index + (event.key === "ArrowLeft" || event.key === "ArrowUp" ? 2 : 1)) % 3;
          const button = event.currentTarget.parentElement?.children[next] as HTMLButtonElement | undefined;
          button?.focus(); button?.click();
        }} aria-checked={kind === option} key={option} className={`flex-1 rounded px-3 py-2 text-sm transition-colors duration-150 motion-reduce:transition-none ${kind === option ? "bg-foreground text-background" : "text-muted-foreground hover:bg-muted"}`} onClick={() => { if (kind !== option) onChange(option === "claude" ? null : { kind: option, codex_profile: null, local_provider: null }); }}>{runtimeLabel({ kind: option })}</button>)}
      </div>
    </fieldset>
    <p className="text-xs text-muted-foreground">{kind === "claude" ? "Uses your Claude Code login on this computer." : kind === "codex" ? "Uses your Codex login (ChatGPT or OpenAI API key) on this computer." : "Uses your Gemini CLI login (Google account or GEMINI_API_KEY)."}</p>
    {kind === "codex" && <div className="grid grid-cols-2 gap-4">
      <div className="space-y-2"><Label htmlFor={`${id}-profile`}>Profile (optional)</Label><Input id={`${id}-profile`} placeholder="from ~/.codex/config.toml" value={value?.codex_profile ?? ""} onChange={event => onChange({ ...value!, codex_profile: event.target.value || null })} /></div>
      <div className="space-y-2"><Label htmlFor={`${id}-local`}>Local model</Label><select id={`${id}-local`} className="w-full rounded-md border bg-background px-3 py-2 text-sm" value={value?.local_provider ?? ""} onChange={event => onChange({ ...value!, local_provider: (event.target.value || null) as RuntimeSpec["local_provider"] })}><option value="">None</option><option value="ollama">Ollama</option><option value="lmstudio">LM Studio</option></select></div>
    </div>}
  </div>;
}
