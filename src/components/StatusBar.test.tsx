import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HealthReport } from "@/types/relay";
import { StatusBar } from "./StatusBar";

const mocks = vi.hoisted(() => ({ health: undefined as HealthReport | undefined, pending: [] as { id: string }[] }));
vi.mock("@/lib/queries", () => ({ useHealth: () => ({ data: mocks.health }), useJobs: () => ({ data: [{ enabled: true, cron: "0 9 * * *" }] }), useAskPending: () => ({ data: mocks.pending }) }));
vi.mock("./NextFire", () => ({ NextFire: () => <span>in 1h</span> }));
afterEach(() => { cleanup(); mocks.pending = []; });
function report(): HealthReport {
  return { runtimes: [], claude: { level: "ok", label: "Claude Code", detail: null }, keyring: { level: "ok", label: "Secrets", detail: "system keyring" }, scheduler: { level: "ok", label: "Scheduler", detail: null }, runner: { level: "ok", label: "Runner", detail: null }, memory: { level: "ok", label: "Memory", detail: null }, next_fire_ms: Date.now() + 3600000, version: "0.5.1", kronbot_ready: true };
}
describe("StatusBar", () => {
  it("renders version and next fire", () => {
    mocks.health = report(); render(<StatusBar />);
    expect(screen.getByText("v0.5.1")).toBeInTheDocument();
    expect(screen.getByText(/Next:/)).toBeInTheDocument();
    expect(screen.getByText("in 1h")).toBeInTheDocument();
  });
  it("shows error copy when claude missing", () => {
    mocks.health = report(); mocks.health.claude = { level: "error", label: "Claude Code not found", detail: null };
    render(<StatusBar />);
    expect(screen.getByText("Claude Code not found")).toHaveClass("text-destructive");
  });
  it("hides nothing when all ok", () => {
    mocks.health = report(); render(<StatusBar />);
    for (const label of ["Claude Code", "Secrets", "system keyring", "Scheduler", "Runner"]) expect(screen.getByText(label)).toBeInTheDocument();
  });
});

it("shows runtime segments from report", () => {
  mocks.health = report();
  mocks.health.runtimes = [
    { kind: "claude", segment: { level: "error", label: "Ollama is not running", detail: "Start Ollama (`ollama serve`)" } },
    { kind: "gemini", segment: { level: "error", label: "Gemini is no longer supported", detail: "Open the job and choose Claude Code." } },
  ];
  render(<StatusBar />);
  expect(screen.getByText("Ollama is not running")).toBeInTheDocument();
  expect(screen.getByText("Start Ollama (`ollama serve`)")).toHaveClass("text-muted-foreground");
  expect(screen.getByText("Gemini is no longer supported")).toBeInTheDocument();
  expect(screen.getByText("Open the job and choose Claude Code.")).toBeInTheDocument();
  expect(screen.getByLabelText("Health: error")).toBeInTheDocument();
});

it("status_bar_memory_segment_names_quarantined_bot", () => {
  mocks.health = report();
  mocks.health.memory = { level: "error", label: "Memory: 1 quarantined", detail: "scout is quarantined" };
  render(<StatusBar />);
  expect(screen.getByText("Memory: 1 quarantined")).toHaveClass("text-destructive");
  expect(screen.getByText("scout is quarantined")).toHaveClass("text-muted-foreground");
  expect(screen.getByLabelText("Health: error")).toBeInTheDocument();
});

it("memory_dot_tweens_on_level_change_only", async () => {
  const { gsap } = await import("@/lib/motion");
  const fromTo = vi.spyOn(gsap, "fromTo");
  const real = window.getComputedStyle;
  vi.spyOn(window, "getComputedStyle").mockImplementation((el: Element) => {
    const style = real(el);
    const colour = el.classList.contains("bg-destructive") ? "rgb(200, 0, 0)" : el.classList.contains("bg-emerald-500") ? "rgb(0, 180, 0)" : style.backgroundColor;
    return { ...style, backgroundColor: colour } as CSSStyleDeclaration;
  });
  mocks.health = report();
  const { rerender } = render(<StatusBar />);
  mocks.health = { ...report() };
  rerender(<StatusBar />);
  expect(fromTo).not.toHaveBeenCalled();
  mocks.health = { ...report(), memory: { level: "error", label: "Memory: 1 quarantined", detail: null } };
  rerender(<StatusBar />);
  expect(fromTo).toHaveBeenCalledTimes(1);
  expect(fromTo.mock.calls[0][1]).toEqual({ backgroundColor: "rgb(0, 180, 0)" });
  fromTo.mockRestore();
});

it("status_bar_shows_error_after_three_failures", () => {
  // The backend's memory segment after a bot's third failed sleep in a row (memory/health.rs).
  mocks.health = report();
  mocks.health.memory = { level: "error", label: "Memory: a check failed", detail: "scout: 3 sleep failures in a row" };
  render(<StatusBar />);
  expect(screen.getByText("Memory: a check failed")).toHaveClass("text-destructive");
  expect(screen.getByText("scout: 3 sleep failures in a row")).toHaveClass("text-muted-foreground");
  expect(document.querySelector("[data-memory-dot]")).toHaveClass("bg-destructive");
  expect(screen.getByLabelText("Health: error")).toBeInTheDocument();
});

describe("waiting for you segment", () => {
  function renderAt(path: string) {
    render(<MemoryRouter initialEntries={[path]}>
      <Routes><Route path="/" element={<p>Home page</p>} /><Route path="/history" element={<p>History page</p>} /></Routes>
      <StatusBar />
    </MemoryRouter>);
  }
  it("status_bar_waiting_segment_one", () => {
    mocks.health = report(); mocks.pending = [{ id: "a" }];
    renderAt("/history");
    expect(screen.getByText("1 waiting for you")).toHaveClass("text-amber-800");
  });
  it("status_bar_waiting_segment_two", () => {
    mocks.health = report(); mocks.pending = [{ id: "a" }, { id: "b" }];
    renderAt("/history");
    expect(screen.getByText("2 waiting for you")).toBeInTheDocument();
  });
  it("status_bar_waiting_segment_click_opens_home", () => {
    mocks.health = report(); mocks.pending = [{ id: "a" }];
    renderAt("/history");
    expect(screen.getByText("History page")).toBeInTheDocument();
    fireEvent.click(screen.getByText("1 waiting for you"));
    expect(screen.getByText("Home page")).toBeInTheDocument();
  });
  it("status_bar_waiting_segment_absent_at_zero", () => {
    mocks.health = report(); mocks.pending = [];
    renderAt("/history");
    expect(screen.queryByText(/waiting for you/)).not.toBeInTheDocument();
  });
});
