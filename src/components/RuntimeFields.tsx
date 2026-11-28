import { useId, type ReactNode } from "react";
import { TriangleAlertIcon } from "lucide-react";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import type { RuntimeSpec } from "@/types/relay";

export const LOCAL_HELP = "Uses a model on this computer through Ollama. Small models often fail at agent work; pick one with tool use.";
export const LOCAL_NEEDS_MODEL = "A local model needs a model name";

/** Claude Code on a local model through Ollama. */
export function isLocal(value?: RuntimeSpec | null) {
  return value?.kind === "claude" && value.local_provider === "ollama";
}
/** Same CLI and same local provider: the rule for inheriting a Kronbot's default model (core `same_runtime`). */
export function sameRuntime(a?: RuntimeSpec | null, b?: RuntimeSpec | null) {
  return (a?.kind ?? "claude") === (b?.kind ?? "claude") && (a?.local_provider ?? null) === (b?.local_provider ?? null);
}
/** Whether this build can run `value` (core `runtime_support`). `null` is the subscription. */
export function runtimeSupported(value: RuntimeSpec | null | undefined, supported: string[] = ["claude"]) {
  if (!value) return true;
  if (value.kind === "claude") return value.local_provider !== "lmstudio";
  if (value.kind === "codex") return supported.includes("codex");
  return false;
}
/** The notice for a job or Kronbot whose runtime this build won't run; null when it runs. */
export function unsupportedNotice(value: RuntimeSpec | null | undefined, supported: string[] = ["claude"], subject = "This job") {
  if (runtimeSupported(value, supported)) return null;
  const end = "Choose Claude Code to run it again.";
  if (value?.kind === "gemini") return `${subject} ran on Gemini, which Kronloop no longer supports. ${end}`;
  if (value?.kind === "codex") return `${subject} ran on Codex, which this build of Kronloop doesn't include. ${end}`;
  if (value?.local_provider === "lmstudio") return `${subject} ran on LM Studio, which Kronloop no longer supports. ${end}`;
  return `${subject} ran on a runtime this build of Kronloop doesn't know. ${end}`;
}

/** Without `supported`, Codex reads as plain "Codex" (the caller doesn't know the build). */
export function runtimeLabel(value?: RuntimeSpec | null, supported?: string[]) {
  switch (value?.kind) {
    case undefined: case "claude": return "Claude Code";
    case "codex": return supported && !supported.includes("codex") ? "Codex (not in this build)" : "Codex";
    case "gemini": return "Gemini (no longer supported)";
    default: return "Unsupported runtime";
  }
}
/** "Claude Code", or "Claude Code · Ollama · <model>" for a local spec with a model. */
export function runtimeDescription(value?: RuntimeSpec | null, model?: string | null, supported?: string[]) {
  const provider = value?.local_provider === "ollama" ? "Ollama" : value?.local_provider === "lmstudio" ? "LM Studio" : null;
  return [runtimeLabel(value, supported), provider, provider ? model : null].filter(Boolean).join(" · ");
}
export function modelPlaceholder(value?: RuntimeSpec | null, ollamaModels: string[] = []) {
  if (isLocal(value)) return ollamaModels[0] ?? "qwen3:4b";
  return value?.kind === "codex" ? value.local_provider ? "qwen3:4b" : "gpt-6.1-sol" : "sonnet";
}

/** Design 02: a segmented control. Selected = ink with light text (never accent). Arrow keys move, like radios. */
/** An option with `disabled` stays visible but cannot be chosen; arrow keys skip it. `value` null = nothing selected. */
export function Segmented<T extends string>({ label, options, value, onSelect }: { label: string; options: { value: T; label: string; disabled?: boolean }[]; value: T | null; onSelect: (v: T) => void }) {
  const focusable = options.some(option => option.value === value) ? value : options.find(option => !option.disabled)?.value;
  return <div role="radiogroup" aria-label={label} className="flex h-[42px] gap-[3px] rounded-md border bg-muted p-[3px]">
    {options.map((option, index) => <button type="button" role="radio" key={option.value} tabIndex={focusable === option.value ? 0 : -1} aria-checked={value === option.value} disabled={option.disabled}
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

type Choice = "same" | "subscription" | "local" | "codex";
/** What the caller's model field gets: the datalist id of installed Ollama models while a local model is in use. */
export interface ModelSlot { local: boolean; list?: string }

/**
 * "Runs on" per design/runtimes 01–03, 06 and the Claude + Ollama spec §4.7. Callers may pass the
 * model and tools inputs so they sit in the design's two-column row: Model | Codex profile (Codex)
 * or Model | Allowed tools (Claude Code).
 *
 * `inherited` is the attached Kronbot's runtime (`undefined` = no Kronbot). With a Kronbot, `null`
 * means "Same as Kronbot" and Subscription writes `{kind:"claude"}`; without one, Subscription is `null`.
 */
export function RuntimeFields({ value, onChange, inherited, inheritedModel, supported = ["claude"], ollamaModels = [], modelField, toolsField, ollamaDown = false, subject = "This job" }: {
  value: RuntimeSpec | null; onChange: (next: RuntimeSpec | null) => void;
  inherited?: RuntimeSpec | null; inheritedModel?: string | null; supported?: string[]; ollamaModels?: string[];
  modelField?: ReactNode | ((slot: ModelSlot) => ReactNode); toolsField?: ReactNode; ollamaDown?: boolean; subject?: string;
}) {
  const id = useId();
  const withBot = inherited !== undefined;
  const effective = value ?? (withBot ? inherited : null);
  const choiceOf = (spec: RuntimeSpec | null): Choice | null => !runtimeSupported(spec, supported) ? null
    : spec?.kind === "codex" ? "codex" : isLocal(spec) ? "local" : "subscription";
  const selected: Choice | null = withBot && value === null ? (runtimeSupported(inherited, supported) ? "same" : null) : choiceOf(value);
  const notice = unsupportedNotice(effective, supported, value === null && withBot ? `${subject}'s Kronbot` : subject);
  // Codex fields edit the job's own spec, so only for an explicit Codex pick.
  const codex = selected === "codex";
  const local = selected !== null && isLocal(effective);
  const options: { value: Choice; label: string; disabled?: boolean }[] = [
    ...(withBot ? [{ value: "same" as const, label: `Same as Kronbot (${runtimeDescription(inherited, inheritedModel, supported)})`, disabled: !runtimeSupported(inherited, supported) }] : []),
    { value: "subscription", label: "Subscription" },
    { value: "local", label: "Local model (Ollama)" },
    ...(supported.includes("codex") ? [{ value: "codex" as const, label: "Codex" }] : []),
  ];
  function select(choice: Choice) {
    onChange(choice === "same" ? null
      : choice === "subscription" ? (withBot ? { kind: "claude" } : null)
      : choice === "local" ? { kind: "claude", local_provider: "ollama" }
      : { kind: "codex", codex_profile: null, local_provider: null });
  }
  const listId = `${id}-ollama-models`;
  const model = typeof modelField === "function" ? modelField({ local, list: local ? listId : undefined }) : modelField;
  const second = codex
    ? <div className="space-y-2"><Label htmlFor={`${id}-profile`}>Codex profile (optional)</Label><Input id={`${id}-profile`} className="font-mono" placeholder="from ~/.codex/config.toml" value={value?.codex_profile ?? ""} onChange={event => onChange({ ...value!, codex_profile: event.target.value || null })} /></div>
    : selected !== null && (effective?.kind ?? "claude") === "claude" ? toolsField ?? null : null;
  return <div className="space-y-5">
    {notice && <div role="note" aria-label="Runtime not supported" className="flex items-center gap-2.5 rounded-md border-l-[3px] border-amber-500 bg-amber-100 px-3.5 py-2.5 text-[13px] font-medium text-amber-800">
      <TriangleAlertIcon aria-hidden="true" className="size-4 shrink-0 text-amber-500" />
      <span>{notice}</span>
    </div>}
    <div className="space-y-2">
      <Label asChild><span>Runs on</span></Label>
      <Segmented label="Runs on" value={selected} options={options} onSelect={select} />
      {selected !== null && <p className="text-[12.5px] text-muted-foreground">{local ? LOCAL_HELP : effective?.kind === "codex" ? "Uses your Codex login (ChatGPT or OpenAI API key) on this computer." : "Uses your Claude Code login on this computer."}</p>}
    </div>
    {codex && <div className="space-y-2">
      <Label asChild><span>Local model</span></Label>
      <Segmented label="Local model" value={value?.local_provider ?? "none"} options={[{ value: "none", label: "None" }, { value: "ollama", label: "Ollama" }, { value: "lmstudio", label: "LM Studio" }]}
        onSelect={option => onChange({ ...value!, local_provider: option === "none" ? null : option })} />
    </div>}
    {(model || second) && <div className="grid grid-cols-2 gap-4">{model}{second}</div>}
    {local && <datalist id={listId}>{ollamaModels.map(name => <option key={name} value={name} />)}</datalist>}
    {ollamaDown && effective?.local_provider === "ollama" && <div role="note" className="flex items-center gap-2.5 rounded-md border-l-[3px] border-amber-500 bg-amber-100 px-3.5 py-2.5 text-[13px] font-medium text-amber-800">
      <TriangleAlertIcon aria-hidden="true" className="size-4 shrink-0 text-amber-500" />
      <span>Ollama isn't running. Start it with <code>ollama serve</code>, or this job will fail when it runs.</span>
    </div>}
  </div>;
}
