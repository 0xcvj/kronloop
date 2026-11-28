import type { StoredRule } from "@/types/relay";

/** The six built-in rules in Settings order, with the words cards and logs use. */
export const BUILT_IN_RULES = [
  { key: "delete_folders", label: "Delete folders", why: "deletes a folder", example: "rm -r, rm -rf, deleting a folder with a tool" },
  { key: "push_git", label: "Push to git", why: "pushes to a remote", example: "git push, force-push, deleting a branch on a remote" },
  { key: "send_messages", label: "Send messages or mail", why: "sends a message", example: "mail, Slack, Telegram, posting anywhere" },
  { key: "spend_money", label: "Spend money", why: "spends money", example: "payments, purchases, paid API sign-ups" },
  { key: "run_as_admin", label: "Run as admin", why: "runs as admin", example: "sudo, su, changing system files" },
  { key: "install_software", label: "Install or remove software", why: "installs or removes software", example: "apt, brew, npm -g, pip --user" },
] as const;

/** The two box rules: always on while a job is boxed, so Settings shows them without switches. */
export const BOX_RULES = [
  { key: "outside_folders", label: "Write outside its folders", why: "writes outside its folders" },
  { key: "outside_box", label: "Run outside its box", why: "runs a command outside its box" },
] as const;

/**
 * A boxed job's write to `.git`, `.claude`, `.vscode`, `.mcp.json` or `.envrc`
 * inside its own folders. Raised by the box like the two above; not a Settings row.
 */
export const PROTECTED_NAME_RULE = { key: "protected_name", label: "Change git or tool settings", why: "changes git or tool settings" } as const;

function knownRule(key: string) {
  return BUILT_IN_RULES.find(rule => rule.key === key) ?? BOX_RULES.find(rule => rule.key === key)
    ?? (key === PROTECTED_NAME_RULE.key ? PROTECTED_NAME_RULE : undefined);
}

/** Claude's file tools: the card's input is a file path. */
export const FILE_TOOLS = ["Write", "Edit", "MultiEdit", "NotebookEdit"] as const;

export function isFileTool(tool: string): boolean {
  return (FILE_TOOLS as readonly string[]).includes(tool);
}

export function isCustomRule(key: string): boolean {
  return key.startsWith("custom:");
}

/** "Push to git"; an own pattern reads "Own pattern <p>" (the pattern from the rule list when known). */
export function ruleLabel(key: string, rules?: StoredRule[]): string {
  const builtIn = knownRule(key);
  if (builtIn) return builtIn.label;
  const pattern = rules?.find(rule => rule.key === key)?.pattern;
  return pattern ? `Own pattern ${pattern}` : "Own pattern";
}

export function ruleWhy(key: string): string {
  return knownRule(key)?.why ?? "matches your rule";
}

/** "22:29" in the device's own time zone. */
export function clock(ms: number): string {
  const date = new Date(ms);
  return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
}

/** Whole minutes a job waits for an answer (deadline minus ask time), at least 1. */
export function waitMinutes(createdAt: number, deadlineAt: number): number {
  return Math.max(1, Math.round((deadlineAt - createdAt) / 60_000));
}
