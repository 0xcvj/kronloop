import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import { routeInvoke } from "@/components/memory/test-utils";
import { useAskPending } from "@/lib/queries";
import type { AskRequest } from "@/types/relay";
import { AskCard } from "./AskCard";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), message: vi.fn() }));
vi.mock("sonner", () => ({ toast }));
afterEach(() => { cleanup(); invoke.mockReset(); toast.success.mockReset(); toast.message.mockReset(); });

// Device local time: the Date constructor with parts is local, so this reads 22:14 / 22:29 anywhere.
const created = new Date(2026, 10, 28, 22, 14, 52).getTime();
const deadline = new Date(2026, 10, 28, 22, 29, 52).getTime();

function askRequest(over: Partial<AskRequest> = {}): AskRequest {
  return {
    id: "ask1", run_id: "run1", kronbot_id: "bot1", chat_turn_id: null, runtime: "claude", tool: "Bash",
    input: "git push origin main", input_hash: "h", rule_key: "push_git", cwd: "~/dev/obsidian-brain",
    state: "pending", created_at: created, deadline_at: deadline, decided_at: null, decided_by: null, ...over,
  };
}

function Waiting() {
  const { data = [] } = useAskPending();
  return <>{data.map(request => <AskCard key={request.id} request={request} title="Inbox Triage · job inbox-sync" />)}</>;
}

function renderList() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><MemoryRouter><Waiting /></MemoryRouter></QueryClientProvider>);
  return client;
}

it("ask_card_shows_command_why_folder_and_job_deadline_in_device_time", async () => {
  routeInvoke(invoke, { ask_list_pending: () => [askRequest()], ask_rules_list: () => [] });
  renderList();
  const command = await screen.findByText("git push origin main");
  expect(command).toHaveClass("font-mono");
  expect(screen.getByText("Inbox Triage · job inbox-sync")).toBeInTheDocument();
  expect(screen.getByText("Waiting for you")).toBeInTheDocument();
  expect(screen.getByTestId("ask-why")).toHaveTextContent(/^Why it asks Push to git$/);
  // A command: terminal icon, no location line.
  expect(screen.getByTestId("ask-icon-command")).toBeInTheDocument();
  expect(screen.queryByTestId("ask-location")).not.toBeInTheDocument();
  expect(screen.getByText("If you don't answer by 22:29 (15 min), it's refused and the job goes on without it.")).toBeInTheDocument();
});

it("ask_card_in_chat_waits_until_answered", async () => {
  routeInvoke(invoke, { ask_list_pending: () => [askRequest({ chat_turn_id: "turn1", deadline_at: null })], ask_rules_list: () => [] });
  renderList();
  expect(await screen.findByText("The bot waits until you answer.")).toBeInTheDocument();
});

it("ask_card_own_pattern_names_the_pattern", async () => {
  routeInvoke(invoke, {
    ask_list_pending: () => [askRequest({ rule_key: "custom:7", input: "terraform apply" })],
    ask_rules_list: () => [{ key: "custom:7", enabled: true, pattern: "terraform apply" }],
  });
  renderList();
  await waitFor(() => expect(screen.getByTestId("ask-why")).toHaveTextContent(/^Why it asks Own pattern terraform apply$/));
});

it("ask_card_allow_once_calls_ask_decide", async () => {
  let pending = [askRequest()];
  routeInvoke(invoke, {
    ask_list_pending: () => pending,
    ask_rules_list: () => [],
    ask_decide: () => { const request = { ...askRequest(), state: "allowed" }; pending = []; return { outcome: "decided", request }; },
  });
  renderList();
  fireEvent.click(await screen.findByRole("button", { name: "Allow once" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_decide", { id: "ask1", decision: "allow" }));
  await waitFor(() => expect(screen.queryByText("git push origin main")).not.toBeInTheDocument());
  expect(toast.success).toHaveBeenCalled();
});

it("ask_card_deny_calls_ask_decide", async () => {
  routeInvoke(invoke, {
    ask_list_pending: () => [askRequest()],
    ask_rules_list: () => [],
    ask_decide: () => ({ outcome: "decided", request: { ...askRequest(), state: "denied" } }),
  });
  renderList();
  fireEvent.click(await screen.findByRole("button", { name: "Deny" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_decide", { id: "ask1", decision: "deny" }));
});

it("ask_card_already_decided_says_already_answered_then_goes_on_refetch", async () => {
  let pending = [askRequest()];
  routeInvoke(invoke, {
    ask_list_pending: () => pending,
    ask_rules_list: () => [],
    ask_decide: () => ({ outcome: "already_decided", request: { ...askRequest(), state: "denied" } }),
  });
  const client = renderList();
  fireEvent.click(await screen.findByRole("button", { name: "Allow once" }));
  expect(await screen.findByText("Already answered")).toBeInTheDocument();
  // The next poll no longer lists it: the card goes.
  pending = [];
  await client.refetchQueries({ queryKey: ["ask"] });
  await waitFor(() => expect(screen.queryByText("git push origin main")).not.toBeInTheDocument());
});

it("ask_card_error_shows_text_and_keeps_buttons", async () => {
  routeInvoke(invoke, {
    ask_list_pending: () => [askRequest()],
    ask_rules_list: () => [],
    ask_decide: () => { throw { kind: "database", message: "database is locked" }; },
  });
  renderList();
  fireEvent.click(await screen.findByRole("button", { name: "Allow once" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("database is locked");
  expect(screen.getByRole("button", { name: "Allow once" })).toBeEnabled();
  expect(screen.getByRole("button", { name: "Deny" })).toBeEnabled();
});

it("ask_card_box_kinds_show_their_labels_and_location_line", async () => {
  routeInvoke(invoke, {
    ask_list_pending: () => [askRequest({ tool: "Write", rule_key: "outside_folders", input: "/home/you/other/notes.md", cwd: "/home/you/site" })],
    ask_rules_list: () => [],
  });
  renderList();
  await waitFor(() => expect(screen.getByTestId("ask-why")).toHaveTextContent(/^Why it asks Write outside its folders$/));
  expect(screen.getByTestId("ask-location")).toHaveTextContent(/^File \/home\/you\/other\/notes\.md$/);
  expect(screen.getByTestId("ask-icon-file")).toBeInTheDocument();
  expect(screen.queryByTestId("ask-icon-command")).not.toBeInTheDocument();
  cleanup();

  routeInvoke(invoke, {
    ask_list_pending: () => [askRequest({ rule_key: "outside_box", input: "git push origin main", cwd: "/home/you/site" })],
    ask_rules_list: () => [],
  });
  renderList();
  await waitFor(() => expect(screen.getByTestId("ask-why")).toHaveTextContent(/^Why it asks Run outside its box$/));
  expect(screen.queryByTestId("ask-location")).not.toBeInTheDocument();
  expect(screen.getByTestId("ask-icon-command")).toBeInTheDocument();
});

it("ask_card_protected_name_inside_its_folders_has_its_own_reason", async () => {
  routeInvoke(invoke, {
    ask_list_pending: () => [askRequest({ tool: "Write", rule_key: "protected_name", input: "/home/you/site/.git/hooks/x", cwd: "/home/you/site" })],
    ask_rules_list: () => [],
  });
  renderList();
  await waitFor(() => expect(screen.getByTestId("ask-why")).toHaveTextContent(/^Why it asks Change git or tool settings$/));
  expect(screen.getByTestId("ask-why")).not.toHaveTextContent("outside");
  expect(screen.getByTestId("ask-location")).toHaveTextContent(/^File \/home\/you\/site\/\.git\/hooks\/x$/);
});

it("ask_card_other_tool_shows_its_folder", async () => {
  routeInvoke(invoke, {
    ask_list_pending: () => [askRequest({ tool: "mcp__gmail__send_email", rule_key: "send_messages", input: "mcp__gmail__send_email bob@x", cwd: "/home/you/site" })],
    ask_rules_list: () => [],
  });
  renderList();
  await waitFor(() => expect(screen.getByTestId("ask-location")).toHaveTextContent(/^Folder \/home\/you\/site$/));
  expect(screen.getByTestId("ask-icon-command")).toBeInTheDocument();
});
