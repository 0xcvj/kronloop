import { AlertTriangle, CheckCircle2, CircleX } from "lucide-react";
import { CronExpressionParser } from "cron-parser";
import { useHealth, useJobs } from "@/lib/queries";
import type { HealthLevel } from "@/types/relay";
import { NextFire } from "./NextFire";

const colors: Record<HealthLevel, string> = {
  ok: "text-muted-foreground",
  warn: "text-accent",
  error: "text-destructive",
};

export function StatusBar() {
  const { data: health, isError } = useHealth();
  const { data: jobs } = useJobs();
  if (!health) {
    return <footer role="status" className="h-7 shrink-0 border-t px-4 flex items-center text-xs text-muted-foreground">
      {isError ? "Health check unavailable" : "Checking health…"}
    </footer>;
  }
  const segments = [health.claude, ...(health.runtimes ?? []).map(runtime => runtime.segment), health.keyring, health.scheduler, health.runner];
  const worst: HealthLevel = segments.some(s => s.level === "error") ? "error"
    : segments.some(s => s.level === "warn") ? "warn" : "ok";
  const Icon = worst === "error" ? CircleX : worst === "warn" ? AlertTriangle : CheckCircle2;
  // NextFire accepts a cron rather than a timestamp. Select the next enabled
  // job using the same parser it uses for its live countdown.
  const next = (jobs ?? []).filter(j => j.enabled).flatMap(job => {
    try { return [{ job, time: CronExpressionParser.parse(job.cron).next().getTime() }]; }
    catch { return []; }
  }).sort((a, b) => a.time - b.time)[0]?.job;
  return (
    <footer role="status" aria-label="System health" className="h-7 shrink-0 border-t px-4 flex items-center gap-2 text-xs overflow-x-auto whitespace-nowrap">
      <Icon aria-label={`Health: ${worst}`} className={`size-3.5 shrink-0 ${colors[worst]}`} />
      {segments.map((segment, index) => <span key={index} className="contents">
        {index > 0 && <span aria-hidden="true" className="text-muted-foreground">·</span>}
        <span className="inline-flex items-center gap-1.5">
          <span aria-hidden="true" className={`size-1.5 rounded-full bg-current ${colors[segment.level]}`} />
          <span className={colors[segment.level]}>{segment.label}</span>
          {segment.detail && <span className="text-muted-foreground">{segment.detail}</span>}
        </span>
      </span>)}
      <span aria-hidden="true" className="text-muted-foreground">·</span>
      <span>Next: {health.next_fire_ms !== null && next
        ? <NextFire cron={next.cron} enabled={true} />
        : "—"}</span>
      <span className="ml-auto pl-4 text-muted-foreground">v{health.version}</span>
    </footer>
  );
}
