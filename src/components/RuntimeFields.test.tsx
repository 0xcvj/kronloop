import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { RuntimeFields } from "./RuntimeFields";
import Editor from "@/routes/Editor";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";
vi.mock("@/lib/ipc", () => ({ ipc: { listKronbots: async () => [], listSecretNames: async () => [] } }));
afterEach(cleanup);
it("RuntimeFields hides codex options for claude and gemini", () => {
  const onChange = vi.fn();
  const { rerender } = render(<RuntimeFields value={null} onChange={onChange} />);
  expect(screen.queryByLabelText("Codex profile (optional)")).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
  expect(onChange).toHaveBeenLastCalledWith({ kind: "codex", codex_profile: null, local_provider: null });
  rerender(<RuntimeFields value={{ kind: "codex", codex_profile: "work", local_provider: "ollama" }} onChange={onChange} />);
  expect(screen.getByLabelText("Codex profile (optional)")).toHaveValue("work");
  fireEvent.click(screen.getByRole("radio", { name: "Claude Code" }));
  expect(onChange).toHaveBeenLastCalledWith(null);
  rerender(<RuntimeFields value={{ kind: "gemini" }} onChange={onChange} />);
  expect(screen.queryByLabelText("Local model")).not.toBeInTheDocument();
});
it("Editor hides tools for codex", async () => {
  sessionStorage.clear();
  render(<QueryClientProvider client={new QueryClient()}><MemoryRouter initialEntries={["/editor/new"]}><Routes><Route path="/editor/:id" element={<Editor />} /></Routes></MemoryRouter></QueryClientProvider>);
  expect(screen.getByLabelText("Tools (comma separated)")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
  expect(screen.queryByLabelText("Tools (comma separated)")).not.toBeInTheDocument();
  expect(screen.getByPlaceholderText("gpt-6.1-sol")).toBeInTheDocument();
});
it("selecting the current runtime preserves its profile and local provider", () => {
  const onChange = vi.fn();
  render(<RuntimeFields value={{ kind: "codex", codex_profile: "work", local_provider: "ollama" }} onChange={onChange} />);
  fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
  expect(onChange).not.toHaveBeenCalled();
});
it("Editor warns that a tool list makes a codex job read-only, and can clear it", async () => {
  sessionStorage.clear();
  render(<QueryClientProvider client={new QueryClient()}><MemoryRouter initialEntries={["/editor/new"]}><Routes><Route path="/editor/:id" element={<Editor />} /></Routes></MemoryRouter></QueryClientProvider>);
  fireEvent.change(screen.getByLabelText("Tools (comma separated)"), { target: { value: "Read" } });
  fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
  expect(screen.getByRole("note")).toHaveTextContent("runs read-only");
  fireEvent.click(screen.getByRole("button", { name: "Clear tool list" }));
  expect(screen.queryByRole("note")).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("radio", { name: "Claude Code" }));
  expect(screen.getByLabelText("Tools (comma separated)")).toHaveValue("");
});
