import { useEffect, useRef } from "react";

export function LogViewer({ text }: { text: string }) {
  const ref = useRef<HTMLPreElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.scrollTop = ref.current.scrollHeight;
  }, [text]);

  const lines = text.split("\n");
  return (
    <pre ref={ref}
         className="bg-black text-stone-100 rounded-md p-4 font-mono text-xs leading-relaxed h-[60vh] overflow-auto">
      {lines.map((line, i) => {
        const isErr = line.includes(" ERR ");
        return <div key={i} className={isErr ? "text-red-300" : ""}>{line || " "}</div>;
      })}
    </pre>
  );
}
