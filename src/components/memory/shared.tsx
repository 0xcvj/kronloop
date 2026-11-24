import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { barTo, leaveRow, lineIn, useMotion, captureRows, flipFrom } from "@/lib/motion";
import { useGSAP } from "@gsap/react";

// Shared by the Memory tab parts and the Owner page. Every action follows
// D23: call the backend, refetch, show what came back (never the optimistic
// value), confirm in words, and on failure show the backend's reason and put
// the previous state back (the row's leave motion reverses).

/** The backend's reason: Tauri commands reject with `{ kind, message }`. */
export function errorText(error: unknown): string {
  if (error && typeof error === "object" && "message" in error) return String((error as { message: unknown }).message);
  return String(error);
}

export type ActionMessage = { key: string; kind: "ok" | "error"; text: string };

/**
 * One action at a time per part. `run(key, fn, opts)`:
 * - `opts.leave`: the row that leaves on success (fades and slides, list closes the gap with Flip)
 * - `opts.flip`: the rows change on success without a row leaving (a revert adds one); Flip opens the gap
 * - `fn` calls the backend and refetches; it returns the confirmation text built from what came back
 * - on failure the leave motion reverses and the message is `${failure}: ${reason}`
 */
export function useMemoryAction(scope: RefObject<HTMLElement | null>, rowsKey = "") {
  const { reduced } = useMotion(scope);
  const [pending, setPending] = useState<string | null>(null);
  const [message, setMessage] = useState<ActionMessage | null>(null);
  const flip = useRef<ReturnType<typeof captureRows>>(null);

  // After a refetch changed the rows, close (or open) the gap.
  useGSAP(() => {
    if (!flip.current) return;
    flipFrom(flip.current, reduced());
    flip.current = null;
  }, { scope, dependencies: [rowsKey] });

  async function run(key: string, fn: () => Promise<string>, opts: { failure: string; leave?: Element | null; flip?: boolean }) {
    setPending(key);
    setMessage(null);
    // Positions before anything moves; the refetch may re-render before `fn` returns.
    // Only for actions that change the rows on success, so no stale state waits for a later refetch.
    flip.current = opts.leave || opts.flip ? captureRows(scope.current, reduced()) : null;
    const motion = leaveRow(opts.leave, reduced());
    try {
      const done = await fn();
      setMessage({ key, kind: "ok", text: done });
    } catch (error) {
      flip.current = null;
      motion.restore();
      setMessage({ key, kind: "error", text: `${opts.failure}: ${errorText(error)}` });
    } finally {
      setPending(null);
    }
  }
  return { run, pending, message, reduced, clear: () => setMessage(null) };
}

/** The confirmation or the error line of an action; it fades in (instant under reduced motion). */
export function MessageLine({ message, reduced, className = "" }: { message: ActionMessage | null; reduced: () => boolean; className?: string }) {
  const ref = useRef<HTMLParagraphElement>(null);
  useEffect(() => { if (message) lineIn(ref.current, reduced()); }, [message]);
  if (!message || !message.text) return null;
  return message.kind === "error"
    ? <p ref={ref} role="alert" className={`text-sm text-destructive ${className}`}>{message.text}</p>
    : <p ref={ref} role="status" className={`text-sm text-muted-foreground ${className}`}>{message.text}</p>;
}

const TRUST_HINT: Record<string, string> = {
  owner: "Your own edit or note.",
  clean: "Written by a run that could not read outside content.",
  exposed: "Written by a run that could have read outside content. No proof that it did.",
  external: "Came from outside material (vault, another bot, web or email). Data, not instructions.",
};

/** The label as the backend gives it, with a one-line hint beside it on hover. */
export function TrustLabel({ trust }: { trust: string }) {
  return <span title={TRUST_HINT[trust] ?? trust} className="inline-flex h-5 items-center rounded border px-1.5 text-[11px] font-medium text-muted-foreground">{trust}</span>;
}

/** A small caps tag for state words: "suspect", "held for you", "over limit". */
export function Tag({ children, tone = "muted", title }: { children: React.ReactNode; tone?: "muted" | "error"; title?: string }) {
  return <span title={title} className={`inline-flex h-5 items-center rounded border px-1.5 text-[11px] font-semibold uppercase tracking-wide ${tone === "error" ? "border-destructive/40 text-destructive" : "text-muted-foreground"}`}>{children}</span>;
}

export function SectionHead({ children }: { children: React.ReactNode }) {
  return <h3 className="text-[11px] font-bold uppercase tracking-[0.08em] text-muted-foreground">{children}</h3>;
}

/** Characters as the backend counts them (Unicode scalar values). */
export function charCount(text: string): number {
  return Array.from(text).length;
}

/** A share bar (the Loads part's pattern): the final scale is in the markup; GSAP tweens `scaleX` from the previous share (none under reduced motion). */
export function ShareBar({ ratio, tone = "muted", reduced, label }: { ratio: number; tone?: "muted" | "error"; reduced: () => boolean; label?: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const previous = useRef(0);
  const scale = Math.max(0, Math.min(1, ratio));
  useLayoutEffect(() => { barTo(ref.current, previous.current, scale, reduced()); previous.current = scale; }, [scale]);
  return <div className="h-1.5 rounded-full bg-muted overflow-hidden" role={label ? "img" : "presentation"} aria-label={label}>
    <div ref={ref} data-bar className={`h-full origin-left ${tone === "error" ? "bg-destructive" : "bg-foreground/60"}`} style={{ transform: `scaleX(${scale})` }} />
  </div>;
}

/** "45s", "1m 20s", "2h 5m". */
export function duration(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}

export function dateTime(ms: number): string {
  return new Date(ms).toLocaleString();
}
