import "@testing-library/jest-dom/vitest";

// jsdom has no matchMedia; GSAP's gsap.matchMedia() (used by src/lib/motion.ts)
// needs it. Default to "no preference" so motion runs; individual tests override
// window.matchMedia to assert reduced-motion behaviour.
if (typeof window !== "undefined" && !window.matchMedia) {
  window.matchMedia = ((query: string) => ({
    matches: query.includes("no-preference"),
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
}
