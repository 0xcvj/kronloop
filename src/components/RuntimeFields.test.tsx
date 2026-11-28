import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { LOCAL_HELP, RuntimeFields, runtimeDescription, runtimeLabel } from "./RuntimeFields";
import Editor from "@/routes/Editor";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import type { RuntimeSpec } from "@/types/relay";

const build = vi.hoisted(() => ({ supported: ["claude"] }));
vi.mock("@/lib/ipc", () => ({ ipc: { listKronbots: async () => [], listSecretNames: async () => [], supportedRuntimes: async () => build.supported, ollamaModels: async () => [] } }));
afterEach(() => { cleanup(); build.supported = ["claude"]; });

const CODEX = ["claude", "codex"];
const runsOn = () => screen.getByRole("radiogroup", { name: "Runs on" });
const options = () => within(runsOn()).getAllByRole("radio").map(radio => radio.textContent);
const checked = () => within(runsOn()).getAllByRole("radio").filter(radio => radio.getAttribute("aria-checked") === "true").map(radio => radio.textContent);
const modelField = ({ list }: { list?: string }) => <input aria-label="Model" list={list} />;

function renderEditor() {
  sessionStorage.clear();
  render(<QueryClientProvider client={new QueryClient()}><MemoryRouter initialEntries={["/editor/new"]}><Routes><Route path="/editor/:id" element={<Editor />} /></Routes></MemoryRouter></QueryClientProvider>);
}

it("two options without a bot", () => {
  const onChange = vi.fn();
  render(<RuntimeFields value={null} onChange={onChange} />);
  expect(options()).toEqual(["Subscription", "Local model (Ollama)"]);
  expect(checked()).toEqual(["Subscription"]);
  expect(screen.getByText("Uses your Claude Code login on this computer.")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("radio", { name: "Local model (Ollama)" }));
  expect(onChange).toHaveBeenLastCalledWith({ kind: "claude", local_provider: "ollama" });
});

it("without a bot, Subscription writes null", () => {
  const onChange = vi.fn();
  render(<RuntimeFields value={{ kind: "claude", local_provider: "ollama" }} onChange={onChange} />);
  fireEvent.click(screen.getByRole("radio", { name: "Subscription" }));
  expect(onChange).toHaveBeenLastCalledWith(null);
});

it("three options with a bot, Same as shows bot label", () => {
  render(<RuntimeFields value={null} onChange={vi.fn()} inherited={{ kind: "claude", local_provider: "ollama" }} inheritedModel="qwen3:4b" />);
  expect(options()).toEqual(["Same as Kronbot (Claude Code · Ollama · qwen3:4b)", "Subscription", "Local model (Ollama)"]);
  expect(checked()).toEqual(["Same as Kronbot (Claude Code · Ollama · qwen3:4b)"]);
  // The bot runs local, so the local help line shows.
  expect(screen.getByText(LOCAL_HELP)).toBeInTheDocument();
});

it("Subscription under a bot writes {kind:\"claude\"}", () => {
  const onChange = vi.fn();
  const { rerender } = render(<RuntimeFields value={null} onChange={onChange} inherited={{ kind: "claude", local_provider: "ollama" }} />);
  fireEvent.click(screen.getByRole("radio", { name: "Subscription" }));
  expect(onChange).toHaveBeenLastCalledWith({ kind: "claude" });
  rerender(<RuntimeFields value={{ kind: "claude" }} onChange={onChange} inherited={{ kind: "claude", local_provider: "ollama" }} />);
  expect(checked()).toEqual(["Subscription"]);
  fireEvent.click(screen.getByRole("radio", { name: "Same as Kronbot (Claude Code · Ollama)" }));
  expect(onChange).toHaveBeenLastCalledWith(null);
});

it("local lists installed models", () => {
  render(<RuntimeFields value={{ kind: "claude", local_provider: "ollama" }} onChange={vi.fn()} ollamaModels={["qwen3:4b", "llama3.2:3b"]} modelField={modelField} />);
  expect(checked()).toEqual(["Local model (Ollama)"]);
  expect(screen.getByText(LOCAL_HELP)).toBeInTheDocument();
  const list = screen.getByLabelText("Model").getAttribute("list");
  expect(list).toBeTruthy();
  const datalist = document.getElementById(list!)!;
  expect(Array.from(datalist.querySelectorAll("option")).map(option => option.getAttribute("value"))).toEqual(["qwen3:4b", "llama3.2:3b"]);
});

it("subscription offers no model list", () => {
  render(<RuntimeFields value={null} onChange={vi.fn()} ollamaModels={["qwen3:4b"]} modelField={modelField} />);
  expect(screen.getByLabelText("Model")).not.toHaveAttribute("list");
  expect(document.querySelector("datalist")).toBeNull();
});

it("gemini job shows notice and no selection", () => {
  const onChange = vi.fn();
  render(<RuntimeFields value={{ kind: "gemini" }} onChange={onChange} />);
  expect(screen.getByRole("note", { name: "Runtime not supported" })).toHaveTextContent("This job ran on Gemini, which Kronloop no longer supports. Choose Claude Code to run it again.");
  expect(checked()).toEqual([]);
  // Still reachable by keyboard with nothing selected.
  expect(screen.getByRole("radio", { name: "Subscription" })).toHaveAttribute("tabindex", "0");
  fireEvent.click(screen.getByRole("radio", { name: "Subscription" }));
  expect(onChange).toHaveBeenLastCalledWith(null);
});

it("unsupported codex job shows the Codex notice", () => {
  render(<RuntimeFields value={{ kind: "codex", codex_profile: "work", local_provider: null }} onChange={vi.fn()} />);
  expect(screen.getByRole("note", { name: "Runtime not supported" })).toHaveTextContent("This job ran on Codex, which this build of Kronloop doesn't include. Choose Claude Code to run it again.");
  expect(checked()).toEqual([]);
  expect(screen.queryByLabelText("Codex profile (optional)")).not.toBeInTheDocument();
});

it("a gemini Kronbot leaves an inheriting job with no selection", () => {
  render(<RuntimeFields value={null} onChange={vi.fn()} inherited={{ kind: "gemini" }} />);
  expect(checked()).toEqual([]);
  expect(screen.getByRole("radio", { name: "Same as Kronbot (Gemini (no longer supported))" })).toBeDisabled();
  expect(screen.getByRole("note", { name: "Runtime not supported" })).toHaveTextContent("This job's Kronbot ran on Gemini");
});

it("codex hidden when not supported", () => {
  render(<RuntimeFields value={null} onChange={vi.fn()} />);
  expect(screen.queryByRole("radio", { name: "Codex" })).not.toBeInTheDocument();
  expect(screen.queryByLabelText("Codex profile (optional)")).not.toBeInTheDocument();
  expect(screen.queryByRole("radiogroup", { name: "Local model" })).not.toBeInTheDocument();
});

it("codex shown when supported", () => {
  const onChange = vi.fn();
  const { rerender } = render(<RuntimeFields value={null} onChange={onChange} supported={CODEX} />);
  expect(options()).toEqual(["Subscription", "Local model (Ollama)", "Codex"]);
  fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
  expect(onChange).toHaveBeenLastCalledWith({ kind: "codex", codex_profile: null, local_provider: null });
  rerender(<RuntimeFields value={{ kind: "codex", codex_profile: "work", local_provider: "ollama" }} onChange={onChange} supported={CODEX} />);
  expect(screen.getByLabelText("Codex profile (optional)")).toHaveValue("work");
  expect(within(screen.getByRole("radiogroup", { name: "Local model" })).getByRole("radio", { name: "LM Studio" })).toBeInTheDocument();
  fireEvent.click(screen.getByRole("radio", { name: "Subscription" }));
  expect(onChange).toHaveBeenLastCalledWith(null);
});

it("selecting the current runtime preserves its profile and local provider", () => {
  const onChange = vi.fn();
  render(<RuntimeFields value={{ kind: "codex", codex_profile: "work", local_provider: "ollama" }} onChange={onChange} supported={CODEX} />);
  fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
  expect(onChange).not.toHaveBeenCalled();
});

it("no Gemini text anywhere", () => {
  const states: [RuntimeSpec | null, RuntimeSpec | null | undefined][] = [
    [null, undefined], [{ kind: "claude", local_provider: "ollama" }, undefined], [{ kind: "claude" }, null], [null, { kind: "claude", local_provider: "ollama" }],
  ];
  for (const [value, inherited] of states) {
    const { unmount } = render(<RuntimeFields value={value} onChange={vi.fn()} inherited={inherited} modelField={modelField} ollamaModels={["qwen3:4b"]} />);
    expect(document.body).not.toHaveTextContent(/Gemini|Codex/);
    unmount();
  }
  // Only a retired row names Gemini, in its notice and label.
  render(<RuntimeFields value={{ kind: "gemini" }} onChange={vi.fn()} />);
  expect(document.body).toHaveTextContent("Gemini");
});

it("labels name retired and unavailable runtimes", () => {
  expect(runtimeLabel(null)).toBe("Claude Code");
  expect(runtimeLabel({ kind: "gemini" })).toBe("Gemini (no longer supported)");
  expect(runtimeLabel({ kind: "codex" }, ["claude"])).toBe("Codex (not in this build)");
  expect(runtimeLabel({ kind: "codex" }, CODEX)).toBe("Codex");
  expect(runtimeDescription({ kind: "claude", local_provider: "ollama" }, "qwen3:4b")).toBe("Claude Code · Ollama · qwen3:4b");
  expect(runtimeDescription({ kind: "claude" }, "sonnet")).toBe("Claude Code");
});

it("Editor shows no Gemini or Codex text in a default build", async () => {
  renderEditor();
  expect(await screen.findByRole("radio", { name: "Subscription" })).toBeInTheDocument();
  expect(document.body).not.toHaveTextContent(/Gemini|Codex/);
});

it("Editor hides tools for codex", async () => {
  build.supported = CODEX;
  renderEditor();
  expect(screen.getByLabelText("Tools (comma separated)")).toBeInTheDocument();
  fireEvent.click(await screen.findByRole("radio", { name: "Codex" }));
  expect(screen.queryByLabelText("Tools (comma separated)")).not.toBeInTheDocument();
  expect(screen.getByPlaceholderText("gpt-6.1-sol")).toBeInTheDocument();
});

it("Editor warns that a tool list makes a codex job read-only, and can clear it", async () => {
  build.supported = CODEX;
  renderEditor();
  fireEvent.change(screen.getByLabelText("Tools (comma separated)"), { target: { value: "Read" } });
  fireEvent.click(await screen.findByRole("radio", { name: "Codex" }));
  expect(screen.getByRole("note")).toHaveTextContent("runs read-only");
  fireEvent.click(screen.getByRole("button", { name: "Clear tool list" }));
  expect(screen.queryByRole("note")).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("radio", { name: "Subscription" }));
  expect(screen.getByLabelText("Tools (comma separated)")).toHaveValue("");
});
