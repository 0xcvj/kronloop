import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import Home from "./Home";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
// Home subscribes to run_started / run_finished; a no-op listener is enough here.
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

it("deferred_run_renders_neutral_on_home_not_failed_or_succeeded", async () => {
  const started = Date.now();
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "list_jobs") return Promise.resolve([{ id: "job1", name: "Nightly", cron: "0 9 * * *", enabled: true, runtime: null, kronbot_id: null }]);
    if (cmd === "list_kronbots") return Promise.resolve([]);
    if (cmd === "list_runs") return Promise.resolve([
      { id: "r1", job_id: "job1", kronbot_id: null, disposition: "deferred_bot_busy", disposition_detail: "held by run X", trigger: "scheduled", started_at: started, ended_at: started, exit_code: null, duration_ms: null, tokens_in: null, tokens_out: null, timed_out: false, log_path: "/tmp/x.log" },
    ]);
    return Promise.resolve(undefined);
  });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter><Home /></MemoryRouter>
    </QueryClientProvider>,
  );
  // Neutral deferred status, never "Succeeded" / "Failed", and no exit code.
  expect(await screen.findByText(/Deferred: bot busy/)).toBeInTheDocument();
  expect(screen.queryByText(/Succeeded/)).not.toBeInTheDocument();
  expect(screen.queryByText(/Failed/)).not.toBeInTheDocument();
  expect(screen.queryByText(/exit null/)).not.toBeInTheDocument();
});

function renderHome(pending: unknown[]) {
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "list_jobs") return Promise.resolve([{ id: "job1", name: "inbox-sync", cron: "0 9 * * *", enabled: true, runtime: null, kronbot_id: "bot1" }]);
    if (cmd === "list_kronbots") return Promise.resolve([{ id: "bot1", name: "Inbox Triage", avatar_color: "#333", default_runtime: null }]);
    if (cmd === "list_runs") return Promise.resolve([{ id: "run1", job_id: "job1", kronbot_id: "bot1", disposition: "executed", disposition_detail: null, trigger: "scheduled", started_at: Date.now(), ended_at: null, exit_code: null, duration_ms: null, tokens_in: null, tokens_out: null, timed_out: false, log_path: "/tmp/x.log" }]);
    if (cmd === "ask_list_pending") return Promise.resolve(pending);
    if (cmd === "ask_rules_list") return Promise.resolve([]);
    return Promise.resolve(undefined);
  });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter><Home /></MemoryRouter>
    </QueryClientProvider>,
  );
}

it("home_waiting_block_with_count_when_pending", async () => {
  const now = Date.now();
  renderHome([
    { id: "ask1", run_id: "run1", kronbot_id: "bot1", chat_turn_id: null, runtime: "claude", tool: "Bash", input: "git push origin main", input_hash: "h", rule_key: "push_git", cwd: null, state: "pending", created_at: now, deadline_at: now + 900_000, decided_at: null, decided_by: null },
  ]);
  const block = await screen.findByRole("region", { name: "Waiting for you" });
  expect(block).toHaveTextContent("git push origin main");
  expect(screen.getByTestId("waiting-count")).toHaveTextContent("1");
  expect(block).toHaveTextContent("Inbox Triage · job inbox-sync");
});

it("home_no_waiting_block_when_none_pending", async () => {
  renderHome([]);
  expect(await screen.findByText("inbox-sync")).toBeInTheDocument();
  expect(screen.queryByRole("region", { name: "Waiting for you" })).not.toBeInTheDocument();
});
