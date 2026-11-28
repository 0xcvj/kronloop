import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { renderWithClient, routeInvoke } from "@/components/memory/test-utils";
import type { StoredRule } from "@/types/relay";
import { AskFirstSettings } from "./AskFirstSettings";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), message: vi.fn() }));
vi.mock("sonner", () => ({ toast }));
afterEach(() => { cleanup(); invoke.mockReset(); toast.success.mockReset(); });

const BUILT_INS: [string, string, string][] = [
  ["delete_folders", "Delete folders", "rm -r, rm -rf, deleting a folder with a tool"],
  ["push_git", "Push to git", "git push, force-push, deleting a branch on a remote"],
  ["send_messages", "Send messages or mail", "mail, Slack, Telegram, posting anywhere"],
  ["spend_money", "Spend money", "payments, purchases, paid API sign-ups"],
  ["run_as_admin", "Run as admin", "sudo, su, changing system files"],
  ["install_software", "Install or remove software", "apt, brew, npm -g, pip --user"],
];

function rules(): StoredRule[] {
  return [
    ...BUILT_INS.map(([key]) => ({ key, enabled: key !== "spend_money", pattern: null })),
    { key: "custom:1", enabled: true, pattern: "terraform apply" },
  ];
}

it("ask_settings_shows_six_switches_with_labels_and_examples", async () => {
  routeInvoke(invoke, { ask_rules_list: () => rules() });
  renderWithClient(<AskFirstSettings />);
  for (const [, label, example] of BUILT_INS) {
    expect(await screen.findByRole("switch", { name: label })).toBeInTheDocument();
    expect(screen.getByText(example)).toBeInTheDocument();
  }
  expect(screen.getByRole("switch", { name: "Push to git" })).toBeChecked();
  expect(screen.getByRole("switch", { name: "Spend money" })).not.toBeChecked();
});

it("ask_settings_toggle_calls_set_enabled", async () => {
  let list = rules();
  routeInvoke(invoke, {
    ask_rules_list: () => list,
    ask_rule_set_enabled: ({ key, enabled }) => { list = list.map(rule => rule.key === key ? { ...rule, enabled: enabled as boolean } : rule); },
  });
  renderWithClient(<AskFirstSettings />);
  fireEvent.click(await screen.findByRole("switch", { name: "Push to git" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_rule_set_enabled", { key: "push_git", enabled: false }));
  await waitFor(() => expect(screen.getByRole("switch", { name: "Push to git" })).not.toBeChecked());
  expect(toast.success).toHaveBeenCalled();
});

it("ask_settings_toggle_error_shows_text", async () => {
  routeInvoke(invoke, {
    ask_rules_list: () => rules(),
    ask_rule_set_enabled: () => { throw { kind: "validation", message: "not allowed inside a run" }; },
  });
  renderWithClient(<AskFirstSettings />);
  fireEvent.click(await screen.findByRole("switch", { name: "Push to git" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("not allowed inside a run");
  expect(screen.getByRole("switch", { name: "Push to git" })).toBeEnabled();
});

it("ask_settings_add_pattern", async () => {
  let list = rules();
  routeInvoke(invoke, {
    ask_rules_list: () => list,
    ask_rule_add_pattern: ({ pattern }) => { const rule = { key: "custom:2", enabled: true, pattern: pattern as string }; list = [...list, rule]; return rule; },
  });
  renderWithClient(<AskFirstSettings />);
  fireEvent.change(await screen.findByLabelText("New pattern"), { target: { value: "kubectl delete" } });
  fireEvent.click(screen.getByRole("button", { name: "Add pattern" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_rule_add_pattern", { pattern: "kubectl delete" }));
  expect(await screen.findByText("kubectl delete")).toBeInTheDocument();
  expect((screen.getByLabelText("New pattern") as HTMLInputElement).value).toBe("");
});

it("ask_settings_remove_own_pattern_and_builtins_have_no_remove", async () => {
  let list = rules();
  routeInvoke(invoke, {
    ask_rules_list: () => list,
    ask_rule_remove: ({ key }) => { list = list.filter(rule => rule.key !== key); },
  });
  renderWithClient(<AskFirstSettings />);
  const remove = await screen.findByRole("button", { name: "Remove terraform apply" });
  // One remove button in all: built-in rules have none.
  expect(screen.getAllByRole("button", { name: /^Remove/ })).toHaveLength(1);
  fireEvent.click(remove);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_rule_remove", { key: "custom:1" }));
  await waitFor(() => expect(screen.queryByText("terraform apply")).not.toBeInTheDocument());
});

it("ask_settings_shows_how_long_a_bot_waits", async () => {
  routeInvoke(invoke, { ask_rules_list: () => rules() });
  renderWithClient(<AskFirstSettings />);
  const waits = await screen.findByRole("region", { name: "How long a bot waits" });
  expect(within(waits).getByTestId("wait-chat")).toHaveTextContent("In chat — until you answer (comes with chat)");
  expect(within(waits).getByTestId("wait-jobs")).toHaveTextContent("Jobs and night runs — 15 min, then refused");
});

it("ask_settings_shows_box_rows_without_switches", async () => {
  routeInvoke(invoke, { ask_rules_list: () => rules() });
  renderWithClient(<AskFirstSettings />);
  const rows = await screen.findByRole("list", { name: "While a job is boxed" });
  const items = within(rows).getAllByRole("listitem");
  expect(items).toHaveLength(2);
  expect(items[0]).toHaveTextContent("Write outside its folders");
  expect(items[1]).toHaveTextContent("Run outside its box");
  for (const item of items) {
    expect(item).toHaveTextContent("Always on while a job is boxed.");
    expect(within(item).queryByRole("switch")).not.toBeInTheDocument();
  }
  // Still six switches for the built-in rules (plus the own pattern).
  expect(screen.getAllByRole("switch")).toHaveLength(7);
});
