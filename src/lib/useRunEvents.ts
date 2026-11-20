import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import { invalidateAfter } from "./invalidate";
import { isDeferred } from "./ipc";
import { fireFirstSuccess } from "@/components/Confetti";
import type { Disposition } from "@/types/relay";

export function useRunEventsInvalidation() {
  const qc = useQueryClient();
  useEffect(() => {
    const started = listen("run_started", () => {
      void invalidateAfter(qc, "run-started");
    });
    const finished = listen<{ job_id?: string; exit_code: number | null; disposition?: Disposition | null }>(
      "run_finished",
      (ev) => {
        // A deferral exits 0 but never ran — it is not a success.
        const disposition = ev.payload.disposition ?? undefined;
        const deferred = disposition != null && isDeferred({ disposition });
        if (ev.payload.exit_code === 0 && !deferred) fireFirstSuccess();
        void invalidateAfter(qc, "run-finished");
      },
    );
    return () => {
      started.then((f) => f());
      finished.then((f) => f());
    };
  }, [qc]);
}
