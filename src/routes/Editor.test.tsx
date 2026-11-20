import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import Editor, { JobBackendFields } from "./Editor";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { fakeBot, routeInvoke } from "@/components/memory/test-utils";
import type { Job } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

function renderFields() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <JobBackendFields jobId="j1" envMode="inherit" memoryAccess="write" showMemoryAccess={false} />
    </QueryClientProvider>,
  );
}

it("editor_env_mode_saves_and_shows_saved_value", async () => {
  // Resolve: the backend echoes the stored value, and the field shows it.
  invoke.mockImplementation((cmd: string, args: { patch: Partial<Job> }) =>
    cmd === "update_job"
      ? Promise.resolve({ id: "j1", env_mode: args.patch.env_mode ?? "inherit", memory_access: args.patch.memory_access ?? "write" } as Job)
      : Promise.resolve(undefined),
  );
  renderFields();
  const select = screen.getByLabelText("Environment") as HTMLSelectElement;
  expect(select.value).toBe("inherit");
  fireEvent.change(select, { target: { value: "clean" } });
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: { env_mode: "clean" } }));
  await waitFor(() => expect((screen.getByLabelText("Environment") as HTMLSelectElement).value).toBe("clean"));
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("editor_env_mode_reject_restores_previous_and_shows_error", async () => {
  invoke.mockImplementation((cmd: string) =>
    cmd === "update_job" ? Promise.reject({ message: "scheduler down" }) : Promise.resolve(undefined),
  );
  renderFields();
  const select = screen.getByLabelText("Environment") as HTMLSelectElement;
  fireEvent.change(select, { target: { value: "clean" } });
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent(/Could not change the environment/));
  // Previous value restored.
  expect((screen.getByLabelText("Environment") as HTMLSelectElement).value).toBe("inherit");
});

it("editor_shows_collision_warning_from_backend", async () => {
  const job = {
    id: "j1", name: "Morning scan", cron: "0 9 * * *", prompt_path: "", enabled: true, model: null, cwd: null, allowed_tools: null, mcp: null, env: null,
    timeout_sec: 3600, dangerously_skip_permissions: false, post_run_hook: null, secret_keys: [], deleted_at: null, created_at: 0, updated_at: 0,
    runtime: null, kronbot_id: "bot1", kind: "user", memory_access: "write", env_mode: "inherit",
  };
  const at = new Date("2026-11-21T09:00:00Z").getTime();
  routeInvoke(invoke, {
    get_job: () => job,
    get_prompt: () => "Scan the news",
    list_kronbots: () => [fakeBot()],
    list_jobs: () => [job, { ...job, id: "j2", name: "Evening digest" }],
    list_secret_names: () => [],
    memory_job_collisions: () => [{ other_job: "j2", at, overlap_sec: 1800 }],
    update_job: () => job,
  });
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={["/editor/j1"]}><Routes><Route path="/editor/:id" element={<Editor />} /></Routes></MemoryRouter>
  </QueryClientProvider>);
  const note = await screen.findByRole("note", { name: "Overlapping runs" });
  expect(invoke).toHaveBeenCalledWith("memory_job_collisions", { job: "j1" });
  expect(note).toHaveTextContent("Evening digest");
  expect(note).toHaveTextContent("30 min");
  expect(note).toHaveTextContent(new Date(at).toLocaleString());
  // Advice only: the save still goes through.
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", expect.objectContaining({ id: "j1" })));
  expect(await screen.findByText("Saved")).toBeInTheDocument();
});
