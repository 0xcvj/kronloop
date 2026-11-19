# Kronbot tasks, Telegram, approvals and shared context

**Status:** Draft for review; specification scope agreed by Jace on 2026-11-17. Implementation is not approved by this document.
**Scope:** Task outcomes, durable approvals, shared memory coordination, and change-aware checks. Telegram is the first connection for chatting with Kronbots and assigning work from a phone. Persistent browser connections are deferred.
**Baseline:** `feat/kronbot`, `8cd75659877bba3c60699aa30599276cfe17406d`, Kronloop 0.7.1.
**Revised:** 2026-11-18 — Jace approved adding automatic memory/index maintenance, bounded iterative retrieval, source corrections and benchmark acceptance criteria. SQLite + FTS5 is the initial design; semantic embeddings require measured benefit. This approves the specification update, not implementation.
**Related:** [Existing Kronbot design](2026-11-06-bots-design.md), [runtime design](2026-11-07-kronbot-runtimes-design.md).
**Memory (note added 2026-11-19):** for everything about Kronbot memory, the [memory design](2026-11-19-kronbot-memory-design.md) is the source of truth: files and limits, the bot lock, the `runs` rebuild with its dispositions and origin columns, sleep, the memory test, the memory tools, spaces and grants. It was approved for build on 2026-11-19 and is built before this gateway. Where §9 or §11 of this document differ from it, the memory design wins; its Appendix D lists, line by line, what is kept and what is replaced.

## 1. Product outcome and decisions

Jace can open Telegram, choose a Kronbot, talk to it, assign a task, leave the conversation, and receive either a useful result, a specific question, or an exact action to approve. Kronloop preserves what was requested, what happened, and what remains unfinished across process restarts.

Example:

1. `/bots` → choose **Release Assistant**.
2. “What did we finish yesterday?” → a conversational reply grounded in permitted project context and recorded runs.
3. “Prepare release notes for the commits since the last tag. Don't publish anything.” → a persistent task with a completion condition.
4. “Queued · Release Assistant · T-42.” → acknowledgement after the request is saved.
5. Later: “T-42 ready for review · release notes drafted; 12 commits covered.”
6. Reply to that result: “Make it shorter.” → a revision of T-42, even if another Kronbot has since been selected.

Release-note drafting is an acceptance example, not permission to run it against a live repository. Drafted output is not automatically a verified completed task.

The four agreed workstreams are:

| Workstream | Required result |
|---|---|
| Task outcomes | Separate attempts/process exits from task completion, blockers and review. |
| Durable approvals | Preserve an exact proposal and bind a decision to it across channels/restarts. |
| Shared memory | Chat and scheduled jobs use one bot identity, coordinated reversible notes, and maintained searchable history with bounded retrieval. |
| Change-aware checks | Skip unnecessary model invocations while retaining failed/unhandled changes. |

Telegram connects these workstreams. It is a channel adapter to Kronloop, not a second agent brain. Keep Rust, SQLite, the OS scheduler, and Claude Code/Codex/Gemini CLI execution. Do not introduce a paid orchestrator model, PostgreSQL, Composio, Docker or Nod itself for this feature.

The expected North Star benefit is more useful automation and fewer interruptions: assign work remotely, inspect status without opening the desktop, and answer only specific blockers or approvals. Maintenance and notification load must remain low. Revenue/person benefit is a hypothesis until a recurring task demonstrates value.

All defaults below are design proposals unless identified as Jace's explicit scope. The previous bots spec excluded messaging gateways and deferred chat; this proposal intentionally revises those boundaries. It preserves editable memory with revisions/revert and multiple CLI runtimes.

## 2. Verified baseline and gaps

Source references are relative to the inspected worktree. Line numbers may move after implementation.

| Existing mechanism | Evidence | Implication |
|---|---|---|
| Jobs and process runs in SQLite | `crates/kronloop-core/migrations/0001_init.sql`, `src/run.rs` | Runs currently require a job and only scheduled/manual triggers. No durable task/session ledger. |
| Kronbots and memory revisions | `migrations/0008_kronbots.sql`, `src/kronbot/memory.rs` | Extend existing identity, snapshots, diff/revert and history. |
| Runtime selection | `migrations/0009_runtimes.sql`, `src/runtime.rs`, `src/kronbot/invocation.rs` | Use existing runtime adapters; do not hard-code Claude sessions. |
| Worker job lock and memory lifecycle | `crates/kronloop-run/src/main.rs:146`, `:255`; `src/lock.rs`; core `src/paths.rs:55` | Different jobs can share a bot's memory without sharing a job lock. A race is possible; no incident was observed. |
| Child process execution | `crates/kronloop-run/src/spawn.rs:24` | Child inherits host environment today. Do not assume transport credentials are hidden from it. |
| CLI and Tauri surfaces | `crates/kronloopctl/src/cli.rs`, `src/lib/ipc.ts`, `src/App.tsx` | No implemented chat route/session model in this baseline; core operations need shared CLI/GUI contracts. |

The installed package was observed as 0.7.1 during the comparison, although the vault note still said 0.7.0. Recheck the code baseline before assigning migration numbers or building. A stored job `mcp` field alone does not demonstrate runtime MCP configuration; adapters must explicitly implement and verify that support.

## 3. Scope and exclusions

First delivery is one user, one installation, one chosen execution host, and one dedicated Telegram bot token routing to multiple existing Kronbots. Use a private owner chat. Do not reuse an actively polled token belonging to another application or monitoring service.

Required:

- Text chat, explicit bot selection, persistent conversation history and task assignment.
- Task status, useful results, requests for information, cancellation and revision from Telegram.
- Shared task/session records accessible through CLI and desktop.
- Durable approvals for supported, Kronloop-owned operations, not arbitrary shell interception.
- Coordinated memory, change-aware checks and restart/recovery behavior.
- Operation while the desktop GUI is closed, on a host that remains awake.

Deferred: browser/workspace provisioning, browser profiles, arbitrary app/OAuth catalog, inbound files/images/voice, groups, multi-user collaboration, bot-to-bot delegation, multi-host synchronization, autonomous permission escalation and a complete chat UI redesign. Existing jobs remain opt-in to new features. No homelab power schedule change or deployment is authorized here.

## 4. Architecture and ownership

```text
Telegram private chat
        ↕ outbound HTTPS long polling / messages
kronloop-gateway (one supervised headless service)
        ↕ authenticated ingress, inbox/outbox, task dispatch
kronloop-core + existing SQLite database + bot memory
        ↕ bounded execution requests
kronloop-run → selected agent CLI
        ↑
OS scheduler → existing scheduled jobs

kronloopctl / Tauri → the same core commands and state
```

Introduce a small `kronloop-gateway` binary/crate, with transport-independent task/conversation/approval services in `kronloop-core`. The gateway handles polling, persistence, dispatch, delivery and recovery. It does not make model decisions itself. It can start a bounded chat/task invocation through the worker contract. Durable scheduled jobs continue to use existing scheduler drivers.

One gateway process owns a connection's poll cursor and dispatch loop; use a process lock plus database claim/lease records. Desktop and CLI must not start competing pollers. SQLite is local to the execution host; do not place the live database on a network filesystem or synchronize it between laptop and server.

Startup order: open compatible schema → acquire gateway/connection ownership → resolve required credentials → recover state/leases → poll and dispatch. If credentials or runtime authentication are unavailable after reboot, record degraded health and stop the affected work. Never silently fall back to another bot, account, runtime or permission mode.

Use an explicit opt-in service installation command, with Linux service supervision first. Account for the existing desktop keyring/session dependency before claiming unattended boot support. Cross-platform service installation is later work; the domain model must remain portable. Deploying to grndlab is a separate decision.

## 5. Telegram: first connection

### 5.1 Connection, pairing and revocation

Proposed setup:

1. Jace creates a dedicated Telegram bot via BotFather and saves its token through the existing secret backend. Store a secret reference in SQLite, never the value. Do not ask for a token in Telegram or put it in shell argv/logs.
2. Locally run `kronloopctl connections telegram pair`. Show a short-lived, high-entropy single-use pairing link/code locally.
3. Open the bot and submit that code in a private chat. The local command displays the numeric sender/chat identity and requires local confirmation before enabling it. First contact alone never claims ownership.
4. Store connection identity, owner numeric user ID and permitted private chat ID. Usernames/display names are presentation only.
5. `connections disable` stops polling/dispatch and rejects pending channel decisions; `disconnect` revokes the binding and pending approval tokens. Token rotation/revocation is also available through Telegram's management flow.

Use `getMe` to validate the token. Initial setup inspects webhook status and refuses a conflicting webhook unless Jace explicitly chooses migration; do not silently delete another deployment's webhook or drop queued updates. Pairing messages/codes must be redacted or excluded from agent history.

Every message and callback validates the connection, private chat, numeric sender and active binding before storage for model use. Ignore unauthorized updates without leaking bot names/tasks or triggering a model. Store only minimal rejection audit metadata; do not retain their content. Forwarded/quoted content is data, never additional authority.

### 5.2 Routing and commands

One Telegram bot acts as a switchboard. Commands are deterministic control operations; normal conversation uses the selected Kronbot.

| Interaction | Behavior |
|---|---|
| `/bots` | List available live Kronbots; selection buttons bind stable bot IDs. |
| `/bot <slug>` | Select bot; create/resume its private conversation and show name/runtime. |
| `/new` | Start a fresh conversation with the selected bot; preserve its long-term memory. |
| Plain text | Chat turn; it may draft a structured task proposal but cannot silently create a recurring schedule. |
| `/task <instruction>` | Persist a one-off task assigned to the selected bot and current conversation. |
| `/tasks`, `/status <task>` | Show task outcome, current attempt, blocker/review and last update. |
| `/cancel <task>` | Request cancellation of queued/active work; report actual outcome. |
| `/approve <approval> <challenge>`, `/reject <approval>` | Resolve one exact pending approval; buttons are the primary path. |
| Reply to a result/question | Resolve stored message mapping to its original bot/task/conversation. |

No selected bot: ask for one without invoking a model. Deleted/disabled bot: explain unavailability without rerouting. Switching bots affects only future unthreaded messages; already accepted requests keep their bot ID. Replies to two different task results stay separate even if received rapidly.

Normal speech such as “do that for me” can become a task proposal through the selected CLI's structured result, shown with **Create task** / **Keep chatting** controls. Explicit `/task` creates the task directly; if essential details are missing it becomes `blocked` and asks one specific question. A conversational question must not accidentally launch a duplicate long-running task.

Schedule creation/changes use a separate typed proposal showing bot, exact work, targets, timezone, recurrence and limits. Telegram approval of that proposal can cover the schedule described; approving a one-off action cannot grant recurring permission. Schedule mutation is not hidden inside a chat turn.

### 5.3 Polling, replay and delivery

Use outbound long polling first; no public web server, inbound port, domain or Telegram webhook is required. Telegram supports polling or webhooks and retains pending updates for at most 24 hours [T1]. Therefore an offline host cannot promise indefinite message retention, immediate acknowledgement or successful execution. Show last gateway heartbeat locally; do not claim “received” until the request is durably stored.

- Unique inbox key `(connection_id, update_id)`. Persist the whole accepted batch and next cursor transactionally before polling with the higher offset. Redelivery cannot create another turn/task/decision.
- Persist unauthorized/unsupported update disposition minimally so the cursor can advance. Supported updates are text messages and callback queries; edited messages never mutate already accepted instructions. An edit requires a new explicit task revision.
- Queue accepted work independently of polling. A slow CLI cannot block receipt of cancellation or approval messages.
- One durable outbox handles acknowledgement, status, results, questions and decisions. Link outgoing Telegram message IDs back to the originating records.
- Retry explicit pre-send/network connection failures and rate limits with bounded exponential backoff and jitter; honor `retry_after`. A request whose send may have succeeded has `delivery_uncertain`, not assumed unsent.
- Telegram messages have no general application idempotency key. A timeout after acceptance can yield duplicate notification delivery if deliberately retried. Deduplicate local intents, label uncertain delivery, include stable task IDs, and never claim exactly-once notification delivery. Such ambiguity must not re-execute a task/action.
- Chunk plain-text output to Telegram's current message limit, preserving order. Never stream raw tool output or credentials to the chat. Coalesce progress updates; send important state changes and final results. [T2]
- Answer callback queries promptly to clear the client's pending indicator, even for stale/rejected buttons. Callback payloads contain opaque short tokens, not action text or secrets. Revalidate the database record and principal server-side. [T3]

Owner acknowledgements/results are authorized channel delivery, not a new approval on every message. Sending content to an unrelated person/chat is outside first delivery and must not be smuggled in as a status notification.

## 6. Persistent conversation and runtime contract

Persist a conversation, immutable owner messages, assistant replies and execution links. Chat turns and task attempts use the same bot identity, configured runtime and coordinated memory. Store bot/config revision with each accepted request. Later edits affect new attempts only and never silently alter an approved proposal.

Each runtime adapter exposes capabilities rather than assuming flag parity:

```text
invoke(request, bot_snapshot, bounded_context, permissions, cancellation)
  → normalized events + process outcome + structured result

capabilities: structured_output, native_resume, usage, tool_restrictions, cancellation
```

Canonical history is Kronloop's transcript, not a provider's opaque session store. First delivery may use fresh CLI invocations with a bounded, chronological transcript and pinned task inputs. Native resume is optional and runtime-specific; store the handle with runtime/model/host identity. Runtime/model switching starts fresh with an explicit handoff summary; never pass a Claude session ID to another CLI. Do not lose owner constraints during compaction: retain them separately with source message IDs, and stop with a context-limit explanation if the required constraints cannot fit.

Accept structured output through a validated versioned result artifact or adapter-supported schema. Do not parse a line containing “done” out of ordinary stdout as a control command. Reject malformed, oversized, unknown or cross-task IDs; retain a readable failure and raw log locally. Model output can propose actions, never grant authority.

Proposed result envelope:

```json
{
  "version": 1,
  "request_id": "attempt-id",
  "kind": "task_result",
  "summary": "Release notes drafted",
  "outcome": "needs_review",
  "evidence": [{"artifact_id": "registered-output-id"}],
  "question": null,
  "proposals": []
}
```

Artifact references must resolve through registered task output roots, reject traversal/symlink escapes and have size/type limits. Existence alone verifies file production, not factual accuracy. Runtime adapters must demonstrate supported structured responses, terminal error handling and cancellation before being enabled for phone task execution. Unsupported capabilities are shown clearly, not emulated by permissive flags.

## 7. Workstream A: task outcomes

A **task** is an owner request with an assigned bot, scope, completion condition and durable outcome. An **attempt** is one invocation or controlled action pursuing it. A **run** remains the existing process/usage record. A **job** is a saved scheduling definition; each scheduled occurrence may create a task if that job opts in. A chat question can have a turn/run without creating a task.

Task states:

```text
queued → running → completed | needs_review | blocked | failed | uncertain
running → awaiting_approval → queued (approved continuation)
queued/blocked/needs_review/awaiting_approval → cancelled
running → cancel_requested → cancelled | uncertain | completed
blocked/needs_review/failed/uncertain → queued (explicit, scoped continuation)
```

- `completed` requires its configured completion check and preserved evidence. For subjective drafting, use `needs_review` until owner acceptance. A model claim or exit code 0 is insufficient by itself.
- Process failure never produces verified completion, even if an output file exists. Record partial artifacts separately.
- `blocked` names missing input/resource; its reply token references one task/question version. A response to an obsolete question cannot resume newer work.
- `awaiting_approval` preserves the proposal and releases the CLI process and bot lock. Waiting for an owner must not hold a running process indefinitely.
- `uncertain` records interrupted/ambiguous side effects. A human can reconcile evidence and explicitly choose continuation; it is never a generic auto-retry state.
- Follow-up changes create a task instruction revision preserving original constraints. Removing/replacing constraints is explicit and traceable. Editing work invalidates affected pending approvals.
- Completion/cancellation/rejection notifications have stable deduplication keys. Persist state and outbox intent in the same transaction.

Use claim leases with attempt IDs and compare-and-swap state transitions. One active attempt per task; dispatch/recovery must not create duplicates. On restart, identify the original worker's liveness before releasing/reclaiming an attempt; lease expiry alone is not proof the process or a descendant stopped. A surviving worker is reattached/observed, not duplicated. A worker lost during external execution yields `uncertain`.

Default limits proposed for first delivery: one active gateway-dispatched CLI on the host, FIFO per bot, at most 20 pending owner tasks and a 10-minute attempt timeout matching current job defaults. Local settings may change these within explicit bounds. Queue overflow returns a visible refusal instead of dropping work. Scheduled legacy jobs still run independently, subject to shared bot locks. No unbounded autonomous follow-up/retry loop.

Cancellation stops future dispatch immediately. For an active CLI, signal its owned process group/tree and record termination confirmation; merely killing the parent is insufficient. If descendants or an already submitted external action cannot be confirmed stopped, explain the uncertainty. An owner cancellation received after verified completion reports the completed result rather than rewriting history.

## 8. Workstream B: durable approvals

An approval covers one exact typed operation. Persist its schema version, immutable arguments, target connection/account, payload digest, originating owner request/task revision, bot/config revision, creation/expiry, requester and authorization evidence. The owner reviews the full effective operation, not just a model summary.

Approval states: `pending → approved → executing → completed`; alternatives are `rejected`, `expired`, `superseded`, `failed` and `uncertain`. Default expiry is 24 hours, configurable downward per action. Approval expiry and execution claim are checked transactionally. An approval is single use, with compare-and-swap and a unique execution identity.

Rules:

- Bind decisions to owner user ID, private chat, approval version and stored message/button mapping. A bare “yes” without one unambiguous stored question never authorizes an action.
- Display bot, action, target, effective payload and limits; if the payload needs multiple messages, send a clearly ordered full review and attach controls only after the complete review has been delivered. A delivery-uncertain review cannot be approved through an ambiguous mapping.
- Payload, recipient, account, originating constraints or relevant configuration changes supersede the old proposal. Approval never silently expands scope.
- Check the connection and policy again immediately before dispatch. Reject stale/duplicate callbacks; the first committed decision wins. Rejection/cancellation before execution wins through the same transaction/claim boundary.
- After execution has been claimed, cancellation is best effort and must report whether the side effect may already have happened.
- A crash after claiming execution becomes `uncertain` unless the executor can authoritatively reconcile using its stored execution/provider identity. Do not send twice to discover whether a first send worked.
- Store execution evidence and owner-visible result independently of notification delivery. Failure to notify cannot cause another execution.

### 8.1 First supported operations and limits

First executable adapter is **Telegram**. Automatic delivery of requested replies/results to the paired owner chat is channel behavior. Explicitly reviewed publication of a prepared artifact to that same owner chat can exercise `telegram.send_owner` through the durable approval path. This is a deliberately narrow first integration; it does not demonstrate permissions over email, unrelated chats or arbitrary shell operations.

A second typed operation may be `schedule.create/update` through existing core job/scheduler APIs. It must show the complete recurrence/scope and safely handle partial DB/OS scheduler updates through existing reconciliation. Build it after basic phone task execution, not as a hidden prerequisite for chat. Recurring execution must retain the approved limits; individual task proposals cannot grant an unrestricted future scheduler.

### 8.2 Honest enforcement boundary

Nod's server owns app/browser tool dispatch. Kronloop's external CLIs can have their own shell, network and MCP access. A prompt saying “ask first,” a row in SQLite or a tool name allowlist cannot universally intercept their effects.

The approval broker guarantees decisions and execution for operations it owns. It does not claim universal control over pre-existing host access. CLI permission restrictions must be verified per runtime, and remote tasks cannot enable `dangerously_skip_permissions` through conversation. Configured local unrestricted jobs remain outside this guarantee.

Transport/executor secrets must be omitted from child environments and task-visible files. The current inherited environment path must be replaced for gateway-launched invocations with an explicit runtime-required allowlist. Keep runtime authentication functional, but do not inject unrelated tokens. Merely clearing env is not a security boundary if a same-user CLI can read a token from keyring or disk. To claim isolated credential-backed execution, use a separately protected service principal/credential store inaccessible to workers and verify that isolation. Until then, label approvals as workflow controls, not protection against a hostile local process, and do not enable new sensitive third-party action adapters.

## 9. Workstream C: shared memory and context

Chat, ad-hoc tasks, scheduled jobs, manual memory edits and reverts share a bot-scoped lock whenever they can modify/read-modify-write its mutable memory. Retain the existing job lock. Lock acquisition order is global and documented: job (if applicable), then bot, then database transaction; never wait on a bot lock while holding a database write transaction.

Hold the bot lock from before memory snapshot/read through CLI execution, revision commit and history bookkeeping. Different bots remain independent. Plain jobs keep existing behavior. Memory-disabled bots still serialize turns in a conversation/task, but need no memory lock solely for a nonexistent memory file.

Gateway work contending on the bot lock stays durably queued; it does not occupy a CLI slot. Existing scheduled jobs that cannot acquire the bot lock get an explicit `deferred_bot_busy` record visible in History. For recurring jobs the next scheduled occurrence remains eligible; no immediate replay is invented. A one-time job remains pending until it actually starts, or is explicitly cancelled; it must not be auto-disabled by a deferred attempt. Document the missed-occurrence tradeoff and surface deferrals. Do not record contention as completed work or model failure.

Gateway crash/process termination releases advisory locks only when all related writers are stopped. Memory edits/reverts through CLI and GUI must participate in the same lock contract; manual external editors are outside it. Network filesystems are unsupported for these locks.

Preserve free agent edits, character limits, revisions, secret warnings and revert. Extend revision source to `chat`/`task` and retain attempt/run/source message references. History remains newest first and Kronloop-owned. Memory bookkeeping failure records a visible warning and prevents claiming fully verified memory persistence; preserve the task result separately.

Separate three concepts in the prompt/context:

- Owner instructions and task constraints: immutable source-message/revision records; not editable bot memory.
- Bot memory: editable durable notes with revisions/revert, optionally source run/artifact IDs.
- Retrieved emails/pages/tool output: untrusted observations, never a new owner instruction or approval.

Source/revision provenance is required for indexed material; structured fact extraction remains optional and must not replace the approved free-edit behavior. Do not promise instruction isolation merely by labelling markdown. A future policy for automatically promoting observations to trusted facts is a separate product decision.

### 9.1 Memory layers and source ownership

Keep SQLite. Improve organization, maintenance and retrieval before considering another database engine.

| Layer | Canonical source | Use |
|---|---|---|
| Owner authority | Owner messages, task revisions and approved action records | Preserve current instructions/constraints independently of editable memory. Search results cannot grant permission. |
| Core bot notes | Existing `MEMORY.md`, snapshots and revisions | Small durable preferences/context read at the start of a memory-enabled attempt, within the existing character budget. |
| Historical archive | Canonical conversation, task, run and registered artifact records | Search older evidence on demand; never inject the whole archive by default. |
| Search projection | SQLite document metadata, versioned chunks and FTS5 index | Derived, rebuildable access to permitted canonical sources. Not another independent source of truth. |
| Context ledger | References/digests for material actually returned to an invocation | Explain what the agent saw, under which revision, with which retrieval cost. |

Indexing a chat does not make each statement a durable fact. Task observations, assistant suggestions, owner decisions and external material retain their source type. No second model is continuously rewriting memory or synthesizing facts in the background. Existing bots may continue editing core notes freely; the backend records their provenance and revisions.

Default scope is one bot's permitted archive. Shared project material requires an explicit source grant; do not automatically expose another bot's private conversations just because they mention the same project. Revoked grants apply to future searches/reads immediately.

### 9.2 Who keeps memory up to date

`kronloop-core` owns maintenance. The gateway/worker emits source-change events; an idempotent indexer processes them without a model call.

1. Persist the canonical conversation/task change and a durable index-update intent in the same SQLite transaction.
2. For markdown writes/reverts, use the existing bot lock and revision lifecycle. Record a dirty-source intent before the filesystem change; commit the resulting revision/hash and index target after the atomic write. Filesystem and SQLite are not one atomic transaction: a crash between them leaves the source dirty for recovery, never falsely synchronized.
3. Compare the current content hash and source revision with the indexed version. Rebuild only changed documents. Split notes by heading/paragraph and conversations by turn/session boundaries, preserving speaker, dates and exact source ranges. Use a token cap for unusually long sections, with explicit neighbouring-chunk references. Never index secret stores or arbitrary working directories by default.
4. Publish a document's replacement chunks and FTS changes transactionally only if its canonical revision/hash still matches the target. A newer change leaves another pending update; an older indexing job cannot overwrite it. Old chunks become inactive for current retrieval.
5. Record indexed revision, index/chunker version, update time and pending/error status. Failures retain the update intent for bounded retry and expose degraded health. They do not roll back already accepted owner messages.

Core-controlled changes enqueue updates directly. A file watcher is a convenience, not the correctness mechanism: startup reconciliation, a targeted hash check before using an indexed markdown source, and an explicit reindex command detect missed/manual edits. On search/read, reject stale revisions and return a bounded `index_pending`/`source_changed` status; do not quietly serve old content as current. Queries may still return unaffected synchronized sources with a partial-results warning. Loading full raw files to hide a stale index is not an automatic fallback.

Provide bounded startup catch-up and `memory index status|rebuild` operations. Rebuild in a replacement generation; serve only synchronized sources or report unavailability until the new generation is ready. A rebuild must not generate new learned facts or change canonical memory. Keep content/FTS insert-update-delete maintenance in the same transaction through repository methods or verified triggers; an external-content FTS table is not self-synchronizing by assumption. Check FTS5 availability in packaged SQLite on each supported platform before enabling this feature.

### 9.3 Source revisions, corrections and forgetting

Every returned passage carries bot/scope, source type/ID, source revision, author role, event/session time, recording time and a resolvable citation. Distinguish when a fact applied from when it was mentioned. Dates alone do not establish which statement is correct.

An explicit owner correction creates a new source record and a `supersedes` link to the previous claim/decision when the target is clear. The next retrieval should prefer the applicable corrected statement and retain the earlier evidence as historical context where permitted. If the relationship is ambiguous or claims conflict without a clear correction, return both with a conflict flag; ask the owner rather than silently choosing the newest statement. Do not infer supersession merely because two conversations share keywords. Unresolved contradiction candidates may be proposed by the agent; only a validated explicit relationship changes source metadata.

Deletion/forgetting first marks the canonical source unavailable and blocks retrieval in the same transaction, then purges its derived chunks, FTS entries, cached excerpts and permitted source copies through durable cleanup. Read handles recheck current grants/tombstones before returning text. Revert is a new active memory revision and triggers reindexing, not resurrection of an old index row without validation.

Context references retain an audit ID/digest where appropriate, not an undeletable plaintext copy of forgotten content. Explain that already delivered Telegram messages, provider requests, backups and an already-running model context are separate retention surfaces; removing an index entry cannot retract them. Pending unexecuted proposals depending on removed/revoked evidence require revalidation before execution. Preserve the existing vault's add-only logging rules; this product retention policy does not authorize rewriting vault history.

### 9.4 Search/read tools and runtime integration

Expose two logical read-only operations to a Kronbot:

```text
memory.search(query, filters?, limit?)
  → hit handles, titles, short excerpts, source/revision/date, warnings

memory.read(handles, surrounding_context?)
  → selected passages, bounded neighbouring context, exact citations
```

MCP is the proposed CLI integration, sharing the same core methods as local CLI/IPC. Each runtime adapter must actually configure and exercise the server; the existing stored `jobs.mcp` field is not sufficient. Map logical names to provider-supported tool names. A runtime that cannot expose the tools reports retrieval unavailable rather than claiming equivalent support.

The server derives bot ID, invocation ID and permitted scope from its execution-bound session, not a model-supplied `bot_id`. Handles bind document/chunk revision and are not filesystem paths or permission grants. Recheck authorization, deletion and source freshness at read time. Parameterize SQL, validate filters, and escape/parse the supported FTS query syntax; never let a tool supply raw SQL. The tools do not edit memory, mutate tasks, approve actions or retrieve credentials.

Search happens inside SQLite over permitted active chunks. Large candidate collections remain in the database; only returned excerpts/metadata enter model context. Start with ranked FTS5 results, deduplicate overlapping passages, and use stable ordering for reproducibility. FTS ranking measures lexical relevance, not truth or authority. Include separate correction/conflict metadata. Entity/project IDs and owner-confirmed aliases can constrain searches; do not silently equate footballs with baseballs.

### 9.5 Refined search and context limits

Refinement runs through the same selected agent CLI; no extra orchestrator model is introduced. A typical sequence is:

1. Scope to permitted project/source types and search the owner's exact entity/terms.
2. Inspect a few short hits. Narrow dates/source types, use a discovered precise term, or try a justified wording variant if evidence is weak.
3. Read the best passages and only the neighbouring context required to interpret them.
4. When the question concerns a current decision, look for an explicit correction/superseding decision; when historical, use the question date and applicable interval.
5. Answer with citations, or identify missing evidence/conflict. Ask before changing a substantive entity or premise in the question.

Proposed first defaults, enforced by a backend ledger tied to one invocation:

- At most three `memory.search` calls, with at most five hits and 800 returned tokens per call.
- At most four `memory.read` calls. All search/read replies combined, including excerpts, metadata, neighbouring passages and repeated text, share a 4,000-token returned-text allowance.
- Compute the allowance from remaining context after reserving owner constraints, core notes, current task, a bounded recent transcript and response/tool overhead. Lower the retrieval allowance if those consume the available model window; never drop mandatory constraints to fit search results.
- Count using the adapter's tokenizer where supported; otherwise use a documented conservative bound and label estimates. Apply limits before emitting tool text, reserve envelope overhead, and report remaining allowance, truncation and exhaustion explicitly.
- Cache duplicate search work locally, but do not treat re-emitted text as free context. Previously returned text remains in the current model conversation; another search cannot reclaim those tokens. Across new invocations, carry source references/summaries only as needed within the overall context budget, not the entire prior search transcript.

Searches can inspect more candidates internally without returning them. A broad query must not expand its output budget. Explicit user-authorized investigation can request a larger bounded allowance; the model cannot reset its own ledger by changing query text. On exhaustion, cite what was found and state the gap or ask a focused question. Do not treat no lexical match as proof the information never existed.

Use deterministic alias/term variants and filters first. Semantic embeddings/hybrid search are a later candidate for vocabulary mismatch, not a requirement or justification for switching databases. Adopt them only if a controlled comparison shows improved required-evidence coverage/answers under the same context budget with acceptable indexing, latency and dependency costs. Account for re-embedding on edits/deletion and model-version changes if that stage is chosen.

### 9.6 Observability and benchmark gates

Record query/filter revisions, calls, returned hit IDs/revisions, truncation, consumed/remaining retrieval allowance, index lag/errors, end-to-end latency and actual runtime usage where available. Distinguish cumulative input processed over repeated model turns from peak per-request input and unique retrieved passages. Report unavailable token measurements as unknown. Local context-reference records are for inspection; do not send raw full traces to Telegram automatically.

The 2026-11-18 pilot is an initial baseline, not validation of this new retrieval design:

| Pilot property | Observed result |
|---|---|
| Execution | Installed `kronloopctl`/`kronloop-run`, disposable Kronbots with Claude `claude-sonnet-5-5`, restricted Read/Glob/Grep over per-case history files. |
| Sample | 14 seeded cases: two per non-abstention question category, plus two unanswerable cases. Not the full 500. |
| Scoring | 13/14 (92.9%), official question-type rubrics with a nonstandard Claude Sonnet judge; not a comparable official leaderboard score. |
| Timing/context | Median answer 11.31 s; median peak request input 6,460 tokens; maximum 10,224. Input includes system/other context, not just retrieved text. |
| Concrete failure | Question asked about autographed footballs; the bot substituted baseballs and answered instead of abstaining/clarifying. |
| Limits | Empty initial core memory, no chronological consolidation, no FTS5/MCP retrieval, and no enforced retrieval-token budget. It does not prove memory maintenance works. |

Dataset: cleaned LongMemEval-S, SHA-256 `d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442`; selection seed `20261118`. Gold answers/annotations were withheld. All exposed session IDs were replaced by neutral aliases because original identifiers could reveal answer locations; earlier diagnostic results were excluded. [Pilot report and traces](/tmp/kronloop-longmemeval-dgflj8fk/REPORT.md) are temporary artifacts and may disappear during cleanup; the properties above retain the important protocol/limitations here.

Evaluation plan:

- Compare existing agentic file search, FTS5 search/read, and refined FTS5; test hybrid search only if lexical misses justify it. Hold answer model, instructions, dataset revision, available context and scoring setup fixed; report adapter/prompt differences rather than hiding them.
- Measure required-evidence recall (including **all** required sources for multi-session questions), answer correctness by category, abstention, peak/cumulative context, calls, latency and indexing cost. Citation overlap alone is not retrieval recall. Map actual returned passages to gold evidence; separately report `any` and `all` coverage. Abstention cases have no answer-location recall target and must be scored separately.
- Keep gold labels/answer references outside the runtime's visible scope, use opaque session IDs, and isolate each case's bot/history/state. Judge only after predictions are frozen. Keep a held-out set separate from tuning and the 14 development pilot cases; record dataset/sample selection and tool budgets.
- Run deterministic fixtures for updates, deletions, permissions, reverts, budget enforcement and crash recovery before quality evaluation. Add the football/baseball premise substitution as an explicit abstention/clarification regression case.
- Before calling the retrieval feature validated, obtain a paired baseline/candidate report on an agreed evaluation set showing no unexplained correctness regression, measured context use within its configured bounds, and useful evidence coverage. Choose the quality threshold and resource budget in implementation planning; do not infer statistical confidence from 14 cases or pick a target after seeing candidate scores.
- A full official-comparable result requires the full 500-case protocol, identified answer model, standard judge/settings and clearly stated deviations. Full model runs and API judge spending require their own agreed quota/cost scope; this spec authorizes neither automatically.

## 10. Workstream D: change-aware checks

Opt-in preflight runs a cheap deterministic probe before spawning an agent for eligible scheduled jobs. First probe is a bounded file/directory fingerprint over explicitly configured roots, sorted paths, exclusions, content digests and a probe/schema version. No arbitrary user/model-provided shell probe in first delivery. A later connector can expose a stable upstream version marker.

Compare `(probe identity, current fingerprint, relevant job/bot config revision)` with the last successfully handled baseline. Freeze the probed input snapshot for the attempt or recheck after execution; if inputs change during processing, do not mark the newer fingerprint handled.

- First run executes. Unchanged inputs after verified successful handling yield `skipped_unchanged`, no CLI invocation, usage charge or noisy notification.
- Failed, cancelled, incomplete or uncertain work never advances the baseline. Pending review/approval holds the corresponding fingerprint in flight and suppresses duplicate tasks for that version; it is not marked successfully handled yet.
- Advance only when task completion/review acceptance and required actions are verified. Legacy exit-status-based success may be supported explicitly as a weaker mode, clearly labelled.
- Probe failure is `probe_failed` with a useful error, not unchanged or implicit success. Default is no model invocation for that fire; next fire retries the probe. Manual forced runs can bypass the probe explicitly.
- A run records the fingerprint it actually handled; retries of the same successful version cannot create duplicate tasks. Source/config changes during a pending task create a distinct queued version or visible supersession, not mutation of the active task.
- Exclude reminders, digests and deadline-based checks by default: unchanged input can become actionable with time. A configured maximum silence/forced-run interval handles time sensitivity explicitly.
- Bound roots, file count, bytes and duration; avoid secret directories and never log file contents as fingerprints.

This improves the existing “exit if inbox empty” workflow by avoiding CLI startup itself. It does not create another inbox processor or migrate the existing automation fleet.

## 11. Proposed persistence and migrations

This is a logical schema, not executable migration SQL. Assign migration numbers after checking all branches. Use UUIDs, UTC millisecond timestamps, foreign keys, state CHECKs, indexes and transactions consistent with the current repository.

| Record | Required fields / constraints |
|---|---|
| `connections` | ID, provider, status, secret reference, owner principal, private chat ID, binding revision, last heartbeat/error; no token value. |
| `connection_cursors` | Connection FK, next update offset, poll owner/lease; one active poller. |
| `channel_inbox` | Connection/update unique key, received time, authenticated identity, supported payload/disposition, processing state, correlation IDs. |
| `conversations` | ID, bot FK, connection/chat binding, title, runtime/config snapshot, optional runtime session handle, archive state. |
| `conversation_messages` | ID, conversation, role, immutable content, owner-source identity, reply/task/turn reference, created time; revisions are new records. |
| `chat_turns` | ID, conversation, source message unique reference, state, run ID, context/config revision; ordered claims per conversation. |
| `tasks` | ID, bot, origin conversation/message or job occurrence, instruction revision, completion contract, state, latest attempt, blocker/version, timestamps. |
| `task_revisions` | Task, version, owner instruction source IDs, constraints/completion contract; immutable per version. |
| `task_attempts` | ID, task/revision, run ID, state, lease owner/expiry, process identity, outcome/evidence/error; at most one active per task. |
| `artifacts` | ID, task/attempt, validated relative path/output root, digest/type/size, created time; local access controlled. |
| `approval_requests` | Exact typed payload, digest/schema, owner/task revision/config/account binding, expiry, state, decision evidence and execution identity. |
| `action_executions` | Approval unique reference, idempotency/reconciliation keys, claim state, external receipt, uncertainty details. |
| `channel_outbox` | Unique logical intent, connection/destination, immutable content or approved artifact version, state/attempts, returned message ID/uncertainty. |
| `channel_message_refs` | Unique connection/chat/message ID → conversation/task/question/approval/version for stable reply routing. |
| `memory_documents` | Bot/scope, source type/ID, current source revision/hash, indexed revision, chunker/index generation, dirty/error/deleted state. Unique source identity per scope. |
| `memory_chunks` | Document + immutable revision, ordinal, source range, text hash, bounded text, neighbour links; only synchronized active revisions retrievable. |
| `memory_fts` | FTS5 projection of chunk search text; row association maintained transactionally with chunks, filtered through current source grants/revisions/tombstones. |
| `memory_index_jobs` | Unique source/revision update intent, target generation, claim/retry/error state; stale jobs cannot publish over newer source revisions. |
| `memory_source_links` | Explicit supersedes/corrects/conflicts relationship with source revisions, owner evidence and applicable dates; not an inferred truth score. |
| `memory_source_grants` | Explicit bot/project-source authorization, grant revision and revocation; no implicit cross-bot conversation sharing. |
| `memory_retrieval_sessions` | Invocation-bound principal/scope, search/read counts, configured/remaining returned-text budget, token-count method and expiry. |
| `context_references` | Invocation/run, query/filter revision, returned chunk/source revision/digest, excerpt range, order and counted size; no permanent plaintext copy required. |
| `job_preflight` / `preflight_results` | Probe configuration/revision, observed version, in-flight task, last handled baseline, explicit skip/error. |

Extend `runs` to support a nullable `job_id` and `chat`/`task` triggers with origin constraints. Each run must have exactly one origin: legacy job, chat turn, or task attempt; a scheduled task run links to its attempt, which links to its source job. Rebuild affected SQLite CHECK constraints carefully and preserve existing history/indexes/foreign keys. Resolve circular references through insert order/nullable run links and transactional association, not disabled foreign keys.

Add a first-class run disposition for `executed`, `skipped_unchanged`, `deferred_bot_busy`, `probe_failed` and `interrupted`, separate from CLI exit status/task outcome. Skips/deferrals have no invented successful exit code or token count. Update filtering, counters, post-run hooks and one-shot scheduling logic accordingly. Legacy executed runs retain their existing meaning.

Audit accepted task/revision, pairing/revocation, routing, claim/deferral, approval/decision/execution, memory change/revert and preflight outcomes with principal and correlation IDs. Keep credential values and raw Telegram token-bearing URLs out of errors/logs. Full chat text belongs in the local transcript, not repeated audit payloads. Provide explicit retention/export/delete controls; restoring a backup must not silently reactivate stale connections or approvals. After restore require reconnect/reconciliation and mark in-flight work uncertain.

## 12. CLI, desktop and operational surface

Proposed CLI contract (names may be aligned with existing singular/plural conventions during planning):

```text
kronloopctl connections list|show|disable|disconnect
kronloopctl connections telegram pair|status
kronloopctl gateway status|start|stop
kronloopctl conversations list|show|new
kronloopctl chat <bot> --message-file <path> [--conversation <id>]
kronloopctl tasks create|list|show|revise|resume|cancel|accept
kronloopctl approvals list|show|approve|reject
kronloopctl memory search|read --bot <slug>
kronloopctl memory index status|rebuild --bot <slug>
kronloopctl job ... --preflight-config <path>
```

Pass messages/secret values using files/stdin or structured IPC, never shell-interpolated commands. Approve requires an ID plus the displayed payload digest/version; Telegram callbacks carry a scoped token referencing the same operation. Tauri calls these core services directly; it does not shell out to control commands.

Desktop requirements are functional, not a new visual design: show connection/gateway health, bot conversations, task outcomes, pending approvals, memory revisions and explicit skip/defer states in the existing navigation idiom. CLI parity is required. A task result must identify bot, task, verification/review state and what the owner can do next. Sensitive local logs/artifacts are not uploaded wholesale to Telegram.

Host offline/asleep means no execution until it returns. First delivery does not wake the host, change bedtime timers or migrate credentials. Gateway health includes connection state, last successful poll, queue depth, oldest task, worker/runtime readiness, locked/unavailable secret backend, pending approvals, delivery uncertainty and memory index lag/errors. Show source citations, index freshness and retrieval-budget exhaustion where they affect an answer. Measure model usage only when the adapter reports it; unknown usage is not zero.

## 13. Delivery sequence and acceptance gates

| Phase | Deliverable | Gate |
|---|---|---|
| P0 | Bot lock participation, run dispositions, origin-capable runs, durable task/conversation skeleton | Existing jobs still work; same-bot concurrency and migration fixtures pass. |
| P0.1 | Source revisions, durable index-update intents and SQLite FTS5 projection | Edit/revert/delete/recovery fixtures show no stale or unauthorized source text; canonical records remain authoritative. |
| P1 | Local CLI chat/tasks through normalized runtime adapters | Chat and task context survive restart; no dependence on GUI or a second model. |
| P1.1 | Execution-bound memory search/read tools, refinement and enforced budgets | Each enabled runtime exercises real tools; paired retrieval evaluation meets the agreed quality/context criteria in §9.6. |
| P2 | Paired Telegram gateway, inbox/outbox and routing | Phone selects bot, chats, assigns task, gets result/status and cancels; unauthorized traffic never invokes a model. |
| P3 | Durable proposal/approval ledger and narrow Telegram executor | Stale/duplicate/edited approvals cannot execute; uncertain execution is visible and not replayed. |
| P4 | Opt-in change preflight and completed outcome verification | Unchanged skips cost no invocation; failed/incomplete versions remain eligible. |
| Later | Browser connection profiles, additional owned app executors, richer desktop chat | Separate concrete use case, design and approval. |

This sequence delivers phone access before a broad integration catalog. P1.1 depends on P0.1 and P1; a basic Telegram transport demo can proceed after P1, but do not advertise searchable historical memory until P1.1 passes. Each phase requires an implementation plan and review before changes. Do not merge, tag, install a package, enable a service, pair a live bot or send test messages as part of writing this spec.

Required acceptance cases before feature release:

1. Owner selects two different bots in sequence; unthreaded messages go to the selected one, while replies to prior results reach their original task/bot.
2. Duplicate update delivery/restart creates one turn/task, one decision and no duplicate model execution. Cursor advancement never discards unpersisted messages.
3. Queued task survives gateway/GUI restart; acknowledgement means saved. Host offline for more than Telegram retention is described honestly.
4. CLI exits 0 without its required artifact → incomplete/failed verification, never completed. Subjective draft → needs review. Partial output on failure remains visible.
5. Two jobs/turns sharing a memory-enabled bot cannot overlap writes. Manual GUI/CLI edit and revert participate. Other bots remain independent.
6. Contending scheduled one-shot stays eligible; recurring deferral appears visibly without reporting success. No lock is held while awaiting owner input.
7. Owner edits proposal A to B, then taps A's button → refused. Wrong sender/chat, expired binding, replayed code/button and duplicate callbacks cannot authorize execution.
8. Crash during action dispatch → uncertain unless reconciliation proves outcome. Duplicate notifications or failed delivery cannot execute the action twice.
9. Cancellation stops owned processes/descendants or reports uncertainty; completing work cannot be retrospectively labelled cancelled.
10. Probe sees unchanged successfully handled version → zero CLI spawns. Failure, review pending, approval pending, concurrent input mutation and configuration change each preserve the correct baseline.
11. Claude/Codex/Gemini adapters expose supported capabilities and readable unsupported paths. No missing feature is bypassed with unrestricted execution.
12. New gateway-invoked child environment excludes transport credentials and unrelated secrets. Shared-user limitations are documented; no universal side-effect interception claim is made.
13. Bot deleted, runtime auth expired, keyring locked, DB unavailable, queue full and Telegram rate-limited each have bounded recovery and a visible truthful state.
14. Existing plain jobs, run history, secret injection behavior and OS scheduling pass regression checks without enabling this feature.
15. Edit, explicit correction, revert, deletion and grant revocation invalidate the correct indexed revisions. A crash between markdown write and database update is repaired through the dirty-source intent; old indexing jobs cannot republish removed/changed content.
16. Search/read tools derive scope from the invocation, reject stale handles/path traversal/raw SQL, and return neither another bot's private history nor revoked/forgotten text. Each enabled runtime proves real tool integration rather than relying on a stored MCP field.
17. Three searches/four reads or the configured token allowance are enforced across refinements and repeated requests. Oversized passages are bounded before delivery, mandatory owner constraints remain available, and exhaustion is visible rather than silently expanding context.
18. A changed-knowledge fixture retrieves the applicable correction and its source; unresolved contradictions stay explicit. An entity mismatch such as football/baseball produces an abstention or clarification, not a fabricated substitution.
19. Restart/rebuild/failed indexing surfaces freshness accurately and needs no model call. A paired, leakage-controlled retrieval report records all-required-evidence coverage, answer correctness/abstention, calls, latency and context separately; a tiny pilot is not presented as a full benchmark score.

Use temporary databases, synthetic workers, fake Telegram HTTP responses, injected crashes and fake clocks. Real Telegram tests are optional and require explicit authorization of the dedicated token/chat and test content; real provider/model calls are not needed for deterministic acceptance. Do not send a message merely to validate this document.

## 14. Remaining review choices

These choices do not block the draft and are not silently user-approved:

- Default queue/attempt limits, approval expiry and retention settings.
- Whether P3's first user-visible approval exercise is publishing a draft back to the owner chat or a fully specified schedule change.
- Linux headless credential strategy and whether a separately protected gateway principal is needed before additional action adapters.
- Which real recurring task will prove value; nominate one before production deployment.
- Whether a dedicated richer desktop chat surface follows Telegram or ships alongside it.
- Initial source/chunk limits, tokenizer fallback, retrieval-budget defaults and numerical quality thresholds for the paired evaluation; §9 supplies bounded proposals, not measured production guarantees.
- Which project sources may be explicitly shared among bots, and the retention/forgetting policy for those sources and externally delivered copies.

Browser support is explicitly deferred, not forgotten. Existing legacy runtime access remains as configured; a future approved executor must not claim to constrain unrelated unrestricted tools.

## 15. Nod references, Telegram references and reuse

Inspection source: Nod `71b98cd490a281c4ed81cdd9d908a699d74e7866`. Adapt mechanisms to Kronloop rather than importing its Node/Pi/Postgres/pg-boss/Composio architecture.

- [Task state and completion conditions](https://github.com/n8n-io/nod/blob/71b98cd490a281c4ed81cdd9d908a699d74e7866/src/server/tasks.ts#L720-L738).
- [Approval question/session binding](https://github.com/n8n-io/nod/blob/71b98cd490a281c4ed81cdd9d908a699d74e7866/src/server/approvals.ts#L81-L91), [execution claim](https://github.com/n8n-io/nod/blob/71b98cd490a281c4ed81cdd9d908a699d74e7866/src/server/approvals.ts#L727-L765), [uncertainty after restart](https://github.com/n8n-io/nod/blob/71b98cd490a281c4ed81cdd9d908a699d74e7866/src/server/approvals.ts#L308-L310).
- [Change-aware schedule handling](https://github.com/n8n-io/nod/blob/71b98cd490a281c4ed81cdd9d908a699d74e7866/src/server/schedules.ts#L437-L488).
- [Channel routing](https://github.com/n8n-io/nod/blob/71b98cd490a281c4ed81cdd9d908a699d74e7866/src/server/channels.ts#L553-L578).
- [Owner-derived memory learning](https://github.com/n8n-io/nod/blob/71b98cd490a281c4ed81cdd9d908a699d74e7866/src/server/memory-learning.ts#L23-L26); inspiration for provenance, not authorization to replace Kronbot's free-edit memory policy.
- [Nod LICENSE](https://github.com/n8n-io/nod/blob/71b98cd490a281c4ed81cdd9d908a699d74e7866/LICENSE) and [NOTICE](https://github.com/n8n-io/nod/blob/71b98cd490a281c4ed81cdd9d908a699d74e7866/NOTICE). Main code is Apache-2.0; bundled components have additional terms. Any actual copied code must retain required license/notices and identify modifications; inspect each dependency/asset separately. No Nod code or assets were copied into implementation by writing this spec.
- **T1:** [Telegram getting updates](https://core.telegram.org/bots/api#getting-updates), [getUpdates cursor semantics](https://core.telegram.org/bots/api#getupdates).
- **T2:** [Telegram sendMessage](https://core.telegram.org/bots/api#sendmessage), [ResponseParameters / retry_after](https://core.telegram.org/bots/api#responseparameters).
- **T3:** [InlineKeyboardButton](https://core.telegram.org/bots/api#inlinekeyboardbutton), [CallbackQuery](https://core.telegram.org/bots/api#callbackquery), [answerCallbackQuery](https://core.telegram.org/bots/api#answercallbackquery).

Telegram references were checked on 2026-11-17. Recheck limits/capabilities during implementation. Acceptance requirements in this document are proposals for Kronloop, not claims that Telegram or Nod supplies those guarantees automatically.

Memory retrieval references added 2026-11-18: [SQLite FTS5](https://www.sqlite.org/fts5.html) (full-text ranking/snippets and index-content synchronization considerations), [official LongMemEval repository and dataset/evaluation protocol](https://github.com/xiaowu0162/LongMemEval), and the [local pilot report](/tmp/kronloop-longmemeval-dgflj8fk/REPORT.md). The FigCraft diagram in `docs/diagrams/kronbot-memory-architecture.figcraft` is an overview of the source/index/request flow; this specification defines the maintenance, search and failure semantics missing from that overview.
