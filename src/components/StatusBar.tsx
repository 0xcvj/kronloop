import { Fragment, useLayoutEffect, useRef } from "react";
import { Link } from "react-router-dom";
import { AlertTriangle, CheckCircle2, CircleX } from "lucide-react";
import { dotColour, useMotion } from "@/lib/motion";
import { CronExpressionParser } from "cron-parser";
import { useAskPending, useHealth, useJobs } from "@/lib/queries";
import type { HealthLevel, HealthSegment } from "@/types/relay";
import { NextFire } from "./NextFire";

// Design 08 (design/runtimes): status colours only say state. The dot carries the
// colour; OK labels stay ink, warnings amber, errors red, the fix in muted text.
const dot: Record<HealthLevel, string> = { ok: "bg-emerald-500", warn: "bg-amber-500", error: "bg-destructive" };
const label: Record<HealthLevel, string> = { ok: "text-foreground", warn: "text-amber-800", error: "text-destructive" };
const icon: Record<HealthLevel, string> = { ok: "text-emerald-500", warn: "text-amber-500", error: "text-destructive" };

export function StatusBar() {
  const { data: health, isError } = useHealth();
  const { data: jobs } = useJobs();
  const { data: pending } = useAskPending();
  const waiting = pending?.length ?? 0;
  if (!health) {
    return <footer role="status" className="h-7 shrink-0 border-t px-4 flex items-center text-xs text-muted-foreground">
      {isError ? "Health check unavailable" : "Checking health…"}
    </footer>;
  }
  const segments: (HealthSegment & { memory?: true })[] = [health.claude, ...(health.runtimes ?? []).map(runtime => runtime.segment), health.keyring, health.scheduler, health.runner];
  if (health.memory) segments.push({ ...health.memory, memory: true });
  const worst: HealthLevel = segments.some(s => s.level === "error") ? "error"
    : segments.some(s => s.level === "warn") || waiting > 0 ? "warn" : "ok";
  const Icon = worst === "error" ? CircleX : worst === "warn" ? AlertTriangle : CheckCircle2;
  // NextFire accepts a cron rather than a timestamp. Select the next enabled
  // job using the same parser it uses for its live countdown.
  const next = (jobs ?? []).filter(j => j.enabled).flatMap(job => {
    try { return [{ job, time: CronExpressionParser.parse(job.cron).next().getTime() }]; }
    catch { return []; }
  }).sort((a, b) => a.time - b.time)[0]?.job;
  return (
    <footer role="status" aria-label="System health" className="h-[30px] shrink-0 border-t bg-card px-4 flex items-center gap-[18px] text-xs font-medium overflow-x-auto whitespace-nowrap">
      <Icon aria-label={`Health: ${worst}`} className={`size-3.5 shrink-0 ${icon[worst]}`} />
      {segments.map((segment, index) => (
        <Fragment key={index}>
          <span className="inline-flex items-center gap-1.5">
            {segment.memory ? <MemoryDot level={segment.level} /> : <span aria-hidden="true" className={`size-[7px] rounded-full ${dot[segment.level]}`} />}
            <span className={label[segment.level]}>{segment.label}</span>
            {segment.detail && <span className="font-normal text-muted-foreground">{segment.detail}</span>}
          </span>
          {/* "Ask me first": requests waiting for the owner, after the Claude Code segment. Opens Home. */}
          {index === 0 && waiting > 0 && <Link to="/" className="inline-flex items-center gap-1.5 hover:underline">
            <span aria-hidden="true" className={`size-[7px] rounded-full ${dot.warn}`} />
            <span className={label.warn}>{waiting} waiting for you</span>
          </Link>}
        </Fragment>
      ))}
      <span className="ml-auto pl-4 font-normal text-muted-foreground">Next: {health.next_fire_ms !== null && next
        ? <NextFire cron={next.cron} enabled={true} />
        : "—"}</span>
      <span className="font-normal text-muted-foreground/70">v{health.version}</span>
    </footer>
  );
}

// The Memory segment's dot tweens its colour when the level changes, and only
// then (MOTION.md "Status": no idle animation; nothing under reduced motion).
export function MemoryDot({ level }: { level: HealthLevel }) {
  const ref = useRef<HTMLSpanElement>(null);
  const { reduced } = useMotion(ref);
  const previous = useRef<{ level: HealthLevel; colour: string } | null>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    const colour = el ? getComputedStyle(el).backgroundColor : "";
    if (previous.current && previous.current.level !== level) dotColour(el, previous.current.colour, reduced());
    previous.current = { level, colour };
  }, [level]);
  return <span ref={ref} data-memory-dot aria-hidden="true" className={`size-[7px] rounded-full ${dot[level]}`} />;
}
