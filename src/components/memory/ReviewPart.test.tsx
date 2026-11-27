import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ReviewPart } from "./ReviewPart";
import { fakeBot, refused, renderWithClient, routeInvoke } from "./test-utils";
import type { MemoryProposal, MemoryRevisionRow, MemorySeenHost } from "@/types/relay";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); invoke.mockReset(); });

function proposal(over: Partial<MemoryProposal> = {}): MemoryProposal {
  return {
    id: "p1", kind: "held_edit", bot_id: "bot1", payload: { files: [{ path: "skills/deploy.md", after: "# Deploy\nRun the new script" }], reason: "instruction check fired" },
    base_hashes: { "skills/deploy.md": "h1" }, state: "proposed", created_at: Date.now() - 3_600_000, ...over,
  };
}
function revision(over: Partial<MemoryRevisionRow> = {}): MemoryRevisionRow {
  return {
    id: "r1", kronbot_id: "bot1", run_id: null, source: "run", file: "facts/tools.md", before_hash: "a", after_hash: "b", snapshot_path: "",
    diff: "@@ -1 +1 @@\n-old\n+See https://Docs.Example.org:443/guide and http://user@evil.example.net/x\n", scope: "bot", author: "bot", rank: "bot",
    source_trust: "external", suspect: ["new-host"], trust_cleared_at: null, consolidation_id: null, entity_id: "fact-tools", override: false,
    orphaned: false, purged_at: null, over_limit: false, created_at: Date.now() - 60_000, ...over,
  };
}

function seenHost(host: string, over: Partial<MemorySeenHost> = {}): MemorySeenHost {
  return { host, file: "facts/tools.md", first_revision: "r1", times_seen: 1, ...over };
}

it("hosts_come_from_the_seen_hosts_command", async () => {
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [], proposals: [] }),
    memory_seen_hosts: () => [seenHost("docs.example.org"), seenHost("evil.example.net", { file: null })],
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  expect(await screen.findByRole("button", { name: "Clear host docs.example.org" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Clear host evil.example.net" })).toBeInTheDocument();
  expect(screen.getByText("in facts/tools.md")).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith("memory_seen_hosts", { bot: "bot1" });
});

it("seen_hosts_failure_shows_reason", async () => {
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [], proposals: [] }),
    memory_seen_hosts: () => { throw refused("no Kronbot `bot1`"); },
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not load the first-seen hosts: no Kronbot `bot1`");
  expect(screen.queryByText("First-seen hosts")).not.toBeInTheDocument();
});

it("approve_calls_ipc_and_shows_backend_state", async () => {
  let open = [proposal()];
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [], proposals: open }),
    memory_seen_hosts: () => [],
    memory_approve_proposal: () => { open = []; return proposal({ state: "approved" }); },
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  expect(await screen.findByText("Held for you")).toBeInTheDocument();
  expect(screen.getByText(/Run the new script/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Approve" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_approve_proposal", { id: "p1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Approved. The change is applied as your edit.");
  await waitFor(() => expect(screen.queryByText(/Run the new script/)).not.toBeInTheDocument());
});

it("approve_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [], proposals: [proposal()] }),
    memory_seen_hosts: () => [],
    memory_approve_proposal: () => { throw refused("the bot is busy: a run holds its lock"); },
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not approve: the bot is busy: a run holds its lock");
  expect(screen.getByText(/Run the new script/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Approve" })).toBeEnabled();
});

it("stale_proposal_shows_superseded_with_current_text", async () => {
  let open = [proposal()];
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [], proposals: open }),
    memory_seen_hosts: () => [],
    memory_approve_proposal: () => { open = []; throw { kind: "validation", field: "superseded", message: "proposal p1 is superseded: a file changed since it was held; nothing was written" }; },
    memory_get_entity: () => ({ path: "skills/deploy.md", text: "# Deploy\nThe owner's newer text", entity: null }),
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
  const box = await screen.findByRole("region", { name: "Superseded proposal" });
  expect(within(box).getByText("superseded")).toBeInTheDocument();
  expect(within(box).getByText(/Nothing was written/)).toBeInTheDocument();
  expect(within(box).getByText(/The owner's newer text/)).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith("memory_get_entity", { bot: "bot1", target: "skills/deploy.md" });
  expect(screen.queryByText(/^Approved/)).not.toBeInTheDocument();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("reject_calls_ipc_and_shows_backend_state", async () => {
  let open = [proposal()];
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [], proposals: open }),
    memory_seen_hosts: () => [],
    memory_reject_proposal: () => { open = []; return proposal({ state: "rejected" }); },
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Reject" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_reject_proposal", { id: "p1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Rejected. Nothing was written.");
  await waitFor(() => expect(screen.queryByText(/Run the new script/)).not.toBeInTheDocument());
});

it("reject_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [], proposals: [proposal()] }),
    memory_seen_hosts: () => [],
    memory_reject_proposal: () => { throw refused("no proposal `p1`"); },
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Reject" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not reject: no proposal `p1`");
  expect(screen.getByRole("button", { name: "Reject" })).toBeEnabled();
});

it("trust_calls_ipc_and_shows_backend_state", async () => {
  let revisions = [revision()];
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions, proposals: [] }),
    memory_seen_hosts: () => [],
    memory_trust_revision: () => { const row = { ...revisions[0], trust_cleared_at: Date.now() }; revisions = []; return row; },
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  expect(await screen.findByText("suspect: new-host")).toBeInTheDocument();
  expect(screen.getByText("external")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Trust" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_trust_revision", { bot: "bot1", revision: "r1" }));
  expect(await screen.findByRole("status")).toHaveTextContent("Trusted. The label on facts/tools.md is cleared.");
  await waitFor(() => expect(screen.queryByText("suspect: new-host")).not.toBeInTheDocument());
});

it("trust_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [revision()], proposals: [] }),
    memory_seen_hosts: () => [],
    memory_trust_revision: () => { throw refused("no revision `r1`"); },
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Trust" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not trust: no revision `r1`");
  expect(screen.getByText("suspect: new-host")).toBeInTheDocument();
});

it("clear_host_calls_ipc_and_shows_backend_state", async () => {
  let hosts = [seenHost("docs.example.org"), seenHost("evil.example.net")];
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [revision()], proposals: [] }),
    memory_seen_hosts: () => hosts,
    memory_clear_host: ({ host }) => { hosts = hosts.filter(h => h.host !== host); return true; },
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Clear host docs.example.org" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("memory_clear_host", { bot: "bot1", host: "docs.example.org" }));
  expect(await screen.findByRole("status")).toHaveTextContent("docs.example.org is now a known host for Scout.");
  await waitFor(() => expect(screen.queryByRole("button", { name: "Clear host docs.example.org" })).not.toBeInTheDocument());
  expect(screen.getByRole("button", { name: "Clear host evil.example.net" })).toBeInTheDocument();
});

it("clear_host_failure_shows_reason_and_restores", async () => {
  routeInvoke(invoke, {
    memory_review_list: () => ({ revisions: [revision()], proposals: [] }),
    memory_seen_hosts: () => [seenHost("docs.example.org")],
    memory_clear_host: () => { throw refused("the bot is busy: a run holds its lock"); },
  });
  renderWithClient(<ReviewPart bot={fakeBot()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Clear host docs.example.org" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not clear the host: the bot is busy: a run holds its lock");
  expect(screen.getByRole("button", { name: "Clear host docs.example.org" })).toBeEnabled();
});
