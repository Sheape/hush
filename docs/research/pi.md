# pi harness adapter: research notes

Subject: `pi` (`@earendil-works/pi-coding-agent`) 1.11.0, released 2026-12-21, on macOS arm64. Researched 2026-12-25. Reference adapter: T3 Code `packages/provider-pi` at `be5b14d842` (MIT).

Evidence tags:

- **[V]** verified by running pi 1.11.0 here. Fixtures are in `crates/hush-harness/tests/fixtures/pi/`.
- **[D]** pi's shipped docs or package source (`docs/*.md`, `dist/**`), or T3 Code source. Not exercised.
- **[I]** inferred.

## 0. Facts most likely to trip an implementer

1. **pi has no approvals.** Every tool runs immediately with the user's permissions. To ask the user, hush must inject an extension with a `tool_call` hook (§3). [V]
2. **A provider login being offered by pi does not make it allowed.** With a Claude subscription login, pi sends Claude Code's identity; with a Copilot login, it sends VS Code Copilot Chat's identity (§1). [D]
3. **The end of a turn is `agent_settled`, not `agent_end`.** The `prompt` response only means "accepted". [V]
4. **Provider errors are not `response` errors.** `prompt` succeeds, then the assistant `message_end` has `stopReason:"error"` and `errorMessage`, then `agent_settled {aborted:false}`. [V]
5. **`tool_execution_start` is emitted before the approval dialog.** Do not show the tool as running while a dialog is open. A declined tool still gets `tool_execution_end` with `isError:true`, without `durationMs`. [V]
6. **Aborting does not cancel an open dialog on the wire.** No event says so; hush must dismiss it when the turn settles. [V]
7. **A dialog raised in an extension's `session_start` kills the process with exit code 0.** pi prints the request but is not reading stdin yet, so it cannot be answered. [V]
8. **`set_thinking_level` accepts anything.** `"ultra"` returned `success:true` and set the level to `off`. Validate against `get_available_thinking_levels`. [V]
9. **An unknown `--model` is only a stderr warning** when the provider is known; the failure arrives on the first turn. `set_model` does reject it. [V]
10. **An aborted streaming reply reports zero usage**, although tokens were spent. [V]
11. **User extensions change everything**: startup went from about 1 s to 6-7 s, 24 tools were active instead of 4, 86 commands were listed, and an installed MCP extension can replace built-in MCP (§5). [V]
12. **Killing pi too early can log the user out** (§2.8). [D]

## 1. Terms

pi itself is MIT licensed (`package.json`, `github.com/earendil-works/pi`), so driving the binary is fine. The risk is in which *provider credential* pi uses. All pages below were read on 2026-12-25 through a fetch service whose copies dated from 2026-12-01 to 2026-12-24. This is a reading of public pages, not legal advice.

| pi provider id | Login | Verdict | Why |
|---|---|---|---|
| any, `authType: api_key` | API key | Fine | Pay-per-use key under the provider's API terms. Plan keys have their own rules, see Kimi below. |
| `openai` | Sign in with ChatGPT | Fine, preferred for ChatGPT plans | OpenAI lists Pi as an open-source integration. |
| `openai-codex` | ChatGPT (Codex) | Low risk | pi identifies itself honestly (`originator: pi`), but uses the Codex client id rather than the Sign in with ChatGPT flow. OpenAI's Pi listing is on the Sign in with ChatGPT page. |
| `google-ai-ultra` | Google AI Ultra | Fine until 2027-01-09 | Google lists Pi in a fixed pilot. Prompts may be logged and used for training. |
| `kimi-coding` | API key or sign-in | Fine if interactive | Plan is for interactive use only. Do not run scheduled or batch jobs on it. |
| `github-copilot` | GitHub device login | **Unendorsed: warn** | GitHub names OpenCode and Zed as partners, not Pi. pi presents itself as VS Code. |
| `anthropic`, `authType: oauth` | Claude Pro/Max/Ultra | **Risky: warn strongly** | See below. |
| Antigravity or Gemini CLI OAuth (third-party extension only) | Google | **Prohibited: block or warn strongly** | See below. |
| `xai`, `meta`, others | Sign-in | Not checked | Treat as unknown. |

### Claude subscription login

- Anthropic, [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance) (undated, copy of 2026-12-24): "Anthropic does not permit third-party developers to offer Claude.ai login into their own applications, or to route requests through Free, Pro, Max, or Ultra plan credentials on behalf of their users." It "reserves the right to take measures to enforce these restrictions and may do so without prior notice."
- Anthropic, [Log in to your Claude account](https://support.claude.com/en/articles/13189465-log-in-to-your-claude-account) (undated, copy of 2026-12-20): "Use of third-party tools that misrepresent their identity to Anthropic's servers, attempt to route third-party traffic against subscription limits, or otherwise violate applicable terms or policies is prohibited and such use may be enforced against." The same page says Anthropic "may at its discretion allow paid subscribers who have enabled usage credits to use certain third-party tools". It names none.
- pi does misrepresent its identity on this path [D]. In `pi-ai/dist/api/anthropic-messages.js` an OAuth token selects `user-agent: claude-cli/<version>`, `x-app: cli` and the system block "You are Claude Code, Anthropic's official CLI for Claude." A source comment calls it "Stealth mode".
- pi's own TUI warning [D]: "Third-party harness usage draws from extra usage and is billed per token, not your Claude plan limits." **It is raised by interactive-mode code only, so an RPC client never sees it.**
- Also counts as this path: `ANTHROPIC_OAUTH_TOKEN` in the environment.
- `earendil-works/pi-claude-code` is an extension that routes model calls through the user's own `claude -p`. Its README says "The future of this extension is uncertain." It avoids the identity problem but still sends another harness's traffic to plan limits, so treat it as grey [I]. For a Claude plan, hush should use its Claude Code adapter.

### Google Antigravity and Gemini CLI

- [Antigravity terms](https://antigravity.google/terms) (undated, copy of 2026-12-24) prohibit "using entitlements or credentials (such as OAuth tokens) provided by the Antigravity service directly within third-party software, tools, or services outside the official Antigravity runtime". "Violations may result in suspension of your Antigravity access".
- Google, [AI Ultra plan in eligible coding agents](https://aistudio.google.com/docs/google-ai-plan-in-other-apps) (copy of 2026-12-23): reusing an Antigravity login "violates the Google Antigravity Additional Terms of Service, even inside an eligible app."
- Google acknowledged flagging accounts for this: [gemini-cli discussion 20632](https://github.com/google-gemini/gemini-cli/discussions/20632), 2026-02-27.
- pi removed built-in Gemini CLI and Antigravity support in 0.71.0 (2026-04-30) [D]. It returns only through community extensions such as `pi-agy`, whose README says "Unofficial integration" and offers multi-account quota failover. That failover is a further reason to refuse it.
- The built-in `google-ai-ultra` provider is separate and allowed: Google's [announcement](https://blog.google/innovation-and-ai/technology/developers-tools/google-ai-ultra-eligible-coding-agents) of 2026-12-09 names Pi, "through January 9, 2027".

### GitHub Copilot

- GitHub, [2026-01-16](https://github.blog/changelog/2026-01-16-github-copilot-now-supports-opencode/): "GitHub is officially supporting using your Copilot Pro, Pro+, Business, or Enterprise subscription with OpenCode." A similar post for Zed is dated 2026-02-19. I found no GitHub statement about Pi, for or against.
- pi sends `User-Agent: GitHubCopilotChat/0.35.0`, `Editor-Version: vscode/1.107.0`, `Copilot-Integration-Id: vscode-chat` [D]. At login it also posts to `/models/<id>/policy` for models whose policy is `unconfigured`, which enables them on the account [D].
- [GitHub Terms, section H](https://docs.github.com/en/site-policy/github-terms/github-terms-of-service): API abuse "may result in the temporary or permanent suspension of your Account's access to the API."

### ChatGPT and Kimi

- OpenAI, [Sign in with ChatGPT](https://learn.chatgpt.com/docs/sign-in-with-chatgpt) (copy of 2026-12-23) lists under "Open-source integrations": OpenClaw, OpenCode, Pi, T3. The [quickstart](https://developers.openai.com/siwc/quickstart) says "ChatGPT plan usage is available to all open-source partners and selected private clients."
- Kimi, [community guidelines](https://www.kimi.com/code/docs/en/kimi-code/community-guidelines.html) (copy of 2026-12-21): "Don't use Kimi Code for non-interactive automation". Its [membership guide](https://www.kimi.ai/help/kimi-code/membership-guide) says tampering with the User-Agent "may result in suspension of membership benefits." I did not check which User-Agent pi sends to Kimi.

### What hush should do

1. Use pi only through `pi --mode rpc` and `pi auth check`. Never read `auth.json`, and never run `pi auth print-api-key`, `pi auth print-bearer-token` or `pi auth check --credentials`.
2. Before the first turn on a provider, classify it by the active model's `provider` plus `authType` from `pi auth check` (§6). Warn on `anthropic` with `oauth` (one-time acknowledgement, recommend the Claude Code adapter or an API key) and on `github-copilot`.
3. Block or strongly warn on providers that an Antigravity or Gemini CLI extension registers. `pi auth check` cannot see extension providers, so match on provider id and package name. The provider id such extensions use was not checked.
4. Do not launch pi logins from hush. Tell the user to run `pi auth login <provider>` in a terminal.
5. Do not offer scheduled runs on Kimi plan credentials.

## 2. RPC protocol

### 2.1 Launch

```
pi --mode rpc [--session <file> | --session-id <id> | --no-session] [--model provider/id] [--thinking level] [flags]
```

cwd is the project folder. Ready in about 1 s without extensions [V]. There is **no hello or ready event**: send `get_state` and wait for its response [V]. `@file` arguments are rejected in RPC mode [D].

`--mode json` is the one-shot sibling: same events plus a leading `{"type":"session",...}` header, no stdin protocol [D].

### 2.2 Framing

- Strict JSONL: one object per `\n`. Accept a trailing `\r`. Do **not** split on U+2028 or U+2029, which occur raw inside strings [D]. In Rust, split bytes on `0x0A` and then decode.
- stdout carries protocol only. stderr carries free text, including extension crashes; never parse it, and avoid logging it verbatim because it may hold prompts or secrets.
- Lines can be large: images are inline base64, and `turn_end`, `agent_end`, `get_messages` and `get_entries` repeat full messages. T3 caps a record and drops oversized ones instead of failing. Do not use a small fixed line limit.
- Keep reading stdout. pi honours backpressure and will stall [D].
- `id` is optional and must be a string. Correlate by `id`, not order. Events carry no id [D]. Malformed JSON gives `{"type":"response","command":"parse","success":false,...}` with no `id` [V]. An unknown command echoes its type as `command` [V].

### 2.3 Commands

`{"id":"h1","type":<command>,...}` gives `{"id":"h1","type":"response","command":<command>,"success":true,"data":...}` or `{...,"success":false,"error":"text"}`. Errors are strings with no codes.

| Command | Fields | Response `data` / notes |
|---|---|---|
| `prompt` | `message`, `images?`, `streamingBehavior?: "steer"\|"followUp"` | `{disposition: "started"\|"queued"\|"handled"}`. While a run is active, omitting `streamingBehavior` fails: "Agent is already processing..." [V]. `handled` means an extension command consumed it and **no `agent_settled` follows** for it. |
| `steer`, `follow_up` | `message`, `images?` | `{disposition: "queued"\|"handled"}`. Extension commands are not allowed here. |
| `abort` | | No data. Responds after the session is idle; `agent_settled` arrives first [V]. |
| `clear_queue` | | `{steering: string[], followUp: string[]}`. Send before `abort`. |
| `get_state` | | See 2.6. |
| `get_messages` | | `{messages}` |
| `get_entries` | `since?` | `{entries, leafId}`. Entry ids are durable cursors. Unknown `since` fails [V]. |
| `get_tree` | | `{tree, leafId}` |
| `get_last_assistant_text` | | `{text \| null}` |
| `get_session_stats` | | See §4. |
| `get_available_models` | | `{models}`; only providers that have credentials. |
| `set_model` | `provider`, `modelId` | Full model. Two fields, not `provider/id`. |
| `cycle_model` | | `{model, thinkingLevel, isScoped}` or `null` |
| `set_thinking_level` | `level` | No data; `thinking_level_changed` is emitted if it changed. |
| `cycle_thinking_level` | | `{level}` or `null` |
| `get_available_thinking_levels` | | `{levels}` |
| `set_steering_mode`, `set_follow_up_mode` | `mode: "all"\|"one-at-a-time"` | Default `one-at-a-time`. |
| `compact` | `customInstructions?` | `{summary, firstKeptEntryId, tokensBefore, estimatedTokensAfter, usage?, details}`. Small session: fails with "Nothing to compact (session too small)", plus `compaction_end` with `errorMessage` [V]. Use a long timeout: it is a model call. |
| `set_auto_compaction`, `set_auto_retry` | `enabled` | |
| `abort_retry`, `abort_bash` | | |
| `bash` | `command`, `excludeFromContext?` | `{output, exitCode, cancelled, truncated, fullOutputPath?}`; streams `bash_execution_update {id, delta}`. This is the user's `!cmd`, and it bypasses `tool_call` approval hooks. |
| `new_session` | `parentSession?` | `{cancelled}` |
| `switch_session` | `sessionPath` | `{cancelled}` |
| `fork` | `entryId` (a **user** message) | `{text, cancelled}` |
| `clone` | | `{cancelled}` |
| `get_fork_messages` | | `{messages: [{entryId, text}]}` |
| `set_session_name` | `name` | Also `--name`. Empty fails. |
| `export_html` | `outputPath?` | `{path}` |
| `get_commands` | | `{commands: [{name, description?, source: "extension"\|"prompt"\|"skill", sourceInfo}]}`. Invoke through `prompt` as `/name`; skills are `/skill:name`. TUI built-ins such as `/compact` are absent, so map `/compact` to the `compact` command as T3 does. |

`cancelled:true` comes with `success:true`: an extension vetoed the action. Check it.

`set_model` and `set_thinking_level` do not change the user's saved defaults: `settings.json` was untouched after these runs [V], and the RPC path does not pass `persist` [D].

### 2.4 Events

Plain text turn (`text-turn.jsonl`) [V]:

```
response(prompt) agent_start turn_start
message_start/_end role=system     (first turn of a session: full system prompt and tool schemas)
message_start/_end role=user
message_start role=assistant  stopReason:"pending"
message_update*  message_end  turn_end  agent_end  agent_settled
```

With tools, each model call is one `turn_start`..`turn_end`. After the assistant `message_end` come `tool_execution_start`, `tool_execution_update*`, `tool_execution_end`, then a `toolResult` `message_start`/`_end`, then `turn_end`.

| Event | Fields |
|---|---|
| `agent_start`, `turn_start` | none |
| `turn_end` | `message`, `toolResults` |
| `agent_end` | `messages`, `willRetry` |
| `agent_settled` | `aborted` |
| `message_start`, `message_end` | `message` (`message_end` is authoritative) |
| `message_update` | `usage`, `assistantMessageEvent` (delta only, no snapshot) |
| `tool_execution_start` | `toolCallId`, `toolName`, `args` |
| `tool_execution_update` | same plus `partialResult` |
| `tool_execution_end` | `toolCallId`, `toolName`, `result`, `isError`, `durationMs?` |
| `queue_update` | `steering`, `followUp` (complete queues, text only) |
| `compaction_start` / `compaction_end` | `reason: manual\|threshold\|overflow` / plus `result?`, `aborted`, `willRetry`, `errorMessage?` |
| `auto_retry_start` / `auto_retry_end` | `attempt`, `maxAttempts`, `delayMs`, `errorMessage` / `success`, `attempt`, `finalError?` |
| `summarization_retry_scheduled` / `_attempt_start` / `_finished` | retry of a compaction or branch summary |
| `thinking_level_changed`, `session_info_changed`, `entry_appended` | `level` / `name?` / `entry` |
| `bash_execution_update` | `id?`, `delta` |
| `extension_ui_request`, `extension_error` | §3 / `extensionPath`, `event`, `error` |

`assistantMessageEvent.type`: `text_start|text_delta|text_end`, `thinking_start|_delta|_end`, `toolcall_start|_delta|_end`, keyed by `contentIndex`. `toolcall_start` has `id` and `toolName`; `toolcall_end` has the full `toolCall`; `*_end` text is authoritative.

Notes:

- Roles seen or documented: `system`, `user`, `assistant`, `toolResult`, `bashExecution`, `custom`, `branchSummary`, `compactionSummary`. Extensions can add more, so decode unknown roles and event types leniently.
- Hide `role:"system"` messages. They are large, repeated in `agent_end`, and also appear mid-session when tools or prompt sections change.
- `stopReason`: `pending|stop|length|toolUse|error|aborted|deferred`.
- `toolCallId` can contain `|` and is about 85 characters for OpenAI models. Treat as opaque.
- `textSignature` and `thinkingSignature` are opaque provider payloads; the latter can be several KB of encrypted reasoning. Do not render.
- Thinking text is a provider summary and may be short or empty.
- `bash` updates start with `partialResult.content: []`. The docs make replace-or-append tool-specific, and these recordings have only one non-empty update each, so take the final text from `tool_execution_end`. `result.structuredContent` gives `output`, `truncated`, `exit_code`. `edit` gives `details.diff` and `details.patch` (unified diff) [V].

### 2.5 Steering and aborting

`steer.jsonl` [V]: a steer sent during a tool is delivered after that tool batch finishes, before the next model call. It does not interrupt the tool. Follow-ups run after that, all inside **one** `agent_start`..`agent_settled`. The user message appears as `message_start` only on delivery, so keep queued messages in a pending state driven by `queue_update`.

Abort [V]: during a tool, the tool ends with `isError:true` ("Command aborted"), then an extra empty assistant message with `stopReason:"aborted"` in its own turn, then `agent_settled {aborted:true}`, then the `abort` response. During text, the partial text is kept in `message_end`.

Abort with a queued steer (`abort-queued.jsonl`) [V]: the steer was consumed into the transcript as a user message and then aborted unanswered. pi's docs say abort may instead continue queued messages, and T3 notes other behaviour on versions before 0.86. So **always send `clear_queue` first** and give the returned text back to the user. `clear_queue` returns no images.

### 2.6 Sessions

`get_state` returns `model` (omitted if none), `thinkingLevel`, `isStreaming`, `isCompacting`, `steeringMode`, `followUpMode`, `sessionFile`, `sessionId`, `sessionName?`, `autoCompactionEnabled`, `messageCount`, `pendingMessageCount`.

- Default storage is `~/.pi/agent/sessions/<encoded cwd>/<timestamp>_<uuid>.jsonl`. Override with `--session-dir`. Leave it at the default so the user can open hush sessions with `pi --resume`.
- `sessionFile` is reported at once, but **the file does not exist until the first message** [V]. Resuming an unused session therefore fails.
- Resume: `--session <path>` keeps the same `sessionId` [V]. A partial id also works [V]. An unknown id exits 1 with a stderr message and no protocol output [V].
- `--session-id <id>` opens or creates with a chosen id (letters, digits, `.`, `_`, `-`) [V], scoped to the current directory [D]. Useful for storing hush's id before launch.
- A session records its cwd and runs there. If that folder is gone, RPC mode exits with an error [D].
- `fork {entryId}` makes a new session holding everything **before** that user message and returns its text for re-editing [V]. `clone` copies the whole branch [V]. Both switch the live process to the new session with **no event**, so call `get_state` afterwards. Same after `new_session` and `switch_session`. An extension command can also switch sessions; T3 re-reads state after a turn for this reason.
- CLI fork: `--fork <path|id>`, optionally with `--session-id <newId>`.
- To rebuild history, use `get_entries` instead of parsing files.

### 2.7 Images

`images: [{"type":"image","data":"<base64>","mimeType":"image/png"}]` on `prompt`, `steer`, `follow_up` [V for `prompt`]. No data-URL prefix. Check that `model.input` contains `"image"`. pi resizes to 2000 px by default. Other files have no attachment type; put the path in the text.

### 2.8 Shutdown and exit codes

| Trigger | Exit | |
|---|---|---|
| stdin EOF | 0 | about 0.03 s when idle [V] |
| SIGTERM | 143 | orderly [V] |
| SIGHUP | 129 | orderly [V] |
| SIGINT | killed by signal | no handler; never forward Ctrl-C [V] |
| second signal during shutdown | 143 or 129 at once | skips cleanup [D] |
| bad session id | 1 | stderr only [V] |
| dialog in `session_start` | 0 | looks like a clean exit [V] |

Close stdin, wait, then SIGTERM, then SIGKILL as a last resort. **Be patient.** pi's changelog (1.5.1, 2026-11-09) describes logins failing with `invalid_grant` because a client stopped pi while it was refreshing an OAuth token: the provider had rotated the token and pi had not saved it. pi now waits for the save on exit, so a quick SIGKILL is what can still cause it. T3 runs short probes with `--offline`, which skips the startup catalog refresh that triggers this. Do the same for probes, and allow at least 10 s before SIGKILL [I]. T3 allows only 1 s; do not copy that.

Start pi in its own process group so MCP servers and shell children can be reaped. `bash` tool children are detached, and only pi's own shutdown kills them.

## 3. Permissions and extension UI

pi "does not ask for approval before every tool call" (`docs/security.md`). There is no sandbox or permission mode. Flags can only restrict tools: `--tools`, `--exclude-tools`, `--no-tools`.

**What T3 does** [D]: writes its own extension to a cache folder and loads it with `--extension`. It hooks `tool_call`, and depending on `T3_PI_RUNTIME_MODE` calls `ctx.ui.confirm("Allow <tool>?", <args JSON>)`:

- `full-access`: never asks.
- `auto-accept-edits`: skips `edit` and `write`.
- `approval-required`: asks for everything except `read`, `grep`, `find`, `ls`, pi's own `tool_search`, and T3's own read-only MCP tools.
- `auto` is mapped to `approval-required`.

"Always allow this session" is kept on the T3 side, keyed by title plus message. Long arguments are cut at 4,000 characters with a SHA-256 of the whole input appended, so two different calls cannot share a grant.

A minimal gate, verified for allow (`mcp-tool.jsonl`), deny (`approval-denied.jsonl`) and abort while pending (`abort-pending-approval.jsonl`):

```ts
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
export default function (pi: ExtensionAPI) {
  pi.on("tool_call", async (event, ctx) => {
    if (["read", "grep", "find", "ls"].includes(event.toolName)) return;
    const ok = await ctx.ui.confirm(`Allow ${event.toolName}?`, JSON.stringify(event.input), { signal: ctx.signal });
    if (!ok) return { block: true, reason: `${event.toolName} was declined in Hush.` };
  });
}
```

Caveats: it is a UX gate, not a security boundary. Extensions run in-process and can do anything. A user extension may replace `read` under the same name, so check `sourceInfo.path` if that matters. MCP calls and nested codemode calls also pass through `tool_call` [D].

Put structured data in the dialog's `message` (for example JSON with the tool call id) so hush can link the dialog to the tool card. The request has no `toolCallId` field of its own.

### Extension UI wire format

`{"type":"extension_ui_request","id":uuid,"method":...}`

| Method | Extra fields | Reply |
|---|---|---|
| `select` | `title`, `options: string[]`, `timeout?` | `{value}` or `{cancelled:true}` |
| `confirm` | `title`, `message`, `timeout?` | `{confirmed: bool}` or `{cancelled:true}` |
| `input` | `title`, `placeholder?`, `timeout?` | `{value}` or `{cancelled:true}` |
| `editor` | `title`, `prefill?` | `{value}` or `{cancelled:true}` |
| `notify` | `message`, `notifyType?: info\|warning\|error` | none |
| `setStatus` | `statusKey`, `statusText?` (absent clears) | none |
| `setWidget` | `widgetKey`, `widgetLines?` (absent clears), `widgetPlacement?` | none |
| `setTitle`, `set_editor_text` | `title` / `text` | none |

Reply: `{"type":"extension_ui_response","id":<same id>, ...}`. It gets **no** `response`, and an unknown id is ignored silently. `timeout` is in ms and pi resolves the dialog itself, again with no event, so expire it locally. Status text can contain ANSI colour codes [V]: strip them. Requests can arrive outside a turn and before the first response [V].

## 4. Usage, cost, models

Per assistant message (`message_end.message.usage`) [V]:

```json
{"input":27,"output":5,"cacheRead":1289,"cacheWrite":0,"reasoning":0,"totalTokens":1321,
 "cost":{"input":2.7e-6,"output":2.5e-6,"cacheRead":1.289e-5,"cacheWrite":0,"total":1.809e-5,"totalFromProvider":false}}
```

- **Per model call, not cumulative.** Sum over assistant messages for a turn. Do not also count `turn_end` or `agent_end`, which repeat the same messages.
- `input` excludes cached tokens, so prompt size is `input + cacheRead + cacheWrite`. `reasoning` is already inside `output`. `cacheWrite1h?` is a subset of `cacheWrite`.
- `message_update.usage` is the running value for that one response and was all zeros until the end with OpenAI Codex.
- `cost` is USD computed from the catalog's list prices. On a subscription it is **notional**: label it "API equivalent". Custom models without prices report 0.
- `toolResult.usage?` holds nested model work (for example subagents) and is separate.
- Failed and aborted streams report zeros.

`get_session_stats` [V]: `{sessionFile, sessionId, userMessages, assistantMessages, toolCalls, toolResults, totalMessages, tokens:{input,output,cacheRead,cacheWrite,total}, cost, contextUsage?:{tokens,contextWindow,percent}}`. `tokens` and `cost` are cumulative for the session file, including abandoned branches, compaction and nested tool usage. `contextUsage` is current occupancy; `tokens` and `percent` are `null` right after compaction. `percent` is 0-100. Call it at `agent_settled`.

pi can spend while idle: `cacheWarming` defaults to `"idle"` and may refresh prompt caches for up to 30 minutes between runs when it estimates at least $0.05 saved [D]. This counts in session stats, not in any message. Close idle processes.

pi has no RPC for plan limits (5-hour or weekly quotas).

**Models**: `get_available_models` returns `id, name, api, provider, baseUrl, reasoning, input[], cost{input,output,cacheRead,cacheWrite,tiers?}, contextWindow, maxTokens, thinkingLevelMap?, compat?`. Prices are USD per million tokens. The key is `(provider, id)`; ids repeat across providers and may contain `/`. Custom providers from `models.json` appear too, and their `baseUrl` may be private. `pi --list-models` prints a text table only.

**Thinking levels**: `off, minimal, low, medium, high, xhigh, max`. From the model object: `reasoning:false` means only `off`; a `null` entry in `thinkingLevelMap` means unsupported; `xhigh` and `max` need an explicit entry. Prefer `get_available_thinking_levels`, which covers the current model only. Changing model can change the level, so re-send the wanted level after `set_model`.

## 5. Subagents, MCP, prompt, trust, extensions

**Subagents**: none built in. README: pi "skips features like sub-agents and plan mode". They come from extensions (an example ships in `examples/extensions/subagent/`), so there is no common event format. They look like an ordinary tool call with extension-specific `details`. T3 special-cases one package's `subagent` tool and its `subagent-async` widget. Start with generic tool rendering.

**System prompt**: `--append-system-prompt <text|file>`, repeatable. If the value names an existing file, the file is read. `--system-prompt` replaces the whole prompt; avoid it. An extension can also add a section in `before_agent_start`. Do not wrap user text with instructions, which breaks leading `/commands`.

**MCP** is built in (stdio and streamable HTTP; no SSE). Config: `~/.pi/agent/mcp.json`, and `.pi/mcp.json` when trusted; key `mcpServers`. There is **no `--mcp-config` flag**. For per-session servers without touching user files, register from the hush extension [V]:

```ts
for (const [name, cfg] of Object.entries(JSON.parse(process.env.HUSH_MCP_SERVERS ?? "{}")))
  pi.registerMcpServer(name, cfg);   // {command,args,env,cwd} | {url,headers}, plus exposure, enabled, timeout
```

- Set `exposure: "direct"`. The default, `codemode`, does not declare tools to the model; it reaches them through a JavaScript tool.
- Tools are named `mcp__<server>__<tool>`. `structuredContent` is passed through in `result`.
- The first prompt waits up to 10 s for servers with `direct` tools [D].
- A same-named server in the user's `mcp.json` wins [D], so use a distinctive name.
- Pass secrets by environment variable, not argv. Children of pi inherit the environment, so delete the variable after reading it [I].
- **If the user has an extension that replaces built-in MCP** (`pi-mcp-adapter` is the common one), `registerMcpServer` no longer yields direct tools. With that adapter, the server was absent from the tool list even with `-e builtin:mcp` [V]; its changelog says such servers are reachable only through its `mcp` proxy tool. T3 avoids this by speaking MCP over HTTP inside its own extension and calling `pi.registerTool` itself. That works in both setups and is the better choice for hush's own server. Keep `registerMcpServer` for `-ne` runs.

**Project trust**: `.pi/settings.json`, `.pi/mcp.json`, `.pi/{extensions,skills,prompts,themes}`, `.pi/SYSTEM.md`, `.pi/APPEND_SYSTEM.md` and project `.agents/skills` load only if trusted. RPC mode cannot prompt and silently skips them, unless a decision is saved or `defaultProjectTrust` is `always`. Confirmed with a project prompt template: missing by default, present with `--approve` [V]. `AGENTS.md` and `CLAUDE.md` load regardless. hush should detect these paths, ask the user, and pass `--approve` or `--no-approve` explicitly. Trusting a folder means running its extension code.

**Extension noise** seen with a real set of installed extensions [V]: `notify`, `setStatus` and `setWidget` requests before and between turns, extra tools, a broken extension printing to stderr, and 6-7 s to first response. See `extension-noise.jsonl` (real shapes, invented text).

### Flags

| Use | Flags |
|---|---|
| Normal thread | `--mode rpc --extension <hush.ts> --session-id <id>` or `--session <file>`, plus `--approve` or `--no-approve`. Keep the user's extensions, since they may supply the model provider. Route `notify` to a collapsible notice, and ignore `setStatus` and `setWidget` at first. |
| "Clean" toggle, tests | `-ne -e builtin:mcp -e builtin:codemode -e builtin:tool-search -e <hush.ts>`. `-ne` drops user **and** built-in extensions; explicit `-e` still loads, even when settings disable that built-in [V]. `builtin:mcp` still starts the user's `mcp.json` servers [V]; omit it for none. |
| Titles, commit messages | `--no-session --no-extensions --no-tools --no-skills --no-context-files --no-prompt-templates`. Models from extension providers are unavailable here. |
| Probes | `--no-session --offline`. If pi exits early, retry with `--no-approve`, as T3 does, in case a project extension opened a startup dialog. |

There is no flag to disable a single extension. Do not point `--agent-dir` at a private folder: it also moves `auth.json`, and copying credentials is forbidden.

If the user can add launch arguments, reject the ones hush owns: `--mode`, `--session*`, `--continue`, `--resume`, `--fork`, `--no-session`, `--print`, `--export`, `--list-models`, `--help`, `--version`. pi treats `--flag=value` as an extension flag, so split known options into two arguments.

## 6. Install, version, login status, file locations

- **Install**: `curl -fsSL https://pi.dev/install.sh | sh`, or `npm install -g --ignore-scripts @earendil-works/pi-coding-agent` (Node 22.19 or newer), or Nix.
- **Version**: `pi --version` prints `1.11.0` on stdout.
- **Update**: `pi update` (pi only), `--extensions`, `--models`, `--all`. It has no dry run. It cannot update pi installed by some package managers, such as Nix. pi here was installed through a version manager, and `pi update` was not tried.
- **Login status** [V]: `pi auth check --provider <id> --json --no-refresh`. Exit 0 ready, 1 not ready, 2 invalid.

```json
{"status":"ready","provider":"openai-codex","authType":"oauth"}
{"status":"not_ready","provider":"anthropic","reason":"credentials_not_configured"}
```

  `authType` (`oauth` or `api_key`) is what §1 needs. `--no-refresh` avoids rotating a token during a probe. Never add `--credentials`. It cannot see providers registered by extensions, so use `get_available_models` for the full set: no models means not logged in. Prompting with no credentials fails cleanly with `prompt` `success:false` and "No API key found for ..." [V].
- **Login**: `pi auth login <provider> [--api-key] [--no-browser]`, needs a real terminal. `pi auth logout <provider>`.

| What | User (`~/.pi/agent/`, or `PI_CODING_AGENT_DIR`) | Project |
|---|---|---|
| Settings | `settings.json` | `.pi/settings.json` |
| MCP | `mcp.json` (tokens in `mcp-auth.json`: never read) | `.pi/mcp.json` |
| Models | `models.json` (may hold API keys: never print) | |
| Credentials | `auth.json` (never read) | |
| Trust | `trust.json` | |
| Extensions | `extensions/`, plus packages in settings | `.pi/extensions/` |
| Skills | `skills/`, and `~/.agents/skills` [D] | `.pi/skills/`, `.agents/skills` up the tree |
| Prompts, themes | `prompts/`, `themes/` | `.pi/prompts/`, `.pi/themes/` |
| Instructions | `AGENTS.override.md`, else `AGENTS.md` or `CLAUDE.md` | same names, cwd and all parents |
| System prompt | `SYSTEM.md`, `APPEND_SYSTEM.md` | `.pi/` versions win |

`get_commands` lists the skills, prompts and extension commands that actually loaded, with paths. Prefer it to scanning folders.

pi sets `AI_AGENT=pi` and `PI_CODING_AGENT=true` for its children, and `PI_SESSION_ID`, `PI_MODEL` and similar for the `bash` tool. Remove inherited `PI_*` session variables when hush itself was started from inside pi [I].

## 7. Fixtures

Each line is `{"dir":"in"|"out","msg":...}`; `out` is from pi. Recorded with `openai-codex/gpt-6-luna`, thinking `low` unless noted, and `--no-extensions` plus the extensions named. Ids are replaced consistently, paths use `/Users/dev`, and encrypted reasoning is `REDACTED`. Structure and order are unchanged except where noted.

| File | Shows |
|---|---|
| `text-turn` | Minimal turn |
| `tool-turn` | `bash` then `edit`, three model calls |
| `two-turns` | Two prompts with `get_session_stats` after each, `get_fork_messages`, `get_entries` |
| `steer` | Rejected plain `prompt`, `follow_up`, `steer`, `queue_update`, one `agent_settled` |
| `abort` / `abort-text` | Abort during a tool / during text |
| `abort-queued` | Abort with a queued steer |
| `state-and-models` | `get_state`, thinking levels, empty stats, models (cut to 3) |
| `errors` | Bad `set_model`, silent bad thinking level, unknown command, bad JSON (`msg:null` plus `raw`), bad cursor |
| `bad-model-turn` | Provider error during a turn |
| `mcp-tool` | MCP call approved through the gate extension. The user's own MCP server name in the system prompt was replaced. |
| `approval-denied` / `abort-pending-approval` | Declined tool / abort while the dialog is open |
| `hush-gate` | hush's own extension: a declined `bash` call, then an allowed call to an attached MCP server |
| `resume-fork` | `--session`, `fork`, `switch_session`, `clone` |
| `thinking-image-compact` | Image input, thinking `high`, refused `compact` |
| `extension-noise` | Only the UI requests from a run with user extensions; text and keys are invented |

Not recorded, shapes from docs only: successful compaction, `auto_retry_*`, `select`/`input`/`editor` dialogs, `bash` command, `extension_error`.

## 8. Not verified

- Behaviour of the `openai`, `google-ai-ultra`, `github-copilot` and `anthropic` logins. Only their code and terms were read.
- Windows. T3 uses `taskkill /T /F` there.
- Whether `pi update` works for every install method.
- Older pi versions. T3 notes that `clear_queue` needs 0.84.4 and `registerMcpServer` needs 0.99. A minimum of 1.5.1 is sensible because of the shutdown and token fixes [I].
