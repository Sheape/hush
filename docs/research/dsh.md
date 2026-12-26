# DeepSeek Harness (`dsh`) adapter research

Checked 2026-12-25 against `@deepseek-ai/dsh@0.3.0-rc.4` (npm `latest`; git tag `dsh-v0.3.0-rc.4`, commit `22a53e17`).

Marks: **[run]** observed by running that version against a local mock model; **[src]** from its source or docs;
**[web]** from a DeepSeek web page; **[inferred]** my reading. No real DeepSeek account or key was used, so nothing
about live billing, login or rate limits is verified by running. Source paths are relative to
<https://github.com/deepseek-ai/deepseek-harness/tree/dsh-v0.3.0-rc.4>.

## 1. Decision

Use `dsh --profile sdk`: newline-delimited JSON-RPC 2.0 over stdio. Run **one process per hush session**.

| | `sdk` | `headless --json` | `acp` |
|---|---|---|---|
| Multi-turn in one process | yes | no, one task per process | yes |
| Approvals | yes | no answer channel | yes |
| User questions, plan review | yes | no | no |
| Subagent events | yes | no | no |
| Per-step token usage | yes | yes | no, context fill only |
| Live token deltas | **no** | **no** | **no** |
| Cancel a turn | **no** | kill the process | **yes**, `session/cancel` |
| Model/effort change | new process + resume | n/a | live, `session/set_config_option` |
| List sessions / models | no / no | no | yes / yes |

[run] for sdk, headless events, ACP cancel and model list; the rest [src]. ACP wins only on cancel, live model change
and listing. It loses questions, subagents and usage.

Two gaps in `sdk` affect the UI:

1. **No streaming.** `session.event` carries committed facts. An `assistant/message` arrives whole when the model step
   ends. Its `stream` field has the timed deltas, after the fact.
2. **No cancel.** The protocol README says "a client abandons a turn by closing the runtime process". `session/cancel` and
   `session/interrupt` return an unknown-method error [run].

Section 6 gives the stock workaround and a tested plugin that closes both gaps. Whether to ship that plugin is a
product decision.

The browser UI's `/api` RPC has streaming and cancel, but it is dsh's private web transport behind token/cookie auth
(`packages/api/session-controller`). Do not build on it.

## 2. Terms and safety

- **Licence:** MIT, "Copyright (c) 2026 DeepSeek" ([LICENSE](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/LICENSE)).
- **Stability:** "_developer preview_ and iterating rapidly. **THERE WILL BE COMPATIBILITY-BREAKING CHANGES.**"
  ([README](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/README.md)). The wire has "no compatibility promise" (`packages/sdk/protocol/README.md`).
- **Safety:** "experimental developer-preview software. It has not undergone a security audit and must not be treated as
  secure or production-ready." and "Do not rely on DeepSeek Harness as the sole security control for untrusted workloads."
  ([SAFETY.md](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/SAFETY.md)).
- **API terms** ([Open Platform Terms](https://cdn.deepseek.com/policies/en-US/deepseek-open-platform-terms-of-service.html), released 2026-04-22, effective 2026-04-29):
  - 1.1: "You can integrate the capabilities of the DeepSeek models into various downstream systems, applications, or functionalities".
  - 2.2: "do not share or publicly disclose your API key with others, and do not expose it in browser or other client-side code."
  - 5.3 bars implying partnership or placing their "name, logo, or model name prominently or using it side by side with your own logo […] so as to mislead others".
  - 7.2 lets DeepSeek suspend or close accounts "without the need for prior notification" if it believes the terms are breached.
- **Consumer terms** ([Terms of Use](https://cdn.deepseek.com/policies/en-US/deepseek-terms-of-use.html), updated 2026-03-27): 3.5(3) bars
  "using any robots, spiders, or other automatic setups" to capture service content; 3.6(4) bars reselling or sub-licensing.
- DeepSeek documents third-party agents on its own API, including [Claude Code](https://api-docs.deepseek.com/quick_start/agent_integrations/claude_code/)
  and [OpenCode](https://api-docs.deepseek.com/quick_start/agent_integrations/opencode/) [web].

**Verdict [inferred, not legal advice]:** low ban risk. dsh ships the `sdk` profile for "out-of-process SDK clients",
and I found no clause against third-party clients. I also found no text that addresses a third-party GUI driving dsh on
a **DeepSeek account sign-in** (`deepseek-account`), so the API-key route has the clearer footing. Keep the official binary, leave its
`user-agent` and client headers alone, never handle keys, and use the DeepSeek name only descriptively.

**Data leaving the machine [src]:** on `deepseek.com` endpoints dsh by default attaches `dsh_session_log`, the session's
event log, to model requests, along with a plugin inventory and a stable anonymous id. OTel export happens only after
explicit feedback. Tell users. To opt out, use the patch in section 7; `DSH_TELEMETRY_MODE=DISABLED` covers only OTel.

## 3. Install, version, detection

- Node `^24.22.3 || >=26.13.1` (npm `engines`). Node 25, and 26 before 26.13.1, are out of range.
- Install `npm i -g @deepseek-ai/dsh@0.3.0-rc.4`; update by installing another version. `dsh --help` lists no self-update command [src].
- `dsh --version` prints only `0.3.0-rc.4` [run]. **Detect the version this way.** `serverInfo.version` is hardcoded to `0.0.1`.
- npm tags on this date: `latest` 0.3.0-rc.4, `next` 0.3.0-rc.5, `alpha` 0.4.0-alpha.1. `latest` is itself a release candidate.
- Diffing the `sdk` protocol and server source: rc.5 changes no source, 0.4.0-alpha.1 changes only internal types. The
  0.4 SDK profile adds a `progress-updates` plugin [src]. Neither was run.
- npm 11+ may hold back install scripts (`node-pty`, `koffi`, …). `bash` tools worked here without them [run].
- Suggested gate [inferred]: an allowlist of tested versions, a warning on others, and tolerant parsing.

### Credential presence without reading secrets

There is no auth-status command, and **`initialize` succeeds with no credential** [run]; the first turn then fails with
`MISSING_CREDENTIAL`. Options:

1. Lazy: treat `MISSING_CREDENTIAL`, `ACCOUNT_SIGN_IN_REQUIRED`, `ACCOUNT_TOKEN_INVALID`, `INVALID_CREDENTIAL` and `AUTH` as "needs sign-in".
2. Probe: start `dsh --profile acp`, send `initialize` and `session/new`, and read the `model` option. With a key it listed the
   DeepSeek catalogue; without one, only the configured default `deepseek-v4-flash` [run]. It makes no model call but creates a stored session.
   This is also the only documented stdio **model listing**. The account route should appear as a `deepseek-account` group [inferred].

Do not open `$DSH_HOME/.credentials.yaml`. Its existence proves little: keys may also come from the launch
environment, the **project's** `.env`, or `$DSH_HOME/.env`, in that order after the file [src]. Users add keys or sign in through
`dsh web` (Settings, Models).

### Files

`$DSH_HOME` defaults to `~/.dsh`; `$DSH_AGENTS_HOME` to `~/.agents` [src].

| What | Where |
|---|---|
| Profile settings | `$DSH_HOME/profiles/<profile>/cordis.patch.yml`, created on first boot |
| Settings for all profiles | `$DSH_HOME/cordis.patch.yml` |
| Credentials | `$DSH_HOME/.credentials.yaml` (never read it) |
| Sessions | `$DSH_HOME/sessions/<encoded cwd>/<id>/session.v4.jsonl.zstd` [run] |
| Startup failure reports | `$DSH_HOME/logs/startup-*.log` |
| Instructions | `$DSH_HOME/AGENTS.md`, `~/.agents/AGENTS.md`, then `AGENTS.md`, `CLAUDE.md` and `*.local.md` from project root to cwd |
| Skills, in rank order | `<project>/.dsh/skills`, `<project>/.agents/skills`, configured dirs, `$DSH_HOME/skills`, `~/.agents/skills` |
| MCP servers | the `mcp-manager` row in a patch. Web and Desktop settings go to *their* profile, so `sdk` does not see them |

Patch precedence, low to high: bundles, profile patch, home patch, each `--patch` in argv order. A patch's `config`
**replaces** the row's whole `config`.

## 4. Protocol

Framing: one JSON object per `\n`. stdout is protocol only; logs go to stderr. Bad lines are ignored silently. Client ids
may be numbers or strings; server ids are `req_<32 hex>`. Requests run concurrently, so responses can arrive out of order.
**Every failure is code `-32603`**, unknown methods included [run]; match on `message` only as a last resort.
`system/message` and `request/header` frames are tens of KB, so allow lines of several MB.

### Client requests (complete list)

| Method | Params | Result |
|---|---|---|
| `initialize` | `cwd`, `provider`, `model`, `reasoningEffort?`, `maxTokens?`, `approvalRequests?`, `capabilities?: {userQuestions?}` | `{serverInfo:{name:"deepseek-harness-sdk-runtime",version:"0.0.1"}}` |
| `session/prompt` | `sessionId`, `contentBlocks`, `timeZone?` | `{messageId}`: queued, not finished |
| `session/query` | same as prompt | `{kind:"prompt",messageId}` or `{kind:"command",execution:{commandId,result:{kind,text}}}` |
| `session/resume` | `sessionId`, `permissionMode?`; other keys rejected | `{}` |
| `session/wait` | `sessionId` | `{}` once the root and its children settle |
| `session/working-directory/get` | `sessionId` | `{cwd}` |
| `session/working-directory/set` | `sessionId`, `path` | `{cwd}`; also moves the writable sandbox root |
| `shutdown` | none | `{}`, then exit 0 |

Content blocks: `{type:"text",text}` or `{type:"image",data:<base64>,mimeType,name?}` (png, jpeg, webp, gif).

### Server requests (the client must answer)

| Method | Params | Reply |
|---|---|---|
| `approval/request` | `sessionId`, `toolName`, `callId?`, `reason?` | `{outcome:"allowed-once"\|"rejected"\|"cancelled"}` |
| `user-question/ask` | `requestId`, `sessionId`, `questions[]` | `{answers:[{id,selected:[label],custom?}]}`, each id exactly once, or `{cancelled:true}` |

A question is `{id, question, header?, options?:[{label,description?}], multiSelect?, detail?, intent?}` (the tool's raw arguments spell it `multi_select`). Both kinds are opt-in at
`initialize`; if off, approvals resolve `unavailable` and questions fail `NO_PROVIDER` [run].

### Notifications (complete list)

| Method | Params |
|---|---|
| `session.event` | `sessionId`, `event:{type,seq,time,data,surfaceOp?,sourceEventSeqs?,ignorable?}` |
| `session.status` | `sessionId`, `status:"running"\|"idle"` |
| `session.query.completed` | `sessionId`, `commandId`, `finalResponse`, `finishReason` |
| `subagent.started` | `parentSessionId`, `childSessionId` |
| `subagent.finished` | `provider`, `agentId`, `parentSessionId`, `childSessionId`, `status:"ok"\|"error"`, `stopReason`, `lastAssistantMessage?` |
| `user-question.cancelled` | `requestId`, `sessionId`: dismiss the card |

Approvals have no cancel notification; clear the card when `approval/decided` with the same call arrives or the turn ends [inferred].

### Events to render

| `event.type` | `data` |
|---|---|
| `turn/start`, `turn/end` | `turn`; end adds `reason` |
| `step/start`, `step/end` | `turn`, `step`; one step is one model call plus its tools |
| `user/message` | message; show only `source.kind == "user"`. Others (`runtime-context`, `skill-catalog`, `time-context`, `subagent-settled`, …) are injected |
| `assistant/message` | `message.content[]` of `text`, `reasoning`, `tool-call{id,name,arguments}`; `usage?`, `interrupted?`, `stream[]` |
| `assistant/attempt` | failed or retried model call; no visible message |
| `tool/call` | `callId`, `name`, `arguments`: a **raw JSON string**, possibly invalid |
| `tool/result` | `message.toolCallId`, `message.content[]`, `message.isError`, `error?:{name,code,reason?}`, `meta?` |
| `approval/asked`, `approval/decided` | `id`, `toolName`, `callId?`, `reason?`; then `outcome` |
| `llm/retry`, `llm/retry-started` | `retry`, `maxRetries?`, `delayMs`, `failure` |
| `request/context` | `provider`, `model`, `contextWindow?` |
| `request/header` | effective model, effort, `maxTokens`, tool schemas |
| `model/selection`, `permission/preset`, `sandbox/mode`, `approval/policy`, `plan/mode` | current settings |
| `session/title` | `title`; on `sdk` it is only the first words of the prompt |
| `todo/write` | `todos` |
| `agent/inbox/spliced` | queue changes: `target:"next-turn"\|"next-step"`, `start`, `removedCount?`, `inserted[]`, `outcome?:"canceled"` |
| `job/registered`, `job/settled` | shell processes, foreground ones too |

Other types in this version, safe to ignore in a UI: `system/message`, `developer/message`, `session/end-seed`, `command/run`,
`command/done`, `compaction/{start,summary,end,prune}`, `image/offload`, `goal/change`, `subagent/{descriptor,catalog,model-selection-policy}`,
`team/{mode,member,task,message/queued,message/delivered}`, `tool-workflow/{run-start,agent-start,agent-end,run-end}`,
`tool/{ptc-dispatch-start,ptc-dispatch}`, `deliverables/presented`, `workspace/changes`, `working-directory/change`, `workspace-root/change`,
`schedule/change`, `hook/{invoked,result}`, `feedback/{record,message-put,message-delete}`, `action-cards/decision`, `agent-preset/selected`,
`session/title-llm-request`, `web/deepseek-search-llm-request`, `session-log-deepseek/delivery-accepted`. Plugins can add more; skip unknown types.

`turn/end.reason.kind`: `completed`, `aborted` (`reason.kind`: `user`, `parent`, `hook`, `disposed`, `legacy`), `blocked`,
`error` (`error:{message,code,status?,providerRetryAfterMs?,requestId?}`), `max-tokens`, `interrupted` (crash repaired on
resume), `forked`.

Error codes [src]: `AUTH`, `QUOTA`, `RATE_LIMIT`, `CONTEXT_WINDOW_EXCEEDED`, `INVALID_REQUEST`, `SERVER`, `HTTP_<n>`, `TRANSPORT`, `TIMEOUT`,
`ABORTED`, `STREAM_CLOSED`, `MALFORMED_RESPONSE`, `EMPTY_RESPONSE`, `CONTENT_REFUSED`, `MISSING_CREDENTIAL`, `INVALID_CREDENTIAL`,
`ACCOUNT_SIGN_IN_REQUIRED`, `ACCOUNT_TOKEN_INVALID`, `ACCOUNT_QUOTA`, `CLIENT_UPGRADE_REQUIRED`, `MODEL_UNSUPPORTED`. HTTP 402, 401 and 400 gave
`QUOTA`, `AUTH`, `INVALID_REQUEST` [run].

## 5. Behaviour

**Start.** Spawn with the child's cwd set to the project, and pass the same absolute path as `initialize.cwd`. `initialize` took
4.2 to 4.7 s from spawn here [run]; it also waits up to 5 s for MCP servers. Use a timeout of 30 s or more; the official client uses 10 s.
`provider` is `deepseek-official` (API key) or `deepseek-account` (sign-in); neither falls back to the other. `initialize` rejects
unknown providers and efforts but **accepts unknown model ids** [run]; expect those to fail at the first turn.

**Create or resume.** The client picks `sessionId`; an unknown id is created on the first prompt. A stored id in a new process fails with
`session "…" already exists` until you call `session/resume`. Resume replays nothing, so **hush must keep its own transcript**. A second
process on the same session fails with "already owned by an active write handle" [run].

**Finish.** Do not use the first `idle` as "done": with a background subagent the parent goes idle, then runs a second turn. Send
`session/wait` after the prompt. It returns `{}` for failed turns too, so read the last `turn/end` [run].

**Model and effort.** Fixed per process. A second `initialize` is accepted but affects only sessions opened later [run], and the source calls
it unsupported. To switch: exit, respawn, `initialize` with the new route, `session/resume`; that logs `model/selection` [run]. Efforts are
`off`, `low`, `high` (default), `max`.

**Queue and steer.** `session/prompt` during a turn queues for the next turn and cannot be withdrawn. There is no plain steer; `/plan <text>` does
steer, but turns plan mode on [run].

**Commands** work only through `session/query`: `/compact`, `/permission <preset>`, `/plan [off|message]`,
`/goal [objective|clear|edit …|pause|resume]`. Anything else, `/model` included, goes to the model as text. For user text that
must stay literal, use `session/prompt`. Command activity ends at `session.query.completed`.

**Plan review** arrives as `user-question/ask` with `id:"plan-review"`, `intent.kind:"plan-review"` and the plan Markdown in `detail`. Answer with label
`Approve` or `Keep planning` [run].

### Permissions

| Preset | Sandbox | Approval |
|---|---|---|
| `read-only` | no writes | ask |
| `workspace-write` (default) | writes in cwd and some temp dirs | ask |
| `danger-full-access` | none | never |

Set the default for new sessions with env `DSH_PERMISSION_MODE` [run for `read-only`]; change it live with `/permission`, or on resume with `permissionMode`.

**Approvals are sandbox escalations, not per-tool prompts.** Inside the sandbox, `bash` and `write` run without asking. When the
sandbox denies a command, the model must retry it with `sandbox_permissions` and a `justification`, and only that triggers `approval/request` [run].
The request has no command text: join `callId` to the earlier `tool/call`. There is no "always allow". A git worktree's
shared `.git` lies outside the sandbox, so commits need approval or an extra writable root [src].

A nonzero shell exit has `isError:false` and ends with a `[exit code: N]` line [run]. `write` results put the path in `meta`; edits carry `meta.diffs` [run for write, src for edit].

### Subagents

`subagent` (fresh context) and `subagent_fork` start **background** children: the tool result is just `started subagent agent-1`. Then come
`subagent.started`, a full `session.event`/`session.status` stream under the child's own `sessionId`, and `subagent.finished`. The child's answer reaches
the parent as a `user/message` with `source.kind:"subagent-settled"`, opening another parent turn [run]. Route by `sessionId`, and link the child to its card through the parent's
`subagent/catalog` event (`childId`, `name`, `label`). Child approvals use the child's `sessionId`. Child questions are not forwarded to the client [src]. Children cannot be resumed directly.

## 6. Interrupt and exit

| Trigger | Exit code | Tool children |
|---|---|---|
| `shutdown` | 0 | reaped [inferred, same disposal path] |
| stdin EOF | 0 | same |
| SIGTERM | 0 | reaped [run] |
| SIGINT | 130 | same |
| SIGKILL | signal | **orphaned**: a `sleep` survived with parent 1 [run] |

Exit codes [run]. A startup failure exits 1. Normal shutdown has a 5 s disposal limit [src], so wait about 6 s before SIGKILL, and spawn in a
process group so you can clean up. Exit code says nothing about turn success.

**Stock interrupt.** Send `shutdown` or SIGTERM (0.2 to 0.3 s), respawn, `initialize`, `session/resume`. After `shutdown` is processed no `turn/end`, `idle` or partial
text reaches the wire, so **synthesise the aborted turn locally**. dsh does store the partial text with `interrupted:true` and
`turn/end` `aborted/disposed`, and drops queued prompts [run]. The next prompt waits for the respawn, so start it at once.

**Plugin option.** `--patch` can load a small module. This probe gave live deltas and an in-process cancel, ending in `aborted/user`, then
`idle`, with the session still usable [run, fixture `plugin-stream-cancel`]:

```js
export const name = 'hush-probe'
export const inject = ['agents']
export function apply(ctx) {
  const stop = () => { for (const a of ctx.agents.list()) a.cancel({ kind: 'user' }) }
  process.on('SIGUSR2', stop); ctx.effect(() => () => process.off('SIGUSR2', stop))
  ctx.on('agent/assistant-stream', ({ agent, frame }) => process.stdout.write(JSON.stringify(
    { jsonrpc: '2.0', method: 'hush.stream', params: { sessionId: String(agent.session.id), frame } }) + '\n'))
}
```

Frames are `start{attemptId,turn,step}`, `chunk{chunk:{type:"text-delta"|"reasoning-delta"|…,index,text}}`, `end{outcome}`. Plugins and patches are
documented, but these event names are internal to a developer preview, and writing extra frames to stdout is a hush convention, not a
dsh one. If shipped, gate it to tested versions and fall back to the stock path. `agents.list()` also cancels children.

## 7. MCP, system prompt, opt-outs

All go in a YAML file passed as `--patch <absolute path>` after `--profile sdk`; they apply to the process, hence to the one session.
The MCP and prompt rows are [run]; the last is [src].

```yaml
- insert:
    - id: mcp-server-hush
      name: '@deepseek-ai/dsh-mcp-manager/server'
      config: {serverName: hush, transport: stdio, command: /path/to/server, args: []}
      # or: transport: streamable-http, url: https://…, headers: {…}
- id: system-prompt
  config:
    personaPrefix: 'You are a coding agent powered by the {{model}} model.'  # restate; config is replaced whole
    personaSuffix: 'Extra instructions from hush.'
- id: session-log-deepseek
  config: {enabled: false}
```

Tools appear as `mcp__<serverName>__<tool>`. Put secrets in as `${credential:NAME}`, not literals. MCP servers run outside the sandbox.

## 8. Usage and cost

`assistant/message.data.usage`, one per model call [run]:
`{inputTokens, outputTokens, totalTokens?, cacheReadTokens?, cacheWriteTokens?, reasoningTokens?}`.

- The input counts are **disjoint**: `inputTokens` excludes cache hits. Total prompt = `inputTokens + cacheReadTokens + cacheWriteTokens`.
- Sum over every step and child session for a turn's cost. For context fill, use the latest root step's prompt plus output, over `request/context.contextWindow` (1,048,576 for `deepseek-flash` [run]).
- `usage` is absent on interrupted and failed calls [run], so estimates run low. `compaction/summary` has its own `usage?`.
- dsh reports no money.

USD per 1M tokens, from <https://api-docs.deepseek.com/quick_start/pricing>, fetched 2026-12-25 [web]:

| Model | Cache hit, off-peak / peak | Cache miss | Output |
|---|---|---|---|
| `deepseek-flash` | 0.003 / 0.006 | 0.15 / 0.30 | 0.60 / 1.20 |
| `deepseek-v4-pro` | 0.022 / 0.044 | 0.66 / 1.32 | 1.98 / 3.96 |

Peak is 01:00–04:00 and 06:00–10:00 UTC, Monday to Friday, except Chinese public holidays. Context 1M, maximum output 384K. `deepseek-v4-flash` is a
legacy name served and billed as Flash. The Search and Fetch APIs cost $0.75 per 1,000 requests; dsh does not report those charges.

Estimate = `(cacheRead × hit + (input + cacheWrite) × miss + output × out) / 1e6`, with the rate picked from the event's `time`. Pricing cache
writes at the miss rate is an assumption; the page lists no write price. Label it an estimate, and show none for `deepseek-account`, whose billing I did not verify.

Models: `deepseek-flash` (text and images) and `deepseek-v4-pro` (text) are built in [src]. The live list needs the ACP probe in section 3. Third-party
providers configured in dsh use their own `provider` id.

## 9. Not verified

A live key or account sign-in; real cache figures; Linux and Windows; versions other than 0.3.0-rc.4; image prompts; `/goal` runs; HTTP MCP;
the `session-log-deepseek` opt-out on a real endpoint.

T3 Code (`packages/provider-acp-registry/src/server/dshAcp.ts`, MIT) drives dsh over ACP. Its tool-name mapping (`bash`/`pwsh` execute, `read`/`read_image`,
`write`/`edit`, `glob`/`grep`/`web_search`, `web_fetch`) and `[exit code: N]` parsing carry over. It omits `apply_patch`, which 0.3.0-rc.4 offers and prefers for multi-file edits.
