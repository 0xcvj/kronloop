import { gsap } from "gsap";
import { Flip } from "gsap/Flip";
import { useGSAP } from "@gsap/react";
import { useRef, type RefObject } from "react";

// The one place GSAP motion is configured (D24 / MOTION.md). Flip is registered
// once here so layout changes (a row leaving a list, a panel opening) animate
// through it; every state-change animation goes through `withMotion` so it is
// disabled under prefers-reduced-motion. No CSS transitions/keyframes for state
// changes, and no other animation library.
gsap.registerPlugin(Flip, useGSAP);

/** One shared matchMedia; reduced motion means no movement. */
export const mm = gsap.matchMedia();

/** Allowed durations (seconds) — MOTION.md keeps motion between 0.15s and 0.35s.
 * `exit` is MOTION.md's outgoing-content fade (0.12 s) for a part change. */
export const DUR = { exit: 0.12, fast: 0.15, base: 0.22, slow: 0.35 } as const;

const REDUCED = "(prefers-reduced-motion: reduce)";
const NORMAL = "(prefers-reduced-motion: no-preference)";

/**
 * Run `build` inside the shared matchMedia, scoped to `scope` so selector text
 * resolves within it. `build` receives whether reduced motion is active; when it
 * is, it must jump to the final state with no movement and zero duration. Use
 * `power2.out` for entrances and `power2.in` for exits.
 */
export function withMotion(scope: Element, build: (reduced: boolean) => void): void {
  mm.add(
    {
      reduced: REDUCED,
      normal: NORMAL,
    },
    (context) => {
      build(context.conditions?.reduced === true);
    },
    scope,
  );
}

/**
 * For motion started by events (a click, a refetch). The reduced-motion state
 * comes from a gsap.matchMedia() owned by the component and reverted when it
 * unmounts, so nothing leaks between routes. `reduced()` is true until the
 * media query says "no preference", so an unknown state never moves.
 */
export function useMotion(scope: RefObject<HTMLElement | null>) {
  const reduced = useRef(true);
  useGSAP(() => {
    const media = gsap.matchMedia();
    media.add({ reduced: REDUCED, normal: NORMAL }, (context) => {
      reduced.current = context.conditions?.normal !== true;
    });
    return () => media.revert();
  }, { scope });
  return { reduced: () => reduced.current };
}

/** A row leaving a list: fade and slide 12 px. `restore` reverses the same tween (failure path). */
export function leaveRow(el: Element | null | undefined, reduced: boolean): { restore: () => void } {
  if (!el || reduced) return { restore: () => {} };
  const tween = gsap.to(el, { autoAlpha: 0, x: 12, duration: DUR.base, ease: "power2.in" });
  return { restore: () => { tween.reverse(); } };
}

/** Record row positions before a list changes; pass the result to `flipFrom` after it rendered. */
export function captureRows(scope: Element | null | undefined, reduced: boolean): Flip.FlipState | null {
  if (!scope || reduced) return null;
  const rows = scope.querySelectorAll("[data-flip-row]");
  return rows.length ? Flip.getState(rows) : null;
}

/** The list closes the gap (or opens one) with Flip. */
export function flipFrom(state: Flip.FlipState | null, reduced: boolean): void {
  if (!state || reduced) return;
  Flip.from(state, { duration: DUR.base, ease: "power2.out" });
}

/** Part change, outgoing half: fade 0.12 s, then `done` switches the part. */
export function partOut(el: Element | null | undefined, reduced: boolean, done: () => void): void {
  if (!el || reduced) { done(); return; }
  gsap.to(el, { autoAlpha: 0, duration: DUR.exit, ease: "power2.in", onComplete: done });
}

/** Part change, incoming half: fade and rise 8 px in 0.22 s. */
export function partIn(el: Element | null | undefined, reduced: boolean): void {
  if (!el || reduced) return;
  gsap.fromTo(el, { autoAlpha: 0, y: 8 }, { autoAlpha: 1, y: 0, duration: DUR.base, ease: "power2.out" });
}

/** A new row in a list (a sleep that just started): fade and rise 8 px. */
export function rowIn(el: Element | null | undefined, reduced: boolean): void {
  if (!el || reduced) return;
  gsap.fromTo(el, { autoAlpha: 0, y: 8 }, { autoAlpha: 1, y: 0, duration: DUR.base, ease: "power2.out" });
}

/** A short line (error or confirmation) appearing. */
export function lineIn(el: Element | null | undefined, reduced: boolean): void {
  if (!el || reduced) return;
  gsap.fromTo(el, { autoAlpha: 0, y: 4 }, { autoAlpha: 1, y: 0, duration: DUR.fast, ease: "power2.out" });
}

/** A budget bar growing to its share. The final scale is already in the markup. */
export function barTo(el: Element | null | undefined, from: number, to: number, reduced: boolean): void {
  if (!el || reduced || from === to) return;
  gsap.fromTo(el, { scaleX: from }, { scaleX: to, duration: DUR.slow, ease: "power2.out" });
}

/** A status dot changing colour (level change only). */
export function dotColour(el: Element | null | undefined, from: string, reduced: boolean): void {
  if (!el || reduced || !from) return;
  const to = getComputedStyle(el).backgroundColor;
  if (!to || to === from) return;
  gsap.fromTo(el, { backgroundColor: from }, { backgroundColor: to, duration: DUR.base, ease: "power2.out", clearProps: "backgroundColor" });
}

export { gsap, Flip };
