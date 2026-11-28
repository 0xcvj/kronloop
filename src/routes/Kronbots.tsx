import { invalidateAfter } from "@/lib/invalidate";
import { Loader2Icon, InfoIcon } from "lucide-react";
import { LOCAL_NEEDS_MODEL, RuntimeFields, isLocal, runtimeLabel, runtimeDescription, runtimeSupported, modelPlaceholder } from "@/components/RuntimeFields";
import { memoryApi, relativeTime } from "@/components/MemoryDiff";
import { useState } from "react";
import { Link, useLocation } from "react-router-dom";
import { useQuery, useQueries, useQueryClient } from "@tanstack/react-query";
import { KronbotAvatar } from "@/components/KronbotAvatar";
import { SecretsPanel } from "@/components/SecretsPanel";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { ipc, isDeferred, deferredLabel } from "@/lib/ipc";
import { qk, useJobs, useKronbots, useMemoryHealth, useOllamaModels, useSecretNames, useSupportedRuntimes, useUpdateKronbot } from "@/lib/queries";
import { MemoryDot } from "@/components/StatusBar";
import type { HealthLevel, Job, Kronbot, NewKronbot, RunFilters } from "@/types/relay";

const palette = ["#CC3300", "#2E4A6E", "#3F7A55", "#8A5A00", "#6B3FA0", "#00707A", "#A0306B", "#4A4A4A"];
function errorMessage(error: unknown): string {
  return error && typeof error === "object" && "message" in error ? String(error.message) : String(error);
}

export default function Kronbots() {
  const { pathname } = useLocation();
  const [created, setCreated] = useState<string>();
  const { data: bots = [], isLoading, error } = useKronbots();
  const { data: jobs = [] } = useJobs();
  if (pathname === "/kronbots/new") return <div className="max-w-2xl space-y-6"><h1 className="font-serif text-[32px] font-semibold leading-tight">New Kronbot</h1><KronbotForm onSaved={setCreated} />{created && bots.filter(bot => bot.id === created).map(bot => <KronbotCard key={bot.id} bot={bot} jobs={jobs.filter(job => job.kronbot_id === bot.id)} />)}</div>;
  return <div className="space-y-6 motion-reduce:[&_*]:!transition-none motion-reduce:[&_*]:!animate-none motion-reduce:[&_.font-mono]:!transform-none motion-reduce:[&_.font-mono]:!opacity-100">
    <div className="flex items-start justify-between gap-4"><div><h1 className="font-serif text-[32px] font-semibold leading-tight">Kronbots</h1><p className="mt-1.5 text-sm text-muted-foreground">Named workers with their own instructions and memory.</p></div><Link to="/kronbots/new"><Button>New Kronbot</Button></Link></div>
    {isLoading ? <p>Loading…</p> : error ? <p role="alert" className="text-destructive">{errorMessage(error)}</p> : bots.length === 0 ? <div className="border rounded-md py-16 text-center"><p className="font-serif text-2xl">No Kronbots yet.</p><p className="text-muted-foreground mt-2">Give a worker a name, instructions, and a job to do.</p></div> : <div className="grid grid-cols-1 lg:grid-cols-2 xl:grid-cols-3 gap-4">{bots.map(bot => <KronbotCard key={bot.id} bot={bot} jobs={jobs.filter(job => job.kronbot_id === bot.id)} />)}</div>}
  </div>;
}

const MEMORY_LEVEL_WORDS: Record<HealthLevel, string> = { ok: "Memory healthy", warn: "Memory needs a look", error: "Memory needs you" };

function KronbotCard({ bot, jobs }: { bot: Kronbot; jobs: Job[] }) {
  const { data: revisions = [] } = useQuery({ queryKey: ["jobs", "memory-revisions", bot.id], queryFn: () => memoryApi.listMemoryRevisions(bot.id), refetchInterval: 10_000 });
  const { data: memory } = useQuery({ queryKey: ["jobs", "memory", bot.id], queryFn: () => memoryApi.getMemory(bot.id), refetchInterval: 10_000 });
  const latest = revisions[0];
  // One memory_health call for every card (shared query key): the same levels as the status bar's Memory segment.
  const { data: memoryHealth } = useMemoryHealth();
  const health = memoryHealth?.find(item => item.bot_id === bot.id);
  // Fetch each job's latest run so a busy unrelated job cannot hide this bot's status.
  const results = useQueries({ queries: jobs.map(job => {
    const filters: RunFilters = { job_id: job.id, since: null, until: null, only_failed: false, limit: 1, offset: 0 };
    return { queryKey: qk.runs(filters), queryFn: () => ipc.listRuns(filters), refetchInterval: 10_000 };
  }) });
  const last = results.flatMap(result => result.data ?? []).sort((a, b) => b.started_at - a.started_at)[0];
  const status = results.some(result => result.isError) ? "Unavailable" : last ? last.ended_at === null ? "Running" : isDeferred(last) ? deferredLabel(last.disposition) : last.timed_out ? "Timed out" : last.exit_code === 0 ? "Success" : "Failed" : results.some(result => result.isPending) ? "Loading…" : "No runs yet";
  return <Link to={`/kronbots/${bot.id}`} className="block rounded-lg border bg-card p-5 space-y-3 hover:border-foreground/30 transition-colors focus-visible:outline focus-visible:outline-2 focus-visible:outline-primary">
    <div className="flex items-center gap-3"><KronbotAvatar name={bot.name} color={bot.avatar_color} size={40} /><div className="min-w-0"><h2 className="text-[15px] font-semibold truncate">{bot.name}</h2><p className="text-xs text-muted-foreground line-clamp-2">{bot.role || "No role yet"}</p></div></div>
    <div className="flex items-center gap-2 text-xs text-muted-foreground"><span className="inline-flex h-5 items-center rounded border px-1.5 text-[11px] font-medium">{runtimeDescription(bot.default_runtime, bot.default_model)}</span><span>{jobs.length} {jobs.length === 1 ? "job" : "jobs"}</span><span className="ml-auto">Last run: {status}</span></div>
    <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground"><span>{latest ? `Memory updated ${relativeTime(latest.created_at)}` : "No memory yet"}</span>{health && <span className="inline-flex items-center gap-1.5" title={health.lines.join("; ") || undefined}><MemoryDot level={health.level} /><span className={health.level === "error" ? "text-destructive" : undefined}>{MEMORY_LEVEL_WORDS[health.level]}</span></span>}{memory && Array.from(memory.memory).length > memory.char_limit && <span className="rounded border border-destructive/30 px-2 py-0.5 text-destructive">over budget</span>}</div>
  </Link>;
}

export function KronbotForm({ bot, onSaved }: { bot?: Kronbot; onSaved?: (id: string) => void }) {
  const qc = useQueryClient();
  const updateMemory = useUpdateKronbot(bot?.id ?? "");
  const { data: secretNames = [] } = useSecretNames();
  const [form, setForm] = useState<NewKronbot>(() => bot ? {
    name: bot.name, role: bot.role, instructions: bot.instructions, working_style: bot.working_style,
    default_runtime: bot.default_runtime ?? null, default_model: bot.default_model, default_tools: bot.default_tools, default_secret_keys: bot.default_secret_keys,
    default_cwd: bot.default_cwd, memory_enabled: bot.memory_enabled, memory_char_limit: bot.memory_char_limit,
  } : { default_runtime: null, name: "", role: "", instructions: "", working_style: "", default_model: null, default_tools: null, default_secret_keys: [], default_cwd: null, memory_enabled: true, memory_char_limit: 4000 });
  const [color, setColor] = useState<string | undefined>(bot?.avatar_color);
  const [createdId, setCreatedId] = useState<string>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string>();
  const [saved, setSaved] = useState(false);
  const { data: supported = ["claude"] } = useSupportedRuntimes();
  const local = isLocal(form.default_runtime);
  const { data: ollamaModels = [] } = useOllamaModels(local);
  // A local bot needs its default model; an old Gemini/Codex bot waits for a new choice.
  const needsModel = local && !form.default_model;
  const canSave = runtimeSupported(form.default_runtime, supported) && !needsModel;
  async function save(event: React.FormEvent) {
    event.preventDefault();
    setSaving(true); setError(undefined);
    try {
      let id = bot?.id ?? createdId;
      if (!id) {
        const created = await ipc.createKronbot(form);
        id = created.id;
        setCreatedId(id);
        if (color) await ipc.updateKronbot(id, { avatar_color: color });
      } else {
        await ipc.updateKronbot(id, { ...form, ...(color ? { avatar_color: color } : {}) });
      }
      await invalidateAfter(qc, "kronbot-saved");
      setSaved(true);
      onSaved?.(id);
    } catch (e) { setError(`${errorMessage(e)}. Check the fields and try saving again.`); }
    finally { setSaving(false); }
  }
  return <div className="space-y-5 max-w-2xl">
    {/* Explicit form ownership keeps SecretsPanel's action buttons from submitting this profile. */}
    <form id="kronbot-profile" onSubmit={save} />
    <div className="flex items-center gap-3"><KronbotAvatar name={form.name || "Kronbot"} color={color ?? palette[0]} size={48} /><Button type="button" variant="outline" size="sm" onClick={() => setColor(palette[(palette.indexOf(color ?? palette[0]) + 1) % palette.length])}>Re-roll color</Button></div>
    <div className="space-y-1"><Label htmlFor="kronbot-name">Name</Label><Input form="kronbot-profile" id="kronbot-name" required maxLength={60} value={form.name} onChange={e => setForm({ ...form, name: e.target.value })} /></div>
    <div className="space-y-1"><Label htmlFor="kronbot-role">Role</Label><Input form="kronbot-profile" id="kronbot-role" placeholder="What this Kronbot does" value={form.role} onChange={e => setForm({ ...form, role: e.target.value })} /></div>
    <div className="space-y-1"><Label htmlFor="kronbot-instructions">Instructions</Label><Textarea form="kronbot-profile" id="kronbot-instructions" rows={5} value={form.instructions} onChange={e => setForm({ ...form, instructions: e.target.value })} /></div>
    <div className="space-y-1"><Label htmlFor="kronbot-style">Working style</Label><Textarea form="kronbot-profile" id="kronbot-style" rows={2} value={form.working_style} onChange={e => setForm({ ...form, working_style: e.target.value })} /></div>
    <details className="rounded-md border bg-card p-4"><summary className="cursor-pointer text-sm font-semibold">Advanced</summary><div className="space-y-4 pt-4">
      <RuntimeFields value={form.default_runtime} onChange={default_runtime => setForm({ ...form, default_runtime, ...(runtimeSupported(form.default_runtime, supported) ? {} : { default_model: null }) })} supported={supported} ollamaModels={ollamaModels} subject="This Kronbot"
        modelField={({ list }) => <div className="space-y-1">
          <Label htmlFor="kronbot-model">Default model</Label>
          <Input form="kronbot-profile" id="kronbot-model" list={list} required={local} aria-invalid={needsModel || undefined} aria-describedby={needsModel ? "kronbot-model-needed" : undefined}
            placeholder={modelPlaceholder(form.default_runtime, ollamaModels)} value={form.default_model ?? ""} onChange={e => setForm({ ...form, default_model: e.target.value || null })} />
          {needsModel && <p id="kronbot-model-needed" className="text-[12.5px] font-medium text-destructive">{LOCAL_NEEDS_MODEL}</p>}
        </div>} />
      {form.default_runtime?.kind === "codex" && supported.includes("codex") && <p role="note" className="rounded-md border border-l-[3px] border-l-muted-foreground bg-muted px-3.5 py-2.5 text-[13px] font-medium"><InfoIcon aria-hidden="true" className="size-4 inline mr-2 text-muted-foreground" />Instructions and memory are added to each prompt, because {runtimeLabel(form.default_runtime)} has no agent setting. Memory still records every change you can revert.</p>}
      {(!form.default_runtime || form.default_runtime.kind === "claude") && <div className="space-y-1"><Label htmlFor="kronbot-tools">Default tools (comma separated)</Label><Input form="kronbot-profile" id="kronbot-tools" placeholder="Claude Code default" value={form.default_tools?.join(", ") ?? ""} onChange={e => setForm({ ...form, default_tools: e.target.value ? e.target.value.split(",").map(tool => tool.trim()) : null })} /></div>}
      <fieldset className="space-y-2"><legend className="text-[11px] font-bold uppercase tracking-[0.08em] text-muted-foreground">Default secrets</legend>{Array.from(new Set([...secretNames, ...form.default_secret_keys])).map(name => <label key={name} className="flex items-center gap-2 text-sm"><input form="kronbot-profile" type="checkbox" checked={form.default_secret_keys.includes(name)} onChange={e => setForm({ ...form, default_secret_keys: e.target.checked ? [...form.default_secret_keys, name] : form.default_secret_keys.filter(key => key !== name) })} />{name}</label>)}</fieldset>
      <SecretsPanel />
      <label className="flex items-center gap-2 text-sm"><input form="kronbot-profile" type="checkbox" disabled={updateMemory.isPending} checked={form.memory_enabled} onChange={e => {
        const previous = form.memory_enabled;
        const next = e.target.checked;
        setForm({ ...form, memory_enabled: next });
        if (bot) updateMemory.mutate({ memory_enabled: next }, { onError: error => {
          setForm(current => ({ ...current, memory_enabled: previous }));
          setError(`${errorMessage(error)}. Try changing memory again.`);
        } });
      }} />Memory enabled{updateMemory.isPending && <Loader2Icon aria-label="Saving memory setting" className="size-4 motion-safe:animate-spin" />}</label>
      <div className="space-y-1"><Label htmlFor="kronbot-limit">Memory character limit</Label><Input form="kronbot-profile" id="kronbot-limit" type="number" required min={500} max={20000} value={form.memory_char_limit} onChange={e => setForm({ ...form, memory_char_limit: Number(e.target.value) })} /></div>
    </div></details>
    {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
    {saved && <p role="status" className="text-sm text-muted-foreground">Kronbot saved. <Link className="underline" to={`/kronbots/${bot?.id ?? createdId}`}>View Kronbot</Link></p>}
    <div className="flex gap-2"><Button type="submit" form="kronbot-profile" disabled={saving || updateMemory.isPending || !canSave}>{saving && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{saving ? "Saving…" : bot || createdId ? "Save Kronbot" : "Create Kronbot"}</Button><Link to={bot ? `/kronbots/${bot.id}` : "/kronbots"}><Button type="button" variant="outline">Cancel</Button></Link></div>
  </div>;
}
