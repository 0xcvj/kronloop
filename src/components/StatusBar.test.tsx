import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HealthReport } from "@/types/relay";
import { StatusBar } from "./StatusBar";

const mocks = vi.hoisted(() => ({ health: undefined as HealthReport | undefined }));
vi.mock("@/lib/queries", () => ({ useHealth: () => ({ data: mocks.health }), useJobs: () => ({ data: [{ enabled: true, cron: "0 9 * * *" }] }) }));
vi.mock("./NextFire", () => ({ NextFire: () => <span>in 1h</span> }));
afterEach(cleanup);
function report(): HealthReport {
  return { runtimes: [], claude: { level: "ok", label: "Claude Code", detail: null }, keyring: { level: "ok", label: "Keyring", detail: null }, scheduler: { level: "ok", label: "Scheduler", detail: null }, runner: { level: "ok", label: "Runner", detail: null }, memory: { level: "ok", label: "Memory", detail: null }, next_fire_ms: Date.now() + 3600000, version: "0.5.1", kronbot_ready: true };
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
    for (const label of ["Claude Code", "Keyring", "Scheduler", "Runner"]) expect(screen.getByText(label)).toBeInTheDocument();
  });
});

it("shows runtime segments from report", () => {
  mocks.health = report();
  mocks.health.runtimes = [
    { kind: "codex", segment: { level: "warn", label: "Codex: not signed in", detail: "run `codex login`" } },
    { kind: "gemini", segment: { level: "ok", label: "Gemini", detail: "auth not checked" } },
  ];
  render(<StatusBar />);
  expect(screen.getByText("Codex: not signed in")).toBeInTheDocument();
  expect(screen.getByText("run `codex login`")).toHaveClass("text-muted-foreground");
  expect(screen.getByText("Gemini")).toBeInTheDocument();
  expect(screen.getByText("auth not checked")).toBeInTheDocument();
  expect(screen.getByLabelText("Health: warn")).toBeInTheDocument();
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
