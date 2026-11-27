import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import Kronbots, { KronbotForm } from "./Kronbots";
import Editor from "./Editor";
import { Route, Routes } from "react-router-dom";
const api = vi.hoisted(() => ({ listKronbots: vi.fn(), listJobs: vi.fn(), listRuns: vi.fn(), listSecretNames: vi.fn().mockResolvedValue([]), createKronbot: vi.fn(), updateKronbot: vi.fn(), createJob: vi.fn(), updateJob: vi.fn(), memoryHealth: vi.fn().mockResolvedValue([]) }));
vi.mock("@/lib/ipc", async (importOriginal) => ({ ...(await importOriginal<typeof import("@/lib/ipc")>()), ipc: api }));
afterEach(cleanup);
it("Kronbots grid shows empty state then card", async () => {
  api.listKronbots.mockResolvedValue([]); api.listJobs.mockResolvedValue([]); api.listRuns.mockResolvedValue([]);
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={qc}><MemoryRouter><Kronbots /></MemoryRouter></QueryClientProvider>);
  expect(await screen.findByText("No Kronbots yet.")).toBeInTheDocument();
  api.listKronbots.mockResolvedValue([{ id: "b1", name: "Threads Writer", role: "Writes posts", avatar_color: "#CC3300" }]);
  api.listJobs.mockResolvedValue([{ id: "j1", kronbot_id: "b1" }]);
  api.listRuns.mockResolvedValue([{ job_id: "j1", started_at: 100, ended_at: 200, exit_code: 0 }]);
  await qc.invalidateQueries();
  expect(await screen.findByText("Threads Writer")).toBeInTheDocument();
  expect(screen.getByText("Writes posts")).toBeInTheDocument();
  expect(screen.getByText("1 job")).toBeInTheDocument();
  expect(await screen.findByText(/Last run: Success/)).toBeInTheDocument();
});

it("Kronbot form saves profile and re-rolled color", async () => {
  api.createKronbot.mockResolvedValue({ id: "new-bot" });
  api.updateKronbot.mockResolvedValue({ id: "new-bot" });
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={qc}><MemoryRouter><KronbotForm /></MemoryRouter></QueryClientProvider>);
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Writer" } });
  fireEvent.change(screen.getByLabelText("Instructions"), { target: { value: "Write clearly" } });
  fireEvent.click(screen.getByRole("button", { name: "Re-roll color" }));
  fireEvent.click(screen.getByRole("button", { name: "Create Kronbot" }));
  await waitFor(() => expect(api.createKronbot).toHaveBeenCalledWith(expect.objectContaining({ name: "Writer", instructions: "Write clearly", memory_enabled: true, memory_char_limit: 4000 })));
  await waitFor(() => expect(api.updateKronbot).toHaveBeenCalledWith("new-bot", { avatar_color: "#2E4A6E" }));
});

it("Editor prefills Kronbot and assigns after creating the job", async () => {
  sessionStorage.clear();
  api.listKronbots.mockResolvedValue([{ id: "b1", name: "Writer", default_model: "haiku", default_tools: ["Read"] }]);
  api.createJob.mockResolvedValue({ id: "new-job" });
  api.updateJob.mockResolvedValue({ id: "new-job" });
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={qc}><MemoryRouter initialEntries={["/editor/new?kronbot=b1"]}><Routes><Route path="/editor/:id" element={<Editor />} /><Route path="/" element={<p>Saved</p>} /></Routes></MemoryRouter></QueryClientProvider>);
  expect(await screen.findByPlaceholderText("haiku")).toHaveValue("");
  // A new Kronbot job starts on "Full access, ask first"; the tools field belongs to "Tool list".
  fireEvent.click(screen.getByRole("radio", { name: "Tool list" }));
  expect(screen.getByPlaceholderText("Read")).toHaveValue("");
  expect(screen.getByLabelText("Kronbot")).toHaveValue("b1");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Saved")).toBeInTheDocument();
  expect(api.createJob).toHaveBeenCalled();
  expect(api.updateJob).toHaveBeenCalledWith("new-job", expect.objectContaining({ kronbot_id: "b1", model: null, allowed_tools: null }));
});

it("managing secrets does not submit the Kronbot form", async () => {
  api.createKronbot.mockClear();
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={qc}><MemoryRouter><KronbotForm /></MemoryRouter></QueryClientProvider>);
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Writer" } });
  fireEvent.click(screen.getByText("Advanced"));
  fireEvent.click(screen.getByRole("button", { name: "+ Add secret" }));
  expect(await screen.findByRole("dialog")).toBeInTheDocument();
  expect(api.createKronbot).not.toHaveBeenCalled();
});

it("card_shows_memory_health_dot_from_memory_health", async () => {
  api.listKronbots.mockResolvedValue([{ id: "b1", name: "Scout", role: "Research", avatar_color: "#CC3300" }, { id: "b2", name: "Writer", role: "Posts", avatar_color: "#2E4A6E" }]);
  api.listJobs.mockResolvedValue([]); api.listRuns.mockResolvedValue([]);
  api.memoryHealth.mockResolvedValue([{ bot_id: "b1", slug: "scout", level: "error", lines: ["3 sleep failures in a row"], pending_notes: 0, over_limit_files: 0, review_items: 0, quarantined: false, legacy_block: false, trust_policy: "standard", sleep_schedule_missing: false }]);
  api.memoryHealth.mockClear();
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={qc}><MemoryRouter><Kronbots /></MemoryRouter></QueryClientProvider>);
  const label = await screen.findByText("Memory needs you");
  expect(label).toHaveClass("text-destructive");
  expect(label.parentElement).toHaveAttribute("title", "3 sleep failures in a row");
  expect(label.parentElement!.querySelector("[data-memory-dot]")).toHaveClass("bg-destructive");
  // A layout 1 bot has no health entry and no dot.
  expect(screen.getByText("Writer").closest("a")!.querySelector("[data-memory-dot]")).toBeNull();
  // One call for the page, not one per card.
  expect(api.memoryHealth).toHaveBeenCalledTimes(1);
});
