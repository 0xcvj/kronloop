import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { qk } from "./queries";

export function useJobsChangedListener() {
  const qc = useQueryClient();
  useEffect(() => {
    const unlistenPromise = listen("jobs_changed", () => {
      qc.invalidateQueries({ queryKey: qk.jobs });
    });
    return () => {
      unlistenPromise.then((fn) => fn()).catch(() => {});
    };
  }, [qc]);
}
