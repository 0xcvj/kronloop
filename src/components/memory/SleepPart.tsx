import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Loader2Icon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { MemoryDiff, relativeTime } from "@/components/MemoryDiff";
import { MemoryDot } from "@/components/StatusBar";
import { rowIn } from "@/lib/motion";
import type { SleepDryRun, SleepRow, SleepState } from "@/lib/ipc";
import {
  useJobs, useMemoryHealth, useMemorySetSleepTime, useMemorySleep, useMemorySleepApply, useMemorySleepDiscard, useMemorySleepInstall,
  useMemorySleepDryRun, useMemorySleepNow, useMemorySleepRevert, useMemorySleeps,
} from "@/lib/queries";
import type { HealthLevel, Kronbot } from "@/types/relay";
import { MessageLine, SectionHead, Tag, duration, errorText, useMemoryAction } from "./shared";

/** The state of a sleep row in plain words. */
export const SLEEP_STATE_WORDS: Record<SleepState, string> = {
  running: "running",
  completed: "completed",
  completed_mechanical: "completed without the model",
  failed_model: "model failed",
  failed: "failed",
  held: "held for you",
  superseded: "superseded",
  discarded: "discarded",
  reverted: "reverted",
  reverted_by_test: "reverted by the test",
  deferred: "deferred",
};

/** The whole-run guards (spec §7.6), as the backend stores them in `guard_reason`. */
const GUARD_WORDS: Record<string, string> = {
  too_many_removals: "more than 5 files, or more than a quarter of the active files, would be retired",
  playbook_gutted: "the playbook would lose more than half its lines",
  read_path_collapses: "what runs load would shrink by more than half",
  scratch_unsafe: "the sleep's work folder held a link or a kind of file that is not allowed",
  identity_or_owner_touched: "the identity or the owner profile changed during the sleep",
};

const LEVEL_WORDS: Record<HealthLevel, string> = { ok: "Healthy", warn: "Needs a look", error: "Needs you" };
const REVERTABLE: SleepState[] = ["completed", "completed_mechanical"];
const ERROR_STATES: SleepState[] = ["failed", "failed_model", "reverted_by_test"];

/** "15 3 * * *" → "03:15"; anything else stays as it is. */
export function cronTime(cron: string): string {
  const [m, h, ...rest] = cron.trim().split(/\s+/);
  if (rest.join(" ") !== "* * *" || !/^\d+$/.test(m ?? "") || !/^\d+$/.test(h ?? "")) return cron;
  return `${h.padStart(2, "0")}:${m.padStart(2, "0")}`;
}

function score(value: number | null): string {
  return value === null ? "–" : String(Math.round(value * 10) / 10);
}

/** The figures of one sleep, said once. */
function figures(row: SleepRow): string {
  const f = row.figures;
  const parts = [`notes ${f.notes_in} in, ${f.notes_resolved} resolved`, `files ${f.files_changed} changed, ${f.files_rejected} rejected`];
  if (f.test_score_before !== null || f.test_score_after !== null) parts.push(`test ${score(f.test_score_before)} → ${score(f.test_score_after)}`);
  if (f.duration_ms !== null) parts.push(duration(f.duration_ms));
  return parts.join(" · ");
}

/** The backend's refusal of a stale apply: a validation error on field `superseded`. */
function isSuperseded(error: unknown): boolean {
  return !!error && typeof error === "object" && (error as { field?: unknown }).field === "superseded";
}

function guardWords(reason: string | null): string {
  return reason ? GUARD_WORDS[reason] ?? reason : "a safety check tripped";
}

/** The dry run's work list in plain words, one line each. */
export function previewLines(work: SleepDryRun): string[] {
  return [
    ...work.pending_notes.map(note => `Note: ${note.text}`),
    ...work.candidates.map(item => `Candidate: ${item.text}${item.similar ? ` (${item.similar} similar)` : ""}`),
    ...work.duplicate_skills.map(([a, b]) => `Skills that look alike: ${a} and ${b}`),
    ...work.over_limit.map(file => `Over its limit: ${file}`),
    ...work.overrides.map(file => `Override to check: ${file}`),
    ...work.review_skills.map(file => `Skill to review: ${file}`),
    ...work.digests_to_polish.map(file => `Digest to polish: ${file}`),
  ];
}

/** Health line, sleep time, held sleeps, the list of sleeps and their diffs. */
export function SleepPart({ bot }: { bot: Kronbot }) {
  const scope = useRef<HTMLDivElement>(null);
  const sleeps = useMemorySleeps(bot.id);
  const rows = sleeps.data ?? [];
  const action = useMemoryAction(scope, rows.map(row => `${row.id}:${row.state}`).join(","));
  const health = useMemoryHealth(bot.id);
  const mine = health.data?.find(item => item.bot_id === bot.id);
  const { data: jobs = [] } = useJobs();
  const sleepJob = jobs.find(job => job.kronbot_id === bot.id && job.kind === "consolidation");
  const stored = sleepJob ? cronTime(sleepJob.cron) : "";
  const [time, setTime] = useState(stored);
  useEffect(() => { setTime(stored); }, [stored]);
  const [selected, setSelected] = useState<string>();
  const [watching, setWatching] = useState(false);

  const sleepNow = useMemorySleepNow(bot.id);
  const revert = useMemorySleepRevert();
  const apply = useMemorySleepApply();
  const discard = useMemorySleepDiscard();
  const setSleepTime = useMemorySetSleepTime(bot.id);
  const sleepInstall = useMemorySleepInstall(bot.id);
  const dryRun = useMemorySleepDryRun(bot.id);
  const [preview, setPreview] = useState<SleepDryRun | null>(null);

  // A started sleep is its own unit: refresh while one runs, or until the new row shows.
  const running = rows.some(row => row.state === "running");
  useEffect(() => {
    if (!watching) return;
    const timer = window.setTimeout(() => setWatching(false), 60_000);
    return () => window.clearTimeout(timer);
  }, [watching]);
  useEffect(() => {
    if (!running && !watching) return;
    const timer = window.setInterval(() => { void sleeps.refetch(); }, 3000);
    return () => window.clearInterval(timer);
  }, [running, watching]);

  // A new sleep row fades and rises 8 px (not on the first load).
  const seen = useRef<Set<string> | null>(null);
  useLayoutEffect(() => {
    if (!sleeps.data) return;
    const before = seen.current;
    seen.current = new Set(rows.map(row => row.id));
    if (!before) return;
    for (const row of rows) {
      if (before.has(row.id)) continue;
      setWatching(false);
      rowIn(scope.current?.querySelector(`[data-sleep-id="${row.id}"]`), action.reduced());
    }
  }, [sleeps.data]);

  function runNow(mechanicalOnly: boolean) {
    void action.run(mechanicalOnly ? "run-mechanical" : "run", async () => {
      const unit = await sleepNow.mutateAsync(mechanicalOnly);
      setWatching(true);
      return `Sleep started${mechanicalOnly ? " without the model" : ""} (${unit}). It shows in the list below while it runs.`;
    }, { failure: "Could not start a sleep", flip: true });
  }

  function previewSleep() {
    void action.run("preview", async () => {
      // On a refusal the last preview comes back; nothing ran.
      const before = preview;
      setPreview(null);
      setPreview(await dryRun.mutateAsync(undefined).catch((error: unknown) => { setPreview(before); throw error; }));
      return "Preview ready. Nothing was started or changed.";
    }, { failure: "Could not preview the sleep" });
  }

  function changeTime() {
    void action.run("time", async () => {
      // On a refusal the field goes back to the stored time; the backend kept it.
      const result = await setSleepTime.mutateAsync(time).catch((error: unknown) => { setTime(stored); throw error; });
      setTime(result.time);
      return result.installed
        ? `Sleep time is now ${result.time}. The schedule was installed again.`
        : `Sleep time is now ${result.time}. This bot's sleep job is not installed, so nothing runs at that time yet.`;
    }, { failure: "Could not change the sleep time" });
  }

  function installSchedule() {
    void action.run("install", async () => {
      const result = await sleepInstall.mutateAsync(undefined);
      return result.already_installed
        ? "The sleep schedule was already installed. Nothing changed."
        : `Sleep schedule installed. This bot now sleeps each night at ${result.time}.`;
    }, { failure: "Could not install the sleep schedule" });
  }

  function revertSleep(row: SleepRow) {
    if (!confirm(`Revert the sleep of ${new Date(row.started_at).toLocaleString()}? Its files go back to how they were before it, and the notes it resolved are pending again.`)) return;
    void action.run("revert", async () => {
      const result = await revert.mutateAsync(row.id);
      const restored = `${result.restored.length} ${result.restored.length === 1 ? "file" : "files"} restored`;
      const notes = `${result.notes_reopened} ${result.notes_reopened === 1 ? "note" : "notes"} pending again`;
      const conflicts = result.conflicts.length ? ` Changed after the sleep, left as they are for you: ${result.conflicts.join(", ")}.` : "";
      return `Reverted. ${restored}, ${notes}.${conflicts}`;
    }, { failure: "Could not revert", flip: true });
  }

  function decide(row: SleepRow, choice: "apply" | "discard", card: Element | null) {
    const question = choice === "apply"
      ? "Apply the held sleep? Its changes go live now."
      : "Discard the held sleep? Nothing from it goes live.";
    if (!confirm(question)) return;
    void action.run(choice, async () => {
      // A stale apply is refused as superseded; the refetch has already moved the
      // row into the list with its own explanation, so it is said there, once.
      const result = await (choice === "apply" ? apply : discard).mutateAsync(row.id)
        .catch((error: unknown) => { if (isSuperseded(error)) return null; throw error; });
      if (selected === row.id) setSelected(undefined);
      if (!result) return "";
      if (choice === "apply") return result.state === "completed" ? "Applied. The held changes are live." : `The sleep is now ${SLEEP_STATE_WORDS[result.state]}.`;
      return result.state === "discarded" ? "Discarded. Nothing from this sleep went live." : `The sleep is now ${SLEEP_STATE_WORDS[result.state]}.`;
    }, { failure: choice === "apply" ? "Could not apply" : "Could not discard", leave: card });
  }

  const busy = action.pending !== null;
  const spin = (key: string) => action.pending === key && <Loader2Icon className="size-4 motion-safe:animate-spin" />;
  const held = rows.filter(row => row.state === "held");
  const listed = rows.filter(row => row.state !== "held");
  const current = rows.find(row => row.id === selected);

  return <div ref={scope} className="space-y-8">
    <section className="space-y-3">
      <SectionHead>Health</SectionHead>
      {health.isError ? <p role="alert" className="text-sm text-destructive">Could not read the memory health: {errorText(health.error)}</p>
        : !mine ? <p className="text-sm text-muted-foreground">Loading…</p>
        : <p className="flex items-center gap-2 text-sm"><MemoryDot level={mine.level} /><span className="font-medium">{LEVEL_WORDS[mine.level]}</span>
          <span className="text-muted-foreground">{mine.lines.length ? mine.lines.join("; ") : "Nothing needs a look."}</span></p>}
    </section>

    <section className="space-y-3 max-w-2xl">
      <SectionHead>Sleep</SectionHead>
      <div className="flex flex-wrap items-end gap-2">
        <div className="space-y-2"><Label htmlFor="sleep-time">Sleep time</Label>
          <Input id="sleep-time" type="time" className="w-32" value={time} onChange={event => setTime(event.target.value)} /></div>
        <Button variant="outline" disabled={busy || !time || time === stored} onClick={changeTime}>{spin("time")}Change time</Button>
      </div>
      {mine?.sleep_schedule_missing && <div className="flex flex-wrap items-center gap-3">
        <p className="text-sm">No sleep schedule: this bot never sleeps on its own until it is installed.</p>
        <Button size="sm" variant="outline" disabled={busy} onClick={installSchedule}>{spin("install")}Install sleep schedule</Button>
      </div>}
      <div className="flex flex-wrap gap-2">
        <Button disabled={busy} onClick={() => runNow(false)}>{spin("run")}Run now</Button>
        <Button variant="outline" disabled={busy} onClick={() => runNow(true)}>{spin("run-mechanical")}Run now without the model</Button>
        <Button variant="ghost" disabled={busy} onClick={previewSleep}>{spin("preview")}Preview tonight's sleep</Button>
      </div>
      <MessageLine message={action.message} reduced={action.reduced} />
      {preview && <div className="space-y-2">
        {previewLines(preview).length === 0 ? <p className="text-sm text-muted-foreground">Nothing for the sleep to do now.</p>
          : <ul aria-label="Sleep preview" className="divide-y rounded-lg border bg-card">{previewLines(preview).map((line, i) => <li key={i} className="px-4 py-2 text-sm">{line}</li>)}</ul>}
        <p className="text-xs text-muted-foreground">{preview.needs_model ? "The sleep would ask the model about this work." : "No model work: the sleep would run without the model."}</p>
      </div>}
    </section>

    {held.length > 0 && <section className="space-y-3 max-w-2xl">
      <SectionHead>Held for you</SectionHead>
      <ul className="space-y-3">{held.map(row => <HeldCard key={row.id} row={row} busy={busy} spin={spin} open={() => { setSelected(row.id); action.clear(); }} decide={decide} />)}</ul>
    </section>}

    {sleeps.isError ? <p role="alert" className="text-sm text-destructive">Could not load sleeps: {errorText(sleeps.error)}</p>
      : !sleeps.data ? <p className="text-sm text-muted-foreground">Loading sleeps…</p>
      : <div className="grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1.15fr)_minmax(0,1fr)]">
        <section className="space-y-2">
          <SectionHead>Sleeps</SectionHead>
          {listed.length === 0 ? <p className="text-sm text-muted-foreground">No sleeps yet.</p>
            : <ul className="divide-y rounded-lg border bg-card">{listed.map(row => <li key={row.id} data-flip-row data-sleep-id={row.id} className={`px-4 py-3 space-y-1.5 ${row.id === selected ? "bg-muted/60" : ""}`}>
              <button type="button" className="flex w-full items-center gap-3 text-left text-sm rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-primary" aria-expanded={row.id === selected} onClick={() => { setSelected(row.id); action.clear(); }}>
                <Tag tone={ERROR_STATES.includes(row.state) ? "error" : "muted"}>{SLEEP_STATE_WORDS[row.state]}</Tag>
                <span className="text-xs text-muted-foreground">{row.trigger}</span>
                <time className="ml-auto text-xs text-muted-foreground" dateTime={new Date(row.started_at).toISOString()}>{relativeTime(row.started_at)}</time>
              </button>
              <p className="text-xs text-muted-foreground">{figures(row)}</p>
              {row.figures.error && <p className="text-xs text-destructive">{row.figures.error}</p>}
              {row.state === "superseded" && <div className="flex flex-wrap items-center gap-3">
                <p className="text-sm">Files changed since this sleep was held, so nothing was applied. The next sleep redoes the work.</p>
                <Button size="sm" variant="outline" disabled={busy} onClick={() => runNow(false)}>Run now</Button>
              </div>}
            </li>)}</ul>}
        </section>
        <section className="space-y-3">{current && <SleepDetail row={current} busy={busy} spin={spin} revert={revertSleep} />}</section>
      </div>}
  </div>;
}

function HeldCard({ row, busy, spin, open, decide }: {
  row: SleepRow; busy: boolean; spin: (key: string) => React.ReactNode; open: () => void;
  decide: (row: SleepRow, choice: "apply" | "discard", card: Element | null) => void;
}) {
  const card = useRef<HTMLLIElement>(null);
  const files = Object.keys(row.base_hashes);
  return <li ref={card} data-flip-row data-sleep-id={row.id} className="rounded-lg border bg-card px-4 py-3 space-y-2">
    <p className="text-sm">The sleep of {new Date(row.started_at).toLocaleString()} was held: {guardWords(row.figures.guard_reason)}. Nothing went live.</p>
    <p className="text-xs text-muted-foreground">{figures(row)}</p>
    {files.length > 0 && <p className="text-xs text-muted-foreground">Would change: <span className="font-mono">{files.join(", ")}</span></p>}
    <div className="flex flex-wrap gap-2">
      <Button size="sm" disabled={busy} onClick={() => decide(row, "apply", card.current)}>{spin("apply")}Apply</Button>
      <Button size="sm" variant="outline" disabled={busy} onClick={() => decide(row, "discard", card.current)}>{spin("discard")}Discard</Button>
      <Button size="sm" variant="ghost" onClick={open}>Show changes</Button>
    </div>
  </li>;
}

/** One sleep opened: its diffs, and Revert for a completed sleep. */
function SleepDetail({ row, busy, spin, revert }: { row: SleepRow; busy: boolean; spin: (key: string) => React.ReactNode; revert: (row: SleepRow) => void }) {
  const detail = useMemorySleep(row.id);
  const revisions = detail.data?.revisions ?? [];
  return <>
    {REVERTABLE.includes(row.state) && <div><Button variant="outline" disabled={busy} onClick={() => revert(row)}>{spin("revert")}Revert</Button></div>}
    {detail.isError ? <p role="alert" className="text-sm text-destructive">Could not load this sleep: {errorText(detail.error)}</p>
      : !detail.data ? <p className="text-sm text-muted-foreground">Loading changes…</p>
      : revisions.length === 0 ? <p className="text-sm text-muted-foreground">No file changes recorded for this sleep.</p>
      : <ul className="space-y-3">{revisions.map(revision => <li key={revision.id} className="space-y-1">
        <p className="font-mono text-xs">{revision.file}</p>
        <MemoryDiff diff={revision.diff} />
      </li>)}</ul>}
  </>;
}
