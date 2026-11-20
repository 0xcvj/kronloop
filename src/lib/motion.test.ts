import { afterEach, expect, it, vi } from "vitest";
import { withMotion, DUR } from "./motion";

function mockMatchMedia(matches: (query: string) => boolean) {
  window.matchMedia = ((query: string) => ({
    matches: matches(query),
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
}

afterEach(() => vi.restoreAllMocks());

it("motion_reduced_sets_zero_duration", () => {
  const el = document.createElement("div");
  document.body.appendChild(el);

  // Reduced motion: build sees reduced=true and must compute a zero duration.
  mockMatchMedia(q => q.includes("reduce"));
  let reducedSeen: boolean | undefined;
  let reducedDuration: number | undefined;
  withMotion(el, (reduced) => {
    reducedSeen = reduced;
    reducedDuration = reduced ? 0 : DUR.base;
  });
  expect(reducedSeen).toBe(true);
  expect(reducedDuration).toBe(0);

  // No preference: build runs with a real, in-range duration.
  mockMatchMedia(q => q.includes("no-preference"));
  let normalReduced: boolean | undefined;
  let normalDuration: number | undefined;
  withMotion(el, (reduced) => {
    normalReduced = reduced;
    normalDuration = reduced ? 0 : DUR.base;
  });
  expect(normalReduced).toBe(false);
  expect(normalDuration).toBe(DUR.base);
  expect(DUR.base).toBeGreaterThanOrEqual(0.15);
  expect(DUR.slow).toBeLessThanOrEqual(0.35);
});
