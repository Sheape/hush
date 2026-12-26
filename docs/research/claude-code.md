# Claude Code adapter research

Checked 2026-12-25 against `claude` 2.1.358 (macOS, Max login), `@anthropic-ai/claude-agent-sdk` 0.3.358 (`sdk.d.ts`), claude-agent-sdk-python (main), T3 Code at `be5b14d842f6`.

Evidence tags:

- **[run]** observed from the real binary on this Mac. Fixture named where one exists.
- **[doc]** stated on a public Anthropic page.
- **[sdk]** only in the official SDK's types or source, not on a docs page. Can change without notice.
- **[inf]** my inference.

Fixtures: `crates/hush-harness/tests/fixtures/claude/<name>.ndjson` (stdout) and `<name>.stdin.ndjson` (what was sent). See [Fixtures](#9-fixtures).

## 1. Terms

### Verdict

**Not cleared. There is no Anthropic statement that a third-party GUI may drive a user's Pro/Max login, and there are three current statements that can be read against it.** The strongest text in hush's favour covers the user signing in to the unmodified binary. The lowest-risk mode is an API key. Subscription mode through the user's own installed binary is what T3 Code does and what the docs partly contemplate, but nothing guarantees an account is safe from enforcement, and Anthropic says it may enforce without notice.

### Exact text

Fetched 2026-12-25. "Undated" means the page shows no date.

**A. Claude Code legal page**, https://code.claude.com/docs/en/legal-and-compliance (undated)

> OAuth authentication is intended exclusively for purchasers of Claude Free, Pro, Max, Ultra, Team, and Enterprise subscription plans and is designed to support ordinary use of Claude Code and other native Anthropic applications.

> Developers building products or services that interact with Claude's capabilities, including those using the Agent SDK, should use API key authentication through Claude Console or a supported cloud provider. Anthropic does not permit third-party developers to offer Claude.ai login into their own applications, or to route requests through Free, Pro, Max, or Ultra plan credentials on behalf of their users. Moreover, developers may not collect, store, or intermediate Claude.ai credentials or session tokens — sign-in to a Claude account must complete through Anthropic's own flow.

> Nor does it prevent an end user from signing in to the unmodified Claude Code binary with their own Claude subscription, including where a platform hosts Claude Code as described under *Can customers offer Claude Code in their products?* above.

> Unless we've mutually agreed otherwise, preinstalling or running Claude Code in your products or services (e.g. in hosted sandboxes or other agent infrastructure) requires agreeing to our Commercial Terms of Service and complying with the conditions below:

> The Claude Code binary must not be modified. Claude Code must be installed and run as published by Anthropic, and customers may not remove, disable, or restrict any authentication method built into it (including methods that permit signing in with a Claude account or the user's own API key).

> Customers may not pay for, resell, or intermediate Claude usage on their end users' behalf. Each end user must authenticate with their own Anthropic API key, Claude subscription plan credentials, or 3P inference provider credential

> But you can't use the Claude Code or Anthropic names or logos as part of your own product, feature, or company name, in your own logo, or in a way that suggests Anthropic built, endorses, or is partnered with your product.

> Advertised usage limits for Pro, Max, and Ultra plans assume ordinary, individual usage of Claude Code and the Agent SDK.

> Anthropic reserves the right to take measures to enforce these restrictions and may do so without prior notice.

**B. Help Center, "Log in to your Claude account"**, https://support.claude.com/en/articles/13189465-log-in-to-your-claude-account (modified 2026-12-16)

> The preferred way to access Anthropic services using third-party software, tools, or services ("third-party tools"), including open-source projects, is through API key authentication through Claude Console or a supported cloud provider, or through linked billing in apps that offer it. Anthropic may at its discretion allow paid subscribers who have enabled usage credits to use certain third-party tools to access Anthropic services included in paid subscription plans, but reserves the right to draw use of such third-party tools from usage credits rather than subscription limits.

> Use of third-party tools that misrepresent their identity to Anthropic's servers, attempt to route third-party traffic against subscription limits, or otherwise violate applicable terms or policies is prohibited and such use may be enforced against.

> If you're building a product, application, or tool for others, use API key authentication through Claude Console or a supported cloud provider.

**C. Usage Policy**, https://www.anthropic.com/legal/aup (effective 2026-12-08), under "Do Not Abuse Our Platform"

> Resell, proxy, or otherwise provide access to Claude through unauthorized means, including services that route requests through consumer subscriptions or misrepresent the product or client being used

**D. Help Center, "Use the Claude Agent SDK with your Claude plan"**, https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan (dated 2026-10-30)

> Update June 15, 2026: We've paused the previously-announced changes to Claude Agent SDK usage. For now, nothing has changed: Claude Agent SDK, claude -p, and third-party app usage still draw from your subscription limits.

> Update October 7, 2026: [...] Nothing changes for your plan: when you're signed in with your Claude plan, the Claude Agent SDK and claude -p still draw from your subscription limits.

**E. Agent SDK overview**, https://code.claude.com/docs/en/agent-sdk/overview (undated)

> Unless previously approved, Anthropic does not allow third party developers to offer claude.ai login or rate limits for their products, including agents built on the Claude Agent SDK.

Its branding list permits "Claude Agent" and "{YourAgentName} Powered by Claude", and does not permit "Claude Code", "Claude Code Agent", or Claude Code-style ASCII art.

**F. Consumer Terms §3**, https://www.anthropic.com/legal/consumer-terms (effective 2025-10-08; governs Pro/Max)

> Except when you are accessing our Services via an Anthropic API Key or where we otherwise explicitly permit it, to access the Services through automated or non-human means, whether through a bot, script, or otherwise.

> You may not share your Account login information, Anthropic API key, or Account credentials with anyone else. You also may not make your Account available to anyone else.

### What it means for hush

This is a reading, not legal advice.

May do:

- Run the unmodified, user-installed `claude` with the user's own API key, or their own cloud provider credentials. Clear under A, B and E.
- Send the user to Anthropic's own flow (`claude auth login`, run visibly) and then run that binary. A says the restriction does not "prevent an end user from signing in to the unmodified Claude Code binary with their own Claude subscription".
- Say in plain text that hush runs Claude Code.

May not do:

- Read, copy, store, refresh or replay the login (keychain item, `.credentials.json`, `CLAUDE_CODE_OAUTH_TOKEN`). Do not call `api.anthropic.com/api/oauth/*` directly.
- Render its own Claude.ai sign-in, or bundle or patch the binary, or hide one of its login methods.
- Pretend to be another client. Never set `CLAUDE_CODE_ENTRYPOINT` to a first-party value such as `claude-desktop`, `sdk-ts` or `cli`.
- Pool, share or resell a subscription, or let one person's login serve another person.
- Put "Claude Code" or the logo in the product or feature name.

Unclear, and not resolvable from public text:

- Whether a local GUI around the user's own binary is "third-party traffic against subscription limits" (B) or "services that route requests through consumer subscriptions" (C). D says third-party app usage *does* draw from subscription limits; B says trying to route it there is prohibited. These conflict. B is newer.
- Whether `claude -p` under a subscription is always "explicitly permitted" automation (F). The docs and D describe it, but no sentence grants it to third-party apps.
- Whether distributing hush counts as "running Claude Code in your products" and so requires accepting the Commercial Terms (A). Personal use is a weaker case for that than a public release.
- Whether showing plan meters counts as offering "rate limits" (E). I read E as being about selling plan capacity, not displaying the user's own meter. [inf]

Recommendations [inf]:

1. Support API keys as a first-class option and say so in the UI. Label subscription mode as the user's choice with a link to B.
2. Identify honestly. `CLAUDE_AGENT_SDK_CLIENT_APP=hush/<version>` is documented as the way to put your app in the User-Agent [doc, TypeScript SDK `env` option]. I did not verify that the bare CLI sends it.
3. Keep use ordinary: human-started turns, no account rotation, no keep-alive prompts to hold caches or windows open.
4. Before a public release, ask through the contact link on page A and keep the answer.
5. Recheck A to E on each release. The credit split announced for June 2026 is only "paused".

T3 Code comparison: its FAQ answers "Can I use T3 Code with my Claude Code subscription?" with "Yes." That is T3's claim, not Anthropic's. T3 sets `CLAUDE_CODE_ENTRYPOINT: "t3-code"` (`provider/Drivers/ClaudeHome.ts:76`), an honest but undocumented value. **Do not port `provider/claudeResetCredits.ts`**: it reads the OAuth access token from Claude's store and calls `https://api.anthropic.com/api/oauth/usage` itself, which breaks hush's hard constraint.

## 2. Process and protocol

### Launch

```
claude -p --input-format stream-json --output-format stream-json --verbose \
  --include-partial-messages --permission-prompt-tool stdio \
  --forward-subagent-text \
  --model <alias|id> --effort <level> --permission-mode <mode> \
  [--session-id <uuid> | --resume <id> [--fork-session]] \
  [--mcp-config <file|json>] [--strict-mcp-config] \
  [--append-system-prompt <text>] [--agents <json|file>] [--allowedTools ...]
```

- One process is one conversation. Keep stdin open and write one JSON object per line. [run]
- A non-JSON line on stdin kills the process: exit 1, stderr `Error parsing streaming input line (type=unknown, 8 chars): SyntaxError`, no result. [run]
- Read stderr separately and always drain it.
- Without `--setting-sources`, the user's settings, hooks, skills, plugins and MCP servers load as in a terminal. That is right for a wrapper. Fixtures used `--setting-sources project --strict-mcp-config` to stay clean.
- **Child environment.** If hush itself was started from a Claude session, remove inherited `CLAUDE*` variables except `CLAUDE_CONFIG_DIR` and any the user configured. All runs here did this. An inherited `ANTHROPIC_API_KEY` silently wins over the subscription in `-p` [doc, env-vars]: show which one is active.
- **No trust dialog.** "`claude -p` runs the hooks in a project's `.claude/settings.json` and connects the MCP servers in its `.mcp.json`, even in a folder you've never trusted" [doc, headless]. A `SessionStart` hook in a never-trusted test repo ran without any prompt [run]. Opening a cloned repo in hush can therefore execute its code. hush needs its own trust step before the first spawn in a folder. For an untrusted folder, pass `--setting-sources user`, which skips the project's settings files and `.mcp.json` [doc, permissions]. Project allow rules are ignored until the folder is trusted, with a stderr warning. [doc]
- **`--bare` risk.** The docs say `--bare` "will become the default for `-p` in a future release", and that bare mode "doesn't use your claude.ai login" [doc, headless]. It also turns off hooks, skills, CLAUDE.md, background tasks and subagents. When that ships, this launch line changes meaning. There is no `--no-bare` in 2.1.358 help [run]. Gate on version and check `apiKeySource`, `skills` and `tools` in `init`.

### What is documented and what is not

| Part | Status |
| - | - |
| `--input-format`/`--output-format stream-json`, `--replay-user-messages`, session flags, MCP flags | [doc] cli-reference |
| Output message shapes (`SDKMessage` union), user message shape, `PermissionResult`, `AskUserQuestion` input | [doc] agent-sdk/typescript |
| Existence of `control_request`/`control_response`, `request_id`, `interrupt` with `cancel_queued`, `pending_permission_requests` on initialize | [doc] in passing. The TS reference addresses "a client that drives the CLI's control protocol directly, rather than through `interrupt()`" |
| Exact envelopes and the full list of request subtypes | [sdk] `sdk.d.ts` declares them but does not export most |
| `--permission-prompt-tool stdio` | [sdk] The docs describe the flag only for an MCP tool name. Both SDKs pass the literal `stdio` |
| `command_lifecycle` events | [run] Not in the public union |

If undocumented wire use is unacceptable, the alternatives are the TS SDK in a sidecar with `pathToClaudeCodeExecutable` (T3's route), or a documented MCP permission tool. The MCP tool route loses interrupt, `set_model` and live mode changes. The SDK is proprietary ("© Anthropic PBC. All rights reserved"), so it cannot be vendored under an open licence. [inf]

### Host to CLI

```json
{"type":"control_request","request_id":"req_1","request":{"subtype":"initialize"}}
{"type":"user","uuid":"<v4>","message":{"role":"user","content":"text or blocks"},"parent_tool_use_id":null}
{"type":"control_response","response":{"subtype":"success","request_id":"<theirs>","response":{...}}}
{"type":"control_response","response":{"subtype":"error","request_id":"<theirs>","error":"..."}}
```

- `initialize` is optional: a turn works without it [run]. Send it anyway, first. It returns in 0.5 to 1.6 s with no model call.
- Always set `uuid` on user messages. Lifecycle events, `user_message_uuid(s)` and `still_queued` only work with it. [doc]
- Optional user fields: `priority` (`now`/`next`/`later`), `shouldQuery:false` (append without a turn), `client_composed:true` (no slash command or `@path` expansion). [sdk]
- **A user message beginning with `/` is run as a slash command**, e.g. `/usage`, `/compact`. [run]
- Images: `{"type":"image","source":{"type":"base64","media_type":"image/png","data":"..."}}` as a block in `content`, next to a text block. [doc][run `image_turn`]

`control_request` subtypes that matter:

| Subtype | Fields | Reply / behaviour |
| - | - | - |
| `initialize` | `appendSystemPrompt`, `agents`, `hooks`, `skills`, `title`, `forwardSubagentText`, `agentProgressSummaries`, `perTaskStopAffordance`, `supportedDialogKinds` | `commands`, `agents`, `models`, `account`, `current_permission_mode`, `claude_code_version`, `capabilities`, `pid`. **`account` contains email and organization: do not log it** [run] |
| `interrupt` | `cancel_queued` | `{"still_queued":[uuid]}`; with the flag, also `cancelled` [run][doc] |
| `set_model` | `model` | `{"model":"claude-sonnet-5-6"}` (resolved id). Unknown model: `error_code:"not_found"` and the current model stays [run] |
| `set_permission_mode` | `mode` | `{"mode":"plan"}`. Bad value: `invalid_mode`. `bypassPermissions` fails with `bypass_not_launched` unless enabled at launch [run] |
| `apply_flag_settings` | `settings`, e.g. `{"effortLevel":"medium"}` | success with no `response` body [run]. T3 changes effort this way (`ClaudeAdapterV2.ts:2361`) |
| `get_usage` | `skip_behaviors` | Plan meters, see section 4 [run] |
| `get_context_usage` | `detail:"summary"\|"full"` | Categories, `totalTokens`, `maxTokens`, `percentage`. `full` makes token-count API calls [run][doc] |
| `list_models`, `get_settings`, `mcp_status`, `get_session_cost`, `get_binary_version` | none | All answered without a turn [run] |
| `mcp_set_servers`, `mcp_reconnect`, `mcp_toggle`, `stop_task` (`task_id`), `cancel_async_message` (`message_uuid`), `rewind_files` | see `sdk.d.ts` | not run |

An unknown subtype gets a normal error, `error_code:"unsupported_request"`, and the session survives [run]. Feature-detect that way. Requests are answered during a running turn [run].

### CLI to host

| `type` / `subtype` | Notes |
| - | - |
| `system/init` | `session_id`, `cwd`, `tools`, `mcp_servers[{name,status}]`, `model`, `permissionMode`, `skills`, `plugins`, `slash_commands`, `apiKeySource`, `claude_code_version`, `capabilities`. **Not sent until the first user message, and sent again at the start of every turn** [run `two_turns`]. Treat it as an upsert |
| `system/status` | `status:"requesting"\|"compacting"\|null` |
| `stream_event` | Raw Messages API events: `message_start`, `content_block_start/delta/stop`, `message_delta`, `message_stop`. Main thread only |
| `assistant` | One frame per finished content block. Several frames share `message.id`. **It can arrive before that block's `content_block_stop`** [run] |
| `user` | Tool results, and synthetic text such as `[Request interrupted by user]`. `tool_use_result` holds structured per-tool output; `tool_result_meta[].permission_decision` says how it was approved |
| `result` | End of a turn, not end of the session |
| `rate_limit_event` | See section 4 |
| `control_request` | `can_use_tool`, plus `hook_callback`, `mcp_message`, `elicitation`, `request_user_dialog` if you opt in to those. Answer unknown ones with an error response, never silence |
| `control_response`, `control_cancel_request` | A cancel means: close that prompt and do not answer it |
| `system/task_*`, `system/background_tasks_changed` | Section 5 |
| `system/permission_denied` | A call was denied without asking the host |
| `command_lifecycle` | `queued` → `started` → `completed` or `cancelled`, per user `uuid`. No `session_id` guarantee; undocumented |
| Others in the union | `api_retry`, `compact_boundary`, `thinking_tokens`, `commands_changed`, `tool_progress`, `hook_*`, `informational`, `conversation_reset`, `model_refusal_*`, `session_writes_lost`, `keep_alive` |

Decode with an unknown-variant fallback at both levels and ignore unknown fields. This version already emits many fields missing from `sdk.d.ts`.

Thinking: with these models `thinking` blocks arrive with an empty `thinking` string and a `signature`. Show duration (`thinking_duration_ms`) or `thinking_tokens`, not text. [run]

### Permission prompts

Request [run `permission_allow`]:

```json
{"type":"control_request","request_id":"57e2…","request":{"subtype":"can_use_tool","tool_name":"Bash","display_name":"Bash","input":{"command":"touch allowed.txt","description":"…"},"permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"touch allowed.txt"}],"behavior":"allow","destination":"localSettings"},{"type":"setMode","mode":"acceptEdits","destination":"session"}],"blocked_path":"…/allowed.txt","tool_use_id":"toolu_…"}}
```

Replies, inside `response.response`:

```json
{"behavior":"allow","updatedInput":{…same input…},"toolUseID":"toolu_…"}
{"behavior":"deny","message":"User declined tool execution.","toolUseID":"toolu_…"}
```

- "Always allow" is `updatedPermissions`: send back chosen entries of `permission_suggestions`. Destination `localSettings` **writes to `.claude/settings.local.json` in the user's repo**. Use `session` unless the user asked for persistence. [doc]
- `updatedInput` may be omitted to run the input as is [sdk]. An empty object does not clear the arguments.
- `deny` lets the model continue the turn with your `message` as the tool error. `"interrupt":true` ends the turn: `terminal_reason:"aborted_streaming"`, `is_error:true`. [run `permission_deny`, `plan_mode_exit`]
- Respect `suppress_always_allow_rule`, `default_to_no`, `requires_user_interaction` and `auto_mode_unchecked` when present. `decision_reason` may contain ANSI escapes. [sdk]
- `agent_id` is set when a subagent is asking. [sdk]
- Prompts can arrive in parallel. Key by `request_id`. [inf]
- You are not asked about everything. Read-only commands, allow rules and mode approvals run silently. For example `sleep 3 && echo done` never prompted [run `queued_message`].
- **Without `--permission-prompt-tool stdio` the CLI does not ask, even after `initialize`**: it denies, emits `system/permission_denied`, and lists it in `result.permission_denials`, with `subtype:"success"` and exit 0. [run `permission_no_host`]

`AskUserQuestion` and `ExitPlanMode` use the same request with `requires_user_interaction:true`:

- `AskUserQuestion`: reply allow with `updatedInput` = original input plus `"answers":{"<question text>":"<label>"}`. Keys are the full question strings. [run `ask_user_question`][doc]
- `ExitPlanMode`: `input.plan` is the markdown and `input.planFilePath` a file under `~/.claude/plans/`. Allow leaves plan mode; deny with a message sends feedback. In plan mode Claude writes that file itself without a prompt. [run `plan_mode_exit`; the allow path was not run]

Modes: `default`, `acceptEdits`, `plan`, `dontAsk`, `auto`, `bypassPermissions`. [doc]

### Turns, queueing and interrupt

- A turn ends at `result`. Send the next user line on the same stdin. `session_id` stays the same. [run `two_turns`]
- **A message sent during a turn does not always get its own `result`.** Sent during a tool call, it is folded into the running turn after the tool finishes: two sends, one `result`, whose `user_message_uuids` lists both [run `queued_message`][doc]. Match on that list, never on a count of sends. `queued_turn_count` on `result` says how many sends are still waiting. [sdk]
- **A `result` can also arrive without a send.** A background subagent that finishes after your `result` triggers a new `init`, a new model turn and a second `result` with `origin.kind:"task-notification"` and no `user_message_uuids` [run `subagent_background`]. The session is idle only when no turn runs and `background_tasks_changed.tasks` is empty. `CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS=1` adds `session_state_changed` [doc], which was not run here.
- Interrupt order [run `interrupt`]: `control_response {still_queued}` → `assistant` with `aborted:true` and partial text → `user` "[Request interrupted by user]" → `result` `subtype:"error_during_execution"`, `is_error:true`, `terminal_reason:"aborted_streaming"`, zeroed `usage`. The process stays usable. Do not show this as an error.
- Interrupt with a prompt open [run `interrupt_pending_permission`]: `control_cancel_request` for the prompt → `control_response` → result with `terminal_reason:"aborted_tools"`.
- With `perTaskStopAffordance:true` in `initialize`, an interrupt leaves background agents running; stop them with `stop_task`. [sdk]

### Sessions

- `--session-id <uuid>` pins the id; otherwise read it from `init`. [doc][run]
- `--resume <id>` keeps the id. `--resume <id> --fork-session` makes a new id with the history. [run `resume_turn`, `fork_turn`]
- Resume works from any working directory on the same machine since 2.1.223; older versions looked only in the current project and its worktrees. Keep the original cwd anyway. [doc]
- An unknown id: exit 1, stderr `No conversation found with session ID: …`, and one `result` with `startup_failure_reason:"resume_target_not_found"` and no `control_response` to a pending `initialize` [run `startup_error_bad_resume`]. Set `CLAUDE_CODE_STARTUP_FAILURE_RESULTS=1` to get a result for other startup failures too. [doc]
- History is not replayed on stdout when resuming. [run] Persist your own copy; do not parse Claude's JSONL as an API.
- A session started on another account can refuse to resume without `--allow-account-switch`. [doc]
- **The system prompt is recorded on the first request.** `--append-system-prompt` text that differs on a later `--resume` is ignored until compaction, unless `--system-prompt-snapshot off`. [doc]

### Exit

| Action | Result |
| - | - |
| Close stdin when idle | exit 0 in 0.5 to 1 s [run] |
| Close stdin during a turn | The turn finishes, `result` is written, exit 0 [run] |
| Close stdin when the last `result` was an error or interrupt | **exit 1** with no stderr [run] |
| SIGTERM during a turn | exit 143, no `result` [run][doc]. Resume leaves the turn unfinished |
| Background work still running at EOF | Waits, up to 10 minutes after the last turn (`CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS`) [doc] |

Shutdown: interrupt if busy, wait for `result`, close stdin, wait about 5 s, SIGTERM, then SIGKILL. Do not use the exit code as the turn outcome.

## 3. Tokens and cost

| Field | Scope |
| - | - |
| `result.usage` | **This turn, main loop only**. Excludes subagents [doc][run] |
| `result.modelUsage[model]` | **Cumulative for the session**, all agents. `inputTokens`, `outputTokens` (includes `thinkingTokens`), `cacheReadInputTokens`, `cacheCreationInputTokens`, `costUSD`, `contextWindow`, `maxOutputTokens`, `costBasis` [doc][run] |
| `result.total_cost_usd` | **Cumulative** [doc][run] |
| `result.model_usage_since_last_result` | This turn by model, subagents included. Present in 2.1.358 [run], not in `sdk.d.ts`. Prefer it, fall back to differencing `modelUsage` |

Proof from `two_turns`: `total_cost_usd` 0.00122283 then 0.00145039, while `usage.output_tokens` was 4 then 3 and `modelUsage.outputTokens` 4 then 7.

- A resumed or forked session **starts from the saved total**. Resuming a session that had cost 0.00122 reported 0.00145 on its first result [run]. If hush keeps its own ledger, store the last total per session and add differences. On a fork, set the baseline to the parent's total. `/clear` resets it. [sdk]
- API usage fields: `input_tokens` excludes cache. Total prompt = `input_tokens + cache_read_input_tokens + cache_creation_input_tokens`. Cache write splits into `cache_creation.ephemeral_5m_input_tokens` and `ephemeral_1h_input_tokens`. On this subscription the main loop wrote 1h entries and subagents wrote 5m. [run]
- **`assistant.message.usage.output_tokens` is a placeholder** [doc]. In `mcp_tool` it says 5 where the real count was 100. The real per-request count is on `stream_event` `message_delta.usage`. Deduplicate by `message.id`.
- Interrupted turns report zero `usage`, but `modelUsage` still counts them. [run]
- Context meter: prompt total of the latest main-thread request plus its output, divided by `modelUsage[model].contextWindow` (1,000,000 for every model seen here). `get_context_usage` gives the exact breakdown. [run/inf]
- `total_cost_usd` is always a client-side estimate at list price, "not authoritative billing data" [doc]. **On a subscription nothing is billed per token, so it is notional**: label it "API-equivalent". It is non-zero on this Max login [run]. Treat cost as notional when `initialize.account.subscriptionType` is set or `claude auth status` reports `authMethod:"claude.ai"`. Do not key off `costBasis`: it says `list` here too.
- Switching model mid-session rebuilds the cache. One "Reply: two" after moving to Sonnet had a notional cost of $0.042, against $0.001 on Haiku. [run `set_model_mode`]

## 4. Subscription limits (session and weekly windows)

Four surfaces. None needs hush to touch a token; the binary makes the request.

| Surface | Status | Gives | Use |
| - | - | - | - |
| `/usage` sent as a user message | **[doc]** command and `usage_report` type; type marked experimental | All meters with reset times | Documented, but slow |
| `rate_limit_event` in the stream | **[doc]** for `status`, `resetsAt`, `utilization`; window map is [run] only | Session and weekly, after model requests | Free live updates |
| `get_usage` control request | **[sdk]** `EXPERIMENTAL … do not rely on it yet` | All meters, fast | Best data, may break. T3 uses it |
| Status line `rate_limits` JSON | **[doc]** `five_hour`/`seven_day` with `used_percentage`, `resets_at` (epoch seconds) | Session and weekly | **Not run in `-p`** [run]. Only for an interactive TTY session, so not useful here |

**`/usage`** [run `usage_report`]. Zero tokens, `num_turns:0`, `total_cost_usd:0`. The `assistant` frame (`message.model:"<synthetic>"`) carries:

```json
"usage_report":{"rate_limits":{"limits":[
 {"kind":"session","group":"session","percent":68,"resets_at":"2026-12-25T03:00:00+00:00","scope":null,"severity":"normal","is_active":true},
 {"kind":"weekly_all","group":"weekly","percent":61,"resets_at":"2026-12-30T05:00:00+00:00","scope":null,"severity":"normal","is_active":false},
 {"kind":"weekly_scoped","group":"weekly","percent":0,"resets_at":"2026-12-30T05:00:00+00:00","scope":{"model":{"display_name":"Fable"},"surface":null},"severity":"normal","is_active":false}],
 "extra_usage":{"is_enabled":false,…}}}
```

It took **47 s** here, because it scans a week of local transcripts for its "what's contributing" text. That text names the user's skills and MCP servers, so do not log it.

**`get_usage`** with `"skip_behaviors":true` answered in 50 ms, before any turn, for free [run]. It returns `subscription_type`, `rate_limits_available`, and `rate_limits` with `five_hour`, `seven_day` (`utilization` 0-100, `utilization_precise`, `resets_at` ISO), the same `limits[]`, and `extra_usage`. Ignore the many unknown null keys. `rate_limits_available:false` means API key or cloud provider: hide the meters.

**`rate_limit_event`** [run, every turn]:

```json
{"status":"allowed","resetsAt":1798167600,"rateLimitType":"five_hour","isUsingOverage":false,
 "unifiedWindows":{"five_hour":{"utilization":0.66,"resetsAt":1798167600,"status":"allowed"},
                   "seven_day":{"utilization":0.6,"resetsAt":1798606800,"status":"allowed"}}}
```

**Units differ**: here `utilization` is a 0-1 fraction and `resetsAt` is epoch seconds. In `get_usage` and `/usage` it is 0-100 and ISO 8601. `unifiedWindows` is not in `sdk.d.ts`. `status` can be `allowed`, `allowed_warning` or `rejected`; `errorCode:"credits_required"` means blocked until credits are bought. [doc]

Recommended [inf]:

1. Render `limits[]` rows as sent (label from `kind` and `scope.model.display_name`, colour from `severity`). The docs say to render rows verbatim, so new meters need no release. Do not hard-code two windows: Ultra has no five-hour window, and Max and Ultra have a separate weekly Fable limit [doc, support 11145838].
2. On start and on manual refresh, use one idle process per account: `initialize`, then `get_usage`. On an error, fall back to `/usage` in the background.
3. During turns, update from `rate_limit_event`. Do not poll on a short timer. The usage endpoint has its own rate limit, and a "rate limited until" message there concerns that endpoint, not the user's work. [doc, costs]
4. Store `checked_at`. Drop a window once its reset time passes, as Claude Code's own status line does. [doc]
5. Never read `~/.claude/.credentials.json`, the keychain, or call the usage endpoint yourself.

## 5. Subagents

The tool is `Agent` in `tool_use` (`init.tools` still lists it as `Task`; accept both) [run]. Input: `subagent_type`, `description`, `prompt`, `run_in_background`.

Foreground order [run `subagent`]:

1. `assistant` with `tool_use` `Agent`, id `T`
2. `system/task_started`: `task_id` (= `agent_id`), `tool_use_id:T`, `subagent_type`, `description`, `prompt`, `is_backgrounded`, `spawn_depth`, `task_type:"local_agent"`
3. `user` with `parent_tool_use_id:T`: the prompt
4. `assistant`/`user` frames with `parent_tool_use_id:T`, `agent_id`, `subagent_type`: the transcript
5. `system/task_progress`: `usage{total_tokens,tool_uses,duration_ms}`, `last_tool_name`
6. `system/task_updated` with `patch.status`, then `system/task_notification` with `status`, `summary`, `usage`
7. `user` tool_result for `T` on the main thread. `tool_use_result` has `agentId`, `resolvedModel`, `totalTokens`, `totalDurationMs`, `usage`

Rules:

- Pass `--forward-subagent-text`. By default only a foreground subagent's `tool_use`/`tool_result` are sent, without text or thinking. [doc]
- **No token streaming for subagents**, even with `--include-partial-messages`. Each block arrives whole. [doc][run]
- Nested agents carry the id of the call that started them, so build the tree from `parent_tool_use_id`. Forked skills started by `/<skill>` use a `forked-command-…` value. [doc]
- `task_started` with `task_type:"local_bash"` is a long shell command, not an agent. [run `queued_message`]
- Background agents: the tool result returns at once ("Async agent launched"), then frames keep coming after the parent `result`. [run `subagent_background`]
- The hand-back text in the main tool_result is wrapped in harness boilerplate. Show `tool_use_result.content` or `task_notification.summary` instead. [run]
- `task_notification.output_file` points to a temp file. Do not depend on it. [inf]

**Token use per subagent is not given exactly.** `task_notification.usage.total_tokens` and `tool_use_result.usage` describe only the *last request* (2,854 = 2 + 168 + 2,366 + 318 in the fixture), not the sum. Sum input and cache fields over that `agent_id`'s frames, deduplicated by `message.id`, for exact input. Per-frame output is a placeholder, so per-agent output is approximate except for one-request agents. Exact totals exist only per model in `modelUsage`. [run]

`--agents` takes `{"name":{"description","prompt","tools","disallowedTools","model","effort","permissionMode","mcpServers","skills","maxTurns","background"}}`. `description` and `prompt` are required. Inline JSON, or a file path with `-p`. An invalid value exits at startup. [doc][run]

## 6. MCP, prompt, models

- `--mcp-config '{"mcpServers":{"hush":{"type":"stdio","command":"…","args":[],"env":{}}}}'` or a file. It adds to the user's servers; `--strict-mcp-config` drops the rest. Do not use strict by default. Use a file with mode 0600 if there are secrets, since argv is visible to other processes. [doc/inf]
- Tool names are `mcp__<server>__<tool>`; characters such as `.` become `_`. Allow all with `mcp__hush__*` in `--allowedTools`. `acceptEdits` does not approve MCP tools. [doc]
- With `-p`, the first turn waits up to 30 s (`MCP_TIMEOUT`) for servers from this flag. Check `init.mcp_servers[].status`. [doc]
- **Tool search**: MCP tools are deferred by default. The model called `ToolSearch` before `mcp__hush__add_numbers`, one extra round trip [run `mcp_tool`]. Put `"alwaysLoad": true` in the server config to avoid that. [doc]
- `tool_use_meta[]` gives `display_name` and `server_display_name` for UI labels. [run]
- An enterprise `managed-mcp.json` forbids `--strict-mcp-config`; T3 checks for it (`ClaudeHome.ts:90`).
- System prompt: `--append-system-prompt` or `--append-system-prompt-file`. See the snapshot rule in Sessions.

Model discovery: use `initialize.models` or `list_models`; do not hard-code. Entries: `value` (pass to `--model`), `resolvedModel`, `displayName`, `description`, `supportsEffort`, `supportedEffortLevels`, `supportsAutoMode`, `supportsFastMode`, `supportsThinkingOff`, `overflow` (put under "more"). The first is `default`. It depends on the account. [run]

Seen 2026-12-25: `default`/`opus` → `claude-opus-5-6`, `fable` → `claude-fable-5-2`, `sonnet` → `claude-sonnet-5-6`, `haiku` → `claude-haiku-5-5`, plus ten `overflow` older versions.

Effort: `low`, `medium`, `high`, `xhigh`, `max`, set by `--effort`. `ultracode` is also accepted as a flag value [doc]. Levels vary: `claude-opus-4-6` lacks `xhigh` and `claude-haiku-4-5-20251001` has no effort at all [run].

## 7. Install, version, login

| Need | Command |
| - | - |
| Install (macOS/Linux) | `curl -fsSL https://claude.ai/install.sh \| bash`, or `brew install --cask claude-code` [doc] |
| Install (Windows) | `irm https://claude.ai/install.ps1 \| iex` [doc] |
| Version | `claude --version` → `2.1.358 (Claude Code)` [run] |
| Update | `claude update`. Homebrew: `brew upgrade claude-code` [doc] |
| Pick a version | `claude install stable\|latest\|2.1.x` [doc] |
| Newest version | `npm view @anthropic-ai/claude-code dist-tags`: `latest` 2.1.358, `stable` 2.1.352 [run] |
| Health | `claude doctor` [doc] |
| Login | `claude auth login` (`--console` for API billing). Let the binary do it [doc] |

- Native installs update themselves in the background: `~/.local/bin/claude` is a symlink into `~/.local/share/claude/versions/`. Running sessions keep the old version, so record `claude_code_version` per process. [run/doc]
- **Login check: `claude auth status`** (JSON; exit 0 signed in, 1 not) [doc][run]. It prints no tokens but **does print `email`, `orgId`, `orgName` and paths**. Keep only `loggedIn`, `authMethod` (`none`, `claude.ai`, `oauth_token`, `api_key`, `api_key_helper`, `third_party`), `apiProvider`, `subscriptionType`, `loginExpiresAt`. Never log the raw output.

## 8. Where things live

`~/.claude` moves with `CLAUDE_CONFIG_DIR`, which also separates accounts and their keychain entries. [doc]

| What | User | Project |
| - | - | - |
| Settings | `~/.claude/settings.json` | `.claude/settings.json`, `.claude/settings.local.json` |
| Memory | `~/.claude/CLAUDE.md` | `CLAUDE.md`, `CLAUDE.local.md` |
| Auto memory | `~/.claude/projects/<cwd>/memory/` (`init.memory_paths.auto`) | |
| Skills | `~/.claude/skills/<name>/SKILL.md` | `.claude/skills/` |
| Subagents | `~/.claude/agents/*.md` | `.claude/agents/` |
| MCP servers | `~/.claude.json` (user and local scope) | `.mcp.json` |
| Transcripts | `~/.claude/projects/<cwd, non-alphanumerics as ->/<session>.jsonl` | |
| Plans | `~/.claude/plans/` | |
| Credentials | **off limits**: macOS keychain or `~/.claude/.credentials.json` | |

Prefer asking the binary: `initialize` for commands, agents and models; `init` for skills, plugins and tools; `mcp_status` for servers. `~/.claude.json` also holds account details, so do not read it wholesale; use `claude mcp list|add|remove`. `claude mcp list` health-checks approved servers, so it starts them.

## 9. Fixtures

Common argv: the launch line in section 2 with `--setting-sources project --strict-mcp-config --model haiku --effort low --permission-mode default`, and env `ENABLE_CLAUDEAI_MCP_SERVERS=false DISABLE_AUTOUPDATER=1`.

| Fixture | Extra argv and content |
| - | - |
| `text_turn` | `--session-id`; one text turn |
| `tool_turn` | `Read` with no prompt |
| `two_turns` | Two turns, cumulative cost |
| `permission_allow`, `permission_deny` | Bash prompt answered each way |
| `permission_no_host` | Without `--permission-prompt-tool stdio` |
| `interrupt` | Interrupted text, then a working turn |
| `interrupt_pending_permission` | `control_cancel_request`; process then exited 1 |
| `queued_message` | Second send folded into the running turn |
| `subagent` | `--forward-subagent-text --agents '{"line-counter":…}'`, foreground |
| `subagent_background` | Same, background; two results for one send |
| `mcp_tool` | `--mcp-config` stdio server, `--allowedTools mcp__hush__add_numbers`, `--append-system-prompt` |
| `ask_user_question`, `image_turn` | |
| `plan_mode_exit` | `--permission-mode plan`; denied with `interrupt:true` |
| `set_model_mode` | Live `set_model`, `set_permission_mode`, effort, and their errors |
| `resume_turn`, `fork_turn` | `--resume`, `--resume --fork-session`, same parent session |
| `startup_error_bad_resume` | `--resume` with an unknown id |
| `usage_report` | `get_usage`, then `/usage` |

Sanitising: account, organization, paths, thinking signatures and scope ids are placeholders; `req_`/`msg_` ids are remapped consistently; the usage breakdown text was cut. Where a path was split over `input_json_delta` chunks, the joined string was cleaned and split again, so chunk boundaries (and some empty trailing chunks) there are artificial. Frame count and order are original. The files do not record stdin/stdout interleaving; replies pair by `request_id`.

## 10. Not verified

- Behaviour with an API key or cloud provider, and at a real limit (`allowed_warning`, `rejected`).
- `ExitPlanMode` allow, `updatedPermissions` persistence, hooks, elicitation, `stop_task`, `mcp_set_servers`, compaction, nested subagents, parallel prompts.
- What User-Agent the bare CLI sends, and how Anthropic classifies it.
- Windows and Linux.
