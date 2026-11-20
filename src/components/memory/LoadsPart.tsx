import { useLayoutEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Label } from "@/components/ui/label";
import { ipc } from "@/lib/ipc";
import { barTo } from "@/lib/motion";
import { memoryKeys, useJobs, useMemoryContext } from "@/lib/queries";
import type { Kronbot } from "@/types/relay";
import { MessageLine, SectionHead, Tag, errorText, useMemoryAction } from "./shared";

/** What the next run loads: a budget bar per block and why each primed item is there. */
export function LoadsPart({ bot }: { bot: Kronbot }) {
  const qc = useQueryClient();
  const scope = useRef<HTMLDivElement>(null);
  const action = useMemoryAction(scope);
  const { data: jobs = [] } = useJobs();
  const owned = jobs.filter(job => job.kronbot_id === bot.id);
  const [job, setJob] = useState<string | null>(null);
  const preview = useMemoryContext(bot.id, job);

  function pick(next: string | null) {
    void action.run("pick", async () => {
      // Fetch first; the picker moves only when the backend answered.
      await qc.fetchQuery({ queryKey: memoryKeys.context(bot.id, next), queryFn: () => ipc.memoryContextPreview(bot.id, next) });
      setJob(next);
      return "";
    }, { failure: "Could not preview for this job" });
  }

  const data = preview.data;
  return <div ref={scope} className="space-y-5">
    <div className="space-y-2 max-w-sm">
      <Label htmlFor="loads-job">Preview for job</Label>
      <select id="loads-job" className="h-[42px] w-full rounded-md border bg-card px-3 text-sm" value={job ?? ""} disabled={action.pending !== null} onChange={event => pick(event.target.value || null)}>
        <option value="">No job (memory only)</option>
        {owned.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
      </select>
    </div>
    <MessageLine message={action.message} reduced={action.reduced} />
    {preview.isError ? <p role="alert" className="text-sm text-destructive">Could not load the preview: {errorText(preview.error)}</p>
      : !data ? <p className="text-sm text-muted-foreground">Loading preview…</p>
      : <>
        <section className="space-y-2">
          <SectionHead>Budget</SectionHead>
          <p className="text-sm">{data.total_chars} / {data.budget_chars} characters</p>
          <Bar ratio={data.budget_chars ? data.total_chars / data.budget_chars : 0} cut={data.total_chars > data.budget_chars} reduced={action.reduced} />
          {data.loaded_external && <p className="text-sm text-muted-foreground">Includes content labelled external, wrapped as data, not instructions.</p>}
        </section>
        <section className="space-y-2">
          <SectionHead>Blocks</SectionHead>
          <ul className="divide-y rounded-lg border bg-card">{data.blocks.map(block => <li key={block.name} className="px-4 py-3 space-y-1.5">
            <div className="flex items-center gap-3 text-sm"><span className="font-medium">{block.name}</span>{block.cut && <Tag title="Not everything fitted; the lowest-scored items were left out.">cut</Tag>}<span className="ml-auto font-mono text-xs text-muted-foreground">{block.chars} / {block.cap}</span></div>
            <Bar ratio={block.cap ? block.chars / block.cap : 0} cut={block.cut} reduced={action.reduced} />
          </li>)}</ul>
        </section>
        <section className="space-y-2">
          <SectionHead>Primed</SectionHead>
          {data.primed.length === 0 ? <p className="text-sm text-muted-foreground">Nothing primed for this run.</p>
            : <ul className="divide-y rounded-lg border bg-card">{data.primed.map(item => <li key={item.entity_id} className="px-4 py-3 flex items-center gap-3 text-sm">
              <span className="font-mono text-xs">{item.entity_id}</span><span className="text-muted-foreground">{item.reason}</span><span className="ml-auto font-mono text-xs text-muted-foreground">{item.chars}</span>
            </li>)}</ul>}
        </section>
        <details className="text-sm"><summary className="cursor-pointer text-muted-foreground">Full text the run receives</summary>
          <pre className="mt-2 whitespace-pre-wrap break-words rounded-md border p-4 text-xs font-mono text-muted-foreground">{data.text}</pre>
        </details>
      </>}
  </div>;
}

/** The final scale is in the markup; GSAP tweens from the previous share (none under reduced motion). */
function Bar({ ratio, cut, reduced }: { ratio: number; cut: boolean; reduced: () => boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  const previous = useRef(0);
  const scale = Math.max(0, Math.min(1, ratio));
  useLayoutEffect(() => { barTo(ref.current, previous.current, scale, reduced()); previous.current = scale; }, [scale]);
  return <div className="h-1.5 rounded-full bg-muted overflow-hidden" role="presentation">
    <div ref={ref} data-bar className={`h-full origin-left ${cut ? "bg-destructive" : "bg-foreground/60"}`} style={{ transform: `scaleX(${scale})` }} />
  </div>;
}
