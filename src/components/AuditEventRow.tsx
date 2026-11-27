import { useState } from "react";

export type AuditEvent = {
  id: number;
  ts: number;
  action: string;
  key_name: string | null;
  principal: string;
  context_kind: string;
  job_id: string | null;
  run_id: string | null;
  detail: string | null;
  success: boolean;
  error: string | null;
};

/** Words for Kronbot actions; any other action shows its raw name. */
const ACTION_LABELS: Record<string, string> = {
  kronbot_create: "Kronbot created",
  kronbot_update: "Kronbot settings changed",
  kronbot_delete: "Kronbot deleted",
  kronbot_identity_changed: "Kronbot identity changed",
  kronbot_memory_set: "Kronbot memory replaced",
  kronbot_memory_revert: "Kronbot memory restored",
};

export function actionLabel(action: string): string {
  return ACTION_LABELS[action] ?? action;
}

export function AuditEventRow({ event }: { event: AuditEvent }) {
  const [expanded, setExpanded] = useState(false);
  const contextSummary =
    event.context_kind === "job_run"
      ? `job: ${event.job_id ?? "?"} · run: ${event.run_id?.slice(0, 6) ?? "?"}`
      : event.context_kind === "cli"
      ? `cli · agent: ${(() => { try { return JSON.parse(event.detail ?? "")?.cli_agent ?? "unknown"; } catch { return "unknown"; } })()}`
      : event.context_kind.replace(/_/g, " ");

  return (
    <li className="border-b last:border-b-0">
      <button
        type="button"
        className="w-full text-left px-3 py-2 hover:bg-muted/40"
        aria-expanded={expanded}
        onClick={() => setExpanded((v) => !v)}
      >
        <div className="flex items-baseline gap-3 text-sm">
          <span className="text-muted-foreground tabular-nums">
            {new Date(event.ts).toLocaleString()}
          </span>
          <span
            className={`inline-flex rounded px-1.5 py-0.5 text-xs font-medium ${
              event.action === "get"
                ? "bg-blue-100 text-blue-800"
                : event.action === "set"
                ? "bg-green-100 text-green-800"
                : event.action === "delete"
                ? "bg-red-100 text-red-800"
                : "bg-amber-100 text-amber-800"
            }`}
          >
            {actionLabel(event.action)}
          </span>
          <span className="font-mono">{event.key_name ?? "—"}</span>
          <span className="text-muted-foreground">{contextSummary}</span>
          <span
            className={`ml-auto text-xs ${
              event.success ? "text-green-600" : "text-red-600"
            }`}
          >
            {event.success ? "OK" : "FAIL"}
          </span>
        </div>
      </button>
      {expanded && (event.detail || event.error) && (
        <pre className="mx-3 mb-2 rounded bg-muted/60 p-2 text-xs whitespace-pre-wrap">
          {event.error && <div className="text-red-700">error: {event.error}</div>}
          {event.detail}
        </pre>
      )}
    </li>
  );
}
