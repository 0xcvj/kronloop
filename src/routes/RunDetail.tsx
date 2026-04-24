import { useParams } from "react-router-dom";
import { ipc } from "@/lib/ipc";
import { useQuery } from "@tanstack/react-query";
import { LogViewer } from "@/components/LogViewer";

export default function RunDetail() {
  const { id } = useParams();
  const { data: log = "" } = useQuery({
    queryKey: ["log", id],
    queryFn: () => ipc.tailLog(id!),
    refetchInterval: 1000,
  });
  return (
    <div className="space-y-6">
      <h1 className="font-serif text-4xl">Run {id?.slice(0, 8)}…</h1>
      <LogViewer text={log} />
    </div>
  );
}
