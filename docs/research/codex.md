# Codex app-server

`codex-cli` 0.180.0 on macOS arm64 with ChatGPT Pro, 2026-12-25.
[Recordings](../../crates/hush-harness/tests/fixtures/codex) preserve event timing and IDs. Account usage history values
were replaced. User hooks, plugins, apps, memories and MCP servers were disabled.

## Authentication and scope

The [app-server docs](https://learn.chatgpt.com/docs/app-server) explicitly allowed existing local or open-source
clients to continue using app-server authentication. They ruled it out for commercial or hosted services.
The wording left new clients and the boundary of commercial use unclear. The recommended
[Sign in with ChatGPT integration](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server)
requires the app to hold a token. Keep login inside Codex. Never use the internal `chatgptAuthTokens` path.

- Use a stable, honest `clientInfo.name`. Follow the [sign-in safeguards](https://openai.com/policies/sign-in-with-chatgpt-terms/)
  for consent to background work and against pooling, rotating accounts or serving another user's requests.
- `codex login status` wrote to stderr and exited 0 signed in or 1 signed out. `account/read` with `refreshToken` false
  returned personal identifiers alongside type and plan. Keep raw responses out of logs.

## Transport and trust

- CLI help marked app-server experimental. Stdio used one JSON object per line with no `jsonrpc` field.
  Server request IDs started at 0 and collided with client IDs. A method plus ID identifies a server request.
- Notifications could precede `initialized`. `turn/started` could precede the `turn/start` reply. Unknown parameters
  were silently ignored. Many unrelated errors used `-32600`. Compare returned effective settings with the request.
- The binary's `generate-json-schema` separates stable and experimental methods. Only plan mode and user-input
  recordings enabled `experimentalApi`. The adapter also needs that capability for background terminal cleanup.
- **Opening a writable thread persisted project trust.** In an isolated home, `thread/start.sandbox` set to
  `workspace-write` or `danger-full-access` added the new project to `config.toml`. Trust enables repo config, hooks and rules.
  Opening `read-only` and setting `turn/start.sandboxPolicy` each turn avoided the write. Turn types use camel case.
- `workspace-write` with `on-request` returned `auto_review` by default. Explicit `approvalsReviewer` `user` on
  both thread and turn keeps approvals with the user. Policies, model and effort can persist across turns.
- Thread `config.mcp_servers` added servers alongside existing ones. Startup could finish after thread creation.
  A failed optional server left the thread alive. A failed required server aborted startup. `developerInstructions`
  preserved `AGENTS.md` discovery. `model/list` exposed model-specific efforts and `multiAgentVersion`.

## Turn boundaries and items

- `turn/start` while busy steered the existing turn with the same ID. Queue separately. `turn/steer` checks
  `expectedTurnId`. The schema excludes review and compaction turns from steering.
- `turn/completed` carried little history. Build from item events. Its status settled failure or interruption.
  An invalid model passed thread startup and failed the turn. A retryable error leaves the turn open per schema.
- Interrupt acknowledged before completion and left a running command without `item/completed`. Close open items.
  A declined command could log an error on stderr even when the turn continued.
- Prefer completed items over deltas. `command_execution` omitted the first output line until `aggregatedOutput`.
  A file addition's `diff` held raw contents. Updates held headerless hunks. Turn diffs are complete snapshots.
- Reasoning could be empty even with detailed summaries. Experimental `collaborationMode` produced a Markdown
  `plan` item. The separate checklist `turn/plan/updated` was schema-only despite attempts on three models.
- Resume and fork replayed the prior turn's usage. A fork inherited its parent's cumulative total. `excludeTurns`
  avoided deprecated history delivery. Paginated turns arrived newest first and items oldest first.
- Children sent events without a child `thread/started`. Match `rootTurnId` to the parent's turn and route completion
  by `threadId`. In v2 `subAgentActivity` changed item IDs across start and finish. Join on `agentThreadId`.
  The prompt was absent and wait targets empty. In v1 `collabAgentToolCall` populated receivers only at completion.

## Approval semantics

- One item can need several approvals. Track by RPC ID and close on `serverRequest/resolved` even without a reply.
  File requests omit paths and diffs. Look up `itemId`. Permission requests required `features.request_permissions_tool`.
- `decline` worked even when missing from `availableDecisions`. It continued the turn. `cancel` interrupted it.
  Both yielded a declined item. Treat policy amendments as potentially persistent.
- `mcp_tool_approval` was an empty elicitation form with `_meta.codex_approval_kind` set to `mcp_tool_call`.
  Acceptance used empty object content. `never` refused both MCP approvals and real elicitations.

## Usage and limits

- In `thread/tokenUsage/updated`, `tokenUsage.total` accumulated per thread, excluding children. `last` covered one response.
  A tool turn sent two updates. Cached input and reasoning output are subsets. Only zero cache writes were seen.
- Compaction changed `last.totalTokens` with other fields zero and no increase in `total`. `threadUsage` was null
  on `account/usage/read` immediately and 5 s after a turn. API price estimates cannot predict included plan tasks.
- `account/rateLimits/read` needed no thread. Prefer `rateLimitsByLimitId`, falling back to `rateLimits`.
  The tested [Pro plan](https://learn.chatgpt.com/docs/pricing) had a weekly `primary` of 10,080 minutes and no second window.
  Name windows by duration. `usedPercent` is 0–100 and `resetsAt` is Unix seconds. Individual caps use remaining percent.
- Live updates covered one `limitId` and omitted fields. A null spend flag followed an explicit false in the read.
  Keep known values. Only the server can confirm `ordinaryUsageAllowed`. Never infer recovery or spend a reset without consent.

Missing recordings include two-window and exhausted plans, API login, retryable errors, network and child approvals,
URL elicitations, remembered MCP decisions, web search and images.
