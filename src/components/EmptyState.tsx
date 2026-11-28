import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { Button } from "@/components/ui/button";

export const AGENTS = ["Claude Code", "local model"] as const;
export const ROTATE_MS = 2400;

function prefersReducedMotion(): boolean {
  return typeof window !== "undefined" && typeof window.matchMedia === "function"
    && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/**
 * Cycles the agent name with a quick fade (UX rules: fast, no bounce).
 * All names share one grid cell, so the widest one sets the width and the
 * heading never shifts. Reduced motion shows a static "AI agent".
 * Screen readers always get "AI agent" instead of a changing word.
 */
export function RotatingAgent() {
  const [reduced] = useState(prefersReducedMotion);
  const [i, setI] = useState(0);

  useEffect(() => {
    if (reduced) return;
    const t = window.setInterval(() => setI(n => (n + 1) % AGENTS.length), ROTATE_MS);
    return () => window.clearInterval(t);
  }, [reduced]);

  if (reduced) return <span>AI agent</span>;

  return (
    <>
      <span className="sr-only">AI agent</span>
      <span aria-hidden="true" className="inline-grid align-baseline">
        {AGENTS.map((name, n) => (
          <span
            key={name}
            data-active={n === i}
            className="col-start-1 row-start-1 transition-opacity duration-200 ease-out data-[active=false]:opacity-0 data-[active=true]:opacity-100"
          >
            {name}
          </span>
        ))}
      </span>
    </>
  );
}

export function EmptyState() {
  return (
    <div className="flex flex-col items-center text-center py-20 gap-6">
      <h2 className="font-serif text-5xl max-w-xl leading-tight">
        Your <RotatingAgent /> prompts, on your schedule.
      </h2>
      <p className="text-muted-foreground max-w-md">
        Kronloop runs your Claude Code prompts on a schedule you control, on your subscription or on a local model through Ollama. Write your first job, and we'll take care of the rest.
      </p>
      <Link to="/editor/new"><Button size="lg">Create your first job</Button></Link>
    </div>
  );
}
