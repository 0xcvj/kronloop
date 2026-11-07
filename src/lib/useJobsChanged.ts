import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { invalidateAfter } from "./invalidate";

export function useJobsChangedListener() {
  const qc = useQueryClient();
  useEffect(() => {
    const unlistenPromise = listen("jobs_changed", () => {
      void invalidateAfter(qc, "job-saved");
    });
    return () => {
      unlistenPromise.then((fn) => fn()).catch(() => {});
    };
  }, [qc]);
}
