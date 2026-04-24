import cronstrue from "cronstrue";

export function humanize(expr: string): string {
  try {
    return cronstrue.toString(expr, { verbose: false, use24HourTimeFormat: true });
  } catch {
    return "";
  }
}
