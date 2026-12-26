# Codex CLI: driving `codex app-server` from hush

Researched 2026-12-25 against `codex-cli 0.180.0` (the latest GitHub, npm and Homebrew release that day), macOS arm64, ChatGPT login on a Pro plan.

Claim marks:

- **[ran]** seen in real output from this binary. Usually there is a fixture.
- **[doc]** stated in OpenAI docs or in the schema the binary generates.
- **[t3]** taken from T3 Code source (MIT) at `182530cb54`. Not re-tested here.
- **[inferred]** my conclusion. Check before relying on it.

Fixtures are in `crates/hush-harness/tests/fixtures/codex/*.jsonl`, listed in section 13.

---

## 1. Terms

### What OpenAI says

| # | Exact text | Source | Date |
|---|---|---|---|
| A | "If you've built a local or open-source application using Codex app-server authentication, you can continue using it, though we recommend migrating to Sign in with ChatGPT so users have greater control over and visibility into their usage." | [app-server docs, Auth endpoints](https://learn.chatgpt.com/docs/app-server) | undated page, read 2026-12-25 |
| B | "App-server authentication has never been permitted for commercial or hosted services. We launched Sign in with ChatGPT to support these use cases" | same | same |
| C | "Use it when you want a deep integration inside your own product: authentication, conversation history, approvals, and streamed agent events." | same, first paragraph | same |
| D | "Use `clientInfo.name` to identify your client for the OpenAI Compliance Logs Platform. If you are developing a new Codex integration intended for enterprise use, please contact OpenAI to get it added to a known clients list." | same, Initialization | same |
| E | "The app-server command is experimental and isn't supported for production workloads." | [MCP server removal](https://learn.chatgpt.com/docs/mcp-server) | undated, read 2026-12-25 |
| F | "Use your app's own name during sign-in and activation. Do not impersonate OpenAI, another application or entity, or another open-source project." | [Sign in with ChatGPT Terms](https://openai.com/policies/sign-in-with-chatgpt-terms/) s.1 | effective 2026-11-04 |
| G | You must not enable or encourage: "Creating multiple accounts, splitting usage, rotating accounts, or otherwise bypassing usage limits." / "Using one user's subscription to fulfill another user's requests." | same, s.3.1 | same |
| H | "Requests must be for the authenticated user and arise from their activity or expressly authorized automations or background processes. Obtain express consent before background use." | same, s.3.1 | same |
| I | "You may not share your account credentials or make your account available to anyone else" | [Terms of Use (rest of world)](https://openai.com/policies/row-terms-of-use/) | effective 2026-01-01 |
| J | You may not: "Interfere with or disrupt our Services, including circumvent any rate limits or restrictions or bypass any protective measures or safety mitigations we put on our Services." | same | same |
| K | "API keys are still the recommended default for automation." | [Authentication](https://learn.chatgpt.com/docs/auth) | undated, read 2026-12-25 |
| L | "For open-source clients, Sign in with ChatGPT provides a supported integration path that can allow eligible users to use their ChatGPT plan without providing an API key." (OpenAI staff) | [community thread 1404507](https://community.openai.com/t/codex-login-on-3rd-party-apps/1404507) | 2026-11-09 |

F, G and H are Sign in with ChatGPT (SIWC) terms. They bind an app that integrates SIWC. An app that only spawns `codex` is not obviously covered, but they are the clearest statement of what OpenAI objects to, so hush should follow them anyway. [inferred]

The [SIWC partner page](https://learn.chatgpt.com/docs/sign-in-with-chatgpt) lists T3 (pingdotgg/t3code), OpenCode, OpenClaw and Pi under "Open-source integrations". T3 has its own SIWC login and token broker (`provider/CodexChatGptAuth.ts`, `CodexManagedTokenBroker.ts`). [t3]

### Verdict

**Allowed:** a local app that spawns the user's installed `codex app-server` and uses the login already in it (A, C). This holds for the ChatGPT login and for an API key. API key use is ordinary metered API use with no app-type restriction found.

**Not allowed:**
- Using the ChatGPT login through app-server in a **commercial or hosted** hush (B). If hush is ever sold, or its daemon runs as a service for other people, this path closes. Use SIWC (OpenAI has an interest form for paid or hosted apps) or API keys.
- Rotating accounts, pooling, or serving one person's requests from another's plan (G, I, J).
- Sending another client's name in `clientInfo` (F). T3 also sets the env var `CODEX_INTERNAL_ORIGINATOR_OVERRIDE` [t3]; hush should not, because it is an internal knob and `clientInfo.name` already does the job.

**Unclear:**
1. Sentence A is written to people who have *already built* an app. It does not say in words that a *new* app may start on this path. Nothing found forbids it for a local or open-source app.
2. "Local **or** open-source" is not defined further, and "commercial" is not defined (donations, a paid companion service).
3. No page found promises that this use will not affect an account. The ToU let OpenAI suspend accounts for breaching the terms.
4. The ToU also ban "Automatically or programmatically extract data or Output". Read literally this could hit any client. Since OpenAI documents app-server for third-party products, I read it as aimed at scraping. [inferred]

**SIWC conflicts with a hush rule.** OpenAI's recommended route has the app hold its *own* OAuth access token and pass it to app-server by env var ([guide](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server)). hush's rule is that it never touches tokens. Staying on the CLI's own login keeps the rule but is the route OpenAI is steering people away from. This is a product decision for the user.

### Rules for the adapter

- Never open `~/.codex/auth.json` or the keychain entry. Never send `account/login/start` with type `chatgptAuthTokens`: the schema says "FOR OPENAI INTERNAL USE ONLY - DO NOT USE".
- For login, run `codex login` in a terminal, or `account/login/start` `{type:"chatgpt"}` where Codex owns the whole flow.
- Send `clientInfo {name:"hush", title:"Hush", version}`. Keep `name` stable.
- When a limit is hit, stop and show the reset time. No retry loops, no account switching.
- Ask before running unattended or scheduled turns (H).

---

## 2. Transport and handshake

- Start: `codex app-server`, stdio by default. One JSON object per line in both directions. JSON-RPC 2.0 **without** the `"jsonrpc"` field. [ran]
- `codex --help` still labels the command `[experimental]`. [ran]
- Logs go to **stderr**, with ANSI colours. Drain it or the pipe fills. Declined commands log an ERROR line there; that is not a failure. [ran]
- Closing stdin makes the process exit 0. [ran]
- WebSocket transport exists but is "experimental and unsupported". Use stdio. [doc]

```jsonc
-> {"id":1,"method":"initialize","params":{"clientInfo":{"name":"hush","title":"Hush","version":"0.0.1"},
     "capabilities":{"experimentalApi":false,"requestAttestation":false}}}
<- {"id":1,"result":{"userAgent":"hush/0.180.0 (Mac OS 27.2.1; arm64) unknown (hush; 0.0.1)",
     "codexHome":"/Users/dev/.codex","platformFamily":"unix","platformOs":"macos"}}
-> {"method":"initialized"}
```

- `capabilities` may be left out. `optOutNotificationMethods: [..]` drops exact method names. [doc]
- `remoteControl/status/changed` can arrive **before** you send `initialized`. [ran]
- Any request before `initialize` fails with `-32600 "Not initialized"`; a second `initialize` with `"Already initialized"`. [ran]

### Message routing

- **Server request ids are a separate id space that starts at 0**, so they collide with your own ids. Classify by shape: `method`+`id` = server request, `method` only = notification, `id` only = response. [ran]
- Notifications carry an extra top-level `emittedAtMs`. Server requests do not. [ran]
- Nearly all errors use `-32600` with prose in `message`: bad params, unknown method, wrong turn id, missing thread. There is no `-32601`. A few have `error.data.type` or `error.data.reason` (`modelProviderMismatch`, `serverShuttingDown`, `usageUnavailable`). [ran]/[doc]
- **Unknown fields are ignored without an error.** A misspelled param fails silently. [ran]
- Accept unknown fields, enum values, item types and notifications. The server sends experimental fields (`thread.environments`, `thread.extra`, `activePermissionProfile`) even with `experimentalApi:false`. [ran]
- **`turn/started` can arrive before the `turn/start` response.** Do not assume an order. [ran: `mcp_tool_call`, `turn_start_while_active`]

### Stable versus experimental

`codex app-server generate-json-schema --out DIR` gives the stable surface; add `--experimental` for all of it. `generate-ts` also works. In 0.180: 111 stable client methods (197 with experimental), 88 notifications, 10 server requests. [ran]

An experimental method or field without `experimentalApi:true` is rejected: `"thread/start.dynamicTools requires experimentalApi capability"`. [ran]

| Stable | Experimental |
|---|---|
| `thread/start` `resume` `fork` `read` `list` `archive` `delete` `unsubscribe` `name/set` `revert` `inject_items` `compact/start` `turns/list` `items/list` | `thread/queue/*`, `thread/search*`, `thread/settings/update`, `thread/backgroundTerminals/*` |
| `turn/start` `steer` `interrupt`, `review/start` | `turn/start.collaborationMode` (plan mode), `.permissions`, `.additionalContext` |
| `model/list`, `account/read`, `account/rateLimits/read`, `account/usage/read` | `accountSession/*` (do not use, see section 1) |
| `skills/list`, `mcpServerStatus/list`, `config/read` | `thread/start.dynamicTools`, `.permissions`, `.historyMode` |

Every flow in this document except plan mode and `request_user_input` was recorded with `experimentalApi:false`. Start there.

---

## 3. Threads

### thread/start

```jsonc
-> {"id":2,"method":"thread/start","params":{
     "model":"gpt-6-luna","cwd":"/abs/path",
     "approvalPolicy":"on-request","approvalsReviewer":"user",
     "sandbox":"read-only",                 // kebab-case string here. Read the trust warning below.
     "developerInstructions":"...",         // optional
     "ephemeral":false,
     "config":{"mcp_servers":{"hush":{...}}} }}   // config.toml keys, this thread only
<- {"id":2,"result":{"thread":{"id":"01a2...","sessionId":"...","status":{"type":"idle"},"path":"/.../rollout-....jsonl",...},
     "model":"...","approvalPolicy":...,"approvalsReviewer":...,"sandbox":{"type":"workspaceWrite",...},
     "reasoningEffort":"medium","instructionSources":["/Users/dev/.codex/AGENTS.md"]}}
<- {"method":"thread/started","params":{"thread":{...}}}
```

The response echoes the *effective* settings. Compare them with what you asked for. [ran]

Other stable params: `modelProvider`, `serviceTier`, `baseInstructions`, `serviceName`, `sessionStartSource`, `threadSource`. There is no effort param: set effort on `turn/start`, or through `config.model_reasoning_effort`. [doc]

### Two defaults that will bite

**1. `sandbox` in `thread/start` writes to the user's `~/.codex/config.toml`.** With `workspace-write` or `danger-full-access` on a project Codex has not seen, it appends

```toml
[projects."/abs/path"]
trust_level = "trusted"
```

[ran, in an isolated `CODEX_HOME`]. Trust also turns on that repo's `.codex/config.toml`, hooks and rules. [doc] What avoids the write [ran]:

- Leave `sandbox` out, or send `read-only`, and pass `sandboxPolicy` on **every `turn/start`**. Recommended: it neither writes nor trusts. T3 does something similar, loading threads read-only unless full access is on. [t3]
- Or pass the table form `config:{"projects":{"/abs/path":{"trust_level":"trusted"}}}`. No write, but the project is trusted for that thread.
- The dotted form `config:{"projects.\"/abs/path\".trust_level":"trusted"}` does **not** work; the file is still written.

The repo's README on `main` describes an experimental `disableImplicitProjectTrust`. It is not in the 0.180 schema.

**2. Approvals may never reach you.** The schema says eligible OpenAI sessions default to `approvalsReviewer:"auto_review"`, where another model decides. I got `auto_review` back for `workspace-write` + `on-request`, and `user` for the other combinations tried. **Always send `approvalsReviewer:"user"`** on thread and turn calls unless the user picked auto-review. [ran]

### resume, fork, read, delete

- `thread/resume {threadId, excludeTurns:true, ...same overrides}`. Works from a new process. [ran] Send `cwd`, policies, `config` (your MCP server) and instructions again. [inferred for MCP and instructions]
- Without `excludeTurns:true` you get the full history plus a `deprecationNotice`. The supported way is `thread/turns/list` and `thread/items/list` with a cursor. `turns/list` returned newest first, `items/list` oldest first. [ran]
- `thread/fork {threadId, lastTurnId?, excludeTurns:true}` returns a new id with `forkedFromId`. [ran]
- Resume and fork **replay a `thread/tokenUsage/updated`** for the old last turn. Do not count it again. A fork's `total` starts at the parent's total. [ran]
- Unknown id: `-32600 "no rollout found for thread id ..."`. [ran]
- `ephemeral:true` threads have `path:null` and leave no session file. [ran]
- `thread/delete` removes the rollout and emits `thread/deleted`. `thread/unsubscribe` returns `{status:"unsubscribed"}`. [ran]
- One connection can carry many threads: every event has a `threadId`. T3 passes `-c thread_unload_delay_secs=0` so that unsubscribing unloads at once. [t3]

---

## 4. Turns

### turn/start

```jsonc
-> {"id":3,"method":"turn/start","params":{"threadId":"...",
     "input":[{"type":"text","text":"...","text_elements":[]}],
     "clientUserMessageId":"hush-msg-1",          // comes back as userMessage.clientId
     "model":"...","effort":"low","summary":"detailed",
     "approvalPolicy":"on-request","approvalsReviewer":"user",
     "sandboxPolicy":{"type":"workspaceWrite","writableRoots":[],"networkAccess":false}}}
<- {"id":3,"result":{"turn":{"id":"...","status":"inProgress","items":[],"itemsView":"notLoaded",...}}}
```

- Input types: `text`, `image` (`url` or `fileId`), `localImage {path}`, `audio`, `localAudio`, `skill {name,path}`, `mention {name,path}`. [doc]
- Model, effort, cwd, policies and summary **stick for later turns**. `outputSchema` applies to one turn. [doc]
- **The sandbox has two spellings.** `thread/start.sandbox` is `"workspace-write"`; `turn/start.sandboxPolicy` is `{"type":"workspaceWrite"}`. Mixing them gives `-32600`. [ran]
- **`turn/start` during a running turn does not queue or fail.** It steers: the response has the *same* turn id and there is no second `turn/started`. If hush wants a queue, hush keeps it. [ran: `turn_start_while_active`]

### turn/steer

`{threadId, expectedTurnId, input, clientUserMessageId?}` returns `{turnId}`. A wrong id gives ``expected active turn id `nope` but found `...` ``. The steered text appears as another `userMessage` item in the same turn. Review and compact turns cannot be steered (`activeTurnNotSteerable`). [ran]/[doc]

### turn/interrupt

`{threadId, turnId}` returns `{}`, then `turn/completed` with `status:"interrupted"`. [ran]

- **A running command gets no `item/completed`.** Close open items yourself on every `turn/completed`. T3 has code for exactly this. [ran: `interrupt`], [t3]
- Subagent turns that start after the parent stopped need their own `turn/interrupt`. [t3]

### Ending

`turn/completed.turn.status` is `completed`, `interrupted` or `failed`. `turn.items` holds only a summary (the final message) or is empty. Build the transcript from `item/*`. [ran]

On failure: `thread/status/changed {type:"systemError"}`, then `error {error, willRetry, threadId, turnId}`, then `turn/completed` with `status:"failed"` and the same error. If `willRetry` is true the turn is still alive, so do not end it. [ran: `turn_error`]/[doc]

`codexErrorInfo` is a string or a one-key object. Worth handling: `usageLimitExceeded`, `rateLimitExceeded`, `contextWindowExceeded`, `unauthorized`, `modelNotFound`, `serverOverloaded`, `sandboxError`, `{httpConnectionFailed:{httpStatusCode}}`, `{responseStreamDisconnected:{...}}`. [doc]

A bad model name does not fail `thread/start`. It produces a `warning` and then a failed turn. [ran]

---

## 5. Transcript events

Every item has `item/started` and `item/completed` with the full item. **The completed item is the truth; deltas are for live display.** [doc]

| Notification | Payload | Notes |
|---|---|---|
| `thread/status/changed` | `status:{type:"idle"\|"active"\|"systemError"\|"notLoaded", activeFlags?}` | flags `waitingOnApproval`, `waitingOnUserInput` |
| `turn/started`, `turn/completed` | `threadId, turn` | |
| `item/agentMessage/delta` | `threadId, turnId, itemId, delta` | |
| `item/reasoning/summaryTextDelta` | plus `summaryIndex` | `summaryPartAdded` marks a new section |
| `item/reasoning/textDelta` | raw reasoning | not seen |
| `item/commandExecution/outputDelta` | `itemId, delta` | stdout and stderr mixed |
| `item/plan/delta` | `itemId, delta` | plan mode only |
| `turn/plan/updated` | `explanation, plan:[{step,status}]` | checklist; status `pending\|inProgress\|completed` |
| `turn/diff/updated` | `diff` | whole-turn git diff, resent in full each time |
| `serverRequest/resolved` | `threadId, requestId` | close the prompt |
| `thread/tokenUsage/updated` | section 7 | |
| `account/rateLimits/updated` | section 8 | |
| `mcpServer/startupStatus/updated` | `threadId, name, status, error, failureReason` | `starting\|ready\|failed\|cancelled` |
| `warning`, `configWarning`, `deprecationNotice`, `error`, `model/rerouted` | | show `model/rerouted`; it changes the price |

Safe to ignore: `turn/moderationMetadata`, `remoteControl/status/changed`, `thread/goal/cleared`, `account/updated` (sent about once per process). Real sessions will also send `hook/*`, `skills/changed` and startup events for the user's MCP servers, which I turned off while recording.

### Item types

`userMessage`, `agentMessage`, `reasoning`, `plan`, `commandExecution`, `fileChange`, `mcpToolCall`, `dynamicToolCall`, `collabAgentToolCall`, `subAgentActivity`, `webSearch`, `imageView`, `imageGeneration`, `sleep`, `functionCallOutput`, `hookPrompt`, `enteredReviewMode`, `exitedReviewMode`, `contextCompaction`. [doc] The docs page says `collabToolCall`; the wire says `collabAgentToolCall`. [ran]

- **agentMessage**: `phase` is `commentary`, `partial_answer`, `final_answer` or null. Only `final_answer` is the reply.
- **reasoning**: often has empty `summary` and `content`, even with `summary:"detailed"`. Do not render an empty block. [ran]
- **commandExecution**: `{command, cwd, processId, source, status, commandActions, aggregatedOutput, exitCode, durationMs}`.
  - `status` is `inProgress|completed|failed|declined`. A non-zero exit is `failed`.
  - **Early output can be missing from the deltas.** In `command_execution` the first line, `one`, never came as a delta but is in `aggregatedOutput`. Replace the streamed text when the item completes. [ran]
  - `command` is wrapped as `/bin/zsh -lc '...'`. Show `commandActions[].command`; its `type` is `read|listFiles|search|unknown`.
- **fileChange**: `{changes:[{path, kind, diff}], status}`. `path` is absolute. `kind` is `{type:"add"}`, `{type:"delete"}` or `{type:"update", move_path}`. **For `add`, `diff` is the raw file content, not a diff.** For `update` it is hunks without file headers. [ran]
- **mcpToolCall**: `{server, tool, arguments, status, result:{content,structuredContent}|null, error:{message}|null, readOnlyHint}`.
- **contextCompaction**: sent on compaction. `thread/compact/start` runs it as its own turn. [ran]

### Plans

- **Checklist** (`turn/plan/updated`): could not be triggered. Luna 6, Luna 5.6 and Terra 6.1 were each asked to use `update_plan`; none produced the event, and Terra answered that it had no such tool. The shape above comes from the schema. The UI must work without it. [ran]
- **Plan mode** (experimental): `turn/start.collaborationMode {mode:"plan", settings:{model, reasoning_effort, developer_instructions:null}}` gives a `plan` item with Markdown in `text`. [ran: `plan_mode_experimental`]

---

## 6. Approvals and other server requests

Order: `item/started`, status flag `waitingOnApproval`, **request**, your response, `serverRequest/resolved`, `item/completed`. Requests can also be cleared by the server (turn ended or interrupted), so close the prompt on `serverRequest/resolved` even if you never answered. [ran]/[doc]

| Request | Response `result` |
|---|---|
| `item/commandExecution/requestApproval` | `{"decision": D}` |
| `item/fileChange/requestApproval` | `{"decision":"accept"\|"acceptForSession"\|"decline"\|"cancel"}` |
| `item/permissions/requestApproval` | `{"permissions":{"network"?:{"enabled":true},"fileSystem"?:{...}},"scope":"turn"\|"session"}` |
| `mcpServer/elicitation/request` | `{"action":"accept"\|"decline"\|"cancel","content":{...}\|null,"_meta":null}` |
| `item/tool/requestUserInput` (experimental) | `{"answers":{"<questionId>":{"answers":["label"]}}}` |
| `item/tool/call` (experimental) | `{"contentItems":[{"type":"inputText","text":"..."}],"success":true}` |
| `account/chatgptAuthTokens/refresh`, `attestation/generate` | never opted into; answer with a JSON-RPC error |
| `applyPatchApproval`, `execCommandApproval` | deprecated legacy API |

`D` is `"accept"`, `"acceptForSession"`, `"decline"`, `"cancel"`, `{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["touch","x"]}}`, or `{"applyNetworkPolicyAmendment":{"network_policy_amendment":{...}}}`.

- **decline** = this action is refused and the turn goes on. **cancel** = refused and the turn ends as `interrupted`. The item is `declined` in both. [ran: `approval_declined`, `approval_cancel`]
- `availableDecisions` arrives on the wire but only the experimental schema has it. It listed `accept`, the amendment and `cancel`, **not `decline`**, yet `decline` worked. Use it as a hint for buttons, not as a whitelist. [ran]
- `acceptWithExecpolicyAmendment` is a lasting "always allow" rule. Label it that way. [inferred]
- The file change request has no paths or diff. Look up the `fileChange` item by `itemId`. [ran]
- One item can have several approvals. Key prompts by the JSON-RPC `id`, not `itemId`. If `networkApprovalContext {host,protocol}` is set, ask about the host, not the command. [doc]
- Permission requests: return only what you grant; `{"permissions":{},"scope":"turn"}` grants nothing [inferred]. The tool that sends them is off by default (`features.request_permissions_tool`), so recording it needed that flag. [ran]

### MCP tool approval uses the elicitation request

A tool without `readOnlyHint:true` triggers `mcpServer/elicitation/request` with an **empty form** and this metadata [ran: `mcp_tool_approval`]:

```json
{"mode":"form","message":"Allow the hush_fixture MCP server to run tool \"save_note\"?",
 "_meta":{"codex_approval_kind":"mcp_tool_call","persist":["session","always"],"tool_name":"save_note",
          "tool_params":{"text":"hi"},"tool_params_display":[...]},
 "requestedSchema":{"type":"object","properties":{}}}
```

If `_meta.codex_approval_kind == "mcp_tool_call"`, show an approve/deny prompt and answer `{"action":"accept","content":{},"_meta":null}`. Otherwise render the form or open the URL. `persist` lists the "remember" choices on offer; the reply shape for them was not tested.

### Policy values

- `approvalPolicy`: `"untrusted"`, `"on-request"`, `"never"`, or `{"granular":{"sandbox_approval":b,"rules":b,"mcp_elicitations":b,"request_permissions":b,"skill_approval":b}}`.
- **`never` also refuses MCP prompts.** A write tool fails with "MCP tool call requires approval, but approval policy is never", and genuine elicitations are auto-declined. [ran] For full access T3 uses `granular` with only `mcp_elicitations:true`. [t3]
- Sandbox for threads: `read-only`, `workspace-write`, `danger-full-access`. For turns: `readOnly`, `workspaceWrite`, `dangerFullAccess`, `externalSandbox`.

| hush mode (T3's mapping [t3]) | approvalPolicy | reviewer | sandboxPolicy |
|---|---|---|---|
| Ask for everything | `untrusted` | `user` | `readOnly` |
| Accept edits | `on-request` | `user` | `workspaceWrite` |
| Auto | `on-request` | `auto_review` | `workspaceWrite` |
| Full access | granular, only `mcp_elicitations` | `user` | `dangerFullAccess` |

---

## 7. Tokens and estimated cost

```json
{"method":"thread/tokenUsage/updated","params":{"threadId":"...","turnId":"...","tokenUsage":{
  "total":{"totalTokens":24466,"inputTokens":24353,"cachedInputTokens":21708,"cacheWriteInputTokens":0,"outputTokens":113,"reasoningOutputTokens":0},
  "last": {"totalTokens":12251,"inputTokens":12242,"cachedInputTokens":12108,"cacheWriteInputTokens":0,"outputTokens":9,"reasoningOutputTokens":0},
  "modelContextWindow":258400}}}
```

- **`total`** = running sum for the *thread*, across turns. **`last`** = the most recent *model response*, not the turn. A turn with one tool call sends this event twice. [ran]
- Turn usage = `total` at the end minus `total` at the start, or the sum of `last` during the turn.
- Context used = `last.totalTokens / modelContextWindow`. The window can be null.
- `totalTokens = inputTokens + outputTokens`. Cached is inside input; reasoning is inside output. [ran] Cache writes are also inside input. [t3]; only 0 was seen here.
- After compaction, `last` has a `totalTokens` (the new context size) with every other field 0, and `total` does not move. So `total` misses the cost of compaction. [ran: `compaction`]
- A subagent has its own thread and its own counts. **The parent's total leaves them out**, so add them up. [ran]
- Even a one-word reply used about 12K input tokens, mostly cached. [ran]

### Price table

Codex sends no price in these events. Standard rates, USD per 1M tokens, from <https://developers.openai.com/api/docs/pricing>, read 2026-12-25. These are all the models `model/list` returned.

| Model id | Listed | Input | Cached | Cache write (30 min) | Output |
|---|---|---|---|---|---|
| gpt-6.3-astra (default) | yes | 8.00 | 0.40 | 10.00 | 40.00 |
| gpt-6.2-astra | yes | 8.00 | 0.40 | 10.00 | 40.00 |
| gpt-6-astra | yes | 10.00 | 1.00 | 12.50 | 50.00 |
| gpt-6.2-sol | yes | 2.00 | 0.10 | 2.50 | 10.00 |
| gpt-6.1-sol | yes | 2.00 | 0.10 | 2.50 | 10.00 |
| gpt-6-sol | yes | 2.00 | 0.20 | 2.50 | 10.00 |
| gpt-6.1-terra | yes | 1.00 | 0.05 | 1.25 | 5.00 |
| gpt-6-luna | yes | 0.10 | 0.01 | 0.125 | 0.50 |
| gpt-5.6-luna | yes | 0.20 | 0.02 | 0.25 | 1.20 |
| gpt-5.6-sol | hidden | 5.00 | 0.50 | 6.25 | 30.00 |
| gpt-5.6-terra | hidden | 2.00 | 0.20 | 2.50 | 12.00 |
| gpt-reserve, codex-auto-review | hidden | no published price: show "unknown", not 0 | | | |

- **Fast** (`serviceTier:"priority"`): 2x every rate above.
- **Ultrafast** (`ultrafast`): `model/list` offered it only on gpt-6.2-sol: 6.00 / 0.30 / 7.50 / 30.00. That is a promotion ending 2027-02-28, after which it is 6x Standard.
- **Long context**: a request over 272,000 input tokens costs 2x input and cache and 1.5x output for the whole request. The window reported for the models I ran was 258,400, so it should not trigger for those. [inferred]

```
per response, using `last`:
cost = (input - cached - cacheWrite)*in + cached*cachedRate + cacheWrite*writeRate + output*out
```

Take the model and tier in force for that response, and follow `model/rerouted`.

**Label it "API-equivalent estimate".** On a ChatGPT plan the user pays nothing per token, and OpenAI states: "API prices don't estimate included tasks." ([plan pricing](https://learn.chatgpt.com/docs/pricing)). That page also has a credit rate card (for example 6.3 Astra 200 / 10 / 1,000 credits per 1M input / cached / output; 6.2 Sol 50 / 2.5 / 250; 6 Luna 2.5 / 0.25 / 12.5) with no cache-write charge.

`account/usage/read {threadId}` has a `threadUsage` with `estimatedUsageCreditsMicros` and `estimatedUsageUsdMicros`. Here it returned `null` right after a turn and 5 s later, so do not depend on it. [ran: `thread_usage_read`]

---

## 8. Usage limits view

### Read

```jsonc
-> {"id":4,"method":"account/rateLimits/read"}        // params omitted, null or {} all accepted
<- {"id":4,"result":{
     "ordinaryUsageAllowed":true,
     "rateLimits":{ <snapshot> },                       // old single-bucket view
     "rateLimitsByLimitId":{"codex":{
        "limitId":"codex","limitName":null,"normalModelSlug":null,
        "primary":{"usedPercent":74,"windowDurationMins":10080,"resetsAt":1798324432},
        "secondary":null,
        "credits":{"hasCredits":false,"unlimited":false,"balance":"0"},
        "individualLimit":null,"spendControlReached":false,
        "planType":"pro","rateLimitReachedType":null}},
     "rateLimitResetCredits":{"availableCount":0,"credits":[]},
     "accountId":"...","rateLimitUpsell":null}}
```

Real response with the account id removed. [ran: `account_rate_limits_models`] It is a stable method, needs no thread and starts no turn, so it can be polled from a short-lived or idle app-server.

### Fields

| Field | Meaning |
|---|---|
| `rateLimitsByLimitId` | Prefer this; fall back to `rateLimits` if null. `"codex"` is the main allowance. Other keys are separate model quotas: label them with `limitName`. |
| `primary`, `secondary` | **Positions, not "5 hour" and "weekly".** Either may be null. Name them from `windowDurationMins`. |
| `usedPercent` | Percent **used**, 0-100. Clamp it. |
| `windowDurationMins` | 300 = 5 hours, 10080 = weekly. May be null. |
| `resetsAt` | Unix **seconds** (item timestamps are in ms). May be null. |
| `ordinaryUsageAllowed` | The backend's yes/no for included usage. Null = unknown. The schema says clients "must not infer recovery from percentages or reset times". |
| `planType` | `free go plus pro prolite promax team business enterprise edu ... unknown` (23 values). Fall back to the raw string. |
| `credits` | `{hasCredits, unlimited, balance}`; `balance` is a decimal **string** or null. |
| `individualLimit` | Spend cap: `{limit, used, remainingPercent, resetsAt, unit:"credit"\|"usd"}`. Note **remaining** percent here. `limit` can be `"unlimited"`; then ignore the percent. |
| `spendControlReached` | Whether that cap is hit. Null = unknown. |
| `rateLimitReachedType` | null, `rate_limit_reached`, `workspace_{owner,member}_credits_depleted`, `workspace_{owner,member}_usage_limit_reached` |
| `rateLimitResetCredits` | Earned resets. `availableCount` is authoritative. `credits` may be null (count only) or capped; rows have `expiresAt`, `title`, `status`. |

**The Pro account tested has one window, weekly, in `primary`, with `secondary` null.** The docs agree: "Pro plans currently have no five-hour limit." Plus and Standard Business do have a five-hour period. [ran]/[doc] A UI hard-wired to "primary = 5h" shows the wrong thing. No account with two windows was available, so there is no fixture for that shape.

If `windowDurationMins` is missing, T3 assumes 5 h for primary and weekly for secondary, and monthly for primary on `free`/`go`. [t3]

### Live updates

`account/rateLimits/updated {rateLimits:<snapshot>}` arrives after every model response, next to the token event. [ran] It is thinner than the read:

- One snapshot only. Merge by `limitId`; never let another bucket overwrite `codex`.
- No `ordinaryUsageAllowed`, no reset credits. `spendControlReached` was null here while the read said `false`. So **null in an update means "not sent"**: keep the old value. [ran]
- Values are cached per session and can be older than a fresh read. [t3]

Suggested policy [inferred]: read on daemon start, when the view opens, when `resetsAt` passes and after a `usageLimitExceeded` error; merge updates in between; show "as of hh:mm".

### Errors

- Logged out: `-32600 "codex account authentication required to read rate limits"`. [ran]
- API key login: these are ChatGPT limits, so expect an error. Hide the view and show the cost estimate. [inferred]
- `error.data.reason:"usageUnavailable"`: hide, do not retry. [doc]

### Related calls

- `account/usage/read` returns `{summary:{lifetimeTokens, peakDailyTokens, longestRunningTurnSec, currentStreakDays, longestStreakDays}, dailyUsageBuckets:[{startDate, tokens}]}`. Good for a history chart; any field may be null. Fixture values are fake. [ran]
- `account/rateLimitResetCredit/consume {idempotencyKey, creditId?}` **spends** an earned reset. Only on an explicit click with confirmation. Outcomes: `reset`, `alreadyRedeemed`, `nothingToReset`, `noCredit`. Re-read afterwards. [doc]

---

## 9. Subagents

Children are full threads on the same connection. **There was no `thread/started` for a child**; the first sign is an event with an unknown `threadId`. [ran]

The wire shape depends on the parent model's `multiAgentVersion` in `model/list`:

**v2** (most current models, `subagent.jsonl`):
1. `subAgentActivity {kind:"started", agentThreadId, agentPath:"/root/ping_only", model, reasoningEffort}` on the parent.
2. The child's own `turn/started`, items, usage and `turn/completed`, under the child's `threadId`.
3. `collabAgentToolCall {tool:"wait", receiverThreadIds:[], agentsStates:{}}` on the parent. The arrays are empty, so it does not say who is awaited.
4. `subAgentActivity {kind:"completed", agentThreadId}` with a **new** item id. Match on `agentThreadId`.

The child's prompt never appears in v2.

**v1** (`gpt-5.6-luna`, `subagent_v1_model.jsonl`): `collabAgentToolCall {tool:"spawnAgent", prompt, model, reasoningEffort, receiverThreadIds, agentsStates:{"<id>":{status, message}}}`. `receiverThreadIds` is empty at start and filled at completion. `wait` then returns the child's final message.

- `turn.rootTurnId` on the child equals the parent's turn id. It is the most reliable link. [ran]
- `turn/completed` for a child is not the end of the user's turn. Filter by `threadId`. [ran]
- Child approvals should arrive with the child's `threadId`; not tested. [inferred]
- `tool`: `spawnAgent sendInput resumeAgent wait closeAgent sendMessage followupTask interruptAgent listAgents`. Agent status: `pendingInit running interrupted completed errored shutdown notFound`. [doc]
- Limit: `agents.max_concurrent_threads_per_session`. Custom agents: `~/.codex/agents/` or `.codex/agents/`. Models delegate when asked; effort `ultra` delegates on its own. [doc]

---

## 10. MCP servers, instructions, models

### An MCP server per session

```json
{"config":{"mcp_servers":{"hush":{"command":"/path/hush-mcp","args":["--thread","..."],"env":{}}}}}
```

- Passed in `thread/start.config`, it is **added to** the user's own servers; it does not replace them. The table form, `"mcp_servers.hush":{...}` and `"mcp_servers.hush.command"` all worked. [ran]
- HTTP: `url` with `bearer_token_env_var` or `env_http_headers`, so that secrets stay out of the request. [doc]
- Useful keys: `required`, `startup_timeout_sec` (10), `tool_timeout_sec` (60), `enabled_tools`, `default_tools_approval_mode`. [doc]
- `thread/start` returns before servers are ready. A broken server gives `status:"failed"` and the thread carries on; with `required:true`, `thread/start` itself fails with `-32603`. [ran]
- Annotate hush's read-only tools with `readOnlyHint:true` or every call asks for approval. [ran]
- `-c key=value` also works process-wide, but `--help` now calls it "Deprecated". Prefer `config`. In `-c`, quoted segments break: `mcp_servers."computer-use".enabled=false` makes app-server die at startup with plain text on stderr and no JSON; without the quotes it works. [ran]

### Instructions

`developerInstructions` adds to Codex's prompt and works. [ran] `baseInstructions` is a separate field for the base prompt; leave it alone. [inferred] AGENTS.md files still load; `instructionSources` in the response lists them. [ran]

### model/list

`{includeHidden?, limit?, cursor?}` returns `data[]` with `id, displayName, description, hidden, isDefault, supportedReasoningEfforts:[{reasoningEffort,description}], defaultReasoningEffort, serviceTiers:[{id,name}], inputModalities, multiAgentVersion, upgrade`. [ran]

- Treat effort as an open string. Seen: `low medium high xhigh max ultra persistent`. `ultra` is missing on the Luna models; `persistent` is only on 6.3 Astra.
- The catalog depends on the account and on the client name. It is cached in `~/.codex/models_cache.json`, shared by all Codex clients and refreshed at startup, so the first answer can be stale. T3 waits for the refresh and lists again. [t3]

---

## 11. Install, update, login check

| Task | Command |
|---|---|
| Install | `curl -fsSL https://chatgpt.com/codex/install.sh \| sh`, or `npm install -g @openai/codex`, or `brew install --cask codex` [doc] |
| Update | `codex update` if the build supports self-update; `brew upgrade --cask codex`; npm install again [doc] |
| Version | `codex --version` prints `codex-cli 0.180.0` [ran] |
| Latest | `https://registry.npmjs.org/@openai/codex/latest` field `version`, or GitHub releases tag `rust-v0.180.0` [ran] |
| Logged in? | `codex login status`: exit **0** in, exit **1** out. The text ("Logged in using ChatGPT", "Not logged in") goes to **stderr**; stdout is empty [ran] |
| Health | `codex doctor --json`, described as "redacted" [doc] |

`codex update` may restart the shared background server and interrupt other work, so ask first. [doc]

Over the protocol, `account/read {"refreshToken":false}` returns `account.type` (`chatgpt`, `apiKey`, ...), `planType`, plus **email, user id and account ids**. Keep `type` and `planType`; never log the rest. Logged out = `account:null` with `requiresOpenaiAuth:true`. [ran]

GUI apps on macOS do not get the shell `PATH`. Look in `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin` and npm's global bin. [inferred]

---

## 12. Where things live

`$CODEX_HOME` defaults to `~/.codex`. The `initialize` response returns the real path.

| What | Where |
|---|---|
| Config | `~/.codex/config.toml`; project `.codex/config.toml` (trusted projects only); `/etc/codex/config.toml` |
| Precedence, high to low | CLI flags and overrides, project, profile file, user, cloud-managed, system, defaults [doc] |
| MCP servers | `[mcp_servers.<name>]` in config; `codex mcp list --json` |
| Skills | `~/.agents/skills`; `.agents/skills` in each folder from cwd up to the repo root; `/etc/codex/skills`. Use `skills/list {cwds:[..]}` |
| Instructions | `~/.codex/AGENTS.override.md`, else `AGENTS.md`; then the same from repo root down to cwd. 32 KiB total |
| Agents, hooks | `~/.codex/agents/`, `~/.codex/hooks.json` |
| Sessions | `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`. Use `thread/*` calls instead of parsing |
| Credentials | `~/.codex/auth.json` or OS keyring. **Never open** |

---

## 13. Fixtures

One `{"dir":"in"|"out","msg":...}` per line, `out` = from Codex. Model `gpt-6-luna` at low effort unless noted.

| File | Shows |
|---|---|
| `text_turn` | handshake and one reply |
| `command_execution` | streamed output, non-zero exit, output missing from deltas |
| `file_change` | add, then update; turn diffs |
| `approval_accepted`, `approval_declined`, `approval_cancel` | command approvals |
| `file_change_approval_accepted`, `file_change_approval_declined` | patch approvals |
| `interrupt` | command left without `item/completed` |
| `two_turns` | cumulative usage across turns |
| `steer`, `turn_start_while_active` | input during a turn |
| `mcp_tool_call`, `mcp_tool_approval`, `mcp_elicitation` | MCP |
| `subagent` (v2), `subagent_v1_model` (gpt-5.6-luna) | both subagent shapes |
| `resume_first_run`, `resume_fork_read_delete` | the same thread in two processes |
| `compaction`, `reasoning_summary`, `developer_instructions`, `turn_error` | |
| `account_rate_limits_models` | `model/list`, `account/read`, rate limits, usage |
| `thread_usage_read` | per-thread usage (null), `items/list`, archive, delete |
| `permissions_request` | with `features.request_permissions_tool=true` |
| `plan_mode_experimental`, `request_user_input_experimental` | with `experimentalApi:true` |

**Sanitised:** paths, host name, installation id, email, user id, account ids, and the numbers in `account/usage/read`. Thread, turn and item ids and timestamps are real, so ordering and timing hold.

**Recorded with** the user's hooks, plugins, apps, memories and MCP servers switched off by `-c`. Real sessions are noisier.

**Not covered:** `turn/plan/updated`, a two-window or exhausted rate limit, `willRetry:true` errors, network approvals, URL elicitations, web search, images, approvals from a subagent, API key login.
