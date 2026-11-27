import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { TestPart } from "./TestPart";
import { fakeBot, refused, renderWithClient, routeInvoke, setReducedMotion } from "./test-utils";
import { Flip, gsap } from "@/lib/motion";
import type { TestQuestion, TestRunRow } from "@/lib/ipc";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const dialog = vi.hoisted(() => ({ open: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => dialog);
const original = window.matchMedia;
afterEach(() => { cleanup(); vi.restoreAllMocks(); invoke.mockReset(); dialog.open.mockReset(); window.matchMedia = original; });

function question(over: Partial<TestQuestion> = {}): TestQuestion {
  return {
    id: "q1", category: "single_fact", tags: [], lang: "en", text: "How long does CI take on macOS?", answer: "About 12 minutes.",
    key_terms: ["12 minutes"], evidence: [["fact-ci-1a2b", "h1"]], origin: "owner", weight: 3, split: "dev", status: "active",
    seeded_kind: null, paraphrase_of: null, created_at: 0, ...over,
  };
}
function run(id: string, created_at: number, per_category: Record<string, unknown>, weighted_score = 80): TestRunRow {
  return { id, consolidation_id: null, phase: "after", per_category, weighted_score, revert_score: null, evidence_intact: null, on_read_path: null, priming_recall: null, fts_recall_at_5: null, duration_ms: 10, created_at };
}

function setup(state: { questions: TestQuestion[]; history?: TestRunRow[] }, extra: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  routeInvoke(invoke, {
    memory_test_history: () => state.history ?? [],
    memory_test_list: () => state.questions,
    memory_list_entities: () => [{ id: "fact-ci-1a2b", title: "CI on macOS", status: "superseded" }],
    memory_test_failing: () => [],
    ...extra,
  });
  return renderWithClient(<TestPart bot={fakeBot()} />);
}

it("score_trend_shows_each_category_and_failing_counts", async () => {
  setup({ questions: [], history: [
    run("t2", 2_000_000_000_000, { single_fact: [2, 3], update: [1, 1] }, 85),
    run("t1", 1_900_000_000_000, { single_fact: [3, 3], update: [1, 1] }, 90),
    { ...run("p1", 2_000_000_000_001, { asked: 6 }), phase: "weekly_priming" },
  ] });
  const table = await screen.findByRole("table");
  const single = within(table).getByText("Single fact").closest("tr")!;
  expect(single).toHaveTextContent("3/3");
  expect(single).toHaveTextContent("2/3");
  expect(single).toHaveTextContent("1 failing");
  expect(within(single).getByRole("img", { name: "2 of 3 passed" })).toBeInTheDocument();
  expect(within(table).getByText("Update").closest("tr")!).toHaveTextContent("all pass");
  expect(within(table).getByText("Weighted score").closest("tr")!).toHaveTextContent("85");
});

it("add_question_calls_ipc_and_shows_backend_state", async () => {
  const state = { questions: [] as TestQuestion[] };
  setup(state, { memory_test_save_question: (args) => {
    const made = question({ id: "q9", text: String((args.question as { question: string }).question) });
    state.questions = [made];
    return made;
  } });
  fireEvent.click(await screen.findByRole("button", { name: "Add question" }));
  const form = screen.getByRole("form", { name: "Add question" });
  fireEvent.change(within(form).getByLabelText("Category"), { target: { value: "update" } });
  fireEvent.change(within(form).getByLabelText("Question"), { target: { value: "Is in-app chat still the plan?" } });
  fireEvent.change(within(form).getByLabelText("Answer"), { target: { value: "No. Telegram first." } });
  fireEvent.change(within(form).getByLabelText("Sources"), { target: { value: "dec-telegram-3c1a, dec-chat-11aa" } });
  fireEvent.click(within(form).getByRole("button", { name: "Save question" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_test_save_question", {
    bot: "bot1", replace: null,
    question: { category: "update", lang: "en", question: "Is in-app chat still the plan?", answer: "No. Telegram first.", must_contain: null, sources: ["dec-telegram-3c1a", "dec-chat-11aa"] },
  }));
  expect(await screen.findByRole("status")).toHaveTextContent("Question added: owner question, weight 3, active.");
  expect(await screen.findByText("Is in-app chat still the plan?")).toBeInTheDocument();
  expect(screen.queryByRole("form")).not.toBeInTheDocument();
});

it("add_question_failure_shows_reason_and_restores", async () => {
  setup({ questions: [] }, { memory_test_save_question: () => { throw refused("unknown memory id `dec-nope`"); } });
  fireEvent.click(await screen.findByRole("button", { name: "Add question" }));
  fireEvent.change(screen.getByLabelText("Question"), { target: { value: "Q?" } });
  fireEvent.change(screen.getByLabelText("Answer"), { target: { value: "A." } });
  fireEvent.change(screen.getByLabelText("Sources"), { target: { value: "dec-nope" } });
  fireEvent.click(screen.getByRole("button", { name: "Save question" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not add the question: unknown memory id `dec-nope`");
  expect((screen.getByLabelText("Sources") as HTMLInputElement).value).toBe("dec-nope");
  expect(screen.getByText("No questions yet. Add one, or import a question file.")).toBeInTheDocument();
});

it("edit_question_calls_ipc_and_shows_backend_state", async () => {
  const state = { questions: [question()] };
  setup(state, { memory_test_save_question: (args) => {
    const made = question({ id: "q2", text: String((args.question as { question: string }).question) });
    state.questions = [made, question({ status: "retired" })];
    return made;
  } });
  fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
  const form = screen.getByRole("form", { name: "Edit question" });
  expect((within(form).getByLabelText("Sources") as HTMLInputElement).value).toBe("fact-ci-1a2b");
  expect((within(form).getByLabelText("Must contain") as HTMLInputElement).value).toBe("12 minutes");
  fireEvent.change(within(form).getByLabelText("Question"), { target: { value: "How long is a macOS CI run?" } });
  fireEvent.click(within(form).getByRole("button", { name: "Save edit" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_test_save_question", {
    bot: "bot1", replace: "q1",
    question: { category: "single_fact", lang: "en", question: "How long is a macOS CI run?", answer: "About 12 minutes.", must_contain: "12 minutes", sources: ["fact-ci-1a2b"] },
  }));
  expect(await screen.findByRole("status")).toHaveTextContent("Saved. The new wording is active; the old one is retired.");
  expect(await screen.findByText("How long is a macOS CI run?")).toBeInTheDocument();
  expect(screen.queryByText("How long does CI take on macOS?")).not.toBeInTheDocument();
});

it("edit_question_failure_shows_reason_and_restores", async () => {
  setup({ questions: [question()] }, { memory_test_save_question: () => { throw refused("an edit must change the question's wording; to change only the answer, retire it and add it again"); } });
  fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
  fireEvent.change(screen.getByLabelText("Answer"), { target: { value: "About 15 minutes." } });
  fireEvent.click(screen.getByRole("button", { name: "Save edit" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not save the edit: an edit must change the question's wording; to change only the answer, retire it and add it again");
  expect((screen.getByLabelText("Answer") as HTMLTextAreaElement).value).toBe("About 15 minutes.");
  expect(screen.getByRole("form", { name: "Edit question" })).toBeInTheDocument();
  expect(screen.getByText("Answer: About 12 minutes.")).toBeInTheDocument();
});

it("needs_confirm_question_shows_what_changed_with_edit_and_retire_only", async () => {
  setup({ questions: [question({ status: "needs_confirm" })] });
  const section = (await screen.findByText("Needs your confirm")).closest("section")!;
  expect(await within(section).findByText("What changed: CI on macOS is now superseded")).toBeInTheDocument();
  expect(within(section).getAllByRole("button").map(button => button.textContent)).toEqual(["Edit", "Retire"]);
  // Said once: not repeated in the question list.
  expect(screen.getByText("No questions yet. Add one, or import a question file.")).toBeInTheDocument();
});

it("retire_calls_ipc_and_shows_backend_state", async () => {
  const state = { questions: [question()] };
  setup(state, { memory_test_retire_question: () => { state.questions = [question({ status: "retired" })]; return question({ status: "retired" }); } });
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  fireEvent.click(await screen.findByRole("button", { name: "Retire" }));
  expect(invoke).not.toHaveBeenCalledWith("memory_test_retire_question", expect.anything());
  confirm.mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Retire" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_test_retire_question", { bot: "bot1", id: "q1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Question retired. It is no longer asked.");
  await waitFor(() => expect(screen.queryByText("How long does CI take on macOS?")).not.toBeInTheDocument());
});

it("retire_failure_shows_reason_and_restores", async () => {
  setup({ questions: [question()] }, { memory_test_retire_question: () => { throw refused("question `q1` is retired"); } });
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(await screen.findByRole("button", { name: "Retire" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not retire the question: question `q1` is retired");
  expect(screen.getByText("How long does CI take on macOS?")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Retire" })).toBeEnabled();
});

const importResult = { dry_run: false, rejected: 1, blocks: [
  { block: "Q1", line: 3, result: "new", reason: null },
  { block: "Q2", line: 11, result: "already_there", reason: null },
  { block: "Q3", line: 19, result: "rejected", reason: "line 22: sources: unknown memory id `dec-nope`" },
] };

it("import_calls_ipc_and_shows_backend_state", async () => {
  const state = { questions: [] as TestQuestion[] };
  dialog.open.mockResolvedValue("/home/me/drafts/scout.md");
  setup(state, { memory_test_import: () => { state.questions = [question({ id: "q5", text: "Imported question?" })]; return importResult; } });
  fireEvent.click(await screen.findByRole("button", { name: "Import file" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_test_import", { bot: "bot1", path: "/home/me/drafts/scout.md", dryRun: false }));
  expect(await screen.findByRole("status")).toHaveTextContent("Imported 1 new, 1 already there, 0 skipped, 1 rejected.");
  expect(await screen.findByText("Imported question?")).toBeInTheDocument();
});

it("import_shows_per_block_result", async () => {
  dialog.open.mockResolvedValue("/home/me/drafts/scout.md");
  setup({ questions: [] }, { memory_test_import: () => importResult });
  fireEvent.click(await screen.findByRole("button", { name: "Import file" }));
  const list = await screen.findByRole("list", { name: "Import result" });
  const items = within(list).getAllByRole("listitem");
  expect(items).toHaveLength(3);
  expect(items[0]).toHaveTextContent("Q1line 3imported");
  expect(items[1]).toHaveTextContent("already there");
  expect(items[2]).toHaveTextContent("Q3line 19rejectedline 22: sources: unknown memory id `dec-nope`");
});

it("import_failure_shows_reason_and_restores", async () => {
  dialog.open.mockResolvedValue("/home/me/drafts/scout.md");
  setup({ questions: [question()] }, { memory_test_import: () => { throw refused("cannot read /home/me/drafts/scout.md: permission denied"); } });
  fireEvent.click(await screen.findByRole("button", { name: "Import file" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not import the file: cannot read /home/me/drafts/scout.md: permission denied");
  expect(screen.queryByRole("list", { name: "Import result" })).not.toBeInTheDocument();
  expect(screen.getByText("How long does CI take on macOS?")).toBeInTheDocument();
});

it("import_cancelled_dialog_calls_nothing", async () => {
  dialog.open.mockResolvedValue(null);
  setup({ questions: [] });
  fireEvent.click(await screen.findByRole("button", { name: "Import file" }));
  await waitFor(() => expect(dialog.open).toHaveBeenCalled());
  expect(invoke).not.toHaveBeenCalledWith("memory_test_import", expect.anything());
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("export_calls_ipc_and_shows_backend_state", async () => {
  setup({ questions: [question()] }, { memory_test_export: () => ({ path: "/data/owner/test-drafts/scout-2026-11-24.md", questions: 1 }) });
  fireEvent.click(await screen.findByRole("button", { name: "Export" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_test_export", { bot: "bot1", path: null }));
  expect(await screen.findByRole("status")).toHaveTextContent("Exported 1 question to /data/owner/test-drafts/scout-2026-11-24.md.");
});

it("export_failure_shows_reason_and_restores", async () => {
  setup({ questions: [question()] }, { memory_test_export: () => { throw refused("cannot write /data/owner/test-drafts: read-only file system"); } });
  fireEvent.click(await screen.findByRole("button", { name: "Export" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not export the questions: cannot write /data/owner/test-drafts: read-only file system");
  expect(screen.getByRole("button", { name: "Export" })).toBeEnabled();
});

it("reduced_motion_runs_no_tween", async () => {
  setReducedMotion(true);
  const to = vi.spyOn(gsap, "to");
  const fromTo = vi.spyOn(gsap, "fromTo");
  const flip = vi.spyOn(Flip, "from");
  const state = { questions: [question(), question({ id: "q2", text: "Second?" })], history: [run("t1", 1, { single_fact: [1, 2] })] };
  setup(state, { memory_test_retire_question: () => { state.questions = [question({ id: "q2", text: "Second?" })]; return question({ status: "retired" }); } });
  expect(await screen.findByRole("img", { name: "1 of 2 passed" })).toBeInTheDocument();
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(screen.getAllByRole("button", { name: "Retire" })[0]);
  expect(await screen.findByRole("status")).toHaveTextContent("Question retired.");
  expect(to).not.toHaveBeenCalled();
  expect(fromTo).not.toHaveBeenCalled();
  expect(flip).not.toHaveBeenCalled();
});

it("failing_questions_listed_from_backend", async () => {
  setup({ questions: [] }, { memory_test_failing: () => [
    { question_id: "q1", text: "How long does CI take on macOS?", category: "single_fact", layer: 1, run_id: "t1", run_at: 1 },
    { question_id: "q2", text: "Is in-app chat still the plan?", category: "update", layer: 2, run_id: "t1", run_at: 1 },
  ] });
  const list = await screen.findByRole("list", { name: "Failing questions" });
  const items = within(list).getAllByRole("listitem");
  expect(items[0]).toHaveTextContent("Single factHow long does CI take on macOS?evidence not reached");
  expect(items[1]).toHaveTextContent("UpdateIs in-app chat still the plan?not answered");
  expect(invoke).toHaveBeenCalledWith("memory_test_failing", { bot: "bot1" });
});

it("failing_questions_empty_state", async () => {
  setup({ questions: [] }, { memory_test_failing: () => [] });
  expect(await screen.findByText("No question failed in the latest test.")).toBeInTheDocument();
});

it("failing_questions_failure_shows_reason", async () => {
  setup({ questions: [] }, { memory_test_failing: () => { throw refused("reading the memory test is refused inside a run"); } });
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not load the failing questions: reading the memory test is refused inside a run");
});

const layer1Result = { layer: 1, started: false, run_id: "t9", weighted_score: 90, revert_score: 90, per_category: { single_fact: [1, 1], abstention: [0, 0] }, owner_evidence_lost: 0 };

it("run_test_calls_ipc_and_shows_backend_state", async () => {
  const state = { questions: [question()], history: [] as TestRunRow[] };
  setup(state, { memory_test_run: () => { state.history = [run("t9", Date.now(), { single_fact: [1, 1] }, 90)]; return layer1Result; } });
  expect(await screen.findByText("No test runs yet. The test runs with each sleep.")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Run test now" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_test_run", { bot: "bot1", layer2: false }));
  expect(await screen.findByRole("status")).toHaveTextContent("Test done. Weighted score 90.");
  const result = screen.getByRole("list", { name: "Test result" });
  expect(within(result).getByText("Single fact")).toBeInTheDocument();
  expect(within(result).getByText("1/1")).toBeInTheDocument();
  expect(within(result).queryByText("Abstention")).not.toBeInTheDocument();
  // The new run row from the backend shows in the trend.
  expect(await screen.findByText("all pass")).toBeInTheDocument();
});

it("run_test_failure_shows_reason_and_restores", async () => {
  setup({ questions: [question()] }, { memory_test_run: () => { throw refused("`scout` uses layout 1 memory; upgrade it first"); } });
  fireEvent.click(await screen.findByRole("button", { name: "Run test now" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not run the test: `scout` uses layout 1 memory; upgrade it first");
  expect(screen.queryByRole("list", { name: "Test result" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Run test now" })).toBeEnabled();
});

it("run_test_with_model_calls_ipc_and_shows_backend_state", async () => {
  const state = { questions: [question()], history: [] as TestRunRow[] };
  setup(state, { memory_test_run: () => { state.history = [run("t9", Date.now(), { single_fact: [0, 1] }, 0)]; return { layer: 2, started: true, unit: "kronloop-test-scout-1" }; } });
  fireEvent.click(await screen.findByRole("checkbox", { name: /Also ask the model \(uses 1–2 of today's 4 upkeep runs\)/ }));
  fireEvent.click(screen.getByRole("button", { name: "Run test now" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_test_run", { bot: "bot1", layer2: true }));
  expect(await screen.findByRole("status")).toHaveTextContent("Test started (kronloop-test-scout-1). The model's answers show here when it is done.");
  expect(screen.queryByRole("list", { name: "Test result" })).not.toBeInTheDocument();
  // When the run row lands, the refreshed trend shows it.
  expect(await screen.findByText("1 failing")).toBeInTheDocument();
});

it("run_test_with_model_failure_shows_reason_and_restores", async () => {
  setup({ questions: [question()] }, { memory_test_run: () => { throw refused("today's upkeep runs for `scout` are used up (the limit counts the last 24 hours); try again later"); } });
  const box = await screen.findByRole("checkbox", { name: /Also ask the model/ });
  fireEvent.click(box);
  fireEvent.click(screen.getByRole("button", { name: "Run test now" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not run the test: today's upkeep runs for `scout` are used up");
  expect(box).toBeChecked();
  expect(screen.getByRole("button", { name: "Run test now" })).toBeEnabled();
  expect(screen.getByText("No test runs yet. The test runs with each sleep.")).toBeInTheDocument();
});
