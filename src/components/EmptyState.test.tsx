import { act, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import { AGENTS, EmptyState, ROTATE_MS } from "./EmptyState";

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const active = () => document.querySelector('[data-active="true"]')?.textContent;

it("cycles Claude Code → Codex → Gemini and back, without remounting", () => {
  vi.useFakeTimers();
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  render(<MemoryRouter><EmptyState /></MemoryRouter>);
  expect(active()).toBe(AGENTS[0]);
  act(() => { vi.advanceTimersByTime(ROTATE_MS); });
  expect(active()).toBe(AGENTS[1]);
  act(() => { vi.advanceTimersByTime(ROTATE_MS); });
  expect(active()).toBe(AGENTS[2]);
  act(() => { vi.advanceTimersByTime(ROTATE_MS); });
  expect(active()).toBe(AGENTS[0]);
  // Screen readers get one stable phrase, not the changing word.
  expect(screen.getByText("AI agent")).toHaveClass("sr-only");
});

it("shows a static 'AI agent' when reduced motion is on", () => {
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  render(<MemoryRouter><EmptyState /></MemoryRouter>);
  expect(screen.getByRole("heading")).toHaveTextContent("Your AI agent prompts, on your schedule.");
  expect(document.querySelector("[data-active]")).toBeNull();
});
