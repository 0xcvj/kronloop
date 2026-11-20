import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import History from "./History";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const base = {
  kronbot_id: null,
  trigger: "scheduled" as const,
  started_at: Date.now(),
  tokens_in: null,
  tokens_out: null,
  timed_out: false,
  log_path: "/tmp/x.log",
};

function setup() {
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "list_runs") {
      return Promise.resolve([
        { ...base, id: "r-deferred", job_id: "job1234abcd", disposition: "deferred_bot_busy", disposition_detail: "held by run abc", ended_at: base.started_at, exit_code: null, duration_ms: null },
        { ...base, id: "r-ok", job_id: "job5678efgh", disposition: "executed", disposition_detail: null, ended_at: base.started_at + 1000, exit_code: 0, duration_ms: 1000 },
      ]);
    }
    if (cmd === "heatmap") return Promise.resolve([]);
    return Promise.resolve(undefined);
  });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter><History /></MemoryRouter>
    </QueryClientProvider>,
  );
}

it("deferred_run_renders_badge_not_failure", async () => {
  setup();
  const badge = await screen.findByText("Deferred: bot busy");
  // Neutral, not the destructive "failed" styling.
  expect(badge.className).toContain("bg-secondary");
  expect(badge.className).not.toContain("bg-destructive");
  // The reason is shown, and the row is never "running", "failed" or an "exit N".
  expect(badge).toHaveAttribute("title", "held by run abc");
  expect(screen.queryByText("running")).not.toBeInTheDocument();
  expect(screen.queryByText(/exit \d/)).not.toBeInTheDocument();
  // The executed run still reads "ok".
  expect(await screen.findByText("ok")).toBeInTheDocument();
});
