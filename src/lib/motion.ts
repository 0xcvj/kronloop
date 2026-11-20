import { gsap } from "gsap";
import { Flip } from "gsap/Flip";

// The one place GSAP motion is configured (D24 / MOTION.md). Flip is registered
// once here so layout changes (a row leaving a list, a panel opening) animate
// through it; every state-change animation goes through `withMotion` so it is
// disabled under prefers-reduced-motion. No CSS transitions/keyframes for state
// changes, and no other animation library.
gsap.registerPlugin(Flip);

/** One shared matchMedia; reduced motion means no movement. */
export const mm = gsap.matchMedia();

/** Allowed durations (seconds) — MOTION.md keeps motion between 0.15s and 0.35s. */
export const DUR = { fast: 0.15, base: 0.22, slow: 0.35 } as const;

/**
 * Run `build` inside the shared matchMedia, scoped to `scope` so selector text
 * resolves within it. `build` receives whether reduced motion is active; when it
 * is, it must jump to the final state with no movement and zero duration. Use
 * `power2.out` for entrances and `power2.in` for exits.
 */
export function withMotion(scope: Element, build: (reduced: boolean) => void): void {
  mm.add(
    {
      reduced: "(prefers-reduced-motion: reduce)",
      normal: "(prefers-reduced-motion: no-preference)",
    },
    (context) => {
      build(context.conditions?.reduced === true);
    },
    scope,
  );
}

export { gsap, Flip };
