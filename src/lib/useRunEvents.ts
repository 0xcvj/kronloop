import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import { invalidateAfter } from "./invalidate";
import { fireFirstSuccess } from "@/components/Confetti";

export function useRunEventsInvalidation() {
  const qc = useQueryClient();
  useEffect(() => {
    const started = listen("run_started", () => {
      void invalidateAfter(qc, "run-started");
    });
    const finished = listen<{ job_id?: string; exit_code: number | null }>(
      "run_finished",
      (ev) => {
        if (ev.payload.exit_code === 0) fireFirstSuccess();
        void invalidateAfter(qc, "run-finished");
      },
    );
    return () => {
      started.then((f) => f());
      finished.then((f) => f());
    };
  }, [qc]);
}
