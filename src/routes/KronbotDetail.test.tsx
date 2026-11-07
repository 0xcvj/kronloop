import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import { MemoryTab } from "./KronbotDetail";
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
