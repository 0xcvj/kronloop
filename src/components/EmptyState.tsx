import { Link } from "react-router-dom";
import { Button } from "@/components/ui/button";

export function EmptyState() {
  return (
    <div className="flex flex-col items-center text-center py-20 gap-6">
      <h2 className="font-serif text-5xl max-w-xl leading-tight">
        Schedule Claude the way Claude schedules itself.
      </h2>
      <p className="text-muted-foreground max-w-md">
        Relay fires your Claude Code prompts on a schedule you control. Write your first job, and we'll take care of the rest.
      </p>
      <Link to="/editor/new"><Button size="lg">Create your first job</Button></Link>
    </div>
  );
}
