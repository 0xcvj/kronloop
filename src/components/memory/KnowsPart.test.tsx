import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { KnowsPart } from "./KnowsPart";
import { fakeBot, refused, renderWithClient, routeInvoke } from "./test-utils";
import type { MemoryEntity } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); invoke.mockReset(); });

function entity(over: Partial<MemoryEntity>): MemoryEntity {
  return {
    id: "proj-site", kind: "project", path: "projects/site.md", title: "Website", summary: "The site", status: "active", importance: 3,
    pinned: false, rank: "bot", source_trust: "exposed", chars: 120, score: 0.82, last_used_at: null, created_at: 0, author: "bot",
    override: false, conflict: false, content_hash: "h", ...over,
  };
}
const entities = [entity({}), entity({ id: "skill-deploy", kind: "skill", path: "skills/deploy.md", title: "Deploy", source_trust: "owner", score: 0.4 })];
const related = { id: "proj-site", items: [{ id: "skill-deploy", direction: "backlink", line: 4, title: "Deploy", summary: null, status: "active", dangling: false }], dangling: [], truncated: false, text: "" };

it("open_calls_ipc_and_shows_backend_state", async () => {
  routeInvoke(invoke, {
    memory_list_entities: () => entities,
    memory_get_entity: () => ({ path: "projects/site.md", text: "# Website\nLaunch in May", entity: entities[0] }),
    memory_related: () => related,
  });
  renderWithClient(<KnowsPart bot={fakeBot()} />);
  expect(await screen.findByText("Projects")).toBeInTheDocument();
  expect(screen.getByText("Skills")).toBeInTheDocument();
  expect(screen.getByText("0.82")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Open Website" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_get_entity", { bot: "bot1", target: "projects/site.md" }));
  expect(await screen.findByText(/Launch in May/)).toBeInTheDocument();
  expect(await screen.findByText("Backlinks")).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith("memory_related", { bot: "bot1", id: "proj-site" });
});

it("open_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    memory_list_entities: () => entities,
    memory_get_entity: () => { throw refused("no memory entry `projects/site.md`"); },
  });
  renderWithClient(<KnowsPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Open Website" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not open the file: no memory entry `projects/site.md`");
  expect(screen.queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Open Website" })).toBeInTheDocument();
});

it("save_calls_ipc_and_shows_backend_state", async () => {
  let text = "# Website\nLaunch in May";
  routeInvoke(invoke, {
    memory_list_entities: () => entities,
    memory_get_entity: () => ({ path: "projects/site.md", text, entity: entities[0] }),
    memory_related: () => related,
    // The backend normalises the text; the UI must show the stored copy, not the draft.
    memory_save_entity: (args) => { text = `${String(args.text)}\n(stored)`; return { path: "projects/site.md", text, revision: null, flags: [], held: [] }; },
  });
  renderWithClient(<KnowsPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Open Website" }));
  fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
  const box = screen.getByRole("textbox", { name: "File text" }) as HTMLTextAreaElement;
  expect(box.value).toBe("# Website\nLaunch in May");
  fireEvent.change(box, { target: { value: "# Website\nLaunch in June" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_save_entity", { bot: "bot1", target: "projects/site.md", text: "# Website\nLaunch in June" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Saved as your edit.");
  expect(await screen.findByText(/\(stored\)/)).toBeInTheDocument();
  expect(screen.queryByRole("textbox", { name: "File text" })).not.toBeInTheDocument();
});

it("save_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    memory_list_entities: () => entities,
    memory_get_entity: () => ({ path: "projects/site.md", text: "# Website\nLaunch in May", entity: entities[0] }),
    memory_related: () => related,
    memory_save_entity: () => { throw refused("projects/site.md would be 9000 characters (limit 6000)"); },
  });
  renderWithClient(<KnowsPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Open Website" }));
  fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
  fireEvent.change(screen.getByRole("textbox", { name: "File text" }), { target: { value: "too long" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not save: projects/site.md would be 9000 characters (limit 6000)");
  // The draft stays so the owner can fix it; the file on disk is unchanged.
  expect((screen.getByRole("textbox", { name: "File text" }) as HTMLTextAreaElement).value).toBe("too long");
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.getByText(/Launch in May/)).toBeInTheDocument();
});
