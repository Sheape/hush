# OpenCode: driving `opencode serve` from hush

Researched 2026-12-24/25 against OpenCode **v2.6.7** (published 2026-12-22, Homebrew tap build), macOS arm64.

Claim marks:

- **[ran]** seen in real output from this binary. Usually there is a fixture.
- **[doc]** stated in OpenCode's docs (`https://opencode.ai/docs`) or its OpenAPI document.
- **[src]** read in the source at tag `v2.6.7`. Not observed running.
- **[t3]** taken from T3 Code's adapter, `packages/provider-opencode/src/server/v2/`. Read at `be5b14d`, plus eight later OpenCode fixes up to `182530cb54` (2026-12-24). Not re-tested here.
- **[inferred]** my conclusion. Check before relying on it.

How the runs were made: an isolated `HOME`, no login, no global config, the free model `opencode/deepseek-v4.1-flash-free`. So nothing here was tested with a paid or subscription provider. Section 13 lists what is untested.

Fixtures: `crates/hush-harness/tests/fixtures/opencode/`, listed in section 12.

---

## 1. Terms

OpenCode is a router: the account at risk is the **provider's**, not OpenCode's. The binary is MIT licensed ("Copyright (c) 2025 opencode"), so driving it is fine. What matters is which login the user has put in it.

### Verdict per provider

| Login inside OpenCode | Verdict | Why |
|---|---|---|
| Any provider API key | Fine | Ordinary metered API use |
| OpenCode Zen / Console, OpenCode Go | Fine | First party. Go is meant for OpenCode and other coding agents; "Traffic is monitored for abuse" (Go docs) |
| GitHub Copilot | Fine | Officially supported (quote 5) |
| ChatGPT plan | Fine | OpenCode is a listed Sign in with ChatGPT integration (quote 6) |
| Google AI Ultra (`google-ai-plan`) | Fine, pilot | OpenCode is a listed app; ends 2027-01-09 unless extended (quote 7) |
| **`claude-agent` provider** (runs the installed Claude Code) | **Grey: warn** | Neither clearly allowed nor clearly banned (quotes 1 to 3) |
| **Claude Pro/Max through an OAuth plugin** | **Ban risk: strong warning** | Anthropic forbids it (quote 1). OpenCode removed its own plugin |
| **Antigravity through an OAuth plugin** | **Ban risk: strong warning** | Google forbids it and names suspension (quote 4) |
| Several accounts of one provider, rotated | Ban risk: strong warning | OpenCode's own terms forbid it for its services (quote 9); providers can be expected to see limit evasion [inferred] |

### Quotes

All pages read in December 2026.

1. Anthropic, [Claude Code legal and compliance](https://code.claude.com/docs/en/legal-and-compliance) (undated): "Anthropic does not permit third-party developers to offer Claude.ai login into their own applications, or to route requests through Free, Pro, Max, or Ultra plan credentials on behalf of their users". It may enforce this "without prior notice". The same page says this does not "prevent an end user from signing in to the unmodified Claude Code binary with their own Claude subscription".
2. Anthropic, [Help Center 13189465](https://support.claude.com/en/articles/13189465): prohibits tools that misrepresent their identity or "attempt to route third-party traffic against subscription limits". API keys are the preferred route for third-party tools.
3. Anthropic, Help Center article 15036540 (dated 2026-10-30): "Claude Agent SDK, `claude -p`, and third-party app usage still draw from your subscription limits".
4. Google, [Antigravity terms](https://antigravity.google/terms) and [FAQ](https://antigravity.google/docs/faq): Antigravity credentials may not be used "directly inside third-party software"; violations "may result in suspension of your Antigravity access".
5. GitHub, [changelog 2026-01-16](https://github.blog/changelog/2026-01-16-github-copilot-now-supports-opencode): "GitHub is officially supporting using your Copilot Pro, Pro+, Business, or Enterprise subscription with OpenCode."
6. OpenAI, [Sign in with ChatGPT](https://learn.chatgpt.com/docs/sign-in-with-chatgpt) (undated): lists OpenCode under open-source integrations. See also [Help Center 20001542](https://help.openai.com/en/articles/20001542).
7. Google, [blog 2026-12-09](https://blog.google/innovation-and-ai/technology/developers-tools/google-ai-ultra-eligible-coding-agents) and [eligible apps](https://aistudio.google.com/docs/google-ai-plan-in-other-apps): pilot through 2027-01-09, personal `@gmail.com` accounts only. Unlisted apps, plugins or proxies "may result in permanent loss of access to this feature". Unpaid-tier data terms apply: prompts are logged and may be read by people.
8. OpenCode, [release v1.3.0, 2026-03-22](https://github.com/anomalyco/opencode/releases/tag/v1.3.0): "Removed anthropic oauth plugin".
9. OpenCode, [Terms of Use](https://opencode.ai/legal/terms-of-service), effective 2026-11-25, for its hosted services: internal use only, no multiple accounts to get around limits, no sharing or reselling credentials. It also restricts anyone who "automatically or programmatically extracts data or Output".

### Reading of the grey cases [inferred]

- **`claude-agent`** (built in since v2.2.3, 2026-10-30). It runs the user's own Claude Code through the Agent SDK, but sets `CLAUDE_CODE_ENTRYPOINT=opencode` and `settingSources: []` and swaps in OpenCode's tools [src]. Quote 3 suggests third-party use is counted, not blocked. Quote 1 can be read against it. hush already has a native Claude Code adapter, so point users there. The provider's documented `configDir` list rotates several accounts; hush must never set it.
- **Google AI Ultra.** hush only drives OpenCode, so the eligible app is still OpenCode. If hush ever sent those requests itself, it would be an unlisted app.
- **"Programmatically extracts Output"** (quote 9). Read literally this could hit any wrapper, but OpenCode documents a server API for this purpose. Low risk.

### What hush should warn about

1. Config `plugins` that supply Claude or Antigravity auth: strong warning, before the first prompt. Detect by plugin name only. Never look at credentials.
2. Selected model's `providerID` is `claude-agent`: warn once and offer the Claude Code harness.
3. Several `claude-agent` config dirs, or several connections of one subscription provider: strong warning.
4. Free `opencode/*` models: some use prompts for training (docs name Big Pickle, Tidepool, Iceman and Flint; Nemotron is trial only, with no personal or confidential data). See the Privacy section of the [Console models page](https://opencode.ai/docs/console). Show this when such a model is picked. **A signed-out OpenCode uses free models by default.**
5. `google-ai-plan`: show the pilot end date and the data terms.

hush must not host a login. Tell the user to run `opencode auth login` in a terminal.

---

## 2. Interface choice

**Use `opencode serve --stdio` over loopback HTTP + SSE.**

| Option | Result |
|---|---|
| `opencode serve` | Everything: deltas, permissions, questions, steer, abort, fork, subagents, usage. Chosen |
| `opencode run --format json` | Lines `step_start`, `tool_use`, `text`, `step_finish` in v1-style shapes. No text deltas, tools only seen once finished [ran]. No way to answer a permission; `--auto` approves everything [src]. Uses the user's background service if one is running [src] |
| `opencode acp` | ACP over stdio, documented. Not evaluated by running |
| The user's background service (`serve --service`) | Do not touch. Its lifetime, version and environment are the user's |

One server handles every directory: each session carries a `location`, and `/api/event` covers all locations [ran]. `GET /openapi.json` (about 589 KB) is the schema; `/doc` is a viewer. It calls itself an "Experimental HttpApi surface", and `/api/experimental/*` "may change without compatibility guarantees" [doc]. Parse leniently: ignore unknown fields and event types.

---

## 3. Starting and stopping

```
OPENCODE_PASSWORD=<random> opencode serve --stdio --hostname=127.0.0.1 --port=0
```

- First stdout line: `{"url":"http://127.0.0.1:PORT"}`. Parse it as JSON. Keep draining stdout and stderr. [ran]
- **Close stdin to stop it.** Exit code 0, 0.27 s idle and 0.09 s in mid-turn [ran]. Source comment: "The server treats EOF on this pipe as the end of its ownership lease". This also prevents orphans: when a parent of mine crashed, its server exited by itself, even in its own process session [ran].
- If it does not exit: SIGTERM, then SIGKILL after 3 s, which is what the CLI does [src].
- `--stdio` is in `--help` without a description and is not in the docs, but the CLI's own `--standalone` mode is built on it [src]. It cannot be combined with `--service`.
- Fallback without `--stdio`: stdout says `server listening on http://127.0.0.1:PORT`, and a second line `server password <generated>` if you set none. SIGTERM exits 143 in under 0.5 s. [ran] It then outlives a crashed parent, so you need T3's machinery: own process group, a ledger on disk (pid, pgid, start time, args, port), reaping at startup.
- Always pass `--port=0`. Without `--port` it took 4096 [ran].

**Auth** [ran]: HTTP Basic, username always `opencode`, on every request including SSE. A wrong name or password gives 401 `{"_tag":"UnauthorizedError"}`. `OPENCODE_PASSWORD` wins over the v1 name `OPENCODE_SERVER_PASSWORD`. In stdio mode both are removed from the server's environment, so tools do not inherit them [src].

**Environment.** `hush-harness/src/process.rs` strips `OPENCODE_*` except `OPENCODE_CONFIG_DIR`. Set hush's own variables after stripping. Some stripped names are ones users set on purpose:

- `OPENCODE_API_KEY`: the user's Zen/Console key. Without it, a user who logs in this way silently falls back to free models with the key `public`, and paid `opencode/*` models are disabled [src]. **Should be added to `KEPT`.**
- `OPENCODE_DB`: another database, so other history and logins [src]. Should be kept too.
- `OPENCODE_DISABLE_FREE_MODELS`, `OPENCODE_DISABLE_CLAUDE_CODE`, `OPENCODE_DISABLE_PROJECT_CONFIG`, `OPENCODE_CLAUDE_PATH`: user preferences. Keep.

**Readiness.** `GET /api/info` gives `{version,pid,hostname,urls,paths,capabilities}` at once. The catalogue comes later: agents at about 0.5 s, models **empty until about 2.6 s**, and `GET /api/mcp` is also `[]` at first [ran]. An empty model list right after start does not mean "no models". Poll, or wait for `model.updated`, `agent.updated`, `mcp.status.changed`.

**Version detection.** `opencode --version` prints `opencode v2.6.7` [ran]. Over HTTP use `/api/info`. For v1, `/global/health` gives `{healthy:true,version}` [t3]. **v2 answers unknown non-`/api` paths, including `/global/health` and `/session`, with 200 and an HTML page** [ran], so check for a JSON content type. Refuse major versions below 2.

---

## 4. Sessions and prompts

Bodies take `location:{directory}`. Queries take `location[directory]=<url-encoded>`. Use absolute paths. Most responses wrap the result in `{data: ...}`.

| Action | Request |
|---|---|
| Create | `POST /api/session` `{id?,title?,agent?,model?:{id,providerID,variant?},location?,metadata?,permissions?}` |
| Read / list | `GET /api/session/{id}`; `GET /api/session?directory=&parentID=&search=&limit=&order=&cursor=` |
| Rename, change rules, archive | `PATCH /api/session/{id}` |
| Delete | `DELETE /api/session/{id}`. Deletes child sessions too |
| Messages | `GET /api/session/{id}/message?order=asc`. Leave out `order` when passing a cursor [t3] |
| Changed files | `GET /api/session/{id}/diff` (file, patch, additions, deletions, status) |
| Prompt | `POST /api/session/{id}/prompt` `{id?,text,files?:[{uri,name?}],delivery?:"steer"\|"queue"}`. Returns 200 once queued |
| Pending prompts | `GET /api/session/{id}/inbox`; `PATCH` or `DELETE .../inbox/{inboxID}` |
| Abort | `POST /api/session/{id}/interrupt` gives `{interrupted:bool}` |
| Switch model / agent | `POST /api/session/{id}/model` `{model}`; `POST .../agent` `{agent}`. Both 204 |
| Fork | `POST /api/session/{id}/fork` `{before?:messageID}` |
| Running sessions | `GET /api/session/active`. Only this process |
| Others | `/compact`, `/revert/stage`, `/revert/commit`, `DELETE /revert`, `/background`, `/synthetic` [doc] |

Behaviour, all [ran] unless marked:

- **Nothing is validated early.** Create and switch accept an unknown model, variant or agent, or a missing directory, and return 200/204. A bad model or agent then fails as `session.execution.failed` with **no step events**: `provider.no-route` "Model unavailable: nope/zzz", or `unknown` "Agent not found". A missing directory gives 404 `LocationNotFoundError` on prompt. A relative directory gives 500.
- **Send a `title`.** Without one, OpenCode makes a second model request to invent it, and those tokens count in the session (3798 input for the step + 218 for the title = 4016 in `text-turn`).
- **Prompt ids are idempotency keys.** They must start with `msg_`. Sending the same id again returns the first payload with 200, even if the text differs, so changed text is dropped without an error. Session ids behave the same way on create.
- **Steer** is the default delivery. A `queue` prompt ran after the current step, inside the same execution: one `execution.succeeded` covered both prompts. Do not count one execution per prompt.
- **A steer waits for a running shell command.** The model reads it only at the next step. T3 calls `POST /api/session/{id}/background` once the prompt is accepted and `tool.progress` shows a `shellID`, which moves the command to the background and frees the step. OpenCode ignores the call if it comes before the job exists [t3].
- **Variant** is reasoning effort; the list is per model (`variants[]`). No variant is reported as `"default"`.
- **Agents**: `build` and `plan` are primary, `general` and `explore` are subagents, `compaction`, `title` and `summary` are hidden.
- **Resume** is just prompting the same session id from any later server on the same database. Context survived SIGKILL and restart.
- **Fork** returns a new session with `fork:{sessionID,boundary}`, new message ids, title "x (fork #1)" and usage back at 0. The response has no `parentID`, but the `session.forked` event has `parentID` = the source. Do not mistake it for a subagent. A fork starts with the parent's messages, so "first user message" is not the fork's own first prompt [t3].
- **Abort** of an idle session returns `{interrupted:false}`; no event followed. An aborted step gives `step.failed` type `aborted` with no token counts, so its usage is lost.

**After a crash the database is misleading** [ran]. After SIGKILL in mid-turn, nothing resumes on restart, the session has no `outcome`, and the assistant message has no `finish` or `completed`. After closing stdin in mid-turn, no terminal event is sent and `outcome` still showed the previous turn's `succeeded`. hush must mark running turns as interrupted itself whenever the stream ends.

---

## 5. Event stream

`GET /api/event` (optional `types` filter). Frames have only `data:` lines, no `event:` or `id:`. A `: heartbeat` comment comes every 15 s [src]; T3 treats 45 s of silence as dead. The first event is `server.connected`.

**It is lossy by contract:** "a slow consumer overflows and fails the stream, and events during disconnection are missed" [doc]. The buffer is 4,096 events per subscriber [src]. Consequences:

- Subscribe and see `server.connected` **before** the first prompt.
- A missed `session.inbox.delivered` or execution end must not leave a turn open for ever. T3 checks the inbox and messages again before it closes a turn that had steers [t3].
- **Never stop reading.** `session.rs` says a full event channel makes the adapter stop reading so the harness blocks. That works for pipes. Here the server drops the stream instead. Read SSE in its own task into a buffer, and merge deltas there when hush falls behind. [inferred]
- On reconnect, re-read the session, its messages, `/api/session/active`, open permissions and open forms, then carry on.
- `/api/experimental/session/{id}/log` looks like a replay API but returned only `log.synced` for past events in every form I tried [ran]. Do not build on it.

Envelope: `{id,created,type,location?,metadata?,data,durable?:{aggregateID,seq,version}}`. Deltas, permission, form, shell and usage events have no `durable`. Route on `data.sessionID` (`data.form.sessionID` for forms).

### Order of a turn [ran]

```
session.inbox.enqueued
session.execution.started            turn starts
  session.instructions.updated       not every turn
  session.inbox.delivered
  session.step.started               assistantMessageID, agent, model, snapshot
    session.step.first-token
    session.reasoning.started / .delta / .ended
    session.text.started / .delta / .ended
    session.tool.input.started / .delta / .ended
    session.tool.called              parsed input
  session.step.streamed
    session.tool.progress            metadata
    session.tool.success | .failed   content[] + metadata | error
  session.step.ended | .failed       finish, tokens, cost, files | error
  session.usage.updated              cumulative
  ... more steps ...
session.execution.succeeded | .failed | .interrupted      turn ends
```

- Only `session.execution.*` ends a turn. `step.ended` with `finish:"tool-calls"` does not.
- Key text and reasoning by `assistantMessageID` + `ordinal`; tools by their call id.
- `reasoning.ended` can arrive after `text.started`. `*.ended` carries the full text: replace the buffer with it.
- `finish`: `stop`, `length`, `tool-calls`, `content-filter`, `error`, `unknown`.
- Also seen or defined: `session.retry.scheduled` (attempt, at, error), `session.compaction.*`, `session.renamed`, `experimental.job.updated`, `shell.created/exited`, and a burst of `*.updated` catalogue events per new location.

### Mapping to `hush_harness::session::Event` [inferred]

| hush | OpenCode |
|---|---|
| `Ready` | response to `POST /api/session` |
| `TurnStarted` / `TurnEnded` | `session.execution.started` / the three endings, for the root session |
| `Item`, `Delta` | text, reasoning and tool events |
| `Subagent` | `session.created` with `parentID`, or `tool.progress` metadata |
| `Request` / `RequestClosed` | `permission.asked`, `form.created` / `permission.replied`, `form.replied`, form cancelled |
| `Usage` | `session.step.ended` |
| `LimitReached` | error type `provider.quota` or `provider.rate-limit` |

A prompt refused over HTTP (404 for a missing directory) produces no events. The contract says a `Prompt` always leads to a turn, so make one up.

### Errors

`{type,message,status?,response?:{body},retryAfterMs?}`. Types: `provider.` + `auth`, `quota`, `rate-limit`, `no-route`, `timeout`, `transport`, `internal`, `invalid-request`, `invalid-output`, `content-filter`, `unsupported-operation`, `unknown`; and `permission.rejected`, `tool.execution`, `aborted`, `unknown` [src]. A 401 gave `provider.auth` on both `step.failed` and `execution.failed`, without a retry [ran, `provider-error`]. `response.body` is raw provider output: do not log it blindly. T3 does not count `provider.quota` with status 402 as a usage limit. An overloaded service can also arrive as 429 `provider.rate-limit`: if the body's `error.type` or `error.code` is `server_error`, `overloaded_error` or `server_is_overloaded`, it is an outage, not a limit. T3 also reads `error.resets_at` (Unix seconds) from ChatGPT 429 bodies [t3].

---

## 6. Permissions

Rules are `{action,resource,effect}` with effect `allow`, `ask` or `deny`. **The last match wins; no match means ask.** Shipped defaults allow nearly everything: `* allow`, asking only for `.env` reads. External directories are allowed (v1 asked). [doc] So hush has to set rules itself if users expect to be asked.

Set `permissions` when creating the session, or later with `PATCH`. Session rules come after config rules: a session `* allow` beat a config `shell ask` [ran]. This also means hush can loosen what the user's config tightened. Do that only when the user chose it.

| Step | Request or event |
|---|---|
| Ask | event `permission.asked` `{id,sessionID,action,resources,save,source:{type:"tool",messageID,id}}` |
| List open | `GET /api/session/{id}/permission` |
| Reply | `POST /api/session/{id}/permission/{permissionID}/reply` `{decision:"once"\|"always"\|"reject",message?}`, 204 |
| Settled | event `permission.replied` (field `reply`). A second reply gives 404 `PermissionNotFoundError` |

Traps, all [ran]:

- **Reject with a `message`**: the tool fails with `permission.rejected`, the model reads the message and carries on, the turn succeeds. **Reject without one**: the whole turn stops as `execution.interrupted`, reason `user`. hush's "Deny" should send a message; "Deny and stop" should not.
- **`always` is not per session.** It saves a project-wide rule in the user's database (here `echo *`), which then applied to another session. Use `once`, and add a session rule with `PATCH` for "allow for this session", as T3 does. Saved rules: `GET` / `DELETE /api/permission/saved`.
- A subagent's asks arrive under the **child's** session id and are not in the parent's list. Children inherited the parent's session rules.
- One rejection also rejects sibling asks from the same tool message [src].

OpenCode has its own scheduler, with tools `automation_create`, `_update`, `_pause`, `_resume`, `_delete` and `_list`. Jobs it stores run outside hush's turns, with the session's permissions. T3 denies all but `automation_list` in its sessions [t3]; hush should do the same.

OpenCode's SECURITY.md says the permission system is not a sandbox. Do not present it as one.

### Questions [ran]

Questions are forms. Event `form.created` `{form:{id,sessionID,title,metadata:{kind:"question"},fields:[{key:"q0",title,description,type:"string",options:[{value,label,description}],custom}]}}`.

- Answer: `POST /api/session/{id}/form/{formID}/reply` `{"answer":{"q0":"Tabs"}}`, 204.
- Decline: `DELETE /api/session/{id}/form/{formID}?message=...`. The tool fails with that message and the turn goes on.
- Already settled: 409 `FormAlreadySettledError`. List: `GET /api/session/{id}/form`.
- MCP elicitation uses the same forms, with other field types [doc].

---

## 7. Subagents

Tool `subagent` (v1: `task`), input `{agent,description,prompt,...}`. The child is a full session with `parentID`, its own agent, events, permissions and usage. **They always run in the background**, which makes one user prompt span two parent turns [ran, `subagent`]:

1. The parent calls `subagent`. The child id shows in `session.created` (`parentID`) and in `tool.progress` metadata.
2. `tool.success` comes **at launch**, with metadata `{sessionID,status:"running"}`. It does not mean the child finished.
3. The parent's execution succeeds while the child is still working.
4. The child ends with its own `session.execution.*`.
5. OpenCode puts a synthetic `<background-result kind="subagent" ...>` message in the parent's inbox and **starts a second parent turn that no client asked for**.

So do not report a thread as idle while a child is running, and hide the synthetic message.

- **Usage is separate.** The parent's totals leave out the child's (752 and 2249 input tokens in the fixture). Add them up yourself.
- **Stopping needs care.** Interrupting an idle parent returns false and leaves the child running. Interrupting the child wakes the parent with state `cancelled`. To stop everything: interrupt the children, then the parent again when it wakes.
- **A failed parent turn does not end its children** [t3]. Only losing the server does. After a Stop, a later run of the same child is a new run and its result counts.
- A child left over from an earlier hush run can still ask for permission. Answer it (reject **with** a message), or it waits for ever [t3].
- `GET /api/experimental/job?sessionID=` and `POST /api/experimental/job/{id}/cancel` exist [doc]. Default nesting depth: `config.mdx` says 2, `tools.mdx` says 1 (setting: `experimental.subagent_depth`), so allow for grandchildren.
- Passing a `sessionID` to `subagent` continues that child, and the parent gets a result after each round [doc]. One child can therefore run many times. The docs call the wrapper `<subagent>`; this version sent `<background-result kind="subagent">` [ran]. Match on the message's `metadata`, not on its text.

---

## 8. Usage, cost, models, limits

- Per step: `session.step.ended.tokens` = `{input,output,reasoning,cache:{read,write}}` plus `cost`. Per session: `session.usage.updated` and `Session.tokens` / `Session.cost`, **cumulative**. The steps added up to the session total in the fixtures, apart from title generation. [ran]
- `input` leaves out cached tokens; prompt size = `input + cache.read + cache.write` [t3].
- Session totals include requests that have no step event: `session.usage.recorded` has source `title`, `compaction` or `generate` [doc]. Use the steps for live detail and the session total for the final sum. Do not add both.
- `cost` was 0 in every run (free models). Docs say ChatGPT and Claude plans show no cost, so 0 can mean "free", "on a plan" or "unknown". Do not show it as $0.00 without checking the provider.
- Context: `GET /api/experimental/session/{id}/context/usage` gives a window with `{measured,limit,compactionTrigger,reserve}` [ran].
- Models: `GET /api/model?location[directory]=` gives `id`, `providerID`, `name`, `limit:{context,input?,output}`, `cost` tiers per million tokens, `variants[]`, `capabilities`, `status`, `enabled`. Also `/api/model/default`, `/api/provider`, `/api/agent` [ran]. The full name is `providerID/id`, and `id` may contain slashes: split at the first one.
- Plan limits: `GET /api/experimental/usage/limits` gave `data:null` when signed out [ran]. Signed in to Go, it has rolling, weekly and monthly percentages [t3].

---

## 9. MCP, instructions, config

`OPENCODE_CONFIG_CONTENT` (a JSON string) set MCP servers, permissions and providers without touching a config file [ran]. It loads after the global, project and `OPENCODE_CONFIG` files, before managed settings [src]. It applies to the **whole server process**, not to one session.

```json
{"mcp":{"servers":{"demo":{"type":"local","command":["python3","server.py"],"environment":{},"codemode":false}}}}
```

Remote servers use `type:"remote"`, `url`, `headers`, `oauth` [doc].

- **Code Mode is the default and hides MCP calls.** The model calls one tool, `execute`, with JavaScript. The real calls are only in metadata: `toolCalls:[{tool:"demo.lookup_code",status,input}]`. With `"codemode":false` the model gets a normal tool, `demo_lookup_code`. Use `false` for hush's own server. [ran, `mcp-codemode` and `mcp-tool`]
- **Adding at run time**: `PUT /api/experimental/mcp/{name}?location[directory]=` `{config}` gives 204, connected within 1 s. `DELETE` removes it. It applies to one **directory**, so two hush threads in one project see each other's servers. [ran]
- To give one session its own server (and its own token), do what T3 does: name servers `hush-<thread>`, then add session rules that deny `hush-*` and allow this thread's own. A deny rule on `demo_*` did hide the tool [ran]. Keep names short: tool names over 64 characters are hidden and over 100 rejected [t3].
- At startup OpenCode waits at most 2 s for MCP servers. MCP calls carry `_meta["ai.opencode/sessionID"]` [doc].
- **Extra instructions per session**: `PUT /api/experimental/session/{id}/instructions/entries/{key}` `{value}` [ran]. Per config: `instructions: [files, globs, URLs]` [doc].

---

## 10. Install, update, login, files

| Task | How |
|---|---|
| Install | `curl -fsSL https://opencode.ai/v2/install`, `brew install anomalyco/tap/opencode-v2`, `npm i -g @opencode/cli` [doc] |
| Update | `opencode upgrade [version] [--method ...]`. Config `update` is `notify` by default |
| Version | `opencode --version` |
| Paths | `opencode debug paths` |

homebrew-core's `opencode` is another formula, at 2.5.1, and conflicts with the tap. An update does not replace running servers: this Mac's background service still runs 2.6.3 beside the 2.6.7 binary [ran]. Compare `/api/info` with `--version`.

**Login status without secrets:** `GET /api/integration?location[directory]=` on hush's own server gives `connections:[{type:"credential",label,method,status}|{type:"env",name}]`. With fake keys, no value appeared in it, nor in `/api/model`, `/api/provider` or `/api/agent` [ran]. Labels may be email addresses: treat them as private.

- **Never call `GET /api/credential`.** It returns secret values [doc]. Never read `auth.json` or the database.
- **Avoid CLI commands that need a server**, such as `opencode auth list` and `opencode api`: they use or try to start the user's shared background service [ran for `auth list`].

| What | Where [doc] |
|---|---|
| Config | `~/.config/opencode/opencode.json(c)`; project `opencode.json(c)` and `.opencode/`; managed `/Library/Application Support/opencode` |
| Instructions | `~/.config/opencode/AGENTS.md`; `AGENTS.md` from the cwd up to home; `CLAUDE.md` and `~/.claude/CLAUDE.md` as fallback |
| Skills | `skills/` in `~/.config/opencode`, `~/.claude`, `~/.agents`, `.opencode`, `.claude`, `.agents` |
| Agents | `.opencode/agents` |
| MCP | `mcp.servers` in config |
| Data | `~/.local/share/opencode/opencode.db`; logs in `log/opencode.log` beside it; state in `~/.local/state/opencode` |

hush's server and the user's own OpenCode share the database. A second server could read a session but got **no events** for turns run by the first [ran]. So sessions the user continues in the TUI appear in hush only after a re-read, and hush should not prompt a session that is active elsewhere, which it cannot detect directly (`active` is per process).

---

## 11. v1 to v2 [doc: `migrate-v1`]

- New HTTP contract under `/api/*`. No v1 route carries over. The username is fixed.
- Config: `permission` (map) is now `permissions` (ordered list); `mcp.<name>` is `mcp.servers.<name>`; `enabled` is `disabled`; `agent` is `agents`; `provider` is `providers`.
- Tools: `bash` is `shell`, `task` is `subagent`. Rewrite rules that use the old names.
- Plugins must be ported. LSP servers are not run. Todos are off by default.
- v2 converts the shared database; going back is not supported [t3]. **hush must never start a v2 binary for a user still on v1 without asking.**

---

## 12. Fixtures

Each scenario is `<name>.events.ndjson` (one SSE payload per line, in order) and `<name>.http.json` (`[{request:{method,path,body},response:{status,body}}]`). Sanitised: home is `/Users/dev`, project `/Users/dev/demo`.

| Name | Shows |
|---|---|
| `text-turn` | Streaming text, title generation, `session.renamed` |
| `tool-turn` | Tool call, two steps in one turn |
| `two-turns` | Second prompt in the same session, cumulative usage |
| `permission-allowed` | Ask, `once`, shell runs |
| `permission-denied` | Reject with message: the turn continues |
| `permission-denied-bare` | Reject without message: the turn is interrupted |
| `question` | Form asked and answered |
| `abort` | Interrupt during streaming, then again when idle |
| `subagent` | Child session, background result, second parent turn |
| `mcp-tool` | Direct MCP tool (`codemode:false`) |
| `mcp-codemode` | The same call through `execute` |
| `provider-error` | 401 from a local stub provider. The key was fake |

There is no recording of an SSE overflow, a retry or a compaction.

---

## 13. Not tested

- Any signed-in provider, so also non-zero `cost`, real plan limits and real 429 bodies.
- Retries, compaction, prompts with files or images, remote MCP servers, MCP OAuth.
- Linux and Windows. The stdin lease is plain pipe EOF and should work the same [inferred].
- Long runs with many sessions on one server, and the SSE overflow point.
