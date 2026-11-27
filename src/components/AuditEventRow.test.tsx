import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { AuditEventRow, actionLabel, type AuditEvent } from "./AuditEventRow";

const row = (action: string): AuditEvent => ({
  id: 1,
  ts: 0,
  action,
  key_name: null,
  principal: "local",
  context_kind: "cli",
  job_id: null,
  run_id: null,
  detail: JSON.stringify({ kronbot_id: "b1", cli_agent: "claude-code" }),
  success: true,
  error: null,
});

it("shows Kronbot actions in words and other actions as their name", () => {
  render(<ul><AuditEventRow event={row("kronbot_update")} /></ul>);
  expect(screen.getByText("Kronbot settings changed")).toBeInTheDocument();
  expect(screen.getByText("cli · agent: claude-code")).toBeInTheDocument();
  for (const a of ["kronbot_create", "kronbot_delete", "kronbot_memory_set", "kronbot_memory_revert"]) {
    expect(actionLabel(a)).toMatch(/^Kronbot /);
  }
  expect(actionLabel("get")).toBe("get");
});
