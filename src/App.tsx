import { Button } from "@/components/ui/button";

export default function App() {
  return (
    <main className="min-h-screen flex flex-col items-center justify-center gap-4">
      <h1 className="font-serif text-5xl">Relay</h1>
      <p className="text-muted-foreground">Schedule Claude Code runs.</p>
      <Button>It works</Button>
    </main>
  );
}
