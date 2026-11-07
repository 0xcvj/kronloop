import { useEffect, useRef } from "react";

export function LogViewer({ text }: { text: string }) {
  const ref = useRef<HTMLPreElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.scrollTop = ref.current.scrollHeight;
  }, [text]);

  const lines = text.split("\n");
  return (
    <pre ref={ref}
         className="rounded-lg border bg-card p-5 font-mono text-xs leading-relaxed text-foreground h-[60vh] overflow-auto">
      {lines.map((line, i) => {
        const warn = /allowed tools can't be enforced|not found/.test(line);
        return <div key={i} className={warn ? "text-amber-800" : ""}>{line || " "}</div>;
      })}
    </pre>
  );
}
