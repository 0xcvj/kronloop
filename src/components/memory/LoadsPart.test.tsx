import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { LoadsPart } from "./LoadsPart";
import { fakeBot, refused, renderWithClient, routeInvoke } from "./test-utils";
import type { MemoryContextPreview } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); invoke.mockReset(); });

function preview(total: number, reason: string): MemoryContextPreview {
  return {
    blocks: [{ name: "skills", cap: 4000, chars: 1000, cut: false, text: "" }, { name: "facts", cap: 2000, chars: 2000, cut: true, text: "" }],
    primed: [{ entity_id: "proj-site", reason, chars: 300 }],
    total_chars: total, budget_chars: 16000, cut_blocks: ["facts"], loaded_external: false, rules: "rules", text: "full text",
  };
}
const jobs = [{ id: "j1", name: "Morning scan", kronbot_id: "bot1" }, { id: "j2", name: "Gone job", kronbot_id: "bot1" }, { id: "j3", name: "Other bot", kronbot_id: "x" }];

it("pick_job_calls_ipc_and_shows_backend_state", async () => {
  routeInvoke(invoke, {
    list_jobs: () => jobs,
    memory_context_preview: ({ job }) => job === "j1" ? preview(5400, "named in the job prompt") : preview(3000, "pinned"),
  });
  renderWithClient(<LoadsPart bot={fakeBot()} />);
  expect(await screen.findByText("3000 / 16000 characters")).toBeInTheDocument();
  expect(screen.getByText("pinned")).toBeInTheDocument();
  expect(screen.getByText("skills")).toBeInTheDocument();
  expect(screen.getByText("1000 / 4000")).toBeInTheDocument();
  expect(screen.queryByRole("option", { name: "Other bot" })).not.toBeInTheDocument();
  fireEvent.change(await screen.findByLabelText("Preview for job"), { target: { value: "j1" } });
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_context_preview", { bot: "bot1", job: "j1" }));
  expect(await screen.findByText("5400 / 16000 characters")).toBeInTheDocument();
  expect(screen.getByText("named in the job prompt")).toBeInTheDocument();
  expect((screen.getByLabelText("Preview for job") as HTMLSelectElement).value).toBe("j1");
});

it("pick_job_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    list_jobs: () => jobs,
    memory_context_preview: ({ job }) => { if (job === "j2") throw refused("unknown job `j2`"); return preview(3000, "pinned"); },
  });
  renderWithClient(<LoadsPart bot={fakeBot()} />);
  expect(await screen.findByText("3000 / 16000 characters")).toBeInTheDocument();
  fireEvent.change(await screen.findByLabelText("Preview for job"), { target: { value: "j2" } });
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not preview for this job: unknown job `j2`");
  expect((screen.getByLabelText("Preview for job") as HTMLSelectElement).value).toBe("");
  expect(screen.getByText("3000 / 16000 characters")).toBeInTheDocument();
});
