import { useRef, useState } from "react";
import { Loader2Icon } from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import type { TestCategory, TestImportResult, TestQuestion, TestQuestionInput, TestRunResult, TestRunRow } from "@/lib/ipc";
import {
  useMemoryEntities, useMemoryTestExport, useMemoryTestFailing, useMemoryTestHistory, useMemoryTestImport, useMemoryTestQuestions,
  useMemoryTestRetireQuestion, useMemoryTestRun, useMemoryTestSaveQuestion,
} from "@/lib/queries";
import type { Kronbot, MemoryEntity } from "@/types/relay";
import { MessageLine, SectionHead, ShareBar, Tag, errorText, useMemoryAction } from "./shared";

const CATEGORIES: TestCategory[] = ["single_fact", "multi_source", "temporal", "update", "abstention"];
const CATEGORY_WORDS: Record<TestCategory, string> = {
  single_fact: "Single fact", multi_source: "Multi source", temporal: "Temporal", update: "Update", abstention: "Abstention",
};
const BLOCK_WORDS: Record<TestImportResult["blocks"][number]["result"], string> = {
  new: "imported", already_there: "already there", skipped: "skipped (keep: no)", rejected: "rejected",
};
/** How many test runs the trend shows. */
const TREND_RUNS = 7;

/** `per_category` of a layer 1 row: {category: [passed, total]}. Anything else reads as no data. */
export function categoryCounts(row: TestRunRow, category: string): [number, number] | null {
  const value = row.per_category[category];
  if (!Array.isArray(value) || value.length < 2) return null;
  const [passed, total] = value as unknown[];
  return typeof passed === "number" && typeof total === "number" ? [passed, total] : null;
}

/** The answer's sources as the owner types them: ids split at commas or spaces. */
function sourceIds(text: string): string[] {
  return text.split(/[\s,]+/).map(id => id.trim()).filter(Boolean);
}

type Draft = { category: TestCategory; lang: "en" | "nl"; question: string; answer: string; must_contain: string; sources: string };
const EMPTY: Draft = { category: "single_fact", lang: "en", question: "", answer: "", must_contain: "", sources: "" };
function draftOf(q: TestQuestion): Draft {
  return { category: q.category, lang: q.lang, question: q.text, answer: q.answer, must_contain: q.key_terms.join("; "), sources: q.evidence.map(([id]) => id).join(", ") };
}
function inputOf(d: Draft): TestQuestionInput {
  return { category: d.category, lang: d.lang, question: d.question, answer: d.answer, must_contain: d.must_contain.trim() || null, sources: sourceIds(d.sources) };
}

/** Score trend per category, questions that need a confirm, the question list, add / edit / retire, import and export. */
export function TestPart({ bot }: { bot: Kronbot }) {
  const scope = useRef<HTMLDivElement>(null);
  const history = useMemoryTestHistory(bot.id);
  const questions = useMemoryTestQuestions(bot.id);
  const live = (questions.data ?? []).filter(q => q.status !== "retired");
  const action = useMemoryAction(scope, live.map(q => q.id).join(","));
  const confirmable = live.filter(q => q.status === "needs_confirm");
  const listed = live.filter(q => q.status !== "needs_confirm");
  const entities = useMemoryEntities(bot.id);
  const failing = useMemoryTestFailing(bot.id);

  const save = useMemoryTestSaveQuestion(bot.id);
  const retire = useMemoryTestRetireQuestion(bot.id);
  const importFile = useMemoryTestImport(bot.id);
  const exportFile = useMemoryTestExport(bot.id);
  const testRun = useMemoryTestRun(bot.id);

  // The form: closed, adding, or editing one question (its id).
  const [form, setForm] = useState<{ replace: string | null; draft: Draft } | null>(null);
  const [imported, setImported] = useState<TestImportResult | null>(null);
  // "Run test now": ask the model too, and the layer 1 result shown in place.
  const [withModel, setWithModel] = useState(false);
  const [ran, setRan] = useState<Extract<TestRunResult, { layer: 1 }> | null>(null);

  function submit() {
    if (!form) return;
    const { replace, draft } = form;
    void action.run("save", async () => {
      const made = await save.mutateAsync({ question: inputOf(draft), replace });
      setForm(null);
      return replace
        ? `Saved. The new wording is ${made.status}; the old one is retired.`
        : `Question added: ${made.origin} question, weight ${made.weight}, ${made.status}.`;
    }, { failure: replace ? "Could not save the edit" : "Could not add the question", flip: true });
  }

  function retireQuestion(q: TestQuestion, row: Element | null) {
    if (!confirm(`Retire this question? It is no longer asked.\n\n${q.text}`)) return;
    void action.run(`retire:${q.id}`, async () => {
      const after = await retire.mutateAsync(q.id);
      if (form?.replace === q.id) setForm(null);
      return after.status === "retired" ? "Question retired. It is no longer asked." : `The question is still ${after.status}.`;
    }, { failure: "Could not retire the question", leave: row });
  }

  function importQuestions() {
    void action.run("import", async () => {
      const path = await openDialog({ multiple: false, directory: false, title: "Import test questions", filters: [{ name: "Question file", extensions: ["md", "txt"] }] });
      if (typeof path !== "string") return "";
      const result = await importFile.mutateAsync({ path });
      setImported(result);
      const count = (kind: string) => result.blocks.filter(block => block.result === kind).length;
      return `Imported ${count("new")} new, ${count("already_there")} already there, ${count("skipped")} skipped, ${result.rejected} rejected.`;
    }, { failure: "Could not import the file", flip: true });
  }

  function exportQuestions() {
    void action.run("export", async () => {
      const result = await exportFile.mutateAsync(null);
      return `Exported ${result.questions} ${result.questions === 1 ? "question" : "questions"} to ${result.path}.`;
    }, { failure: "Could not export the questions" });
  }

  function runTest() {
    void action.run("test-run", async () => {
      // On a refusal the last result comes back; nothing new ran.
      const before = ran;
      setRan(null);
      const result = await testRun.mutateAsync(withModel).catch((error: unknown) => { setRan(before); throw error; });
      if (result.layer === 2) return `Test started (${result.unit}). The model's answers show here when it is done.`;
      setRan(result);
      return `Test done. Weighted score ${Math.round(result.weighted_score * 10) / 10}.`;
    }, { failure: "Could not run the test" });
  }

  const busy = action.pending !== null;
  const spin = (key: string) => action.pending === key && <Loader2Icon className="size-4 motion-safe:animate-spin" />;
  const formFor = (id: string | null) => form && form.replace === id
    ? <QuestionForm draft={form.draft} editing={id !== null} busy={busy} saving={action.pending === "save"} onChange={draft => setForm({ replace: id, draft })} onSave={submit} onCancel={() => setForm(null)} />
    : null;

  return <div ref={scope} className="space-y-8">
    <section className="space-y-3">
      <SectionHead>Score per category</SectionHead>
      {history.isError ? <p role="alert" className="text-sm text-destructive">Could not load the test history: {errorText(history.error)}</p>
        : !history.data ? <p className="text-sm text-muted-foreground">Loading test history…</p>
        : <Trend rows={history.data} reduced={action.reduced} />}
    </section>

    <section className="space-y-3 max-w-2xl">
      <SectionHead>Run the test now</SectionHead>
      <label className="flex items-center gap-2 text-sm cursor-pointer">
        <input type="checkbox" checked={withModel} disabled={busy} onChange={event => setWithModel(event.target.checked)} />
        Also ask the model (uses 1–2 of today's 4 upkeep runs)
      </label>
      <Button disabled={busy} onClick={runTest}>{spin("test-run")}Run test now</Button>
      {action.message?.key === "test-run" && <MessageLine message={action.message} reduced={action.reduced} />}
      {ran && <ul aria-label="Test result" className="divide-y rounded-lg border bg-card">
        {CATEGORIES.map(category => { const counts = ran.per_category[category]; return counts && counts[1] > 0
          ? <li key={category} className="px-4 py-2 flex items-center gap-3 text-sm"><span>{CATEGORY_WORDS[category]}</span><span className="ml-auto font-mono text-xs">{counts[0]}/{counts[1]}</span></li>
          : null; })}
        {ran.owner_evidence_lost > 0 && <li className="px-4 py-2 text-sm text-destructive">{ran.owner_evidence_lost} of your questions lost their evidence</li>}
      </ul>}
    </section>

    <section className="space-y-2 max-w-3xl">
      <SectionHead>Failing now</SectionHead>
      {failing.isError ? <p role="alert" className="text-sm text-destructive">Could not load the failing questions: {errorText(failing.error)}</p>
        : !failing.data ? <p className="text-sm text-muted-foreground">Loading failing questions…</p>
        : failing.data.length === 0 ? <p className="text-sm text-muted-foreground">No question failed in the latest test.</p>
        : <ul aria-label="Failing questions" className="divide-y rounded-lg border bg-card">{failing.data.map(item => <li key={`${item.question_id}:${item.layer}`} className="px-4 py-3 flex flex-wrap items-center gap-3 text-sm">
          <Tag>{CATEGORY_WORDS[item.category] ?? item.category}</Tag>
          <span>{item.text}</span>
          <span className="ml-auto text-xs text-muted-foreground">{item.layer === 1 ? "evidence not reached" : "not answered"}</span>
        </li>)}</ul>}
    </section>

    <section className="space-y-3 max-w-2xl">
      <div className="flex flex-wrap gap-2">
        <Button disabled={busy} onClick={() => { setForm({ replace: null, draft: EMPTY }); action.clear(); }}>Add question</Button>
        <Button variant="outline" disabled={busy} onClick={importQuestions}>{spin("import")}Import file</Button>
        <Button variant="outline" disabled={busy} onClick={exportQuestions}>{spin("export")}Export</Button>
      </div>
      {action.message?.key !== "test-run" && <MessageLine message={action.message} reduced={action.reduced} />}
      {formFor(null)}
      {imported && <ul aria-label="Import result" className="divide-y rounded-lg border bg-card">{imported.blocks.map(block => <li key={`${block.block}:${block.line}`} className="px-4 py-2 flex flex-wrap items-center gap-3 text-sm">
        <span className="font-mono text-xs">{block.block}</span>
        <span className="text-xs text-muted-foreground">line {block.line}</span>
        <Tag tone={block.result === "rejected" ? "error" : "muted"}>{BLOCK_WORDS[block.result]}</Tag>
        {block.reason && <span className="text-xs text-muted-foreground">{block.reason}</span>}
      </li>)}</ul>}
    </section>

    {questions.isError ? <p role="alert" className="text-sm text-destructive">Could not load the questions: {errorText(questions.error)}</p>
      : !questions.data ? <p className="text-sm text-muted-foreground">Loading questions…</p>
      : <>
        {confirmable.length > 0 && <section className="space-y-2 max-w-3xl">
          <SectionHead>Needs your confirm</SectionHead>
          <p className="text-sm text-muted-foreground">The memory behind these answers changed. Edit the question to the new answer, or retire it.</p>
          <ul className="divide-y rounded-lg border bg-card">{confirmable.map(q => <QuestionRow key={q.id} q={q} busy={busy} spin={spin} entities={entities.data}
            edit={() => { setForm({ replace: q.id, draft: draftOf(q) }); action.clear(); }} retire={retireQuestion}>{formFor(q.id)}</QuestionRow>)}</ul>
        </section>}
        <section className="space-y-2 max-w-3xl">
          <SectionHead>Questions</SectionHead>
          {listed.length === 0 ? <p className="text-sm text-muted-foreground">No questions yet. Add one, or import a question file.</p>
            : <ul className="divide-y rounded-lg border bg-card">{listed.map(q => <QuestionRow key={q.id} q={q} busy={busy} spin={spin}
              edit={() => { setForm({ replace: q.id, draft: draftOf(q) }); action.clear(); }} retire={retireQuestion}>{formFor(q.id)}</QuestionRow>)}</ul>}
        </section>
      </>}
  </div>;
}

/** Layer 1 results of the nightly test ("after" rows), oldest to newest; the last column is the latest share passed. */
function Trend({ rows, reduced }: { rows: TestRunRow[]; reduced: () => boolean }) {
  const runs = rows.filter(row => row.phase === "after").sort((a, b) => a.created_at - b.created_at).slice(-TREND_RUNS);
  if (runs.length === 0) return <p className="text-sm text-muted-foreground">No test runs yet. The test runs with each sleep.</p>;
  const latest = runs[runs.length - 1];
  return <table className="w-full max-w-3xl text-sm">
    <thead className="text-left text-muted-foreground">
      <tr className="border-b"><th className="py-2 font-medium">Category</th>
        {runs.map(run => <th key={run.id} className="px-2 font-mono text-xs font-normal">{new Date(run.created_at).toLocaleDateString(undefined, { day: "numeric", month: "short" })}</th>)}
        <th className="w-40 font-medium">Latest</th></tr>
    </thead>
    <tbody>
      {CATEGORIES.map(category => {
        const now = categoryCounts(latest, category);
        const failing = now ? now[1] - now[0] : 0;
        return <tr key={category} className="border-b">
          <td className="py-2">{CATEGORY_WORDS[category]}</td>
          {runs.map(run => { const counts = categoryCounts(run, category); return <td key={run.id} className="px-2 font-mono text-xs">{counts ? `${counts[0]}/${counts[1]}` : "–"}</td>; })}
          <td className="space-y-1 py-2">{now && now[1] > 0 ? <>
            <ShareBar ratio={now[0] / now[1]} tone={failing > 0 ? "error" : "muted"} reduced={reduced} label={`${now[0]} of ${now[1]} passed`} />
            <span className={`text-xs ${failing > 0 ? "text-destructive" : "text-muted-foreground"}`}>{failing > 0 ? `${failing} failing` : "all pass"}</span>
          </> : <span className="text-xs text-muted-foreground">no questions</span>}</td>
        </tr>;
      })}
      <tr><td className="py-2 font-medium">Weighted score</td>
        {runs.map(run => <td key={run.id} className="px-2 font-mono text-xs">{run.weighted_score === null ? "–" : Math.round(run.weighted_score * 10) / 10}</td>)}
        <td /></tr>
    </tbody>
  </table>;
}

function QuestionRow({ q, busy, spin, entities, edit, retire, children }: {
  q: TestQuestion; busy: boolean; spin: (key: string) => React.ReactNode; entities?: MemoryEntity[];
  edit: () => void; retire: (q: TestQuestion, row: Element | null) => void; children?: React.ReactNode;
}) {
  const row = useRef<HTMLLIElement>(null);
  return <li ref={row} data-flip-row className="px-4 py-3 space-y-1.5">
    <div className="flex flex-wrap items-center gap-2">
      <Tag>{CATEGORY_WORDS[q.category]}</Tag>
      <span className="text-xs text-muted-foreground">{q.origin}, weight {q.weight}{q.lang === "nl" ? ", Dutch" : ""}</span>
      {q.status === "stale" && <Tag title="The memory behind it changed; the next sleep may write a new one.">stale</Tag>}
    </div>
    <p className="text-sm">{q.text}</p>
    <p className="text-sm text-muted-foreground">Answer: {q.answer}</p>
    {q.status === "needs_confirm" && <p className="text-sm">What changed: {changed(q, entities)}</p>}
    {children ?? <div className="flex gap-2">
      <Button size="sm" variant="outline" disabled={busy} onClick={edit}>Edit</Button>
      <Button size="sm" variant="ghost" disabled={busy} onClick={() => retire(q, row.current)}>{spin(`retire:${q.id}`)}Retire</Button>
    </div>}
  </li>;
}

/** The evidence of a question that is no longer current, from the bot's index. */
function changed(q: TestQuestion, entities?: MemoryEntity[]): string {
  if (!entities) return "loading…";
  const lines = q.evidence.map(([id]) => {
    const entity = entities.find(item => item.id === id);
    if (!entity) return `${id} is no longer in memory`;
    return entity.status === "active" ? null : `${entity.title || id} is now ${entity.status}`;
  }).filter(Boolean);
  return lines.length ? lines.join("; ") : "the files it cites changed";
}

function QuestionForm({ draft, editing, busy, saving, onChange, onSave, onCancel }: {
  draft: Draft; editing: boolean; busy: boolean; saving: boolean;
  onChange: (draft: Draft) => void; onSave: () => void; onCancel: () => void;
}) {
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) => onChange({ ...draft, [key]: value });
  const id = editing ? "edit" : "add";
  return <form aria-label={editing ? "Edit question" : "Add question"} className="space-y-3 rounded-lg border bg-card p-4" onSubmit={event => { event.preventDefault(); onSave(); }}>
    <div className="flex flex-wrap gap-3">
      <div className="space-y-2"><Label htmlFor={`${id}-category`}>Category</Label>
        <select id={`${id}-category`} className="h-[42px] rounded-md border bg-card px-3 text-sm" value={draft.category} onChange={event => set("category", event.target.value as TestCategory)}>
          {CATEGORIES.map(category => <option key={category} value={category}>{CATEGORY_WORDS[category]}</option>)}
        </select></div>
      <div className="space-y-2"><Label htmlFor={`${id}-lang`}>Language</Label>
        <select id={`${id}-lang`} className="h-[42px] rounded-md border bg-card px-3 text-sm" value={draft.lang} onChange={event => set("lang", event.target.value as "en" | "nl")}>
          <option value="en">English</option><option value="nl">Dutch</option>
        </select></div>
    </div>
    <div className="space-y-2"><Label htmlFor={`${id}-question`}>Question</Label><Textarea id={`${id}-question`} rows={2} value={draft.question} onChange={event => set("question", event.target.value)} /></div>
    <div className="space-y-2"><Label htmlFor={`${id}-answer`}>Answer</Label><Textarea id={`${id}-answer`} rows={2} value={draft.answer} onChange={event => set("answer", event.target.value)} /></div>
    <div className="space-y-2"><Label htmlFor={`${id}-must`}>Must contain</Label><Input id={`${id}-must`} value={draft.must_contain} placeholder="Terms separated by ; (empty: taken from the answer)" onChange={event => set("must_contain", event.target.value)} /></div>
    <div className="space-y-2"><Label htmlFor={`${id}-sources`}>Sources</Label><Input id={`${id}-sources`} value={draft.sources} placeholder="Memory ids that hold the answer (empty for abstention)" onChange={event => set("sources", event.target.value)} /></div>
    <div className="flex gap-2">
      <Button type="submit" disabled={busy || !draft.question.trim() || !draft.answer.trim()}>{saving && <Loader2Icon className="size-4 motion-safe:animate-spin" />}{editing ? "Save edit" : "Save question"}</Button>
      <Button type="button" variant="ghost" disabled={busy} onClick={onCancel}>Cancel</Button>
    </div>
  </form>;
}
