import type { QueryClient } from "@tanstack/react-query";

export type ActionKind = "job-saved" | "job-toggled" | "job-deleted" | "run-started" | "run-finished" | "kronbot-saved" | "kronbot-deleted" | "memory-changed" | "secret-changed";

/** Prefixes include every active filter and every Kronbot memory subquery. */
export async function invalidateAfter(qc: QueryClient, kind: ActionKind) {
  const keys: string[][] = [["health"]];
  const memoryKeys = [["jobs", "memory"], ["jobs", "memory-revisions"], ["jobs", "run-memory"]];
  switch (kind) {
    case "secret-changed":
      keys.push(["secret-names"]);
      break;
    case "memory-changed":
      keys.push(...memoryKeys);
      break;
    case "run-finished":
    case "run-started":
      if (kind === "run-finished") keys.push(...memoryKeys);
      keys.push(["jobs"], ["job"], ["runs"], ["heatmap"], ["log"]);
      break;
    default:
      // The DB watcher emits job-saved for scheduler/CLI run writes too.
      keys.push(["jobs"], ["job"], ["prompt"], ["installed"], ["runs"], ["heatmap"], ["log"]);
  }
  await Promise.all(keys.map(queryKey => qc.invalidateQueries({ queryKey })));
}
