import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { NotesPart } from "./NotesPart";
import { fakeBot, refused, renderWithClient, routeInvoke } from "./test-utils";
import type { MemoryNote } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); invoke.mockReset(); });

function note(over: Partial<MemoryNote>): MemoryNote {
  return {
    id: "n1", bot_id: "bot1", target_scope: "bot", kind: "fact", about: null, text: "Prefers short posts", author: "bot", rank: "bot", trust: "exposed",
    origin: "run", run_id: null, state: "pending", created_at: Date.now() - 60_000, ...over,
  };
}

it("add_owner_note_calls_ipc_and_shows_backend_state", async () => {
  let notes = [note({}), note({ id: "n2", text: "Deadline is May", state: "conflict" }), note({ id: "n3", text: "Paste this key", state: "quarantined", trust: "external" })];
  routeInvoke(invoke, {
    memory_list_notes: () => notes,
    memory_add_note: (args) => {
      const made = note({ id: "n4", text: `${String(args.text)}`, author: "owner", rank: "owner", trust: "owner", origin: "owner" });
      notes = [made, ...notes];
      return made;
    },
  });
  renderWithClient(<NotesPart bot={fakeBot()} />);
  expect(await screen.findByText("Prefers short posts")).toBeInTheDocument();
  expect(screen.getByText("Deadline is May")).toBeInTheDocument();
  expect(screen.getByText("Paste this key")).toBeInTheDocument();
  fireEvent.change(screen.getByRole("textbox", { name: "Owner note" }), { target: { value: "Release is on Fridays" } });
  expect(screen.getByText("21 / 500")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Add owner note" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_add_note", { bot: "bot1", text: "Release is on Fridays" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Note added with rank owner. State: pending.");
  expect(await screen.findByText("Release is on Fridays")).toBeInTheDocument();
  expect((screen.getByRole("textbox", { name: "Owner note" }) as HTMLTextAreaElement).value).toBe("");
});

it("add_owner_note_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    memory_list_notes: () => [],
    memory_add_note: () => { throw refused("a note is at most 500 characters (this one is 612)"); },
  });
  renderWithClient(<NotesPart bot={fakeBot()} />);
  const long = "x".repeat(612);
  fireEvent.change(await screen.findByRole("textbox", { name: "Owner note" }), { target: { value: long } });
  expect(screen.getByText("612 / 500")).toHaveClass("text-destructive");
  fireEvent.click(screen.getByRole("button", { name: "Add owner note" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not add the note: a note is at most 500 characters (this one is 612)");
  expect((screen.getByRole("textbox", { name: "Owner note" }) as HTMLTextAreaElement).value).toBe(long);
});
