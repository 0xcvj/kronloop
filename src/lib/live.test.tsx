import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import Home from "@/routes/Home";
import Editor from "@/routes/Editor";
import Kronbots from "@/routes/Kronbots";
import KronbotDetail from "@/routes/KronbotDetail";
import { StatusBar } from "@/components/StatusBar";
import { useRunEventsInvalidation } from "./useRunEvents";
import { useJobsChangedListener } from "./useJobsChanged";
const { api, invoke, listeners } = vi.hoisted(() => ({
  api: { listJobs: vi.fn(), listKronbots: vi.fn(), listRuns: vi.fn(), listSecretNames: vi.fn(), getJob: vi.fn(), getPrompt: vi.fn(), updateJob: vi.fn(), createJob: vi.fn(), runNow: vi.fn(), healthCheck: vi.fn(), createKronbot: vi.fn(), updateKronbot: vi.fn(), getKronbot: vi.fn(), deleteJob: vi.fn() },
  invoke: vi.fn(), listeners: new Map<string, (event: { payload: Record<string, unknown> }) => void>(),
}));
vi.mock("./ipc", async (importOriginal) => ({ ...(await importOriginal<typeof import("./ipc")>()), ipc: api }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async (name, handler) => { const previous = listeners.get(name); const combined = (event: { payload: Record<string, unknown> }) => { previous?.(event); handler(event); }; listeners.set(name, combined); return () => listeners.delete(name); }) }));
vi.mock("@/components/Confetti", () => ({ fireFirstSuccess: vi.fn() }));
const job = { id: "j1", name: "Daily", cron: "0 9 * * *", enabled: true, runtime: null, kronbot_id: null, secret_keys: [], model: null, timeout_sec: 600 };
const bot = { id: "b1", name: "Writer", avatar_color: "#CC3300", default_runtime: null, default_secret_keys: [], memory_enabled: true, memory_char_limit: 4000 };
function deferred<T>() { let resolve!: (v: T) => void; let reject!: (e: Error) => void; const promise = new Promise<T>((a, b) => { resolve = a; reject = b; }); return { promise, resolve, reject }; }
function Events() { useRunEventsInvalidation(); useJobsChangedListener(); return null; }
function setup(element: React.ReactNode, path = "/", route = "/") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  render(<QueryClientProvider client={qc}><MemoryRouter initialEntries={[path]}><Events /><StatusBar /><Routes><Route path={route} element={element} /></Routes></MemoryRouter></QueryClientProvider>);
  return qc;
}
beforeEach(() => {
  vi.clearAllMocks(); listeners.clear(); localStorage.clear(); sessionStorage.clear();
  api.listJobs.mockResolvedValue([job]); api.getJob.mockResolvedValue(job); api.getPrompt.mockResolvedValue("Work");
  api.listKronbots.mockResolvedValue([]); api.listRuns.mockResolvedValue([]); api.listSecretNames.mockResolvedValue([]);
  api.getKronbot.mockResolvedValue(bot); api.updateJob.mockResolvedValue(job); api.updateKronbot.mockResolvedValue(bot);
  const segment = { level: "ok", label: "Ready", detail: null };
  api.healthCheck.mockResolvedValue({ claude: segment, runtimes: [], keyring: segment, scheduler: segment, runner: segment, next_fire_ms: null, version: "test" });
  invoke.mockImplementation(async (command: string) => command === "get_memory" ? { memory: "", history: "", char_limit: 4000 } : []);
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
it("run now shows running then finished in place", async () => {
  const pending = deferred<void>(); api.runNow.mockReturnValue(pending.promise);
  setup(<Home />);
  fireEvent.click(await screen.findByRole("button", { name: "Run now" }));
  expect(screen.getByRole("button", { name: "Running…" })).toBeDisabled();
  await act(async () => { pending.resolve(); });
  await act(async () => { listeners.get("run_finished")?.({ payload: { job_id: "j1", exit_code: 0 } }); });
  expect(await screen.findByText(/^Succeeded/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Run now" })).toBeEnabled();
  await waitFor(() => expect(api.healthCheck.mock.calls.length).toBeGreaterThan(1));
});
it("saving a job refreshes the status bar without navigation", async () => {
  setup(<Editor />, "/editor/j1", "/editor/:id");
  await screen.findByDisplayValue("Daily");
  await screen.findByDisplayValue("Work");
  const before = api.healthCheck.mock.calls.length;
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(api.healthCheck.mock.calls.length).toBeGreaterThan(before));
  expect(screen.getByRole("heading", { name: "Edit job" })).toBeInTheDocument();
});
it("toggling a job flips immediately and rolls back on error", async () => {
  localStorage.setItem("kronloop.home.filter", "all");
  const pending = deferred<typeof job>(); api.updateJob.mockReturnValue(pending.promise);
  setup(<Home />);
  const toggle = await screen.findByRole("switch", { name: "Disable job" });
  fireEvent.click(toggle);
  await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "false"));
  await act(async () => { pending.reject(new Error("Scheduler unavailable")); });
  await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "true"));
  expect(await screen.findByRole("alert")).toHaveTextContent("Scheduler unavailable");
});
it("creating a kronbot adds its card in place", async () => {
  api.createKronbot.mockImplementation(async () => { api.listKronbots.mockResolvedValue([bot]); return bot; });
  setup(<Kronbots />, "/kronbots/new", "/kronbots/new");
  await screen.findByRole("heading", { name: "New Kronbot" });
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Writer" } });
  fireEvent.click(screen.getByRole("button", { name: "Create Kronbot" }));
  expect(await screen.findByRole("heading", { name: "Writer" })).toBeInTheDocument();
});
it("memory revert updates the memory tab in place", async () => {
  let memory = "Old note";
  invoke.mockImplementation(async (command: string) => command === "get_memory" ? { memory, history: "", char_limit: 4000 } : command === "revert_memory" ? (memory = "Restored note", {}) : [{ id: "rev", source: "manual", created_at: Date.now(), diff: "-a\n+b" }]);
  vi.spyOn(window, "confirm").mockReturnValue(true);
  setup(<KronbotDetail />, "/kronbots/b1", "/kronbots/:id");
  fireEvent.click(await screen.findByRole("tab", { name: "Memory" }));
  await screen.findByText("Old note");
  fireEvent.click(await screen.findByRole("button", { name: /manual/ }));
  fireEvent.click(screen.getByRole("button", { name: "Revert to before this" }));
  expect(await screen.findByText("Restored note")).toBeInTheDocument();
  await waitFor(() => expect(api.healthCheck.mock.calls.length).toBeGreaterThan(1));
});
it("buttons show pending label while mutation runs", async () => {
  const pending = deferred<typeof job>(); api.updateJob.mockReturnValue(pending.promise);
  setup(<Editor />, "/editor/j1", "/editor/:id");
  await screen.findByDisplayValue("Daily");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  const saving = screen.getByRole("button", { name: "Saving…" });
  expect(saving).toBeDisabled(); expect(saving.querySelector("svg")).not.toBeNull();
  await act(async () => { pending.reject(new Error("Save failed")); });
  expect(await screen.findByRole("button", { name: "Save" })).toBeEnabled();
});
it("reduced motion disables animation classes", async () => {
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  const pending = deferred<void>(); api.runNow.mockReturnValue(pending.promise);
  setup(<Home />);
  fireEvent.click(await screen.findByRole("button", { name: "Run now" }));
  const button = screen.getByRole("button", { name: "Running…" });
  expect(button.querySelector(".motion-safe\\:animate-pulse, .motion-safe\\:animate-spin")).not.toBeNull();
  expect(button.querySelector(".animate-spin, .animate-pulse")).toBeNull();
  vi.unstubAllGlobals();
});
it("memory toggle flips immediately and rolls back on error", async () => {
  const pending = deferred<typeof bot>(); api.updateKronbot.mockReturnValue(pending.promise);
  setup(<KronbotDetail />, "/kronbots/b1", "/kronbots/:id");
  fireEvent.click(await screen.findByRole("tab", { name: "Profile" }));
  fireEvent.click(screen.getByText("Advanced"));
  const toggle = screen.getByRole("checkbox", { name: "Memory enabled" });
  fireEvent.click(toggle);
  expect(toggle).not.toBeChecked();
  await waitFor(() => expect(api.updateKronbot).toHaveBeenCalledWith("b1", { memory_enabled: false }));
  await act(async () => { pending.reject(new Error("Database busy")); });
  await waitFor(() => expect(toggle).toBeChecked());
  expect(await screen.findByRole("alert")).toHaveTextContent("Database busy");
});
it("scheduler changes refresh run status through jobs_changed", async () => {
  setup(<Home />);
  await screen.findByRole("button", { name: "Run now" });
  api.listRuns.mockResolvedValue([{ id: "r1", job_id: "j1", started_at: 100, ended_at: null, exit_code: null }]);
  await act(async () => { listeners.get("jobs_changed")?.({ payload: {} }); });
  expect(await screen.findByRole("button", { name: "Running…" })).toBeDisabled();
  api.listRuns.mockResolvedValue([{ id: "r1", job_id: "j1", started_at: 100, ended_at: 200, exit_code: 1 }]);
  await act(async () => { listeners.get("jobs_changed")?.({ payload: {} }); });
  expect(await screen.findByText(/^Failed/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Run now" })).toBeEnabled();
});
