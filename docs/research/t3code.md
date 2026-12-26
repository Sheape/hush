# T3 Code: what hush should learn from it

Source: `pingdotgg/t3code` (MIT), upstream `main` at `182530cb54` (2026-12-24). All paths are relative to that tree. "Baseline" means `be5b14d842` (2026-11-25), the older checkout this research started from; upstream has moved 9,524 commits since, so expect line numbers to drift. Everything here comes from reading source, docs and git history. Nothing was built or run.

Path shorthand: `srv/` = `apps/server/src/`, `v2/` = `apps/server/src/orchestration-v2/`, `web/` = `apps/web/src/`, `core/` = `packages/provider-core/src/server/`.

Contents: 1 Usage limits · 2 Token usage and cost · 3 Domain model · 4 Server ownership and sync · 5 Subagents and MCP · 6 Remote · 7 Resource telemetry · 8 UX · 9 Recurring bugs · 10 Recommendations

## 1. Usage limits

"Limits" (how much of a subscription window is left) and "usage" (tokens and estimated dollars) are separate systems in T3 and share almost no code. Limits come from asking the provider. Usage comes from reading transcripts on disk (section 2).

### 1.1 The model

`packages/contracts/src/providerUsageLimits.ts`:

```
Window   { id, kind: session|weekly|monthly|other, label, usedPercent 0-100,
           resetsAt?, windowDurationMins?, modelIds?, providerIds?, overageAllowed? }
Limits   { checkedAt, windows[], zeroSpendCap?, resetCredits?, externalUsage?,
           credentialFingerprint?, needsUsageAccess?,
           unavailable? { reason: unsupported|probeFailed, message? } }
Update   { windows[] }            // partial, merged into Limits by window id
```

Three choices matter:

- **Window ids are stable per provider.** A sparse live update can therefore be merged into the last full reading.
- **`unsupported` and `probeFailed` differ.** `unsupported` (API key account, old CLI) clears the bars. `probeFailed` keeps the last good bars.
- **Everything is stored as percent used.** "Percent left" is only a display setting.

Email, plan label and workspace id live on the provider's auth snapshot, not on the limits object.

### 1.2 How each provider is read

| Provider | Method | Reads the harness's stored tokens? |
|---|---|---|
| **Claude**, full reading | Starts the CLI through the Agent SDK with a prompt generator that never yields, so no API turn happens. Waits for `initializationResult()`, then sends the `get_usage` control request (`q.usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET({skipBehaviors: true})`), hooks disabled. `srv/provider/ClaudeProvider.ts:595-760`, `claudeUsageLimits.ts` | **No.** The CLI uses its own login |
| **Claude**, live | `rate_limit_event` messages in the normal turn stream. `v2/Adapters/ClaudeAdapter.ts` (`claudeRateLimitEventToUpdate`) | **No** |
| **Claude**, reset credits | Reads `claudeAiOauth.accessToken` from `<configDir>/.credentials.json`, then calls `api.anthropic.com/api/oauth/usage` with a `claude-cli` user agent and an OAuth beta header; redeems with a POST to `/api/organizations/{org}/reset_rate_limits`. Skipped on macOS. `srv/provider/claudeResetCredits.ts` | **YES. Do not copy** |
| **Codex**, full reading | app-server JSON-RPC: `account/read`, `config/read`, `account/rateLimits/read`. `srv/provider/CodexProvider.ts:780-1155`, `codexUsageLimits.ts` | **No** |
| **Codex**, live | `account/rateLimits/updated` notification on the running app-server | **No** |
| **Codex**, reset credits | `account/rateLimitResetCredit/consume` on the app-server | **No** |
| **Antigravity** | `agy --log-file <f> usage --json` (needs agy 1.5.22 or later, 30 s timeout). T3 runs it in a temporary HOME, into which it **copies the OAuth token file** of the Antigravity profile it manages. It also hashes the token file and reads `id_token_email` from it. `srv/provider/antigravityUsageLimits.ts` | **YES (copies and parses the token file).** The command itself does not require it, see below |
| Cursor | Cursor dashboard HTTP API with `CURSOR_AUTH_TOKEN`, or a token exchanged from `CURSOR_API_KEY`. `packages/provider-cursor/src/server/usageLimits.ts` | Env or sign-in token |
| OpenCode | Reads the Go key from OpenCode's `auth.json` or SQLite, calls `opencode.ai/zen/go/v1/usage`. `packages/provider-opencode/src/server/usageLimits.ts` | **YES** |
| Copilot | SDK RPC `account.getQuota` | No |
| Hubs | CLIProxyAPI management API, or a user-defined HTTP JSON quota source. `srv/usage/UsageLimitSources.ts`, `cliproxyApi.ts` | Key supplied by the user |

T3 puts token-reading methods behind a per-instance "usage access" consent (`usageAccess`, `packages/contracts/src/providerInstance.ts:85`), asked the first time Usage opens.

**For hush, all three harnesses have a path that never touches a token:**

- **Claude:** `get_usage` control request plus `rate_limit_event`. Give up reset credits, or link to the web page.
- **Codex:** `account/rateLimits/read` plus the live notification.
- **Antigravity:** run `agy usage --json` in the real HOME. T3 copies the token only because its sessions use a separate profile with file-based tokens, and a missing token there must not fall through to the user's Keychain login (`antigravityUsageLimits.ts:195-197`). hush wraps the user's own login, so falling through is the desired result. agy 1.6.4 on this machine lists `usage --json`; the call itself was not run. The JSON has no account identity, so hush will not know the email unless agy reports it elsewhere. T3 scrapes it from the CLI's log, which is fragile.

T3 used to call Google's internal quota APIs directly and removed that (#43026), replacing it with `agy usage` (#47750). It is a useful precedent for not calling private endpoints.

### 1.3 Normalising: traps per provider

**Claude**

- `five_hour` becomes Session (300 min), `seven_day` becomes Weekly (10,080 min). `model_scoped[]` rows become extra weekly rows with id `seven_day_<token>`.
- **The two sources use different units.** Live events: `utilization` 0-1, `resetsAt` in epoch seconds. `get_usage`: 0-100 and ISO strings. Convert at the edge and test both.
- The live type `seven_day_overage_included` carries no model name, so T3 drops it until a full reading has named that window.
- API key accounts report `rate_limits_available=false`. Treat it as `unsupported`, not as an error.
- Extra usage is a money cap (`spend` in minor units, or `extra_usage`). An enabled cap of 0 needs its own flag (`zeroSpendCap`), otherwise it divides by zero or shows 0 % used.
- The SDK method name says it will change. Isolate it and degrade to `probeFailed`.

**Codex**

- **`primary` and `secondary` are positions, not kinds.** Classify by `windowDurationMins` (30 days or more is monthly, 7 days or more is weekly, otherwise session). Free and Go plans put a monthly window in `primary`.
- Ignore snapshots whose `limitId` is not `codex`; prefer `rateLimitsByLimitId.codex`.
- Notifications are partial. An omitted field means "unchanged", not "zero" (`mergeCodexRateLimits`).
- Token ticks repeat limits cached by the session, which can be older than your last full reading or older than a reset. T3 applies only windows whose value changed.
- An app-server that survives a login switch keeps reporting the old account (`isUsageLoginCurrent`).
- `individualLimit` is a monthly credit cap, separate from plan windows; mixing them was a bug (#46206).
- Some failures only give text such as "Try again at 3:37 PM." T3 parses it in the local time zone and adds one minute (`codexMessageResetAt`).

**Antigravity**

- Two groups are metered separately, Gemini and "Claude and GPT" (bucket ids starting `3p-`), each with `5h` and `weekly` buckets. A thread's limit depends on its model.
- `usedPercent = (1 - remaining_fraction) * 100`.
- An untouched bucket reports the Unix epoch as its reset time. That means the window has not started, not that it reset in 1970.

### 1.4 Refresh

`core/managedProvider.ts`, `core/usageLimits.ts`, `srv/provider/ProviderRegistry.ts:1683-1810`, `packages/client-runtime/src/state/usage.ts`:

1. **Startup** reading once the server is ready.
2. **Interval** of 5 minutes by default, only while a client holds an activity lease (45 s, `srv/background/BackgroundPolicy.ts`). A failure retries after 30 s.
3. **Live** updates from running turns.
4. **Opening the Limits page**, throttled to once per 5 minutes per environment.
5. **Manual** refresh passes `fresh: true` and runs after a pending automatic one instead of joining it.
6. **Auth change** (Codex auth file watch).

Healthy Codex is deliberately not on the interval, because each check starts an app-server (`shouldRefreshCodexProviderOnInterval`).

Ordering rules worth copying (`resolveUsageLimitsAfterProbe`):

- A reading does not overwrite a window that a live event updated **after the reading began**.
- A live update that omits `resetsAt` or the duration keeps the old one.
- An unchanged result publishes nothing.
- A failed reading keeps the last good bars.
- If the account (email or workspace) changed while a reading ran, discard the reading.

### 1.5 Stale data: the gap in T3

`checkedAt` is recorded and sent to clients, but **no web or mobile limits component shows it** (checked by grep). Only `t3 usage limits` in the CLI prints it. As a result:

- Bars that failed to refresh for hours look current in the web app. Mobile shows a refresh-failed flag.
- A window whose reset time has passed shows "resets now" with the old percent still filled.
- Limits are not saved across a server restart. `srv/provider/providerStatusCache.ts` restores auth, version and models only, so bars are missing until the first reading.

hush can do better cheaply: store the last reading, show "checked 4 min ago", grey out old readings, and once `resetsAt` passes, show the window as reset and unconfirmed until the next reading.

### 1.6 Several accounts and machines

`packages/shared/src/usageLimits.ts`:

- Account key is `driver:email` (lowercased) plus `:workspaceId` when known, or a credential fingerprint, or `environmentId:instanceId` as a last resort. If an email is known to have several workspaces and one report lacks the id, it is not merged.
- For one account seen from several machines, windows come from the report with the newest `checkedAt`. Plan and credits are picked separately, because the newest report may lack them. **Never add percentages of the same account.**
- Different accounts of one provider form a pool: an average weighted by plan size (Codex Plus 1, Pro 5 or 20; Claude Pro 1, Max 5 or 20). If any plan is unknown, all weights are equal.
- A spent weekly window makes the session window show as fully used, because the session cannot be used either.
- `exhaustedUsageWindow` is model-aware: a scoped window blocks only its model.

Adding "available quota by account" was tried and reverted (#54605, #55810).

### 1.7 Display

- **Usage page** (`mod+u`), tabs Cost, Tokens, Limits (keys `c`, `t`, `l`). One section per provider, one card per window. `web/components/usage/UsageLimitsPooled.tsx` splits the bar by account and shows a hatch for what a coming reset restores and a tick for even pace. A popover gives plan, email (hidden until clicked), machines signed in, percent left, and reset time both absolute and relative.
- **Window row** (`UsageLimits.tsx`, `WindowBar`): label, "62% left", bar, pace icon, "resets in 2h 5m". Used or left is a setting (`usageLimitsShowUsed`).
- **Pace:** `elapsed = (length - (resetsAt - now)) / length`. Used minus elapsed above 5 points is "ahead of pace", below -5 "under". This is the most useful number on the page, since it answers "will I run out?"
- **Next to the thread** (`web/components/chat/ThreadDetailsUsage.tsx`): only the windows that apply to this thread's account and model, plus context window use. Warning at 20 % left or ahead of pace, error at 10 % left. Collapsible since #55118.
- **`/usage-limits`** in the composer opens a local banner and costs no agent turn (`useUsageLimitsPanel.ts`).
- **Plain words:** "This account has no subscription limits.", "Could not read limits.", "Allow usage access to show this agent's limits."
- Small fixes to pre-empt: "resets in 0m" in the last minute (#53822) and rounding that made bars flip by a percent between refreshes (#42416).

### 1.8 When a limit is hit

`v2/usageLimitRecovery.ts`, `UsageLimitRecoveryWorker.ts`, `web/components/chat/UsageLimitRecoveryBanner.tsx`:

- A run that fails with class `usage_limit` stores the reset time. The thread shows "Usage limit reached · Resets …" with **Resume at reset** and **Snooze until reset**.
- A server sweep sends "Continue where you left off." with a deterministic command id (`limit-resume:thread:run:reset:request`), so it cannot be sent twice.
- It will not arm if the reset is not later than the failure (this stops a retry loop) or is more than 24 h overdue, and it skips archived threads and threads waiting for an answer. If several windows are exhausted, it waits for all of them.
- An overloaded service is not a usage limit. Confusing them was a bug (#65001).

### 1.9 New since the baseline

`agy usage` (`antigravityUsageLimits.ts` is a new file), `overageAllowed`, `needsUsageAccess`, per-window update times, interval refresh policy, `t3 usage` CLI, and collapsible limits in thread details.

## 2. Token usage and cost

Files: `srv/usage/{UsageService,usageTranscriptReader,usageAggregation,usagePricing,usageScanCache}.ts`, `srv/provider/Drivers/{claudeUsage,codexUsage,antigravityUsageReader}.ts`, `docs/user/usage.md`.

**Source of truth is the harness's own files, not T3's event log**, so work done outside T3 counts too. Claude: `~/.claude/projects/**/*.jsonl`. Codex: rollout files, including archived and zstd-compressed ones. Antigravity: its SQLite conversation stores, opened read-only.

A record is `{provider, timestamp, model, sessionId, totals {uncachedInput, cachedInput, cacheCreation, output, reasoning}, reportedCostUsd?, speed, dedupeKey}`.

### 2.1 Double counting

**Claude** (per-message figures)

- Claude Code writes one line **per content block**, each repeating the message's usage. Deduplicate on `message.id:requestId`.
- Subagent lines can progress from stream-start numbers to final ones, so neither "first wins" nor "sum" works. Take the **maximum per token channel** per key (`mergeUsageCopies`).
- Resumed and forked sessions copy old lines into new files, so deduplicate **across files**, not only within one.
- Advisor calls run on another model and appear only in `usage.iterations`; each is a separate record.
- Skip model `<synthetic>`, which never reached the API.
- One-hour cache writes (`cache_creation.ephemeral_1h_input_tokens`) have their own price.

**Codex** (cumulative counters; the hardest part, about 300 lines of state machine)

- `token_count` events carry both `last_token_usage` (delta) and `total_token_usage` (cumulative), and Codex re-emits them. An event whose cumulative equals the previous one is a repeat.
- Bill `last` only when `cumulative - previous == last`. If it does not reconcile, count it as malformed rather than guess.
- **Counters restart** when a session resumes in a new process (`cumulative == last`), and can go backwards after a resume or compaction.
- **Forks and subagents copy the parent's history** into their own file with new timestamps, in a burst with gaps of 0-40 ms. T3 skips usage until the first gap of 1 s or more (`FORK_COPY_MAX_GAP_MS`) but still uses the copied counters as the child's baseline.
- Zero-component snapshots describe context size after compaction, not spending.
- Newer CLIs write `token_usage_record` with a `response_id`. When present it is authoritative: dedupe on session + response id and ignore the snapshots.
- `input_tokens` **includes** cached tokens; subtract them. Claude's does not. `reasoning_output_tokens` is already inside `output_tokens`; never add it.
- Model and service tier are not on the usage event. Carry them forward from the last `turn_context` and `thread_settings_applied`.

**Antigravity:** retries can use a different model from their enclosing step, and model names need a learned id-to-name map.

### 2.2 Pricing

- LiteLLM's `model_prices_and_context_window.json` from GitHub, cached 24 h. An unknown model triggers an early refetch, once per model.
- A cost reported by the provider beats the estimate; a user override beats both.
- Unpriced models are counted as **unpriced records and tokens**, never as $0. Unknown cache savings are likewise shown as unknown.
- Details that bit T3: context tiers apply per request rather than per turn, fast and priority tiers cost more, reseller entries carry markups, `alias_of` chains can loop, negative reported costs exist.
- The UI says these are API-equivalent estimates, not what a subscriber pays.

### 2.3 Scan mechanics

- A cold scan is about 1.4 GB in 1,500 files (`usageTranscriptReader.ts:2`). T3 filters lines by byte search for `"usage"` before parsing JSON.
- It resumes a file from an offset only if the file **strictly grew**, has the same device and inode, and a hash guard before the offset matches. The unfinished last line is reread next time.
- A failed read is not an empty file; caching it as empty silently drops usage.
- Keep saved records of deleted transcripts: Claude Code cleans up after 30 days by default, and T3 retains 92.
- Day buckets need the user's time zone, including days with a DST change.

## 3. Domain model

`packages/contracts/src/orchestrationV2.ts` (5,514 lines), `docs/internals/{00_glossary,01_architecture,03_providers}.md`.

| Entity | Meaning |
|---|---|
| Project | A folder on one environment |
| AppThread | A conversation the app owns, about 45 fields |
| Run | One user-visible turn: `preparing, queued, starting, running, waiting, completed, interrupted, failed, cancelled, rolled_back` |
| RunAttempt | One try at a run: initial, steering restart, retry, provider recovery |
| ProviderSession | A live process or connection |
| ProviderThread | The harness's own conversation, with its native id |
| ProviderTurn | One native turn, with token usage |
| TurnItem | One transcript row |
| ExecutionNode | Execution tree node |
| Subagent | Native or app-owned child work |
| RuntimeRequest | Pending approval or question; `responseCapability: live, message, not_resumable` |
| Checkpoint | Git snapshot for diff and rewind |
| ContextHandoff / Transfer | Moving context between providers or threads |

**Normalisation.** Each adapter turns native events into upserts of whole entities (`turn-item.updated` and similar) keyed by app-generated ids. Native ids are kept as `ProviderRef {driver, nativeId, strength: strong|weak|none}`. Item kinds include user and assistant message, reasoning, plan, to-do list, command, file change, search, approval, question, compaction, subagent, error, and a generic `dynamic_tool` for anything unknown. Rules worth keeping:

- App ids are primary; native ids are references, and some are unreliable.
- Features depend on **capabilities the adapter declares**, never on provider names.
- Do not emulate a permission mode the harness lacks.
- "Default model" is a sentinel, not a model id.
- Failures get a class: `usage_limit, provider_error, transport_error, permission_error, validation_error, unknown`.
- Live command output does **not** go through entity updates. It streams through `v2/CommandOutputHub.ts`, only to clients with that row open. Otherwise one noisy command floods the store.

**Essential for one person:** Project, Thread, Turn, Item, Session, native thread id, Request, Subagent, queued messages.

**Accidental:**

- ExecutionNode mostly repeats items; T3 now deletes finished nodes for that reason.
- RunAttempt and ProviderTurn can collapse into fields on Turn.
- Handoffs, transfers, peers, guest links, workflows, thread groups, cloud relay, V1 import.
- Forward-compatible schemas for old clients. hush ships daemon and app together, so a version check is enough.

Size is the warning: `v2/Orchestrator.ts` 21,670 lines, `ClaudeAdapter.ts` 19,627, `CodexAdapter.ts` 11,903, `ProviderSessionManager.ts` 4,653. The orchestrator is accidental size. The adapters mostly are not: they encode what each harness really does.

## 4. Server ownership, persistence, sync

### 4.1 Write path

Command → `Orchestrator` (serial, no I/O) → `v2/EventSink.ts` commits events, projections, the command receipt and outbox effects in **one SQLite transaction** → publish → `v2/EffectWorker.ts` performs effects and feeds results back as commands.

- A command ack means "intent saved", not "done".
- Receipts keyed by command id make client retries harmless.
- Effects run in lanes by kind, so a hung provider call cannot block Stop.
- Many writes are conditional (`writeIfUnchanged`, `writeIfOwner`), so late events cannot revive a finished turn.
- Provider events are batched: 64 events, 1 MiB or 100 ms (`ProviderCommitBatch.ts`). Live client events coalesce at 50 ms.

Schema: `orchestration_v2_events(sequence, event_id, command_id, thread_id, run_id, …, payload_json)`, `_command_receipts`, `_effect_outbox`, and about 16 `_projection_*` tables. WAL mode, more than 168 migrations.

**It is event-sourced in name only.** The log keeps **one day** (`ProjectionMaintenance.ts:71`) and projections cannot be rebuilt from it. The log is a replay buffer for reconnecting clients; the tables are the truth. hush should start there.

### 4.2 Client sync

- Two streams: a **shell** (sidebar rows for all threads) and one **per open thread**.
- Subscribe with `afterSequence`. If the gap is at most 128 events and 1 MiB, replay; otherwise send a bounded snapshot with a history cursor (`v2/ThreadStream.ts`).
- The cursor is sequence **plus `eventLogId`**, because a restored backup reuses sequence numbers.
- The client saves cached state and cursor together.
- A client whose live buffer overflows resubscribes (#64024).
- Snapshots omit raw tool output; fetch it on demand. This was a repeated performance fix.
- Every client uses the same path, including the one on the same machine, so multi-client consistency needs no extra mechanism.

### 4.3 Reconnection

`docs/internals/09_connection-runtime.md`, `packages/client-runtime/src/connection/supervisor.ts`:

- One supervisor owns retries, with capped and jittered backoff that resets only after a connection has stayed up. Offline and auth failures wait for a change instead of polling.
- Probe an old socket before replacing it, and connect a new route beside the old one.
- Reconnecting never resends commands by itself; receipts make explicit retries safe.
- Transport health and data freshness are separate states in the UI.

### 4.4 Daemon restart while an agent is working

`v2/ProviderRuntimeRecoveryService.ts`, `RestartContinuation.ts`, `docs/internals/07_server-updates.md`. The harness process does not survive, so on start T3:

1. Closes tool rows, subagents and requests left open.
2. Resends a run that has no native turn (it never started), at most 3 times.
3. Otherwise resumes the native conversation with: *"Continue where you left off. Your last turn was cut short, so a command or other action it started may have finished or may still be running. Before you repeat one that changes state, confirm it did not take effect and is not still running; if you cannot tell, say so instead of repeating it."*
4. Allows at most 3 chained continuations within 5 minutes, which stops crash loops.
5. Never continues threads the user stopped, archived or snoozed, or that wait for an answer. Lost background work is listed in a note.

### 4.5 Orphaned harness processes

- One owner per data directory, enforced with a lock in SQLite (`srv/serverOwnership.ts`).
- The server polls its parent every 2 s and exits when the launcher dies (`launcherWatch.ts`).
- `srv/process/providerProcesses.ts` records pid, boot id + start time and process group **before** letting the child run. The next start kills only exact matches of a dead owner.
- **That last part is Linux only.** On macOS it returns early, leaving only an in-memory pid map. Linux also uses systemd scopes, Windows uses job objects.

hush runs on macOS first, so it must build this itself: own process group per harness, a persisted pid + start-time record, and a check on start. **Never kill by name or by pid alone.**

Idle sessions close after 2 minutes if resumable, or 30 if not. Background work holds a session open for up to 4 h of silence, as does an agent-started dev server that is listening (`ProviderSessionManager.ts:109-133`).

## 5. Subagents and MCP

### 5.1 Two kinds

| | Native | App-owned (`delegate_task`) |
|---|---|---|
| Started by | Harness's own tool | T3's MCP server |
| Child thread | Yes, read-only | Yes, a full thread with a composer |
| Provider | Same as parent | Any |
| Approvals | Shown in the parent with the subagent's name | In the child and surfaced in the parent |
| Stop one alone | Only Claude and Copilot, and only with a strong native id | Yes |

One entity covers both: `{origin, parent, childThreadId, nativeTaskRef, status, progress, result, completionWake, completionDelivery}`.

### 5.2 Returning a result to a parent whose turn ended

This is the best-designed part of T3 (`v2/Orchestrator.ts`: `delegatedCompletionWakeDetail` at 1206, `acceptDelegatedCompletionDelivery` near 2715):

1. The child ends and the result is stored on the subagent row: `completionDelivery = pending`.
2. If the parent is idle, all finished siblings are gathered into **one** wake message and marked `claimed`. Siblings that finish later wait for the next one.
3. The wake is an ordinary queued message: `Delegated task "title" [completed] in child thread X (…abcd):` followed by the result, up to 16,000 bytes in total. Longer results say `Use task_status with taskId … to read the result.`
4. When the provider accepts the message, results become `delivered`. If the parent already read one through `task_status`, it is `acknowledged` and not sent again.
5. Stop on the parent disposes pending deliveries, so a stopped thread does not start again by itself.

A child's question also wakes the parent with instructions to answer it or ask the user (`DelegatedTaskQuestionReactor.ts`).

### 5.3 Limits and cancellation

- **No hard depth limit.** Depth is only reported for analytics; a prompt rule says "Subagent or child: do the work yourself. No subagents unless your task says to."
- **No fixed concurrency limit either.** Launches run freely while an account is healthy. After a rate limit, overload or spent window, launches for that account are held or trickled, then ramped back up (`v2/DelegateLaunches.ts`, recovery window up to 24; added in #56301).
- A child's permission mode can never exceed its parent's (`srv/mcp/delegatedTaskModes.ts`).
- Stop on a parent stops its delegated children, recursively. A finished task keeps its result.

### 5.4 Tool surface and wording

`delegate_task` takes `task` plus optional `target {providerInstanceId, model, options}`, `title`, `role`, `isolation: shared|worktree`, `mode: async|wait`, `timeoutMs` (at most 45 s; a timeout does not cancel), `clientRequestId`, `runtimeMode`. Companions: `orchestrator_capabilities`, `task_status`, `task_cancel`. Everything else is thread management.

Descriptions (`srv/mcp/toolkits/orchestrator/tools.ts`):

> **delegate_task**: Start one child agent with only `task`. No parent history. Separate checkout or PR per child: `isolation:'worktree'`. Keep `taskId` for `task_status` and `task_cancel`. No secrets in `task`.
>
> **task_status**: Read one delegated task you started. Do not call it on a running task before its completion wakes you…

What makes models use it well:

- **The result carries the next step:** `next: "Completion wakes this thread. Do not wait on it or poll it. Continue other work, and end your turn when none is left."` This matters more than the description because it arrives at the moment of temptation.
- `async` is the default, and `wait` is capped below harness tool timeouts.
- Instructions name the bad habits: "Don't poll it (task_status, sleep, watchers, Monitor, ScheduleWakeup)" (`core/orchestrationInstructions.ts`).
- They say when to use which: the native tool for the same provider, `delegate_task` for another provider, a worktree or special settings.
- Instruction sections stay under 4,000 bytes because Codex truncates them.
- Claude hides MCP tools behind tool search, so key tools carry `anthropic/alwaysLoad`.
- `target` accepts JSON text as well as an object, because models send both.
- Wording is tested with evals (`evals/mcp-tool-use/cases/*.ndjson`).

## 6. Remote

`docs/internals/{04_environment-auth,05_remote}.md`, `SECURITY.md`, `docs/user/remote-access.md`.

**The core rule:** every route (LAN, Tailscale, SSH, relay) changes only how a client reaches the server. Execution, identity and auth stay the same.

| Mode | What binds | Notes |
|---|---|---|
| Desktop or default | `127.0.0.1`, port 3773 | `srv/auth/utils.ts:66`, `srv/config.ts:30` |
| LAN | `0.0.0.0`, dropping connections from non-private addresses | opt-in |
| Tailscale | Server stays on loopback; `tailscale serve --bg --https=443 http://127.0.0.1:<port>` | `packages/tailscale/src/tailscale.ts:488` |
| SSH | Remote server on its own `127.0.0.1`; client opens `ssh -N -L` | `packages/ssh/src/tunnel.ts:1275,1789` |
| T3 Connect | Outbound cloudflared tunnel | Not needed for hush |

**Tailscale** gives reachability and TLS only. Pairing is still required; no use of Tailscale's identity headers was found in the server. `tailscale serve` can print a notice and exit 0 when HTTPS is not enabled, so check the resulting status.

**SSH** starts or reuses a server under `~/.t3`, waits until ready, fetches a pairing token over SSH, then tunnels with `ExitOnForwardFailure=yes`, `ServerAliveInterval=15` and `ServerAliveCountMax=3`. It stops the remote server only if it started it. The launch script (about 700 lines of shell) handles locks, stale pids, upgrades and PATH differences; non-interactive shells often lack the harness on PATH.

**Pairing and sessions**

- One-time code: 12 characters from a 32-character alphabet (60 bits), valid 5 minutes (`packages/contracts/src/auth.ts:293`, `srv/auth/PairingGrantStore.ts:326`).
- Sessions renew while used and expire after 30 days unused; access tokens live 1 h.
- WebSockets use a short-lived ticket, so long-lived tokens never appear in a URL.
- A pairing link carries its secret in the URL **fragment**, which browsers do not send to servers.
- Remote web pairing can bind tokens to a device key (DPoP).

**Security decisions worth copying**

- State the truth plainly: *a full-scope session equals a shell as the server's user*. Security is about who gets a session and whether revoking works.
- Verify that a route answers as the expected environment id **before** sending credentials.
- Never downgrade an HTTPS-paired token to HTTP. Never fall back to loopback when a remote address fails, since that names a different machine.
- MCP credentials given to agents are a separate kind and are rejected everywhere else.

**Over-built for one person:** 18 scopes, guest links, peer links, OAuth for outside agents, managed policy.

## 7. Resource telemetry

`native/resource-monitor/src/main.rs` (Rust, 1,985 lines), `srv/resourceTelemetry/{Model,HostResources,NativeTelemetryClient}.ts`, `srv/process/agentScope.ts`.

**Sampling.** A Rust sidecar samples T3's process tree (250 ms to 60 s intervals, one hour of history in memory). Processes are identified by **pid + start time**. Two passes save work: list all pids cheaply, then read details for tracked ones. Command lines are reduced to a label inside the sidecar and never stored, because they can contain secrets.

**Attribution to threads.**

- **macOS:** adapters register each harness root as `pid → {agent, threadId, registeredAt}`. `macAgentUsage` (`Model.ts:36`) walks parent links from each root and sums the tree. A process whose start time is later than its registration is a reused pid and is ignored. If one agent's root sits inside another's tree, it becomes its own root and is not counted twice.
- **Linux:** one systemd scope per agent, read from cgroup files. This also catches processes that detached from their parent.
- **Windows:** job objects.

**Weak points on macOS:**

- One Codex app-server can serve several threads, so it registers **without a thread id** (`CodexAdapter.ts:2462`) and its memory shows as `shared:codex`. Its shells do carry `T3CODE_THREAD_ID` in their environment, which T3 uses to match listening ports to threads. That marker is the way to split a shared process's children.
- A daemonised child is re-parented to launchd and leaves the tree. Tracking process group or session id as well would keep it.
- Per-thread totals are computed only once T3 exceeds 8 GB (`MAC_MEMORY_WARNING_BYTES`), with memory but no CPU.

**Metric:** T3 uses macOS **physical footprint**, not RSS, which counts shared pages repeatedly across a tree.

**Not what the name suggests:** `ResourceAttribution.ts` counts T3's own disk reads and writes by component, not by thread.

**Presentation.** It surfaces mostly as a warning ("Low on memory") with the heaviest agents and a force stop, not as a permanent graph.

## 8. UX

**Thread view**

- Prompts and answers are prominent; tool calls fold into one summary row per group, expandable to output and diff. Four levels: show all, hide successful, hide all, Zen (only prompt and final answer). Approvals, questions and errors always show (`docs/user/activity-log.md`).
- It follows the bottom until the user scrolls, then keeps position. Virtualised rows keep their open state outside the row, since rows unmount.
- Each thread remembers its position. There is a minimap of prompts.

**Composer**

- While a turn runs, Enter does the default (**queue** or **steer**, a setting) and `mod+Enter` does the other. Queued messages can be edited, reordered or sent now.
- Drafts survive everything: thread switch, restart, failed send. `mod+s` stashes a draft. Up recalls earlier prompts.
- Paste of 32 KiB or more becomes an attachment.
- `mod+Enter` in a new thread starts it in the background and opens another draft. In an idle thread it sends and moves to the next thread. This suits running many agents.
- Slash commands wait for the turn to end.

**Approvals**

- Answered in the composer area, without a modal dialog. For Claude, typing a reply while an approval is pending declines it with that text as feedback.
- A subagent's approval appears in the parent, named, so the user need not go looking.
- Modes per thread: Supervised, Auto-accept edits, Auto, Full access.

**Subagents**

- A list under the turn's work duration, with status and progress. A child opens in the right panel by default, so the parent stays visible. A native child is read-only: a bar replaces its composer (`web/components/chat/ProviderSubagentBar.tsx`).

**Sidebar**

- Pinned, Active, Settled, Snoozed. Running threads fold into **Working** and return to the top of Active when they finish or need input, so the top of the list is "what needs me".
- Destructive actions show a 5-second Undo.

**Keyboard** (`packages/shared/src/keybindings.ts`; user file with `when` conditions, last match wins)

| Keys | Action |
|---|---|
| `mod+k` / `mod+p` / `mod+shift+f` | Palette / files / project search |
| `mod+n` / `mod+shift+n` | New thread / in current checkout |
| `mod+1`-`9`, `mod+shift+[` `]`, `ctrl+tab` | Switch thread |
| `mod+shift+m` `e` `a` `g` | Model / effort / permissions / branch |
| `mod+enter` / `mod+shift+enter` | Opposite of queue or steer / send queued now |
| `alt+up` | Edit last queued message |
| `esc` | Stop, only when nothing else would use Escape |
| `mod+d` / `mod+j` / `mod+u` | Diff / terminal / usage |
| `mod+shift+s` / `mod+shift+p` | Settle / pin |
| `F6` / `shift+F6` | Move between areas |

**What makes it feel good:** nothing typed is lost, nothing moves under the cursor, the list always shows what needs attention, and switching threads is instant from cache.

## 9. Recurring bugs

`git log -n 400 --format=%s`, which covers only recent days: 299 `fix`, 43 `perf`, 38 `feat`. Over the month since 2026-11-20: 8,956 fixes in 10,827 commits. Counts below are keyword matches on `fix` subjects, so they are approximate and overlap.

| Class | Last 400 | Month | Examples | Design it out by |
|---|---|---|---|---|
| Background work, subagents, wakes | 26 | 346 | "an earlier wake's result no longer completes a run Claude is still working on" (#65187); "background work that ends just before a follow-up starts is no longer listed as running"; "re-deliver a delegated result the provider queued but never read" (#51994) | Tie every native event to a turn id at arrival. Model background work as its own entity that outlives turns |
| Stop, interrupt, steer, queue | 26 | 519 | "steers sent as a turn ends … are no longer lost" (#63850); "Stop no longer kills a new worktree's background setup script" (#64727); "stopping a turn while it starts keeps the provider conversation" (#64149) | One state machine per thread with explicit `starting` and `stopping`. Test each command in every state |
| Worktrees, checkpoints, git | 26 | 493 | "a failed worktree removal no longer overwrites newer files" (#65192) | Keep checkpoints out of the first version |
| Late or repeated events | 14 | 334 | "a late Git listing no longer restores a stale … backoff" (#54930); "avoid counting late Codex usage twice" (#54918) | Conditional writes with a generation number; terminal states are final |
| Restart, resume, reconnect | 12 | 296 | "recover unstarted workflow turns after restart" (#64395) | Recovery as one routine run at every start, tested by killing the daemon |
| Drafts, typing, focus | 17 | 535 | "a failed commit keeps your message when you switch threads"; "words typed in a removed side chat stay out of the main thread" | Drafts keyed by thread, saved in the daemon, cleared only after the ack |
| Reading whole history | 11 of the `perf` commits | | "stopping a thread no longer reads every run of its finished subagents" (#64019) | Queries by thread and status; never load a thread to change one row |
| Paths, links, Markdown | 26 | 1,164 | | Use an established Markdown parser; do not write one |
| Platforms | 10 | 287 | Windows, WSL, Wayland | macOS only at first |

Two lessons from T3's own `AGENTS.md`: the most common defect is "a change that works on the path you tested and is missing everywhere else", and "never kill processes by pattern".

## 10. Recommendations for hush

Ranked by value for one person on macOS.

### Copy

1. **Read limits through the harness, never through its tokens.** Claude `get_usage` + `rate_limit_event`; Codex `account/rateLimits/read` + `account/rateLimits/updated`; `agy usage --json` in the real HOME. *Reason:* covers all three without credentials, and T3 itself retreated from private Google endpoints.
2. **One window model with stable ids, partial merges, and `unsupported` distinct from `probeFailed`.** Include the rule that a reading cannot overwrite a newer live event. *Reason:* these rules are most of what T3's limits code learned.
3. **Pace and a thread-side limits card for this thread's account and model.** *Reason:* "will I run out before the reset?" is the question, and it is asked while working, not on a settings page.
4. **Durable intent.** One SQLite transaction writes state, the client-visible event, the command receipt and pending effects. *Reason:* it makes retries, reconnects and restarts the same problem.
5. **Completion delivery for delegated work.** Result stored first, one wake for all finished siblings, `pending → claimed → delivered/acknowledged/disposed`. *Reason:* a parent's turn normally ends before its children do, and without this results are lost or delivered twice.
6. **`delegate_task` async by default with a `next` line in the result.** *Reason:* it stops models from polling.
7. **The restart prompt in 4.4 and its limits** (never after a user stop, at most 3 in 5 minutes). *Reason:* the prompt prevents repeating commands with side effects.
8. **Loopback only, with Tailscale Serve or an SSH tunnel in front, and hush's own pairing on every route.** *Reason:* the smallest exposed surface.
9. **Queue and steer as two actions, and drafts that are never lost.**

### Simplify

10. **Tables are the truth; the event log is only a short replay buffer.** *Reason:* T3 keeps one day of log anyway.
11. **Seven entities:** Project, Thread, Turn, Item, Session, Request, Subagent. Attempts and native turns become fields. *Reason:* T3's extra layers repeat each other.
12. **Sync by snapshot plus sequence, with a log id.** Replay a small gap, otherwise send a fresh snapshot. Leave out old-client compatibility.
13. **A fixed concurrency limit and a hard depth limit** (suggest 4 children per account and depth 1). *Reason:* T3 relies on a prompt for depth and reacts to rate limits only after hitting them.
14. **Auth with one scope.** One-time code, revocable device session, separate MCP credential per thread. *Reason:* any full session is already a shell.
15. **Usage: Claude and Codex first,** with the dedupe rules in 2.1 written as fixtures before the parser. Show unpriced tokens as unpriced. *Reason:* every rule there was a bug first.

### Do better than T3

16. **Show the age of a limit reading, save the last one, and treat a passed reset as "reset, not yet confirmed".** *Reason:* T3's web app shows stale bars as current.
17. **Orphan cleanup on macOS:** process group per harness, persisted pid + start time, exact match before killing. *Reason:* T3 does this only on Linux.
18. **Attribute processes by pid tree, process group and start time, with a thread id wherever one exists,** measured by physical footprint. *Reason:* T3 loses detached children and lumps Codex together. If one Codex app-server serves several threads, mark its shells with a thread id in the environment and call the rest "shared".

### Avoid

19. **A single orchestrator that knows every feature** (21,670 lines). Keep the turn state machine small; put delegation, limits recovery and scheduling beside it as clients of the same commands.
20. **Reset credits, pooled bars across accounts, relay, peers, guest links, workflows and checkpoints** in the first version. *Reason:* high cost, and one person with one account per provider gains little.
21. **Raw command output in the event stream.** Stream it separately, only to an open row.
22. **Provider-name checks outside adapters.** Use declared capabilities.
