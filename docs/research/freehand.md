# Freehand as a hush harness

Researched 2026-12-25 on macOS. Installed build: `freehand 0.1.5`, installed by uv from
`github.com/microsoft/FreeHand` at commit `9f33bc6` (32 commits after the `v0.1.5` tag). Login: ChatGPT (Pro).

Marks: **[run]** seen in real output, **[src]** read in the installed source or its docs, **[inf]** inferred.
Fixtures and the exact commands: `crates/hush-harness/tests/fixtures/freehand/`.

## Summary for the adapter

- Run one `freehand -p - --json` process per turn. Write the prompt to stdin and close it. Read NDJSON from stdout.
- Take the session id from the first line. Send later turns with `--resume <full id> -p -`.
- Pass `--model` and `--effort` on every turn. They apply to that run only.
- Stop with SIGINT to the `freehand` pid. Never SIGTERM or SIGKILL first: both leave the model's command running.
- An interrupted turn has no `result` line. The end of a turn is process exit, not `result`.
- There is no approval prompt and no sandbox, in any mode.
- `-p` cannot steer a running turn. Neither can ACP. Only the terminal UI and `freehand web` can.
- Freehand reports no plan limits in `-p`. Read them from the Codex CLI's app server (section 5).

## 1. Terms

**Verdict: Freehand's ChatGPT sign-in uses a flow OpenAI documents for open-source, locally run apps. It is not a
reused Codex login. Driving the official binary for one user on that user's machines fits the published terms. No
OpenAI text found addresses a second program (hush) driving such an app.**

What Freehand does **[src]**: `runtime/auth.py` calls it "OpenAI's documented self-serve flow for open-source, locally
run apps". It registers with `client_id=dynamic_agent_client`, gets its own client id, asks for the scope
`chatgpt.tokens.use.direct`, and calls the public `https://api.openai.com/v1/responses`.

What OpenAI says:

| Source | Quote |
|---|---|
| [Token sharing overview](https://developers.openai.com/siwc/token-sharing-open-source) (undated, copy of 2026-12-21) | "your open-source app can request permission to use the user's ChatGPT plan for eligible Responses API requests"; "These docs explain ChatGPT plan usage for open-source and locally hosted apps." |
| [Quickstart](http://developers.openai.com/siwc/quickstart) (undated) | "ChatGPT plan usage is available to all open-source partners and selected private clients." |
| [Sign in with ChatGPT Terms](https://openai.com/policies/sign-in-with-chatgpt-terms), effective 2026-11-04, section 3.1 | "Requests must originate from the user's local runtime or a remote runtime only that user controls." |
| same | "Requests must be for the authenticated user and arise from their activity or expressly authorized automations or background processes. Obtain express consent before background use." |
| same | "Use the user's plan only for the application they connected. Do not provide general-purpose API access for other tools or unrelated requests." |
| same | Apps must not enable "Creating multiple accounts, splitting usage, rotating accounts, or otherwise bypassing usage limits" or "Pooling, transferring, reselling, gifting, or sharing ChatGPT plan usage or Authentication Tokens". |
| same, section 7 | "we may suspend or disable your application's access to SIWC if it violates these Terms" |
| [Help Center](https://help.openai.com/en/articles/20001542-using-your-chatgpt-plan-in-other-apps-and-sites) ("Updated: 4 days ago", copy of 2026-12-23) | "Supported open-source tools remain available to all ChatGPT users." "Do not share passwords, API keys, access or refresh tokens, or local files containing sign-in credentials." |

Freehand's own docs carry no warning about account risk with ChatGPT. Its README says it "is not affiliated with or
endorsed by OpenAI, Anthropic or Google". For Claude it says "Claude subscriptions cannot be used; Claude models need
an API key" (`session.py`).

Unclear:

- The terms bind the app's developer. "Connected application only" is aimed at proxies that expose the plan to other
  tools. hush launching Freehand, with Freehand making every request, looks different, but OpenAI does not say so.
- [OpenAI's partner page](https://learn.chatgpt.com/docs/sign-in-with-chatgpt) (copy of 2026-12-23) lists OpenClaw,
  OpenCode, Pi and T3 as open-source integrations. The copy read does not list Freehand. The flow is self-serve, so
  this need not mean anything.

Consequences for hush:

- Never read `auth.json`, never proxy requests, never switch accounts when a limit is hit.
- Ask the user before running scheduled or unattended turns on the plan.
- Run Freehand only on machines the user controls.

## 2. Headless protocol

### Command line

```
freehand [--model M] [--effort E] [--resume ID | -c] -p - --json
```

| Fact | Mark |
|---|---|
| `-p -` reads all of stdin, so close it. Use it always: it avoids argv limits and prompts that begin with `-`. | [run] |
| The working directory of a new session is the process's cwd. There is no `--cwd`. | [run] |
| On resume, the session's saved `workdir` is used and the process's cwd is ignored. | [src] |
| `--resume` takes a unique id prefix. No match, or several: stderr message, exit 2, nothing on stdout. | [run] |
| `-c` picks the latest session of this cwd, or silently starts a new one if none. Do not use it from hush. | [src] |
| `--fork` with `-p` is **silently ignored**: the original session continues. | [run] |
| `--provider`, `--api-base`, `--api-key-env` are ignored on resume, with a note on stderr. | [src] |
| A prompt starting with a slash command that is a message (a skill, `/init`, `/review`, the user's own) is expanded. `/model` and similar are sent to the model as plain text. | [src], `/model` [run] |
| Images cannot be attached in `-p`. Mention the path; the model can view it by editing its transcript. | [src] |

### Events

`JsonEvents` in `ui.py` is the whole list **[src]**. `schema` is 1 and rises only when an event changes meaning or
loses a field. Ignore unknown types and fields.

| `type` | Fields | Notes |
|---|---|---|
| `session` | `schema`, `id`, `path`, `version`, `resumed` | First line, before any network call. `id` looks like `20261225-104802-2cce8f`. |
| `model_call` | `turn` | Before each model request. `turn` counts requests over the whole session, not user turns. |
| `text` | `delta` | Token-sized pieces. No message id and no end marker. |
| `reasoning` | `delta` | Summary text. Not sent by default, see below. |
| `tool_start` | `name`, `args` | `name` is always `bash`. `args`: `command`, optional `timeout_s`. **No call id.** |
| `tool_end` | `name`, `result` | `result` is a string: output, then a status line such as `[exit 0, 0.1s]`. |
| `context_edit` | `when`, `before`, `after`, `bytes_before`, `bytes_after`, `tokens_before`, `tokens_after_est`, `images_before`, `images_after`, `viewed` | The model rewrote its own transcript. Normal for Freehand. |
| `compaction_start` | `tokens_before`, `reason` (`threshold`, `overflow`, `fallback`) | |
| `compaction` | `tokens_before`, `estimated_tokens_after`, `old_items`, `new_items`, `archive`, `reason`, `fallback` | |
| `compaction_failed` | `error` | |
| `retry` | `reason`, `status`, `wait_s`, `attempt`, `max_retries`, `layer`; usually also `detail`, `retry_at`, `waiting_for_network` | Drop the text streamed since the last `model_call`: it is sent again. |
| `transport_fallback` | `message`, `detail` | Not in the docs table. |
| `result` | `status`, `summary`, `session`, `model`, `usage` | Last line, when there is one. `session` is the **path**, not the id. |

Other points:

- Calls run one after another even when the model asks for several, so each `tool_end` closes the latest `tool_start`.
  Make your own ids. **[src]**
- There is no live command output. The file `<session path>/log/outputs/t<turn>_c<n>.txt` grows while the command
  runs, but its layout is internal. **[src]**
- `tool_end` has no success flag. Parse the last line. Long results are cut in the middle at 40,000 characters. **[src]**
- Reasoning summaries are requested only by interactive sessions (`reasoning_summary: "auto"`). Headless leaves it
  null, so expect no `reasoning` events. `reasoning_summary` is not among the settings copied from the global
  `config.json`; it can be set only in a session's own `config.json`, between turns. **[src]**
- The `description` argument on bash calls exists only in interactive, web and ACP sessions. **[src]**, ACP **[run]**
- `context_edit`, compaction and `retry` were not triggered in the recordings.

### End of a turn

| Outcome | `result.status` | Exit |
|---|---|---|
| First turn finished | `done` | 0 [run] |
| Resumed turn finished | `replied` | 0 [run] |
| Model or API error | `error` | 1 [run] |
| Plan limit reached | `stopped_usage_limit` | 1 [src] |
| Refusal, full context, turn cap, cost cap | `stopped_refusal`, `context_full`, `stopped_max_turns`, `stopped_max_cost` | **0** [src] |
| Not signed in, new session | `error`, with only `type`, `status`, `summary` and **no `session` line before it** | 2 [src] |
| Bad arguments, unknown session, broken `config.json` | no JSON at all | 2 [run], config [src] |
| Session already running in another process | `session` line, then a Python traceback on stderr, no `result` | 1 [run] |
| SIGINT | no `result` | 130 [run] |
| SIGTERM | no `result` | killed by signal 15 [run] |

So: decide success from `status`, not the exit code, and treat exit without `result` as interrupted or crashed. A bad
model name is only found at the first request: "The 'gpt-0-nonexistent' model is not supported when using Codex with a
ChatGPT account." **[run]**

With the network down, `unbounded_connection_retries` (default true) keeps a turn alive for ever, sending `retry`
events with `waiting_for_network: true`. Show this state and let the user stop it. **[src]**

### Interrupt

- SIGINT ended the process in 0.1 s while streaming and 0.3 s during a command. The command was killed, and the next
  `--resume` knew it had been interrupted. **[run]**
- SIGTERM ended Freehand at once and left `sleep 53` running. The model's shell has its own session
  (`start_new_session`), so killing Freehand's process group does not reach it either. **[run]**
- After SIGTERM the unfinished tool call was missing from the transcript. On resume the model claimed the command had
  finished. **[run]**
- If SIGINT is not enough, list Freehand's child processes before SIGKILL and kill their groups too. **[inf]**
- A child started with SIGINT ignored (a background job of a non-interactive shell) keeps ignoring it, because Python
  then installs no handler. Spawn with default signal handling. **[inf]**

### Steering, and the other two interfaces

`docs/usage.md`: "headless runs never use it", meaning mid-turn steering. With `-p`, hush must queue the message until
the turn ends, or interrupt and resume.

| | `-p --json` | `acp` | `web` |
|---|---|---|---|
| Steer a running turn | no | **no**: "A prompt is already running in this session." [run] | yes [run] |
| Live command output | no | yes [run] | yes [src] |
| Tool call ids | no | yes [run] | no [src] |
| MCP servers per session | by the workaround below | yes, in `session/new` [run] | no |
| Tokens and cost | in `result` | none [src] | in session state [run] |
| Usage limit told apart from other errors | yes | no, one generic error [src] | yes [src] |
| Approvals | none | none | none |
| Plan limits | no | no | yes, through Codex [run] |

**What avoiding ACP costs:** live command output, tool ids, clean per-session MCP, a cancel that returns a proper
reply, and one process for many turns. It does *not* cost steering, because Freehand's ACP has none.

**`freehand web --json --no-open`** prints `{"url", "version"}`, then serves on 127.0.0.1. The token in the URL goes in
`Authorization: Bearer`. Steering is `POST /api/sessions/ID/message` with `{"text", "mode": "steer" | "queue"}`, events
are SSE at `GET /api/sessions/ID/events`. A steer sent while a count to 200 was streaming was taken up only after the
count finished, in the same turn **[run]**. This HTTP API is undocumented and belongs to Freehand's own page, so it is
outside hush's "documented interfaces" rule. It also refuses to create a session in an untrusted folder (409
`needs_trust`) **[run]**, and choosing a model there can change the user's global default **[src]**.

### Permissions

None. `docs/security.md`: "It has no sandbox and no approval prompt". hush must label Freehand sessions as full access.
The only gate is a `pre_bash` hook in the user's global `config.json`: it gets the command as JSON on stdin, and a
non-zero exit blocks it. Its timeout is at most 120 s, so it could carry an approval round trip, but installing it
changes every Freehand session of that user. **[src]**

## 3. Tokens, cost, models

- `result.usage`: `model_calls`, `tool_calls`, `input_tokens` (cached included), `cached_tokens`,
  `cache_write_tokens`, `output_tokens` (reasoning included), `cost_usd`. **[run]**
- **These are totals for the whole session**, not the turn: the resumed fixture reports `model_calls: 2`. Subtract the
  previous `result`. An interrupted turn reports nothing, so its cost shows up in the next turn's difference. **[run]**
- `cost_usd` is an estimate at API list prices. On a ChatGPT plan it is not a charge. Label it that way. **[src]**
- A model without a known price adds 0, and the JSON has no flag for it (`cost_known` is internal). `gpt-6.3-astra` had
  no price in this build's `stats` output. Do not show "$0.00" for it. **[src]**, stats **[run]**
- Context size is not in the JSON. `<session path>/.state/meta.json` has `last_context_tokens` and `config.json` has
  `context_window`; both are internal files. If a turn made one model call, the difference in `input_tokens` is the
  context size. **[run]**
- `freehand stats [--days N] [--by-model]` prints a text table with no JSON option. It also reads the local logs of
  Codex and Claude Code. Not useful to hush. **[run]**
- `freehand models` prints `id  (Name)` per line, no JSON, live from the service. On this account: `gpt-6.3-astra`,
  `gpt-6.2-astra`, `gpt-6.2-sol`, `gpt-6.1-terra`, `gpt-6.1-sol` (the default), `gpt-6-astra`, `gpt-6-sol`,
  `gpt-6-luna`, `gpt-5.6-luna`. **[run]**
- Efforts: `none low medium high xhigh max`, default `high`. `none` works only for `gpt-6.1-terra`, `gpt-6-sol`,
  `gpt-6-luna` and `gpt-5.6-luna` here. No command lists this. A new session with an unsupported effort exits 2 and
  names the valid ones on stderr; a resumed one is not checked. **[src]**

## 4. Subagents, MCP, instructions, trust

**Subagents:** none. The model has one tool, `bash`. It may start `freehand -p` itself, which hush sees only as a
command. **[src]**

**MCP.** Servers live only in `mcp_servers` in the global `config.json`; a repository cannot add any. MCP tools are not
model tools: the first message names the servers, and the model runs `freehand mcp tools NAME` and
`freehand mcp call NAME TOOL '{json}'` in bash. In the stream an MCP call is a `bash` call, so parse the command to
show it as MCP. **[src]**, **[run]**

Per-session MCP without touching global config, tested in `mcp_tool_call.ndjson`:

1. Make a directory for the session. Run `FREEHAND_HOME=<dir> freehand mcp add NAME -- CMD ARGS`. This needs no login.
2. Start the turn with the normal home.
3. Put the server names and the two commands, each prefixed with `FREEHAND_HOME=<dir>`, in the first prompt.

Limits: the user's global servers stay visible, the text is part of the user message, and stdio servers start afresh on
each call unless added with `--persistent` (stops after 5 idle minutes). Secrets: use `${VAR}` in `--env` and
`--header`, resolved from the environment at each call.

**Do not set `FREEHAND_HOME` for the turn itself.** `auth.json` lives there, so the session is signed out **[run]**.
Do not link `auth.json` into another home either: a token refresh replaces the file, which would turn the link into a
separate copy, and refresh tokens rotate, so one of the two logins would break **[src]**, **[inf]**.

**Extra instructions.** No flag exists. Options:

- Text at the start of the first prompt. Best for hush.
- `~/.freehand/AGENTS.md`: every session of the user.
- The project's `AGENTS.md` (or `CLAUDE.md`): trusted folders only.

**Trust** decides only whether the project's `AGENTS.md` and skills are loaded; commands run either way. It is stored
under `projects` in the global `config.json` and decided when the session is created. Headless never asks. In an
untrusted folder it runs without them and prints "This folder is not trusted, so its AGENTS.md and project skills are
left out..." on stderr **[run]**. There is no trust command: the user runs `freehand` there once. Show that line in
hush.

**Skills:** `~/.freehand/skills/*/SKILL.md`, and in trusted folders `.agents/skills/` and `.freehand/skills/` in the
repository root and cwd. `freehand skills` lists them. **[src]**

## 5. ChatGPT plan limits (windows and resets)

Freehand cannot read them with its own sign-in. `limits.py`: "the sign-in's own token cannot read the plan's limits
(api.openai.com reports none, checked 2026-12-05), but the Codex CLI can, through its app server". Freehand's own
Settings page starts `codex app-server` and asks it.

**Recommendation:** hush asks the Codex CLI directly and shows one shared "ChatGPT plan" meter for Codex and Freehand.

```
codex app-server        (NDJSON on stdio)
-> {"id":0,"method":"initialize","params":{"clientInfo":{"name":"hush","title":"hush","version":"..."}}}
-> {"method":"initialized"}
-> {"id":1,"method":"account/rateLimits/read"}
```

This returned live data on this Mac **[run]**; see `limits_codex_app_server.json`. Freehand sends
`account/read {"refreshToken": true}` first, so that Codex renews an expired token, and caches the answer for 60 s.

| Field in `rateLimitsByLimitId.codex` (else `rateLimits`) | Meaning |
|---|---|
| `primary`, `secondary` | A window, or null |
| `.usedPercent` | 0 to 100 |
| `.windowDurationMins` | 300 is five hours, 10080 is a week |
| `.resetsAt` | Unix seconds |
| `planType`, `credits`, `rateLimitReachedType` | Plan name, credits, which limit was hit |

Rules for the view:

- **Label windows by duration, not position.** On this Pro account `primary` is the weekly window and `secondary` is
  null **[run]**. [OpenAI](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions) says the
  five-hour limit "is shared across all apps" for Plus and "does not apply for Pro users".
- **Check that it is the same account.** The numbers belong to the account Codex is signed in to, which may differ from
  Freehand's. `freehand status` prints Freehand's email. Without a match, name the source ("from Codex CLI").
- **Freehand can stop while the meter shows room.** ChatGPT settings allow a weekly cap per app, and nothing found
  exposes that cap to programs. `stopped_usage_limit` covers both cases: "Usage limit reached on your ChatGPT plan (or
  on Freehand's share of it)."
- **Never invent a reset time from the error.**
  [OpenAI](https://developers.openai.com/siwc/token-sharing-open-source/errors-and-recovery): "Do not assume the entire
  plan is empty or infer a reset time from this code alone". Show the Codex windows if present, and a "Manage usage"
  link to <https://chatgpt.com/settings/usage>. Do not retry automatically.
- Without Codex installed and signed in, show only that link and Freehand's token totals.

`freehand web` gives the same data at `GET /api/workbench/limits` **[run]**, but it is undocumented and needs Codex too.

## 6. Install, update, login, files

| Task | How |
|---|---|
| Install | `uv tool install freehand-ai`, `pipx`, `pip`, or the repo's `install.sh` [src] |
| Update | `freehand update` runs the tool that installed it (`uv tool upgrade freehand-ai` here) [src]. This install tracks the Git repository with no fixed revision, so an update should take the newest `main`, not the newest release [inf]. |
| Version | `freehand --version` gives `freehand 0.1.5`. This build is 32 commits past that tag and reports the same, so test for behaviour rather than trust the number. [run] |
| Login check | `freehand status`. **Exit code is 0 even when signed out** [run]. Match the start of the first line: `Signed in with ChatGPT as ` or `Not signed in with ChatGPT`. A second line `Plan usage is not enabled for this sign-in` means login without plan use. The first line contains the email, so redact logs. |
| Offline health check | `freehand doctor` [run] |
| Live check | `freehand check` spends plan usage [src] |
| Login | The user runs `freehand login` (browser, callback on port 1455) |

Files under `~/.freehand` (or `$FREEHAND_HOME`):

| Path | Sync between machines? |
|---|---|
| `AGENTS.md`, `skills/` | Yes |
| `config.json` | With care: `projects` and `mcp_servers` hold local paths, and may hold secrets typed in literally |
| `auth.json`, `host_id` | **Never.** Tokens rotate, and OpenAI wants a distinct host id per machine. Sign in on each one. |
| `sessions/` | Avoid: plain text of everything the model saw, with absolute paths |
| `trace/`, `snapshots/`, `workspaces/`, `models.json`, `*.lock` | No |

Every new headless session stays on disk. `freehand sessions rm ID -y` **deletes it permanently**, with its trace; only
the web and desktop delete goes through a trash folder **[run]**, **[src]**. `freehand gc` clears old trash, orphaned
traces and snapshots, and has `--dry-run` **[src]**.

## 7. Upstream changes to watch

`v0.1.6` (2026-12-19) and main, compared with the installed commit **[src]**:

- Model and sign-in requests no longer follow HTTP redirects. The installed build already refuses them for MCP.
- Main also reads personal skills from `~/.agents/skills/`, but not when `FREEHAND_HOME` is set.
- Main adds a `request_user_input` tool for interactive sessions. "Headless runs and ACP clients do not receive this
  tool."
- Main adds a preview of native Windows support. The installed build refuses to run there.

The project is five weeks old and labels its releases "Preview", so pin tested versions and keep the fixtures current.

## Not tested

A real usage-limit stop, `retry`, `context_edit` and compaction events, a signed-out `-p` run, sign-in itself, and
Linux.
