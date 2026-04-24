import { useEffect, useRef, useState } from "react";
import gsap from "gsap";
import { CronExpressionParser } from "cron-parser";

export function NextFire({ cron, enabled }: { cron: string; enabled: boolean }) {
  const [label, setLabel] = useState<string>("");
  const ref = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    if (!enabled) { setLabel("paused"); return; }
    const compute = () => {
      try {
        const it = CronExpressionParser.parse(cron);
        const next = it.next().toDate().getTime();
        const delta = next - Date.now();
        setLabel(fmtDelta(delta));
      } catch {
        setLabel("invalid cron");
      }
    };
    compute();
    const h = window.setInterval(compute, 1000);
    return () => window.clearInterval(h);
  }, [cron, enabled]);

  useEffect(() => {
    if (ref.current) {
      gsap.fromTo(ref.current,
        { opacity: 0.5, y: -2 },
        { opacity: 1, y: 0, duration: 0.25, ease: "power2.out" });
    }
  }, [label]);

  return <span ref={ref} className="font-mono text-xs text-muted-foreground">{label}</span>;
}

function fmtDelta(ms: number): string {
  if (ms < 0) return "any moment";
  const s = Math.floor(ms / 1000);
  if (s < 60) return `in ${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `in ${m}m ${s % 60}s`;
  const h = Math.floor(m / 60);
  if (h < 24) return `in ${h}h ${m % 60}m`;
  return `in ${Math.floor(h / 24)}d ${h % 24}h`;
}
