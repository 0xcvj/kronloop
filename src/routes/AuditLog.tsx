import { useState, useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AuditEventRow, type AuditEvent } from "@/components/AuditEventRow";

type Filter = {
  action?: string;
  context_kind?: string;
  key_name?: string;
  since_ts?: number;
};

export default function AuditLog() {
  const [filter, setFilter] = useState<Filter>({});

  const { data: events = [], isLoading } = useQuery({
    queryKey: ["audit-events", filter],
    queryFn: () =>
      invoke<AuditEvent[]>("list_audit_events", {
        filter,
        limit: 200,
        beforeId: null,
      }),
  });

  const queryClient = useQueryClient();
  useEffect(() => {
    const unlistenPromise = listen("audit_event_appended", () => {
      queryClient.invalidateQueries({ queryKey: ["audit-events"] });
    });
    return () => {
      unlistenPromise.then((f) => f());
    };
  }, [queryClient]);

  return (
    <div className="space-y-4 p-6">
      <header>
        <h1 className="text-2xl font-semibold">Audit Log</h1>
        <p className="text-sm text-muted-foreground">
          Every read, write, delete, and allow-list change. Append-only.
        </p>
      </header>

      <div className="flex flex-wrap gap-2 text-sm">
        {["get", "set", "delete", "allow_list_change"].map((a) => (
          <button
            key={a}
            type="button"
            aria-pressed={filter.action === a}
            className={`rounded border px-2 py-1 ${
              filter.action === a ? "bg-primary text-primary-foreground" : ""
            }`}
            onClick={() =>
              setFilter((f) => ({
                ...f,
                action: f.action === a ? undefined : a,
              }))
            }
          >
            {a}
          </button>
        ))}
        <input
          className="rounded border px-2 py-1"
          placeholder="filter by key name"
          value={filter.key_name ?? ""}
          onChange={(e) =>
            setFilter((f) => ({
              ...f,
              key_name: e.target.value || undefined,
            }))
          }
        />
      </div>

      {isLoading ? (
        <div className="text-sm text-muted-foreground">Loading…</div>
      ) : events.length === 0 ? (
        <div className="rounded border border-dashed p-8 text-center text-sm text-muted-foreground">
          No audit events yet. Relay will log secret access here as it happens.
        </div>
      ) : (
        <ul className="rounded border bg-card">
          {events.map((e) => (
            <AuditEventRow key={e.id} event={e} />
          ))}
        </ul>
      )}
    </div>
  );
}
