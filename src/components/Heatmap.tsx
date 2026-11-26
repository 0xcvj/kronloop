import { useHeatmap } from "@/lib/queries";

/** The local calendar day of the device, `YYYY-MM-DD` (never the UTC day). */
export function localDayKey(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

export function Heatmap({ days = 90 }: { days?: number }) {
  const { data = [] } = useHeatmap(days);
  const byDay = new Map(data.map(d => [d.day, d]));
  const cells = [];
  const now = new Date();
  for (let i = days - 1; i >= 0; i--) {
    const d = new Date(now); d.setDate(d.getDate() - i);
    const key = localDayKey(d);
    const row = byDay.get(key);
    let cls = "bg-muted";
    if (row) {
      if (row.failures === 0) cls = "bg-emerald-500/70";
      else if (row.failures < row.total) cls = "bg-amber-500/70";
      else cls = "bg-destructive/70";
    }
    cells.push(
      <div key={key} title={`${key}: ${row ? row.total : 0} runs, ${row ? row.failures : 0} failed`}
           className={`h-3 w-3 rounded-sm ${cls}`} />
    );
  }
  return <div className="grid grid-flow-col auto-cols-[theme(spacing.3)] grid-rows-7 gap-[2px]">{cells}</div>;
}
