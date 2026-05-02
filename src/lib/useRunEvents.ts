import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import { qk } from "./queries";
import { fireFirstSuccess } from "@/components/Confetti";

export function useRunEventsInvalidation() {
  const qc = useQueryClient();
  useEffect(() => {
    const started = listen("run_started", () => {
      qc.invalidateQueries({ queryKey: ["runs"] });
      qc.invalidateQueries({ queryKey: qk.jobs });
    });
    const finished = listen<{ job_id?: string; exit_code: number | null }>(
      "run_finished",
      (ev) => {
        if (ev.payload.exit_code === 0) fireFirstSuccess();
        qc.invalidateQueries({ queryKey: ["runs"] });
        qc.invalidateQueries({ queryKey: qk.jobs });
        qc.invalidateQueries({ queryKey: ["heatmap"] });
      },
    );
    return () => {
      started.then((f) => f());
      finished.then((f) => f());
    };
  }, [qc]);
}
