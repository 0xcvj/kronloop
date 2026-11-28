import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import KronbotDetail, { MemoryTab } from "./KronbotDetail";
import { gsap } from "@/lib/motion";
import { fakeBot, routeInvoke, setReducedMotion } from "@/components/memory/test-utils";
const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); });
function setup(memory = "🦀".repeat(4001)) {
  invoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "get_memory" ? { memory, history: "run history", char_limit: 4000 } : cmd === "list_memory_revisions" ? [{ id: "rev", source: "run", run_id: "run1", created_at: Date.now(), diff: "-old\n+new\n" }] : undefined));
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}><MemoryRouter><MemoryTab id="bot" /></MemoryRouter></QueryClientProvider>);
}
it("Memory tab shows over-budget counter", async () => {
  setup();
  expect(await screen.findByText("4001 / 4000 characters")).toHaveClass("text-destructive");
  expect(screen.getByText("run history")).toBeInTheDocument();
});
it("revert asks for confirmation then calls api", async () => {
  setup();
  fireEvent.click(await screen.findByRole("button", { name: /run.*\+1/ }));
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  fireEvent.click(screen.getByRole("button", { name: "Revert to before this" }));
  expect(confirm).toHaveBeenCalled();
  expect(invoke).not.toHaveBeenCalledWith("revert_memory", expect.anything());
  confirm.mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Revert to before this" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("revert_memory", { revisionId: "rev" }));
});
it("manual edit saves the entire memory", async () => {
  setup();
  fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Memory" }), { target: { value: "# Preferences\nShort posts" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("save_memory", { id: "bot", content: "# Preferences\nShort posts" }));
});

it("Memory tab renders headings and lists without blank separators", async () => {
  setup("# Preferences\n- **Short** posts\n- Read `MEMORY.md`");
  expect(await screen.findByRole("heading", { name: "Preferences" })).toBeInTheDocument();
  expect(screen.getAllByRole("listitem").some(item => item.textContent === "Short posts")).toBe(true);
  expect(screen.getByText("Short").tagName).toBe("STRONG");
});

// ---- Layout 2 Memory tab (Task 16) ----

const contextPreview = { blocks: [{ name: "skills", cap: 4000, chars: 1000, cut: false, text: "" }], primed: [], total_chars: 1000, budget_chars: 16000, cut_blocks: [], loaded_external: false, rules: "", text: "" };
function renderDetail(layout: number) {
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot({ memory_layout: layout }),
    list_jobs: () => [],
    get_memory: () => ({ memory: "# Notes\n- old memory line", history: "run history", char_limit: 4000 }),
    list_memory_revisions: () => [],
    memory_context_preview: () => contextPreview,
    memory_list_entities: () => [],
    memory_list_revisions: () => [],
  });
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={["/kronbots/bot1"]}><Routes><Route path="/kronbots/:id" element={<KronbotDetail />} /></Routes></MemoryRouter>
  </QueryClientProvider>);
}

it("layout1_bot_sees_old_memory_tab_and_upgrade_card", async () => {
  renderDetail(1);
  fireEvent.click(await screen.findByRole("tab", { name: "Memory" }));
  expect(await screen.findByText("old memory line")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Upgrade memory" })).toBeInTheDocument();
  expect(screen.queryByRole("tablist", { name: "Memory parts" })).not.toBeInTheDocument();
});

it("sleep_and_test_parts_rendered_reminders_not", async () => {
  renderDetail(2);
  fireEvent.click(await screen.findByRole("tab", { name: "Memory" }));
  const parts = await screen.findByRole("tablist", { name: "Memory parts" });
  expect(Array.from(parts.querySelectorAll("[role=tab]")).map(tab => tab.textContent)).toEqual(["Loads", "Knows", "Changes", "Review", "Notes", "Sleep", "Test", "Safety"]);
  expect(screen.queryByRole("tab", { name: "Reminders" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Upgrade memory" })).not.toBeInTheDocument();
  expect(await screen.findByText("1000 / 16000 characters")).toBeInTheDocument();
});

it("sleep_part_hidden_for_layout1", async () => {
  invoke.mockClear();
  renderDetail(1);
  fireEvent.click(await screen.findByRole("tab", { name: "Memory" }));
  expect(await screen.findByText("old memory line")).toBeInTheDocument();
  for (const name of ["Sleep", "Test"]) expect(screen.queryByRole("tab", { name })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Run now" })).not.toBeInTheDocument();
  expect(invoke).not.toHaveBeenCalledWith("memory_list_sleeps", expect.anything());
  expect(invoke).not.toHaveBeenCalledWith("memory_test_list", expect.anything());
});

it("reduced_motion_runs_no_tween", async () => {
  const original = window.matchMedia;
  try {
    setReducedMotion(true);
    const to = vi.spyOn(gsap, "to");
    const fromTo = vi.spyOn(gsap, "fromTo");
    const from = vi.spyOn(gsap, "from");
    renderDetail(2);
    fireEvent.click(await screen.findByRole("tab", { name: "Memory" }));
    expect(await screen.findByText("1000 / 16000 characters")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Knows" }));
    expect(await screen.findByText("No knowledge files yet.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Changes" }));
    expect(await screen.findByText("No revisions yet.")).toBeInTheDocument();
    expect(to).not.toHaveBeenCalled();
    expect(fromTo).not.toHaveBeenCalled();
    expect(from).not.toHaveBeenCalled();
    cleanup();
    // Control: with no preference the same part change does tween.
    setReducedMotion(false);
    renderDetail(2);
    fireEvent.click(await screen.findByRole("tab", { name: "Memory" }));
    await screen.findByText("1000 / 16000 characters");
    fireEvent.click(screen.getByRole("tab", { name: "Knows" }));
    expect(to).toHaveBeenCalled();
    expect(await screen.findByText("No knowledge files yet.")).toBeInTheDocument();
  } finally {
    window.matchMedia = original;
  }
});

it("header_shows_local_runtime_with_model", async () => {
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot({ default_runtime: { kind: "claude", local_provider: "ollama" }, default_model: "qwen3:4b" }),
    list_jobs: () => [],
    get_memory: () => ({ memory: "", history: "", char_limit: 4000 }),
    list_memory_revisions: () => [],
    memory_context_preview: () => contextPreview,
    memory_list_entities: () => [],
    memory_list_revisions: () => [],
  });
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={["/kronbots/bot1"]}><Routes><Route path="/kronbots/:id" element={<KronbotDetail />} /></Routes></MemoryRouter>
  </QueryClientProvider>);
  expect(await screen.findByText("Claude Code · Ollama · qwen3:4b")).toBeInTheDocument();
});
