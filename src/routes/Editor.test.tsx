import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { JobBackendFields } from "./Editor";
import type { Job } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

function renderFields() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <JobBackendFields jobId="j1" envMode="inherit" memoryAccess="write" showMemoryAccess={false} />
    </QueryClientProvider>,
  );
}

it("editor_env_mode_saves_and_shows_saved_value", async () => {
  // Resolve: the backend echoes the stored value, and the field shows it.
  invoke.mockImplementation((cmd: string, args: { patch: Partial<Job> }) =>
    cmd === "update_job"
      ? Promise.resolve({ id: "j1", env_mode: args.patch.env_mode ?? "inherit", memory_access: args.patch.memory_access ?? "write" } as Job)
      : Promise.resolve(undefined),
  );
  renderFields();
  const select = screen.getByLabelText("Environment") as HTMLSelectElement;
  expect(select.value).toBe("inherit");
  fireEvent.change(select, { target: { value: "clean" } });
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: { env_mode: "clean" } }));
  await waitFor(() => expect((screen.getByLabelText("Environment") as HTMLSelectElement).value).toBe("clean"));
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("editor_env_mode_reject_restores_previous_and_shows_error", async () => {
  invoke.mockImplementation((cmd: string) =>
    cmd === "update_job" ? Promise.reject({ message: "scheduler down" }) : Promise.resolve(undefined),
  );
  renderFields();
  const select = screen.getByLabelText("Environment") as HTMLSelectElement;
  fireEvent.change(select, { target: { value: "clean" } });
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent(/Could not change the environment/));
  // Previous value restored.
  expect((screen.getByLabelText("Environment") as HTMLSelectElement).value).toBe("inherit");
});
