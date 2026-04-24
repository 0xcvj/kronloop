import { humanize } from "@/lib/cron-humanize";

export function SchedulePreview({ cron }: { cron: string }) {
  const human = humanize(cron);
  return (
    <div className="text-sm text-muted-foreground">
      {human ? <span>{human}</span> : <span className="text-destructive">Invalid cron expression</span>}
    </div>
  );
}
