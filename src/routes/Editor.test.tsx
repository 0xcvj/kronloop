import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import Editor, { JobBackendFields } from "./Editor";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { fakeBot, routeInvoke } from "@/components/memory/test-utils";
import type { Job } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const platform = vi.hoisted(() => ({ windows: false }));
vi.mock("@/lib/platform", () => ({ isWindows: () => platform.windows }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); platform.windows = false; });
beforeEach(() => { sessionStorage.clear(); });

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

it("editor_shows_collision_warning_from_backend", async () => {
  const job = {
    id: "j1", name: "Morning scan", cron: "0 9 * * *", prompt_path: "", enabled: true, model: null, cwd: null, allowed_tools: null, mcp: null, env: null,
    timeout_sec: 3600, dangerously_skip_permissions: false, post_run_hook: null, secret_keys: [], deleted_at: null, created_at: 0, updated_at: 0,
    runtime: null, kronbot_id: "bot1", kind: "user", memory_access: "write", env_mode: "inherit",
  };
  const at = new Date("2026-11-21T09:00:00Z").getTime();
  routeInvoke(invoke, {
    get_job: () => job,
    get_prompt: () => "Scan the news",
    list_kronbots: () => [fakeBot()],
    list_jobs: () => [job, { ...job, id: "j2", name: "Evening digest" }],
    list_secret_names: () => [],
    memory_job_collisions: () => [{ other_job: "j2", at, overlap_sec: 1800 }],
    update_job: () => job,
  });
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={["/editor/j1"]}><Routes><Route path="/editor/:id" element={<Editor />} /><Route path="/" element={<p>Home page</p>} /></Routes></MemoryRouter>
  </QueryClientProvider>);
  const note = await screen.findByRole("note", { name: "Overlapping runs" });
  expect(invoke).toHaveBeenCalledWith("memory_job_collisions", { job: "j1" });
  expect(note).toHaveTextContent("Evening digest");
  expect(note).toHaveTextContent("30 min");
  expect(note).toHaveTextContent(new Date(at).toLocaleString());
  // Advice only: the save still goes through.
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", expect.objectContaining({ id: "j1" })));
  expect(await screen.findByText("Home page")).toBeInTheDocument();
});

function renderNew(path: string, notifier: "none" | "desktop" = "desktop", extra: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  routeInvoke(invoke, {
    list_kronbots: () => [fakeBot()],
    list_jobs: () => [],
    list_secret_names: () => [],
    memory_get_notifier: () => ({ notifier }),
    ...extra,
  });
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={[path]}><Routes><Route path="/editor/:id" element={<Editor />} /><Route path="/" element={<p>Home page</p>} /></Routes></MemoryRouter>
  </QueryClientProvider>);
}
const permissions = () => screen.getByRole("radiogroup", { name: "Permissions" });
const choice = (name: string) => within(permissions()).getByRole("radio", { name });

it("editor_permissions_new_kronbot_job_defaults_to_boxed", async () => {
  renderNew("/editor/new?kronbot=bot1");
  await waitFor(() => expect(choice("Boxed, ask first")).toHaveAttribute("aria-checked", "true"));
  // Four options, Boxed first.
  expect(within(permissions()).getAllByRole("radio").map(radio => radio.textContent))
    .toEqual(["Boxed, ask first", "Full access, ask first", "Tool list", "Skip all checks"]);
  expect(choice("Full access, ask first")).toHaveAttribute("aria-checked", "false");
  expect(choice("Tool list")).toHaveAttribute("aria-checked", "false");
  expect(choice("Skip all checks")).toHaveAttribute("aria-checked", "false");
  // The tools field shows only for "Tool list".
  expect(screen.queryByLabelText("Tools (comma separated)")).not.toBeInTheDocument();
  fireEvent.click(choice("Tool list"));
  expect(screen.getByLabelText("Tools (comma separated)")).toBeInTheDocument();
  fireEvent.click(choice("Skip all checks"));
  expect(screen.queryByLabelText("Tools (comma separated)")).not.toBeInTheDocument();
});

it("editor_box_folders_only_for_boxed_add_remove_and_save", async () => {
  const job = {
    id: "j1", name: "Morning scan", cron: "0 9 * * *", prompt_path: "", enabled: true, model: null, cwd: "/home/you/site", allowed_tools: null, mcp: null, env: null,
    timeout_sec: 3600, dangerously_skip_permissions: false, post_run_hook: null, secret_keys: [], deleted_at: null, created_at: 0, updated_at: 0,
    runtime: null, kronbot_id: "bot1", kind: "user", memory_access: "write", env_mode: "inherit", ask_first: true, boxed: true, box_folders: ["/home/you/notes"],
  };
  let refuse = true;
  routeInvoke(invoke, {
    get_job: () => job, get_prompt: () => "Scan", list_kronbots: () => [fakeBot()], list_jobs: () => [job], list_secret_names: () => [],
    memory_get_notifier: () => ({ notifier: "desktop" }), memory_job_collisions: () => [],
    update_job: () => {
      if (refuse) { refuse = false; throw { kind: "validation", field: "box_folders", message: "/home/you/notes/.ssh: inside a folder bots can't read" }; }
      return job;
    },
  });
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={["/editor/j1"]}><Routes><Route path="/editor/:id" element={<Editor />} /><Route path="/" element={<p>Home page</p>} /></Routes></MemoryRouter>
  </QueryClientProvider>);
  await waitFor(() => expect(choice("Boxed, ask first")).toHaveAttribute("aria-checked", "true"));
  const list = screen.getByRole("list", { name: "Folders it may change" });
  // The working folder comes first, always in, with no remove button.
  const rows = within(list).getAllByRole("listitem");
  expect(rows[0]).toHaveTextContent("/home/you/site");
  expect(rows[0]).toHaveTextContent("Always included");
  expect(within(rows[0]).queryByRole("button")).not.toBeInTheDocument();
  expect(rows[1]).toHaveTextContent("/home/you/notes");

  // Only for Boxed.
  fireEvent.click(choice("Full access, ask first"));
  expect(screen.queryByRole("list", { name: "Folders it may change" })).not.toBeInTheDocument();
  fireEvent.click(choice("Boxed, ask first"));

  // A relative path is refused inline; an absolute one is added.
  const input = screen.getByLabelText("Folder to add");
  fireEvent.change(input, { target: { value: "projects/site" } });
  fireEvent.click(screen.getByRole("button", { name: "Add" }));
  expect(screen.getByText("Use a full path, like /home/you/project")).toBeInTheDocument();
  expect(within(screen.getByRole("list", { name: "Folders it may change" })).getAllByRole("listitem")).toHaveLength(2);
  fireEvent.change(input, { target: { value: "/home/you/drafts" } });
  expect(screen.queryByText("Use a full path, like /home/you/project")).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Add" }));
  expect(screen.getByRole("list", { name: "Folders it may change" })).toHaveTextContent("/home/you/drafts");
  expect((input as HTMLInputElement).value).toBe("");
  fireEvent.click(screen.getByRole("button", { name: "Remove /home/you/notes" }));
  expect(screen.getByRole("list", { name: "Folders it may change" })).not.toHaveTextContent("/home/you/notes");

  // A server refusal on the list shows under the list.
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: expect.objectContaining({ ask_first: true, boxed: true, box_folders: ["/home/you/drafts"], dangerously_skip_permissions: false }) }));
  expect(await screen.findByTestId("box-folders-error")).toHaveTextContent("/home/you/notes/.ssh: inside a folder bots can't read");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Home page")).toBeInTheDocument();
  expect(screen.queryByTestId("box-folders-error")).not.toBeInTheDocument();
});

it("editor_permissions_windows_disables_boxed_and_defaults_to_full", async () => {
  platform.windows = true;
  renderNew("/editor/new?kronbot=bot1");
  await waitFor(() => expect(choice("Full access, ask first")).toHaveAttribute("aria-checked", "true"));
  expect(choice("Boxed, ask first")).toBeDisabled();
  expect(choice("Boxed, ask first")).toHaveAttribute("aria-checked", "false");
  expect(screen.getByText("On Windows, bots aren't boxed. Set up WSL to box them.")).toBeInTheDocument();
  expect(screen.queryByRole("list", { name: "Folders it may change" })).not.toBeInTheDocument();
});

it("editor_permissions_plain_new_job_defaults_to_tool_list", async () => {
  renderNew("/editor/new");
  await waitFor(() => expect(choice("Tool list")).toHaveAttribute("aria-checked", "true"));
  expect(screen.getByLabelText("Tools (comma separated)")).toBeInTheDocument();
});

it("editor_permissions_non_claude_runtime_disables_ask_first", async () => {
  renderNew("/editor/new?kronbot=bot1", "desktop", { supported_runtimes: () => ["claude", "codex"] });
  await waitFor(() => expect(choice("Boxed, ask first")).toHaveAttribute("aria-checked", "true"));
  fireEvent.click(await screen.findByRole("radio", { name: "Codex" }));
  expect(choice("Boxed, ask first")).toBeDisabled();
  expect(choice("Full access, ask first")).toBeDisabled();
  expect(choice("Boxed, ask first")).toHaveAttribute("aria-checked", "false");
  expect(choice("Full access, ask first")).toHaveAttribute("aria-checked", "false");
  expect(screen.getByText("Needs Claude Code")).toBeInTheDocument();
});

it("editor_permissions_notifier_none_hint_links_to_alerts", async () => {
  renderNew("/editor/new?kronbot=bot1", "none");
  const hint = await screen.findByRole("note", { name: "No alerts" });
  expect(hint).toHaveTextContent("You won't be told when a job asks — turn on desktop alerts");
  expect(within(hint).getByRole("link", { name: "Owner → Alerts" })).toHaveAttribute("href", "/owner");
  fireEvent.click(choice("Tool list"));
  expect(screen.queryByRole("note", { name: "No alerts" })).not.toBeInTheDocument();
});

it("editor_permissions_no_hint_with_desktop_alerts", async () => {
  renderNew("/editor/new?kronbot=bot1", "desktop");
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_get_notifier"));
  await waitFor(() => expect(choice("Boxed, ask first")).toHaveAttribute("aria-checked", "true"));
  expect(screen.queryByRole("note", { name: "No alerts" })).not.toBeInTheDocument();
});

it("editor_permissions_skip_all_checks_saves_dangerously_skip_permissions", async () => {
  const job = {
    id: "j1", name: "Morning scan", cron: "0 9 * * *", prompt_path: "", enabled: true, model: null, cwd: null, allowed_tools: null, mcp: null, env: null,
    timeout_sec: 3600, dangerously_skip_permissions: false, post_run_hook: null, secret_keys: [], deleted_at: null, created_at: 0, updated_at: 0,
    runtime: null, kronbot_id: "bot1", kind: "user", memory_access: "write", env_mode: "inherit", ask_first: true,
  };
  routeInvoke(invoke, {
    get_job: () => job, get_prompt: () => "Scan", list_kronbots: () => [fakeBot()], list_jobs: () => [job], list_secret_names: () => [],
    memory_get_notifier: () => ({ notifier: "desktop" }), memory_job_collisions: () => [], update_job: () => job,
  });
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={["/editor/j1"]}><Routes><Route path="/editor/:id" element={<Editor />} /><Route path="/" element={<p>Home page</p>} /></Routes></MemoryRouter>
  </QueryClientProvider>);
  await waitFor(() => expect(choice("Full access, ask first")).toHaveAttribute("aria-checked", "true"));
  fireEvent.click(choice("Skip all checks"));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: expect.objectContaining({ dangerously_skip_permissions: true, ask_first: false, boxed: false }) }));
});

function storedJob(over: Partial<Job> = {}) {
  return {
    id: "j1", name: "Morning scan", cron: "0 9 * * *", prompt_path: "", enabled: true, model: null, cwd: null, allowed_tools: null, mcp: null, env: null,
    timeout_sec: 3600, dangerously_skip_permissions: false, post_run_hook: null, secret_keys: [], deleted_at: null, created_at: 0, updated_at: 0,
    runtime: null, kronbot_id: "bot1", kind: "user", memory_access: "write", env_mode: "inherit", ask_first: true, ...over,
  } as Job;
}
function renderStored(job: Job, bot = fakeBot(), extra: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  routeInvoke(invoke, {
    get_job: () => job, get_prompt: () => "Scan", list_kronbots: () => [bot], list_jobs: () => [job], list_secret_names: () => [],
    memory_get_notifier: () => ({ notifier: "desktop" }), memory_job_collisions: () => [], update_job: () => job, ...extra,
  });
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={["/editor/j1"]}><Routes><Route path="/editor/:id" element={<Editor />} /><Route path="/" element={<p>Home page</p>} /></Routes></MemoryRouter>
  </QueryClientProvider>);
}
const runsOnChoice = (name: string) => within(screen.getByRole("radiogroup", { name: "Runs on" })).getByRole("radio", { name });

it("Subscription under a bot writes {kind:\"claude\"}", async () => {
  renderStored(storedJob(), fakeBot({ default_runtime: { kind: "claude", local_provider: "ollama" }, default_model: "qwen3:4b" }));
  await waitFor(() => expect(runsOnChoice("Same as Kronbot (Claude Code · Ollama · qwen3:4b)")).toHaveAttribute("aria-checked", "true"));
  fireEvent.click(runsOnChoice("Subscription"));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: expect.objectContaining({ runtime: { kind: "claude" } }) }));
});

it("local requires a model before save", async () => {
  renderStored(storedJob({ kronbot_id: null }), fakeBot(), { ollama_models: () => ["llama3.2:3b", "qwen3:4b"] });
  expect(await screen.findByDisplayValue("Morning scan")).toBeInTheDocument();
  fireEvent.click(runsOnChoice("Local model (Ollama)"));
  const model = screen.getByLabelText("Model");
  expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  expect(model).toBeRequired();
  expect(model).toHaveAttribute("aria-invalid", "true");
  expect(screen.getByText("A local model needs a model name")).toBeInTheDocument();
  expect(screen.getByText("Uses a model on this computer through Ollama. Small models often fail at agent work; pick one with tool use.")).toBeInTheDocument();
  // The first installed model is the placeholder, and every installed one is offered.
  await waitFor(() => expect(model).toHaveAttribute("placeholder", "llama3.2:3b"));
  expect(document.getElementById(model.getAttribute("list")!)!.querySelectorAll("option")).toHaveLength(2);
  fireEvent.change(model, { target: { value: "qwen3:4b" } });
  expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: expect.objectContaining({ runtime: { kind: "claude", local_provider: "ollama" }, model: "qwen3:4b" }) }));
});

it("local falls back to qwen3:4b when Ollama is not running", async () => {
  renderStored(storedJob({ kronbot_id: null, runtime: { kind: "claude", local_provider: "ollama" }, model: null }), fakeBot(), { ollama_models: () => { throw "Ollama is not running"; } });
  await waitFor(() => expect(runsOnChoice("Local model (Ollama)")).toHaveAttribute("aria-checked", "true"));
  expect(screen.getByLabelText("Model")).toHaveAttribute("placeholder", "qwen3:4b");
});

it("gemini job shows notice and no selection", async () => {
  renderStored(storedJob({ kronbot_id: null, runtime: { kind: "gemini" } }));
  expect(await screen.findByRole("note", { name: "Runtime not supported" })).toHaveTextContent("This job ran on Gemini, which Kronloop no longer supports. Choose Claude Code to run it again.");
  expect(await screen.findByDisplayValue("Morning scan")).toBeInTheDocument();
  expect(within(screen.getByRole("radiogroup", { name: "Runs on" })).getAllByRole("radio").filter(radio => radio.getAttribute("aria-checked") === "true")).toHaveLength(0);
  expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  fireEvent.click(runsOnChoice("Subscription"));
  expect(screen.queryByRole("note", { name: "Runtime not supported" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
});

it("a job under a gemini Kronbot loads and waits for a choice", async () => {
  renderStored(storedJob(), fakeBot({ default_runtime: { kind: "gemini" } }));
  expect(await screen.findByRole("note", { name: "Runtime not supported" })).toHaveTextContent("This job's Kronbot ran on Gemini");
  expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  fireEvent.click(runsOnChoice("Subscription"));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: expect.objectContaining({ runtime: { kind: "claude" } }) }));
});

it("ollama down warning shows for a local job", async () => {
  renderStored(storedJob({ kronbot_id: null, runtime: { kind: "claude", local_provider: "ollama" }, model: "qwen3:4b" }), fakeBot(), {
    health_check: () => ({ runtimes: [{ kind: "claude", segment: { level: "error", label: "Ollama is not running", detail: "Start Ollama (`ollama serve`)" } }] }),
  });
  expect(await screen.findByText(/Ollama isn't running/)).toBeInTheDocument();
});

it("leaving a gemini runtime clears its model", async () => {
  renderStored(storedJob({ kronbot_id: null, runtime: { kind: "gemini" }, model: "gemini-2.5-pro" }));
  expect(await screen.findByDisplayValue("gemini-2.5-pro")).toBeInTheDocument();
  fireEvent.click(runsOnChoice("Subscription"));
  expect(screen.getByLabelText("Model")).toHaveValue("");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: expect.objectContaining({ runtime: null, model: null }) }));
});

const cwdField = () => screen.getByLabelText("Working folder") as HTMLInputElement;

it("editor_working_folder_loads_saves_and_clears_to_null", async () => {
  renderStored(storedJob({ cwd: "/home/you/site" }));
  await waitFor(() => expect(cwdField().value).toBe("/home/you/site"));
  expect(screen.getByText("Leave empty to use its Kronbot's folder.")).toBeInTheDocument();
  fireEvent.change(cwdField(), { target: { value: "/home/you/other" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: expect.objectContaining({ cwd: "/home/you/other" }) }));
  expect(await screen.findByText("Home page")).toBeInTheDocument();
});

it("editor_working_folder_empty_saves_null", async () => {
  renderStored(storedJob({ cwd: "/home/you/site" }));
  await waitFor(() => expect(cwdField().value).toBe("/home/you/site"));
  fireEvent.change(cwdField(), { target: { value: "" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", { id: "j1", patch: expect.objectContaining({ cwd: null }) }));
});

it("editor_working_folder_help_without_kronbot", async () => {
  renderNew("/editor/new");
  await waitFor(() => expect(choice("Tool list")).toHaveAttribute("aria-checked", "true"));
  expect(cwdField().value).toBe("");
  expect(screen.getByText("Use a full path, like /home/you/project.")).toBeInTheDocument();
  expect(screen.queryByText("Leave empty to use its Kronbot's folder.")).not.toBeInTheDocument();
});

it("editor_working_folder_shows_in_boxed_list", async () => {
  renderNew("/editor/new?kronbot=bot1");
  await waitFor(() => expect(choice("Boxed, ask first")).toHaveAttribute("aria-checked", "true"));
  const firstRow = () => within(screen.getByRole("list", { name: "Folders it may change" })).getAllByRole("listitem")[0];
  expect(firstRow()).toHaveTextContent("Its Kronbot's folder");
  fireEvent.change(cwdField(), { target: { value: "/home/you/site" } });
  expect(firstRow()).toHaveTextContent("/home/you/site");
});

it("editor_working_folder_server_error_shows_under_field_and_stays", async () => {
  renderStored(storedJob({ boxed: true }), fakeBot(), {
    update_job: () => { throw { kind: "validation", field: "cwd", message: "/: too wide for a box" }; },
  });
  await waitFor(() => expect(choice("Boxed, ask first")).toHaveAttribute("aria-checked", "true"));
  fireEvent.change(cwdField(), { target: { value: "/" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByTestId("cwd-error")).toHaveTextContent("/: too wide for a box");
  expect(screen.queryByText("Home page")).not.toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "Edit job" })).toBeInTheDocument();
  // Typing again clears the error.
  fireEvent.change(cwdField(), { target: { value: "/home/you/site" } });
  expect(screen.queryByTestId("cwd-error")).not.toBeInTheDocument();
});

it("editor_save_new_job_goes_home", async () => {
  const created = storedJob({ id: "j9", kronbot_id: null });
  renderNew("/editor/new", "desktop", { create_job: () => created, update_job: () => created });
  await waitFor(() => expect(choice("Tool list")).toHaveAttribute("aria-checked", "true"));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_job", expect.objectContaining({ id: "j9" })));
  expect(await screen.findByText("Home page")).toBeInTheDocument();
});

it("editor_save_failure_stays_on_the_editor", async () => {
  renderStored(storedJob(), fakeBot(), { update_job: () => { throw { message: "scheduler down" }; } });
  await waitFor(() => expect(cwdField()).toBeInTheDocument());
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("scheduler down");
  expect(screen.queryByText("Home page")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Save" })).toBeInTheDocument();
});
