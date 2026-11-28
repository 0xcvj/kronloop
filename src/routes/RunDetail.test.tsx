import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import { fakeBot, routeInvoke } from "@/components/memory/test-utils";
import RunDetail from "./RunDetail";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), message: vi.fn() }));
vi.mock("sonner", () => ({ toast }));
afterEach(() => { cleanup(); invoke.mockReset(); toast.success.mockReset(); });

const started = new Date(2026, 10, 28, 22, 14, 1).getTime();
const job = {
  id: "job1", name: "inbox-sync", cron: "0 22 * * *", prompt_path: "", enabled: true, model: null, cwd: null, allowed_tools: null, mcp: null, env: null,
  timeout_sec: 3600, dangerously_skip_permissions: false, post_run_hook: null, secret_keys: [], deleted_at: null, created_at: 0, updated_at: 0,
  runtime: null, kronbot_id: "bot1", kind: "user", memory_access: "write", env_mode: "inherit", ask_first: true,
};
const run = {
  id: "run1", job_id: "job1", kronbot_id: "bot1", disposition: "executed", disposition_detail: null, trigger: "scheduled", started_at: started,
  ended_at: started + 1_060_000, exit_code: 0, duration_ms: 1_060_000, tokens_in: null, tokens_out: null, timed_out: false, log_path: "/tmp/x.log",
};
const refused = {
  id: "ask1", run_id: "run1", kronbot_id: "bot1", chat_turn_id: null, runtime: "claude", tool: "Bash", input: "git push origin main", input_hash: "h",
  rule_key: "push_git", cwd: null, state: "timed_out", created_at: started + 51_000, deadline_at: started + 51_000 + 900_000, decided_at: started + 951_000, decided_by: "timeout",
};

function renderRun(asks: unknown[], extra: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  routeInvoke(invoke, {
    list_runs: () => [run], list_jobs: () => [job], list_kronbots: () => [fakeBot({ name: "Inbox Triage" })],
    tail_log: () => "", list_run_memory_revisions: () => [], ask_list_for_run: () => asks, ask_rules_list: () => [], ...extra,
  });
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={["/runs/run1"]}><Routes><Route path="/runs/:id" element={<RunDetail />} /></Routes></MemoryRouter>
  </QueryClientProvider>);
}

it("run_detail_refused_shows_status_callout_and_buttons", async () => {
  renderRun([refused]);
  expect(await screen.findByText("Finished, 1 action refused")).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith("ask_list_for_run", { runId: "run1" });
  const callout = screen.getByRole("note", { name: "Refused actions" });
  expect(callout).toHaveTextContent("git push origin main");
  expect(callout).toHaveTextContent("rule: Push to git");
  expect(screen.getByRole("button", { name: "Run again, allow this once" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Dismiss" })).toBeInTheDocument();
});

it("run_detail_two_refused_says_actions", async () => {
  renderRun([refused, { ...refused, id: "ask2", input: "rm -rf build", rule_key: "delete_folders", state: "denied", decided_by: "app" }]);
  expect(await screen.findByText("Finished, 2 actions refused")).toBeInTheDocument();
});

it("run_detail_run_again_calls_ask_run_again", async () => {
  renderRun([refused], { ask_run_again: () => ({ run_started: true }) });
  fireEvent.click(await screen.findByRole("button", { name: "Run again, allow this once" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_run_again", { id: "ask1" }));
  await waitFor(() => expect(toast.success).toHaveBeenCalled());
});

it("run_detail_run_again_error_shows_text_and_keeps_button", async () => {
  renderRun([refused], { ask_run_again: () => { throw { kind: "validation", message: "the job is disabled" }; } });
  fireEvent.click(await screen.findByRole("button", { name: "Run again, allow this once" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("the job is disabled");
  expect(screen.getByRole("button", { name: "Run again, allow this once" })).toBeEnabled();
});

it("run_detail_dismiss_hides_callout_for_this_view", async () => {
  renderRun([refused]);
  fireEvent.click(await screen.findByRole("button", { name: "Dismiss" }));
  expect(screen.queryByRole("note", { name: "Refused actions" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Run again, allow this once" })).not.toBeInTheDocument();
  expect(invoke).not.toHaveBeenCalledWith("ask_run_again", expect.anything());
});

it("run_detail_without_refusals_is_unchanged", async () => {
  renderRun([{ ...refused, state: "allowed", decided_by: "app" }]);
  expect(await screen.findByText("Succeeded")).toBeInTheDocument();
  expect(screen.queryByRole("note", { name: "Refused actions" })).not.toBeInTheDocument();
});

it("run_detail_log_shows_kronloop_lines_in_the_plain_style", async () => {
  const krl = "[2026-11-28 14:57:03.120 +01:00] KRL ask first: denied by app";
  renderRun([], { tail_log: () => `${krl}\n[2026-11-28 14:57:04.000 +01:00] ERR not signed in` });
  const line = await screen.findByText(krl);
  expect(line.className).toBe("");
});
