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
