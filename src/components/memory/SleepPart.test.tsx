import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SleepPart } from "./SleepPart";
import { fakeBot, refused, renderWithClient, routeInvoke, setReducedMotion } from "./test-utils";
import { Flip, gsap } from "@/lib/motion";
import type { SleepRow } from "@/lib/ipc";
import type { BotMemoryHealth, Job } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const original = window.matchMedia;
afterEach(() => { cleanup(); vi.restoreAllMocks(); invoke.mockReset(); window.matchMedia = original; });

function sleep(over: Partial<SleepRow> = {}, figures: Partial<SleepRow["figures"]> = {}): SleepRow {
  return {
    id: "s1", bot_id: "bot1", trigger: "schedule", state: "completed", started_at: Date.now() - 3_600_000, ended_at: Date.now() - 3_500_000,
    invocations_used: 1, retry_at: null, base_hashes: {}, ...over,
    figures: {
      run_id: null, notes_in: 4, notes_resolved: 3, candidates_in: 0, candidates_resolved: 0, files_changed: 2, files_rejected: 1,
      chars_before: null, chars_after: null, test_score_before: 80, test_score_after: 85, duration_ms: 80_000, tokens_in: null, tokens_out: null,
      guard_reason: null, error: null, retry_at: null, work_dir: null, ...figures,
    },
  };
}
function health(over: Partial<BotMemoryHealth> = {}): BotMemoryHealth[] {
  return [{ bot_id: "bot1", slug: "scout", level: "ok", lines: [], pending_notes: 0, over_limit_files: 0, review_items: 0, quarantined: false, legacy_block: false, trust_policy: "standard", sleep_schedule_missing: false, ...over }];
}
function sleepJob(cron: string): Partial<Job> {
  return { id: "j-sleep", name: "scout-sleep", kronbot_id: "bot1", kind: "consolidation", cron, enabled: true };
}
const revision = { id: "rev1", file: "facts/ci.md", diff: "-old line\n+new line\n" };

/** Handlers for a part with `rows`; extra handlers override. */
function setup(state: { rows: SleepRow[]; cron?: string }, extra: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  routeInvoke(invoke, {
    memory_list_sleeps: () => state.rows,
    memory_get_sleep: (args) => ({ ...state.rows.find(row => row.id === args.id)!, revisions: [revision] }),
    memory_health: () => health(),
    list_jobs: () => [sleepJob(state.cron ?? "0 3 * * *")],
    ...extra,
  });
  return renderWithClient(<SleepPart bot={fakeBot()} />);
}

it("run_now_calls_ipc_and_shows_backend_state", async () => {
  const state = { rows: [] as SleepRow[] };
  setup(state, { memory_sleep_now: () => { state.rows = [sleep({ id: "s9", state: "running", trigger: "manual" })]; return "kronloop-sleep-scout.service"; } });
  expect(await screen.findByText("No sleeps yet.")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Run now" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_sleep_now", { bot: "bot1", mechanicalOnly: false }));
  expect(await screen.findByRole("status")).toHaveTextContent("Sleep started (kronloop-sleep-scout.service).");
  expect(await screen.findByText("running")).toBeInTheDocument();
});

it("run_now_failure_shows_reason_and_restores", async () => {
  setup({ rows: [] }, { memory_sleep_now: () => { throw refused("a sleep is running for scout"); } });
  fireEvent.click(await screen.findByRole("button", { name: "Run now" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not start a sleep: a sleep is running for scout");
  expect(screen.getByText("No sleeps yet.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Run now" })).toBeEnabled();
});

it("run_now_without_the_model_calls_ipc_and_shows_backend_state", async () => {
  const state = { rows: [] as SleepRow[] };
  setup(state, { memory_sleep_now: () => { state.rows = [sleep({ id: "s9", state: "completed_mechanical", trigger: "manual" })]; return "unit-m"; } });
  fireEvent.click(await screen.findByRole("button", { name: "Run now without the model" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_sleep_now", { bot: "bot1", mechanicalOnly: true }));
  expect(await screen.findByRole("status")).toHaveTextContent("Sleep started without the model (unit-m).");
  expect(await screen.findByText("completed without the model")).toBeInTheDocument();
});

it("run_now_without_the_model_failure_shows_reason_and_restores", async () => {
  setup({ rows: [] }, { memory_sleep_now: () => { throw refused("scout is quarantined"); } });
  fireEvent.click(await screen.findByRole("button", { name: "Run now without the model" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not start a sleep: scout is quarantined");
  expect(screen.getByText("No sleeps yet.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Run now without the model" })).toBeEnabled();
});

it("change_time_calls_ipc_and_shows_backend_state", async () => {
  const state = { rows: [] as SleepRow[], cron: "0 3 * * *" };
  setup(state, { memory_set_sleep_time: (args) => { state.cron = "30 4 * * *"; return { cron: state.cron, time: String(args.time), job: "scout-sleep", installed: true }; } });
  const input = await screen.findByLabelText("Sleep time") as HTMLInputElement;
  await waitFor(() => expect(input.value).toBe("03:00"));
  fireEvent.change(input, { target: { value: "04:30" } });
  fireEvent.click(screen.getByRole("button", { name: "Change time" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_set_sleep_time", { bot: "bot1", time: "04:30" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Sleep time is now 04:30. The schedule was installed again.");
  expect(input.value).toBe("04:30");
  expect(screen.getByRole("button", { name: "Change time" })).toBeDisabled();
});

it("change_time_failure_shows_reason_and_restores", async () => {
  setup({ rows: [] }, { memory_set_sleep_time: () => { throw refused("the scheduler could not install the new sleep time: denied; the sleep time stays 03:00"); } });
  const input = await screen.findByLabelText("Sleep time") as HTMLInputElement;
  await waitFor(() => expect(input.value).toBe("03:00"));
  fireEvent.change(input, { target: { value: "04:30" } });
  fireEvent.click(screen.getByRole("button", { name: "Change time" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not change the sleep time: the scheduler could not install the new sleep time: denied; the sleep time stays 03:00");
  expect(input.value).toBe("03:00");
});

it("install_sleep_calls_ipc_and_shows_backend_state", async () => {
  const state = { missing: true };
  routeInvoke(invoke, {
    memory_list_sleeps: () => [],
    memory_health: () => state.missing
      ? health({ level: "warn", lines: ["no sleep schedule — install it"], sleep_schedule_missing: true })
      : health(),
    list_jobs: () => state.missing ? [] : [sleepJob("0 22 * * *")],
    memory_sleep_install: () => {
      state.missing = false;
      return { installed: ["kronloop-sleep-scout", "kronloop-due-check"], already_installed: false, job: "kronloop-sleep-scout", cron: "0 22 * * *", time: "22:00" };
    },
  });
  renderWithClient(<SleepPart bot={fakeBot()} />);
  expect(await screen.findByText("No sleep schedule: this bot never sleeps on its own until it is installed.")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Install sleep schedule" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_sleep_install", { bot: "bot1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Sleep schedule installed. This bot now sleeps each night at 22:00.");
  // Refetched from the backend in place: the block is gone, the time is filled in.
  await waitFor(() => expect(screen.queryByRole("button", { name: "Install sleep schedule" })).not.toBeInTheDocument());
  expect(await screen.findByText("Nothing needs a look.")).toBeInTheDocument();
  await waitFor(() => expect((screen.getByLabelText("Sleep time") as HTMLInputElement).value).toBe("22:00"));
});

it("install_sleep_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    memory_list_sleeps: () => [],
    memory_health: () => health({ level: "warn", lines: ["no sleep schedule — install it"], sleep_schedule_missing: true }),
    list_jobs: () => [],
    memory_sleep_install: () => { throw refused("scheduler install of kronloop-sleep-scout failed: denied"); },
  });
  renderWithClient(<SleepPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Install sleep schedule" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not install the sleep schedule: scheduler install of kronloop-sleep-scout failed: denied");
  expect(screen.getByRole("button", { name: "Install sleep schedule" })).toBeEnabled();
  expect(screen.getByText("No sleep schedule: this bot never sleeps on its own until it is installed.")).toBeInTheDocument();
});

it("revert_calls_ipc_and_shows_backend_state", async () => {
  const state = { rows: [sleep()] };
  setup(state, { memory_sleep_revert: () => { state.rows = [sleep({ state: "reverted" })]; return { restored: ["facts/ci.md", "skills/a.md"], conflicts: ["facts/b.md"], revision_ids: ["r2"], notes_reopened: 1 }; } });
  fireEvent.click(await screen.findByRole("button", { name: /completed/ }));
  expect(await screen.findByText("facts/ci.md")).toBeInTheDocument();
  expect(screen.getByLabelText("Memory diff")).toHaveTextContent("+new line");
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  fireEvent.click(screen.getByRole("button", { name: "Revert" }));
  expect(invoke).not.toHaveBeenCalledWith("memory_sleep_revert", expect.anything());
  confirm.mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Revert" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_sleep_revert", { id: "s1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Reverted. 2 files restored, 1 note pending again. Changed after the sleep, left as they are for you: facts/b.md.");
  expect(await screen.findByText("reverted")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Revert" })).not.toBeInTheDocument();
});

it("revert_failure_shows_reason_and_restores", async () => {
  setup({ rows: [sleep()] }, { memory_sleep_revert: () => { throw refused("the bot is busy: a run holds its lock"); } });
  fireEvent.click(await screen.findByRole("button", { name: /completed/ }));
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(await screen.findByRole("button", { name: "Revert" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not revert: the bot is busy: a run holds its lock");
  expect(screen.getByText("completed")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Revert" })).toBeEnabled();
});

const heldRow = () => sleep({ id: "h1", state: "held", base_hashes: { "facts/a.md": "abc", "facts/new.md": null } }, { guard_reason: "too_many_removals" });

it("held_run_shows_apply_and_discard", async () => {
  setup({ rows: [heldRow()] });
  expect(await screen.findByText(/was held: more than 5 files, or more than a quarter of the active files, would be retired\. Nothing went live\./)).toBeInTheDocument();
  expect(screen.getByText("facts/a.md, facts/new.md")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Apply" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Discard" })).toBeInTheDocument();
  // Said once: the held sleep is not repeated in the list.
  expect(screen.getByText("No sleeps yet.")).toBeInTheDocument();
});

it("apply_calls_ipc_and_shows_backend_state", async () => {
  const state = { rows: [heldRow()] };
  setup(state, { memory_sleep_apply: () => { state.rows = [sleep({ id: "h1", state: "completed" })]; return { id: "h1", state: "completed" }; } });
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  fireEvent.click(await screen.findByRole("button", { name: "Apply" }));
  expect(invoke).not.toHaveBeenCalledWith("memory_sleep_apply", expect.anything());
  confirm.mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_sleep_apply", { id: "h1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Applied. The held changes are live.");
  await waitFor(() => expect(screen.queryByText("Held for you")).not.toBeInTheDocument());
  expect(screen.getByText("completed")).toBeInTheDocument();
});

it("apply_failure_shows_reason_and_restores", async () => {
  setup({ rows: [heldRow()] }, { memory_sleep_apply: () => { throw refused("the bot is busy: a run holds its lock"); } });
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(await screen.findByRole("button", { name: "Apply" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not apply: the bot is busy: a run holds its lock");
  expect(screen.getByText("Held for you")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Apply" })).toBeEnabled();
});

it("discard_calls_ipc_and_shows_backend_state", async () => {
  const state = { rows: [heldRow()] };
  setup(state, { memory_sleep_discard: () => { state.rows = [sleep({ id: "h1", state: "discarded" })]; return { id: "h1", state: "discarded" }; } });
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_sleep_discard", { id: "h1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Discarded. Nothing from this sleep went live.");
  expect(await screen.findByText("discarded")).toBeInTheDocument();
  expect(screen.queryByText("Held for you")).not.toBeInTheDocument();
});

it("discard_failure_shows_reason_and_restores", async () => {
  setup({ rows: [heldRow()] }, { memory_sleep_discard: () => { throw refused("sleep h1 is not held"); } });
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not discard: sleep h1 is not held");
  expect(screen.getByRole("button", { name: "Discard" })).toBeEnabled();
});

it("superseded_run_explains_and_offers_run_now", async () => {
  setup({ rows: [sleep({ id: "x1", state: "superseded" })] }, { memory_sleep_now: () => "unit-x" });
  const row = (await screen.findByText(/Files changed since this sleep was held, so nothing was applied\. The next sleep redoes the work\./)).closest("li")!;
  const runNow = Array.from(row.querySelectorAll("button")).find(button => button.textContent === "Run now")!;
  fireEvent.click(runNow);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_sleep_now", { bot: "bot1", mechanicalOnly: false }));
  expect(await screen.findByRole("status")).toHaveTextContent("Sleep started (unit-x).");
});

it("health_line_reads_the_backend_level_in_words", async () => {
  routeInvoke(invoke, {
    memory_list_sleeps: () => [],
    memory_health: () => health({ level: "error", lines: ["3 sleep failures in a row"] }),
    list_jobs: () => [],
  });
  renderWithClient(<SleepPart bot={fakeBot()} />);
  expect(await screen.findByText("Needs you")).toBeInTheDocument();
  expect(screen.getByText("3 sleep failures in a row")).toBeInTheDocument();
});

it("reduced_motion_runs_no_tween", async () => {
  setReducedMotion(true);
  const to = vi.spyOn(gsap, "to");
  const fromTo = vi.spyOn(gsap, "fromTo");
  const flip = vi.spyOn(Flip, "from");
  const state = { rows: [heldRow()] };
  setup(state, { memory_sleep_apply: () => { state.rows = [sleep({ id: "h1", state: "completed" }), sleep({ id: "n1", state: "completed" })]; return { id: "h1", state: "completed" }; } });
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(await screen.findByRole("button", { name: "Apply" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Applied.");
  expect(to).not.toHaveBeenCalled();
  expect(fromTo).not.toHaveBeenCalled();
  expect(flip).not.toHaveBeenCalled();
  cleanup();
  // Control: with no preference the held card leaves with a tween.
  setReducedMotion(false);
  state.rows = [heldRow()];
  setup(state, { memory_sleep_apply: () => { state.rows = [sleep({ id: "h1", state: "completed" })]; return { id: "h1", state: "completed" }; } });
  fireEvent.click(await screen.findByRole("button", { name: "Apply" }));
  await waitFor(() => expect(to).toHaveBeenCalled());
});

it("apply_superseded_is_said_once_in_the_row", async () => {
  const state = { rows: [heldRow()] };
  setup(state, { memory_sleep_apply: () => {
    state.rows = [sleep({ id: "h1", state: "superseded" })];
    throw { kind: "validation", field: "superseded", message: "sleep h1 is superseded: a file changed since it was held; nothing was applied and the next sleep redoes the work" };
  } });
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(await screen.findByRole("button", { name: "Apply" }));
  expect(await screen.findAllByText(/nothing was applied/)).toHaveLength(1);
  expect(screen.getByText(/Files changed since this sleep was held/)).toBeInTheDocument();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  expect(screen.queryByText("Held for you")).not.toBeInTheDocument();
});

const work = {
  needs_model: true, pending_notes: [{ id: "n-1", text: "The CI runs on Fridays." }], candidates: [],
  duplicate_skills: [["skills/a.md", "skills/b.md"]], over_limit: [], overrides: [], review_skills: [], digests_to_polish: [],
};

it("preview_sleep_calls_ipc_and_shows_backend_state", async () => {
  setup({ rows: [] }, { memory_sleep_dry_run: () => work });
  fireEvent.click(await screen.findByRole("button", { name: "Preview tonight's sleep" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_sleep_dry_run", { bot: "bot1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Preview ready. Nothing was started or changed.");
  const list = screen.getByRole("list", { name: "Sleep preview" });
  expect(list).toHaveTextContent("Note: The CI runs on Fridays.");
  expect(list).toHaveTextContent("Skills that look alike: skills/a.md and skills/b.md");
  expect(screen.getByText("The sleep would ask the model about this work.")).toBeInTheDocument();
  expect(invoke).not.toHaveBeenCalledWith("memory_sleep_now", expect.anything());
  expect(screen.getByText("No sleeps yet.")).toBeInTheDocument();
});

it("preview_sleep_failure_shows_reason_and_restores", async () => {
  setup({ rows: [] }, { memory_sleep_dry_run: () => { throw refused("previewing a sleep is refused inside a run"); } });
  fireEvent.click(await screen.findByRole("button", { name: "Preview tonight's sleep" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not preview the sleep: previewing a sleep is refused inside a run");
  expect(screen.queryByRole("list", { name: "Sleep preview" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Preview tonight's sleep" })).toBeEnabled();
});

it("preview_sleep_with_no_work_says_so", async () => {
  setup({ rows: [] }, { memory_sleep_dry_run: () => ({ ...work, needs_model: false, pending_notes: [], duplicate_skills: [] }) });
  fireEvent.click(await screen.findByRole("button", { name: "Preview tonight's sleep" }));
  expect(await screen.findByText("Nothing for the sleep to do now.")).toBeInTheDocument();
  expect(screen.getByText("No model work: the sleep would run without the model.")).toBeInTheDocument();
});
