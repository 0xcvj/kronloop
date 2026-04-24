import { useParams } from "react-router-dom";
import { ipc } from "@/lib/ipc";
import { useQuery } from "@tanstack/react-query";

export default function RunDetail() {
  const { id } = useParams();
  const { data: log = "" } = useQuery({
    queryKey: ["log", id],
    queryFn: () => ipc.tailLog(id!),
    refetchInterval: 1000,
  });
  return (
    <div>
      <h1 className="font-serif text-4xl mb-6">Run {id?.slice(0, 8)}…</h1>
      <pre className="bg-muted rounded-md p-4 font-mono text-xs whitespace-pre-wrap">{log}</pre>
    </div>
  );
}
