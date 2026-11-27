import { useId, type ReactNode } from "react";
import { TriangleAlertIcon } from "lucide-react";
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

/** Design 02: a segmented control. Selected = ink with light text (never accent). Arrow keys move, like radios. */
/** An option with `disabled` stays visible but cannot be chosen; arrow keys skip it. */
export function Segmented<T extends string>({ label, options, value, onSelect }: { label: string; options: { value: T; label: string; disabled?: boolean }[]; value: T; onSelect: (v: T) => void }) {
  return <div role="radiogroup" aria-label={label} className="flex h-[42px] gap-[3px] rounded-md border bg-muted p-[3px]">
    {options.map((option, index) => <button type="button" role="radio" key={option.value} tabIndex={value === option.value ? 0 : -1} aria-checked={value === option.value} disabled={option.disabled}
      onKeyDown={event => {
        if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
        event.preventDefault();
        const n = options.length;
        const back = event.key === "ArrowLeft" || event.key === "ArrowUp" || event.key === "End";
        let next = event.key === "Home" ? 0 : event.key === "End" ? n - 1 : (index + (back ? n - 1 : 1)) % n;
        for (let step = 0; step < n && options[next].disabled; step++) next = (next + (back ? n - 1 : 1)) % n;
        const button = event.currentTarget.parentElement?.children[next] as HTMLButtonElement | undefined;
        button?.focus(); button?.click();
      }}
      className={`flex-1 rounded-[4px] text-sm transition-colors duration-150 motion-reduce:transition-none disabled:cursor-not-allowed disabled:opacity-50 ${value === option.value ? "bg-foreground font-semibold text-background" : "font-medium text-foreground hover:bg-background/70"}`}
      onClick={() => { if (value !== option.value) onSelect(option.value); }}>{option.label}</button>)}
  </div>;
}

/**
 * "Runs on" per design/runtimes 01–03, 06. Callers may pass the model and tools inputs so they
 * sit in the design's two-column row: Model | Codex profile (Codex) or Model | Allowed tools (Claude).
 */
export function RuntimeFields({ value, onChange, modelField, toolsField, ollamaDown = false }: { value: RuntimeSpec | null; onChange: (next: RuntimeSpec | null) => void; modelField?: ReactNode; toolsField?: ReactNode; ollamaDown?: boolean }) {
  const id = useId();
  const kind = value?.kind ?? "claude";
  const second = kind === "codex"
    ? <div className="space-y-2"><Label htmlFor={`${id}-profile`}>Codex profile (optional)</Label><Input id={`${id}-profile`} className="font-mono" placeholder="from ~/.codex/config.toml" value={value?.codex_profile ?? ""} onChange={event => onChange({ ...value!, codex_profile: event.target.value || null })} /></div>
    : kind === "claude" ? toolsField ?? null : null;
  return <div className="space-y-5">
    <div className="space-y-2">
      <Label asChild><span>Runs on</span></Label>
      <Segmented label="Runs on" value={kind} options={[{ value: "claude", label: "Claude Code" }, { value: "codex", label: "Codex" }, { value: "gemini", label: "Gemini" }]}
        onSelect={option => onChange(option === "claude" ? null : { kind: option, codex_profile: null, local_provider: null })} />
      <p className="text-[12.5px] text-muted-foreground">{kind === "claude" ? "Uses your Claude Code login on this computer." : kind === "codex" ? "Uses your Codex login (ChatGPT or OpenAI API key) on this computer." : "Uses your Gemini CLI login (Google account or GEMINI_API_KEY)."}</p>
    </div>
    {kind === "codex" && <div className="space-y-2">
      <Label asChild><span>Local model</span></Label>
      <Segmented label="Local model" value={value?.local_provider ?? "none"} options={[{ value: "none", label: "None" }, { value: "ollama", label: "Ollama" }, { value: "lmstudio", label: "LM Studio" }]}
        onSelect={option => onChange({ ...value!, local_provider: option === "none" ? null : option })} />
    </div>}
    {(modelField || second) && <div className="grid grid-cols-2 gap-4">{modelField}{second}</div>}
    {ollamaDown && value?.local_provider === "ollama" && <div role="note" className="flex items-center gap-2.5 rounded-md border-l-[3px] border-amber-500 bg-amber-100 px-3.5 py-2.5 text-[13px] font-medium text-amber-800">
      <TriangleAlertIcon aria-hidden="true" className="size-4 shrink-0 text-amber-500" />
      <span>Ollama isn't running. Start it with <code>ollama serve</code>, or this job will fail when it runs.</span>
    </div>}
  </div>;
}
