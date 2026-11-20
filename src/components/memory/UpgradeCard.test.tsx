import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { UpgradeCard } from "./UpgradeCard";
import { fakeBot, refused, renderWithClient, routeInvoke } from "./test-utils";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); invoke.mockReset(); });

it("upgrade_calls_ipc_and_shows_backend_state", async () => {
  routeInvoke(invoke, {
    memory_upgrade: () => ({ memory_layout: 2, report: { playbook_seeded: true, notes_created: 3, legacy_block: true, next_steps: ["Look at Loads before the next run."] } }),
  });
  const onUpgraded = vi.fn();
  renderWithClient(<UpgradeCard bot={fakeBot({ memory_layout: 1 })} onUpgraded={onUpgraded} />);
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  fireEvent.click(screen.getByRole("button", { name: "Upgrade memory" }));
  expect(confirm).toHaveBeenCalled();
  expect(invoke).not.toHaveBeenCalledWith("memory_upgrade", expect.anything());
  confirm.mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Upgrade memory" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_upgrade", { bot: "bot1" }));
  // The confirmation is built from what the backend returned.
  await waitFor(() => expect(onUpgraded).toHaveBeenCalledWith(expect.stringContaining("layout 2")));
  expect(onUpgraded.mock.calls[0][0]).toContain("3 notes");
  expect(onUpgraded.mock.calls[0][0]).toContain("Look at Loads before the next run.");
});

it("upgrade_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, { memory_upgrade: () => { throw refused("the bot is busy: a run holds its lock"); } });
  renderWithClient(<UpgradeCard bot={fakeBot({ memory_layout: 1 })} />);
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Upgrade memory" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not upgrade: the bot is busy: a run holds its lock");
  expect(screen.getByRole("button", { name: "Upgrade memory" })).toBeEnabled();
});
