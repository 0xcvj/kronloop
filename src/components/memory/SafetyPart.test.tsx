import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SafetyPart } from "./SafetyPart";
import { fakeBot, refused, renderWithClient, routeInvoke } from "./test-utils";
import type { BotMemoryHealth, Kronbot } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("sonner", () => ({ toast }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); invoke.mockReset(); toast.success.mockReset(); toast.error.mockReset(); });

function health(over: Partial<BotMemoryHealth> = {}): BotMemoryHealth[] {
  return [{ bot_id: "bot1", slug: "scout", level: "ok", lines: [], pending_notes: 0, over_limit_files: 0, review_items: 0, quarantined: false, legacy_block: true, trust_policy: "standard", sleep_schedule_missing: false, ...over }];
}
function restoreResult(at: string, undo: string) {
  return { at, undo_at: undo, report: { at: 0, revisions: ["r1"], restored: ["facts/a.md", "skills/b.md"], archived: [], notes_after: [], undo_at: 0 } };
}

it("quarantine_calls_ipc_and_shows_backend_state", async () => {
  let bot: Kronbot = fakeBot();
  routeInvoke(invoke, {
    get_kronbot: () => bot,
    memory_health: () => health(),
    memory_quarantine: (args) => { bot = { ...bot, quarantined_at: Date.now(), quarantine_reason: String(args.reason) }; return bot; },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  fireEvent.change(await screen.findByLabelText("Reason"), { target: { value: "odd skill edits" } });
  fireEvent.click(screen.getByLabelText("Also stop this bot's jobs"));
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  fireEvent.click(screen.getByRole("button", { name: "Quarantine" }));
  expect(invoke).not.toHaveBeenCalledWith("memory_quarantine", expect.anything());
  confirm.mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Quarantine" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_quarantine", { bot: "bot1", reason: "odd skill edits", stopJobs: true }));
  expect(await screen.findByRole("status")).toHaveTextContent("Quarantined. Reason: odd skill edits.");
  expect(await screen.findByText(/Quarantined since/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Release" })).toBeInTheDocument();
});

it("quarantine_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health(),
    memory_quarantine: () => { throw refused("Scout is already quarantined"); },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  fireEvent.change(await screen.findByLabelText("Reason"), { target: { value: "x" } });
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Quarantine" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not quarantine: Scout is already quarantined");
  expect((screen.getByLabelText("Reason") as HTMLInputElement).value).toBe("x");
  expect(screen.getByRole("button", { name: "Quarantine" })).toBeEnabled();
});

it("release_calls_ipc_and_shows_backend_state", async () => {
  let bot: Kronbot = fakeBot({ quarantined_at: Date.now(), quarantine_reason: "odd skill edits" });
  routeInvoke(invoke, {
    get_kronbot: () => bot,
    memory_health: () => health({ quarantined: true }),
    memory_release: () => { bot = { ...bot, quarantined_at: null, quarantine_reason: null }; return bot; },
  });
  renderWithClient(<SafetyPart bot={bot} />);
  expect(await screen.findByText(/odd skill edits/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Release" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_release", { bot: "bot1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Released. Scout loads and writes its memory again.");
  expect(await screen.findByRole("button", { name: "Quarantine" })).toBeInTheDocument();
});

it("release_failure_shows_reason_and_restores", async () => {
  const bot = fakeBot({ quarantined_at: Date.now(), quarantine_reason: "odd skill edits" });
  routeInvoke(invoke, {
    get_kronbot: () => bot,
    memory_health: () => health({ quarantined: true }),
    memory_release: () => { throw refused("Scout is not quarantined"); },
  });
  renderWithClient(<SafetyPart bot={bot} />);
  fireEvent.click(await screen.findByRole("button", { name: "Release" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not release: Scout is not quarantined");
  expect(screen.getByText(/Quarantined since/)).toBeInTheDocument();
});

it("restore_to_a_time_calls_ipc_and_shows_backend_state", async () => {
  let calls = 0;
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health(),
    memory_restore_at: (args) => { calls += 1; return calls === 1 ? restoreResult(String(args.at), "2026-11-20T12:00:00.000Z") : restoreResult(String(args.at), "2026-11-20T12:05:00.000Z"); },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  const local = "2026-11-20T10:00";
  fireEvent.change(await screen.findByLabelText("Restore to"), { target: { value: local } });
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  fireEvent.click(screen.getByRole("button", { name: "Restore" }));
  expect(invoke).not.toHaveBeenCalledWith("memory_restore_at", expect.anything());
  confirm.mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Restore" }));
  // A local date-time goes out as RFC 3339.
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_restore_at", { bot: "bot1", at: new Date(local).toISOString() }));
  expect(await screen.findByRole("status")).toHaveTextContent("2 files restored.");
  expect(screen.getByText(new RegExp(`Undo point: ${escape(new Date("2026-11-20T12:00:00.000Z").toLocaleString())}`))).toBeInTheDocument();
});

it("undo_restore_calls_ipc_with_backend_undo_time", async () => {
  let calls = 0;
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health(),
    memory_restore_at: (args) => { calls += 1; return calls === 1 ? restoreResult(String(args.at), "2026-11-20T12:00:00.000Z") : restoreResult(String(args.at), "2026-11-20T12:05:00.000Z"); },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.change(await screen.findByLabelText("Restore to"), { target: { value: "2026-01-01T09:00" } });
  fireEvent.click(screen.getByRole("button", { name: "Restore" }));
  fireEvent.click(await screen.findByRole("button", { name: "Undo this restore" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_restore_at", { bot: "bot1", at: "2026-11-20T12:00:00.000Z" }));
  expect(await screen.findByText(/Restore undone\./)).toBeInTheDocument();
});

function escape(text: string) { return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"); }

it("restore_to_a_time_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health(),
    memory_restore_at: () => { throw refused("2020-01-01 is before the first revision"); },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  fireEvent.change(await screen.findByLabelText("Restore to"), { target: { value: "2020-01-01T09:00" } });
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Restore" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not restore: 2020-01-01 is before the first revision");
  expect(screen.queryByRole("button", { name: "Undo this restore" })).not.toBeInTheDocument();
  expect((screen.getByLabelText("Restore to") as HTMLInputElement).value).toBe("2020-01-01T09:00");
});

it("dismiss_legacy_block_calls_ipc_and_shows_backend_state", async () => {
  let legacy = true;
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health({ legacy_block: legacy }),
    memory_dismiss_legacy: () => { legacy = false; return { legacy_block: false }; },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Dismiss legacy block" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_dismiss_legacy", { bot: "bot1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Legacy block dismissed. Runs no longer load the old MEMORY.md.");
  expect(await screen.findByText("No legacy block is loaded.")).toBeInTheDocument();
});

it("dismiss_legacy_block_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health(),
    memory_dismiss_legacy: () => { throw refused("no legacy block is loaded"); },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Dismiss legacy block" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not dismiss the legacy block: no legacy block is loaded");
  expect(screen.getByRole("button", { name: "Dismiss legacy block" })).toBeEnabled();
});

it("downgrade_calls_ipc_and_shows_backend_state", async () => {
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health(),
    memory_downgrade: () => ({ memory_layout: 1 }),
  });
  const onNotice = vi.fn();
  renderWithClient(<SafetyPart bot={fakeBot()} onNotice={onNotice} />);
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  fireEvent.click(await screen.findByRole("button", { name: "Downgrade" }));
  expect(invoke).not.toHaveBeenCalledWith("memory_downgrade", expect.anything());
  confirm.mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: "Downgrade" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_downgrade", { bot: "bot1" }));
  await waitFor(() => expect(onNotice).toHaveBeenCalledWith(expect.stringContaining("layout 1")));
});

it("downgrade_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health(),
    memory_downgrade: () => { throw refused("the bot is busy: a run holds its lock"); },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  vi.spyOn(window, "confirm").mockReturnValue(true);
  fireEvent.click(await screen.findByRole("button", { name: "Downgrade" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not downgrade: the bot is busy: a run holds its lock");
  expect(screen.getByRole("button", { name: "Downgrade" })).toBeEnabled();
});

const PUT_BACK_LINE = "put-back failed 3 times for digests/day/2026-11-19.md; fix its permissions, then press Try again (or run `kronloopctl memory recover --bot scout`)";

it("try_again_calls_recover_and_shows_backend_state", async () => {
  let lines = [PUT_BACK_LINE];
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health({ level: lines.length ? "error" : "ok", lines }),
    memory_recover: () => { lines = []; return [{ run_id: "run-x", put_back: ["digests/day/2026-11-19.md"], still_failing: [] }]; },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  expect(await screen.findByText(PUT_BACK_LINE)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_recover", { bot: "bot1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Put back: digests/day/2026-11-19.md.");
  await waitFor(() => expect(screen.queryByText(PUT_BACK_LINE)).not.toBeInTheDocument());
});

it("try_again_failure_shows_reason_and_keeps_the_line", async () => {
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health({ level: "error", lines: [PUT_BACK_LINE] }),
    memory_recover: () => { throw refused("put-back failed again for digests/day/2026-11-19.md; fix its permissions and try again"); },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not put back: put-back failed again for digests/day/2026-11-19.md");
  expect(screen.getByText(PUT_BACK_LINE)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Try again" })).toBeEnabled();
});

it("SafetyPart shows the trust setting and saves strict", async () => {
  let policy: "standard" | "strict" = "standard";
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health({ trust_policy: policy }),
    memory_set_trust_policy: (args) => { policy = args.policy as typeof policy; return { trust_policy: policy }; },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  const group = await screen.findByRole("radiogroup", { name: "Edits by this bot" });
  const standard = screen.getByRole("radio", { name: "Standard" });
  const strict = screen.getByRole("radio", { name: "Strict" });
  await waitFor(() => expect(standard).toHaveAttribute("aria-checked", "true"));
  expect(strict).toHaveAttribute("aria-checked", "false");
  expect(group.parentElement).toHaveTextContent("Skill and playbook edits go live; held when the instruction check fires or the run read web content");
  fireEvent.click(strict);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_set_trust_policy", { botId: "bot1", policy: "strict" }));
  await waitFor(() => expect(screen.getByRole("radio", { name: "Strict" })).toHaveAttribute("aria-checked", "true"));
  expect(screen.getByRole("radiogroup", { name: "Edits by this bot" }).parentElement).toHaveTextContent("Skill, playbook and instruction edits wait for your review");
  expect(toast.success).toHaveBeenCalledWith("Scout's edits now wait for your review.");
});

it("trust_setting_failure_shows_reason_and_keeps_value", async () => {
  routeInvoke(invoke, {
    get_kronbot: () => fakeBot(),
    memory_health: () => health(),
    memory_set_trust_policy: () => { throw refused("changing the trust policy is refused inside a run; the owner does this"); },
  });
  renderWithClient(<SafetyPart bot={fakeBot()} />);
  await waitFor(() => expect(screen.getByRole("radio", { name: "Standard" })).toHaveAttribute("aria-checked", "true"));
  fireEvent.click(screen.getByRole("radio", { name: "Strict" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not change the setting: changing the trust policy is refused inside a run");
  expect(screen.getByRole("radio", { name: "Standard" })).toHaveAttribute("aria-checked", "true");
  expect(toast.success).not.toHaveBeenCalled();
});
