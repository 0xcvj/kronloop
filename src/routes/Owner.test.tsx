import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Owner from "./Owner";
import { refused, renderWithClient, routeInvoke } from "@/components/memory/test-utils";
import type { MemoryProposal } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); invoke.mockReset(); });

/** The alert setting every Owner render loads. */
const alertsOff = { memory_get_notifier: () => ({ notifier: "none" }) };

function profile(text: string) {
  return { text, chars: Array.from(text).length, limit: 1500, revision: null };
}
function proposal(over: Partial<MemoryProposal> = {}): MemoryProposal {
  return { id: "op1", kind: "owner_profile", bot_id: "bot1", payload: { text: "Works four days a week", mode: "append" }, base_hashes: { "owner/profile.md": "h" }, state: "proposed", created_at: Date.now() - 60_000, ...over };
}

it("save_owner_profile_calls_ipc_and_shows_backend_state", async () => {
  let stored = "Lives in the Netherlands";
  routeInvoke(invoke, {
    ...alertsOff,
    owner_profile_get: () => profile(stored),
    memory_list_proposals: () => [],
    owner_profile_save: (args) => { stored = String(args.text).trim(); return { id: "rev", after_text: stored }; },
  });
  renderWithClient(<Owner />);
  const box = await screen.findByRole("textbox", { name: "Owner profile" }) as HTMLTextAreaElement;
  await waitFor(() => expect(box.value).toBe("Lives in the Netherlands"));
  expect(screen.getByText(/Every Kronbot loads this profile/)).toBeInTheDocument();
  expect(screen.getByText("24 / 1500 characters")).toBeInTheDocument();
  fireEvent.change(box, { target: { value: "Lives in Amsterdam   " } });
  expect(screen.getByText("21 / 1500 characters")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Save profile" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("owner_profile_save", { text: "Lives in Amsterdam   " }));
  expect(await screen.findByRole("status")).toHaveTextContent("Saved. Every Kronbot loads it from its next run.");
  // The stored copy (trimmed by the backend) is shown, not the draft.
  await waitFor(() => expect((screen.getByRole("textbox", { name: "Owner profile" }) as HTMLTextAreaElement).value).toBe("Lives in Amsterdam"));
});

it("save_owner_profile_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    ...alertsOff,
    owner_profile_get: () => profile("Lives in the Netherlands"),
    memory_list_proposals: () => [],
    owner_profile_save: () => { throw refused("the owner profile is at most 1500 characters (this is 1600)"); },
  });
  renderWithClient(<Owner />);
  const box = await screen.findByRole("textbox", { name: "Owner profile" });
  await waitFor(() => expect((box as HTMLTextAreaElement).value).toBe("Lives in the Netherlands"));
  const long = "y".repeat(1600);
  fireEvent.change(box, { target: { value: long } });
  expect(screen.getByText("1600 / 1500 characters")).toHaveClass("text-destructive");
  fireEvent.click(screen.getByRole("button", { name: "Save profile" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not save the profile: the owner profile is at most 1500 characters (this is 1600)");
  expect((screen.getByRole("textbox", { name: "Owner profile" }) as HTMLTextAreaElement).value).toBe(long);
  fireEvent.click(screen.getByRole("button", { name: "Discard changes" }));
  expect((screen.getByRole("textbox", { name: "Owner profile" }) as HTMLTextAreaElement).value).toBe("Lives in the Netherlands");
});

it("owner_approve_calls_ipc_and_shows_backend_state", async () => {
  let stored = "Lives in the Netherlands";
  let open = [proposal(), proposal({ id: "x", kind: "held_edit", payload: { files: [] } })];
  routeInvoke(invoke, {
    ...alertsOff,
    owner_profile_get: () => profile(stored),
    memory_list_proposals: () => open,
    memory_approve_proposal: () => { stored = `${stored}\nWorks four days a week`; open = open.filter(p => p.id !== "op1"); return proposal({ state: "approved" }); },
  });
  renderWithClient(<Owner />);
  expect(await screen.findByText("Works four days a week")).toBeInTheDocument();
  // Only owner-profile proposals are listed here.
  expect(screen.getAllByRole("button", { name: "Approve" })).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "Approve" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_approve_proposal", { id: "op1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Approved.");
  await waitFor(() => expect((screen.getByRole("textbox", { name: "Owner profile" }) as HTMLTextAreaElement).value).toContain("Works four days a week"));
  expect(screen.queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
});

it("owner_approve_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    ...alertsOff,
    owner_profile_get: () => profile("Lives in the Netherlands"),
    memory_list_proposals: () => [proposal()],
    memory_approve_proposal: () => { throw refused("with this addition the owner profile would be 1620 characters (limit 1500)"); },
  });
  renderWithClient(<Owner />);
  fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not approve: with this addition the owner profile would be 1620 characters (limit 1500)");
  expect(screen.getByRole("button", { name: "Approve" })).toBeEnabled();
});

it("owner_reject_calls_ipc_and_shows_backend_state", async () => {
  let open = [proposal()];
  routeInvoke(invoke, {
    ...alertsOff,
    owner_profile_get: () => profile("Lives in the Netherlands"),
    memory_list_proposals: () => open,
    memory_reject_proposal: () => { open = []; return proposal({ state: "rejected" }); },
  });
  renderWithClient(<Owner />);
  fireEvent.click(await screen.findByRole("button", { name: "Reject" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_reject_proposal", { id: "op1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Rejected. Nothing was written.");
  await waitFor(() => expect(screen.queryByRole("button", { name: "Reject" })).not.toBeInTheDocument());
});

it("owner_reject_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    ...alertsOff,
    owner_profile_get: () => profile("Lives in the Netherlands"),
    memory_list_proposals: () => [proposal()],
    memory_reject_proposal: () => { throw refused("no proposal `op1`"); },
  });
  renderWithClient(<Owner />);
  fireEvent.click(await screen.findByRole("button", { name: "Reject" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not reject: no proposal `op1`");
  expect(screen.getByRole("button", { name: "Reject" })).toBeEnabled();
});

it("stale_owner_proposal_shows_superseded_with_current_profile", async () => {
  let open = [proposal()];
  routeInvoke(invoke, {
    ...alertsOff,
    owner_profile_get: () => profile("Changed meanwhile"),
    memory_list_proposals: () => open,
    memory_approve_proposal: () => { open = []; throw { kind: "validation", field: "superseded", message: "proposal op1 is superseded: a file changed since it was held; nothing was written" }; },
  });
  renderWithClient(<Owner />);
  fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
  const box = await screen.findByRole("region", { name: "Superseded proposal" });
  expect(within(box).getByText("Changed meanwhile")).toBeInTheDocument();
  expect(within(box).getByText(/Nothing was written/)).toBeInTheDocument();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("set_notifier_calls_ipc_and_shows_backend_state", async () => {
  let stored = "none";
  routeInvoke(invoke, {
    owner_profile_get: () => profile("Lives in the Netherlands"),
    memory_list_proposals: () => [],
    memory_get_notifier: () => ({ notifier: stored }),
    memory_set_notifier: (args) => { stored = String(args.notifier); return { notifier: stored }; },
    memory_notify_test: () => ({ sent: true, notifier: stored }),
  });
  renderWithClient(<Owner />);
  const group = await screen.findByRole("radiogroup", { name: "Alerts" });
  expect(within(group).getByRole("radio", { name: "Off" })).toHaveAttribute("aria-checked", "true");
  expect(screen.getByRole("button", { name: "Send test alert" })).toBeDisabled();
  fireEvent.click(within(group).getByRole("radio", { name: "Desktop notification" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_set_notifier", { notifier: "desktop" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Alerts now show as a desktop notification.");
  await waitFor(() => expect(within(group).getByRole("radio", { name: "Desktop notification" })).toHaveAttribute("aria-checked", "true"));
  expect(screen.getByRole("button", { name: "Send test alert" })).toBeEnabled();
});

it("set_notifier_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    owner_profile_get: () => profile("Lives in the Netherlands"),
    memory_list_proposals: () => [],
    memory_get_notifier: () => ({ notifier: "none" }),
    memory_set_notifier: () => { throw refused("changing the alert channel is refused inside a run; the owner does this"); },
  });
  renderWithClient(<Owner />);
  const group = await screen.findByRole("radiogroup", { name: "Alerts" });
  fireEvent.click(within(group).getByRole("radio", { name: "Desktop notification" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not change alerts: changing the alert channel is refused inside a run; the owner does this");
  expect(within(group).getByRole("radio", { name: "Off" })).toHaveAttribute("aria-checked", "true");
  expect(screen.getByRole("button", { name: "Send test alert" })).toBeDisabled();
});

it("notify_test_calls_ipc_and_shows_backend_state", async () => {
  routeInvoke(invoke, {
    owner_profile_get: () => profile("Lives in the Netherlands"),
    memory_list_proposals: () => [],
    memory_get_notifier: () => ({ notifier: "desktop" }),
    memory_notify_test: () => ({ sent: true, notifier: "desktop" }),
  });
  renderWithClient(<Owner />);
  const button = await screen.findByRole("button", { name: "Send test alert" });
  await waitFor(() => expect(button).toBeEnabled());
  fireEvent.click(button);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_notify_test"));
  expect(await screen.findByRole("status")).toHaveTextContent("Test alert sent.");
  expect(screen.getByRole("button", { name: "Send test alert" })).toBeEnabled();
});

it("notify_test_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    owner_profile_get: () => profile("Lives in the Netherlands"),
    memory_list_proposals: () => [],
    memory_get_notifier: () => ({ notifier: "desktop" }),
    memory_notify_test: () => { throw refused("`notify-send` was not found: install it to get desktop alerts"); },
  });
  renderWithClient(<Owner />);
  const button = await screen.findByRole("button", { name: "Send test alert" });
  await waitFor(() => expect(button).toBeEnabled());
  fireEvent.click(button);
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not send the test alert: `notify-send` was not found: install it to get desktop alerts");
  expect(screen.getByRole("button", { name: "Send test alert" })).toBeEnabled();
  expect(within(screen.getByRole("radiogroup", { name: "Alerts" })).getByRole("radio", { name: "Desktop notification" })).toHaveAttribute("aria-checked", "true");
});
