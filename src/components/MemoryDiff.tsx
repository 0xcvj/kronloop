import { invoke } from "@tauri-apps/api/core";

export interface MemoryRevision {
  id: string;
  kronbot_id: string;
  run_id: string | null;
  source: "run" | "manual" | "revert";
  file: string;
  before_hash: string | null;
  after_hash: string | null;
  snapshot_path: string;
  diff: string;
  over_budget: boolean;
  created_at: number;
}
export interface MemoryContent { memory: string; history: string; char_limit: number }
// Kept with the memory surface because Lane E does not own the shared IPC module.
export const memoryApi = {
  getMemory: (id: string) => invoke<MemoryContent>("get_memory", { id }),
  saveMemory: (id: string, content: string) => invoke<MemoryRevision | null>("save_memory", { id, content }),
  listMemoryRevisions: (id: string) => invoke<MemoryRevision[]>("list_memory_revisions", { id }),
  revertMemory: (revisionId: string) => invoke<MemoryRevision>("revert_memory", { revisionId }),
  listRunMemoryRevisions: (runId: string) => invoke<MemoryRevision[]>("list_run_memory_revisions", { runId }),
};
function diffLines(diff: string) {
  let inHunk = !diff.startsWith("--- ");
  return diff.split("\n").map(line => {
    // File headers before the first hunk and the @@ hunk markers are "meta": counted as neither
    // added nor removed, and not shown (design 07 shows only the memory lines themselves).
    if (line.startsWith("@@")) { inHunk = true; return { line, kind: "meta" }; }
    if (!inHunk) return { line, kind: "meta" };
    return { line, kind: line.startsWith("+") ? "added" : line.startsWith("-") ? "removed" : "context" };
  });
}
export function diffCounts(diff: string) {
  const lines = diffLines(diff);
  return { added: lines.filter(line => line.kind === "added").length,
    removed: lines.filter(line => line.kind === "removed").length };
}
export function relativeTime(ms: number) {
  const seconds = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (seconds < 60) return "just now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ago`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h ago`;
  return `${Math.floor(seconds / 86400)}d ago`;
}
export function MemoryDiff({ diff }: { diff: string }) {
  return <pre aria-label="Memory diff" className="overflow-x-auto rounded-md border bg-card py-2 font-mono text-xs leading-relaxed [&>div]:px-3">{diffLines(diff).filter(({ kind }) => kind !== "meta").map(({ line, kind }, i) => <div key={i} className={kind === "added" ? "text-green-700 dark:text-green-400 bg-emerald-50" : kind === "removed" ? "text-destructive bg-destructive/10" : "text-muted-foreground"}>{line || " "}</div>)}</pre>;
}
