# Google Antigravity CLI (`agy`) as a hush harness

Researched 2026-12-25 against `agy` 1.6.4 on macOS arm64, signed in with a personal Google account.

Evidence tags:

- **[V]** verified by running `agy` 1.6.4; the fixture is named where one exists.
- **[D]** documented by Google; the URL or `agy` help is named.
- **[I]** inferred. Treat as a hypothesis and test it.

Fixtures: `crates/hush-harness/tests/fixtures/antigravity/`. `X.stdin.ndjson` is what was sent, `X.ndjson` is stdout, and `X.stderr` exists only when stderr was non-empty. IDs, paths and one CDN header are rewritten; nothing else is.

## 0. Decisions for the adapter

1. Spawn one long-lived `agy --input-format stream-json --output-format stream-json …` per thread, and write one line per turn.
2. Interrupt means signal the process, let it die, then respawn with `--conversation <id>`. There is no in-band interrupt.
3. stream-json never surfaces a permission request. The documented way to ask the user is a `PreToolUse` hook that blocks while hush asks. This was tested and works, including for `ask_question` and for subagents' tool calls (section 3).
4. Attach hush's hook, MCP server and instructions with `--add-dir <hush-owned dir>` containing `.agents/` and `AGENTS.md`. Nothing is written to the user's repo or config.
5. Always pass `--settings` and `--mode` explicitly. Otherwise the user's own settings apply, which may be `always-proceed`.
6. Limits view: poll `agy usage --json`. It costs no model turn and has real reset timestamps (section 5).
7. Never read the keychain, `~/.gemini` token files, or Google's quota endpoints directly.

## 1. Terms

### Current text

Google Antigravity Additional Terms of Service, clause 6, <https://antigravity.google/terms>, fetched 2026-12-25. The page carries no effective date.

> Do not abuse, harm, interfere with, or disrupt the Service. This includes, but is not limited to: (a) using entitlements or credentials (such as OAuth tokens) provided by the Antigravity service directly within third-party software, tools, or services outside the official Antigravity runtime; (b) modifying or bypassing the Antigravity runtime, or repurposing the Antigravity harness to act as a raw model proxy for an external agent loop or inference backend; or (c) sharing, pooling, or reselling individual entitlements across multiple users. However, running the unmodified Antigravity harness through its supported interfaces—such as wrapping it with a third-party user interface (e.g., via agent client protocol), calling it as a tool or subagent from another harness, using the Antigravity CLI in headless mode, or configuring it through supported customization and extension mechanisms (such as custom agents, MCP servers, skills, rules, hooks, plugins, or supported prompt extensions)—is permitted. Violations may result in suspension of your Antigravity access with an appeal path for re-enablement. This will have no impact on your broader Google account.

FAQ, <https://antigravity.google/docs/faq>, fetched 2026-12-25:

> Yes, running the unmodified Antigravity CLI in headless mode (agy -p)—including calling it as a tool or subagent from another harness—is permitted under our Terms of Service. However, repurposing the Antigravity harness as a raw model proxy for an external agent loop or sharing, pooling, or reselling individual entitlements across multiple users is not permitted.

### This permission is under a month old

- The previous clause 6 banned this outright. Copies of the older page still appear in search indexes; one such excerpt reads:
  > This includes, but is not limited to, using the Service in connection with products not provided by us. Using third party software, tools, or services to access the Service (e.g. using OpenClaw with Antigravity OAuth) is a breach of this Agreement. Such actions may be grounds for suspension or termination of your Antigravity and/or Gemini CLI accounts.
- The change was announced by Varun Mohan (Google DeepMind) at 3:00 AM on 2026-12-01 as shown on X, <https://x.com/_mohansolo/status/2127598572006744189>: "we've updated them to be more clear about what's acceptable use, including allowing developers to call the AGY harness from other harnesses." Press coverage: <https://9to5google.com/2026/11/30/google-antigravity-terms-account-bans>.
- The live page, checked three ways (plain, `?format=md`, `?hl=en`), served only the new text on 2026-12-25. The Internet Archive was offline, so the old text was not checked against an archive copy.

### Suspensions are real

These are user reports on Google's forum, not confirmed facts about cause.

- 2026-03-12, OpenCode with Antigravity OAuth: "This service has been disabled in this account for violation of Terms of Service." <https://discuss.ai.google.dev/t/131169>
- 2026-10-27, OpenCode over OAuth, HTTP 403: <https://discuss.ai.google.dev/t/196319>
- 2026-12-19: a user says they were suspended in **early December after using ACP** in a third-party tool: <https://discuss.ai.google.dev/t/216004>. A forum responder (badge "Regular"; Google affiliation not shown) replied on 2026-12-22: "using an ACP-compatible third-party client with the unmodified official Antigravity runtime is permitted", and also "Support cannot check individual appeal status, view enforcement details, or manually reinstate accounts." The user was still locked out that day.

### Verdict

| | hush |
| --- | --- |
| **May** | Run the installed, unmodified `agy` in headless mode behind its own UI. Attach MCP servers, rules, hooks and agents through documented mechanisms. Run `agy login --status`, `agy models` and `agy usage`. |
| **May not** | Read, copy, store or replay Antigravity OAuth tokens. Call Google's backend with them. Patch the binary or bypass its runtime. Strip `agy` down to a bare model behind hush's own agent loop, or expose it as an OpenAI-style endpoint. Share or pool one login across people. |
| **Unclear** | Where "raw model proxy for an external agent loop" starts. One user turn to one `agy` turn is clearly on the right side. Automated fan-out (another agent driving many `agy` sessions) reads as "calling it as a tool or subagent from another harness", but no threshold is published. Remote use of one person's hush by that same person is not addressed. |
| **Residual risk** | Not zero. The terms permit this design, but enforcement is automated, its signals are unpublished, and appeals are reported to take weeks. The stated penalty is Antigravity access only. |

Practical rules [I]: identify honestly (T3 Code sends client name `zed` to ACP runtimes older than 1.5.1 to unlock models; do not copy that), do not auto-retry quota errors, do not rotate accounts to dodge limits, and recheck clause 6 before each hush release.

Clause 5 also matters to users: on consumer plans Google may use Interactions to improve its products, and human reviewers may see them, unless the user opts out in settings.

## 2. stream-json protocol

Docs: <https://antigravity.google/docs/cli/headless>. No `-p` is needed with `--input-format stream-json`; a prompt passed with `-p` is dropped [D].

### Input, one JSON object per line

```json
{"event":"user","message":{"content":"text"}}
{"event":"user","message":{"content":[{"type":"text","text":"text"}]}}
```

- `user` is the only useful event. Text is the only block type: **no images**; any other block type ends the session with exit 1 [D].
- Unknown `event` names are skipped with a stderr warning [V `control-request`].
- `control_request` ends the session with exit 2 and `"stream input message event \"control_request\" is not supported yet"` [V `control-request`].
- **A prompt such as `/usage` or `/model` kills the session** (exit 2) because the CLI answers it itself [V `slash-usage`]. With `--disable-slash-commands` the text goes to the model instead [V `slash-disabled`], but that flag also disables skill expansion [D help]. Intercept CLI-answered commands in hush, or pass the flag.
- A line sent while a turn is running is **queued as the next turn, not steered** into the current one [V `burst`].
- Closing stdin lets queued turns finish, then the process exits 0 [V `burst`].

### Output events

`init` once, then `step_update` many times, then one `result` per turn. No event carries a timestamp, so stamp on receipt.

**`init`** [V]

```json
{"event":"init","conversation_id":"…","init":{"model":"gemini-4-hydrogen-low","cwd":"…","tools":["…"],"permission_mode":"request-review"}}
```

- It arrives about 4 s after spawn, **before any stdin is sent**, so the conversation ID is known at startup [V].
- `permission_mode` reports `toolPermission` (`request-review` or `always-proceed`). It does **not** reflect `--mode`: `auto`, `plan` and `accept-edits` all said `request-review` [V `perm-*`].
- `tools` uses legacy names (`view_file`, `write_to_file`, `replace_file_content`) that **do not match** the `tool_name` values in steps (`read_file`, `write_file`, `edit_file`) [V].
- `model` and `agent` are present only when set by flag [D].
- On startup failure there is **no `init`**, only a `result` with `status:"ERROR"` [V `bad-model`, `bad-conversation`, `effort`, `not-logged-in`].

**`step_update`**: `conversation_id`, `step_index`, `state`, `step_type`, plus optional fields.

| `step_type` | States seen | Extra fields |
| --- | --- | --- |
| `user_input` | DONE | none; the text is not echoed |
| `system_message` | DONE | `duration_seconds`; content is not exposed |
| `agent_response` | ACTIVE, DONE | `text_delta`; on DONE also `duration_seconds` and `usage` |
| `tool` | ACTIVE, DONE, ERROR | `tool_name`, `tool_info{name,parameters,output?,error?{type,message}}`, `duration_seconds` |
| `subagent` | ACTIVE, DONE | `tool_name:"invoke_subagent"`, `subagent_info` |
| `unknown` | DONE, ERROR | `duration_seconds` only. This is what `ask_question` looks like |
| `checkpoint` | DONE | [D] compaction or internal model call; carries `usage`. Not observed here |

Docs list only ACTIVE and DONE; **ERROR exists** [V]. Parse all enums leniently.

Rules for the reducer [V]:

- Key steps by `(conversation_id, step_index)`. Indexes keep increasing across turns and across resume.
- `text_delta` is append-only. The final DONE also carries a delta, sometimes a long one, and must be appended.
- Chunks are roughly 10 to 40 characters and split words. There is **no thinking text**; thinking is only a token count.
- An `agent_response` DONE without `text_delta` is a model call that only issued tool calls. It still carries `usage`.
- `run_command` sends only `CommandLine`, and output arrives once, on DONE. There is no live command output. Output begins `Command exited with code N.\n\nCommand output:\n` and uses `\r\n`. **A non-zero exit is still `state:"DONE"`**, so parse the code [V `tools-misc`].
- **`write_file` and `edit_file` expose only `Path`**: no content, no diff [V `tools-misc`]. `read_file` output is only `"2 lines, 33 bytes"`. Compute diffs from git or file snapshots, or take full arguments from the hook (section 3).

**`result`**

```json
{"event":"result","result":{"conversation_id":"…","status":"SUCCESS","response":"…","duration_seconds":18.5,"num_turns":2,"usage":{…},"denied_actions":[{"action":"command","display_name":"Bash"}],"error":"…","finished_reason":"interrupted"}}
```

- `duration_seconds` also counts idle time between processes: a resumed conversation reported 744 s after three short turns [V `resume-other-model`]. Time turns in hush instead.
- `response` covers this turn only and concatenates all of the turn's `agent_response` text.
- `usage`, `num_turns` and `duration_seconds` are **cumulative over the conversation, including turns from earlier processes** after a resume [V `resume`].
- `finished_reason` is absent on a normal finish; otherwise `interrupted`, `error`, or `print_timeout` [V first two; D changelog 1.4.11].
- Documented statuses are SUCCESS, ERROR, CANCELED, INTERRUPTED, INVALID, WAITING and RUNNING. **An interrupt actually reports `ERROR`** with `error:"interrupted"` [V], so key on `finished_reason`.

### Exit codes

| Case | Exit | Fixture |
| --- | --- | --- |
| stdin closed, turns done; also when tools were denied | 0 | `burst`, `perm-default` |
| SIGINT or SIGTERM | 1 | `interrupt-*`, `sigterm-tool` |
| Bad model, model/effort conflict, unknown conversation, bad JSON, not signed in | 1 | same names |
| `control_request`, or a slash command the CLI answers | 2 | `control-request`, `slash-usage` |
| `--print-timeout` expired | 3 | [D] changelog 1.5.0 |

`error:` lines on stderr repeat the `result.error` text.

### Interrupt and resume

- SIGINT mid-text and mid-tool: a `result` with the partial `response` arrives in under 0.1 s, and the process exits 0.2 to 0.6 s after the signal. SIGTERM behaves the same [V].
- The open step never gets a closing event. The adapter must close any ACTIVE step itself [V `interrupt-tool`].
- Nothing checked whether files half-written by an interrupted tool are rolled back. Assume they are not [I].
- The running `sleep` child was gone afterwards [V].
- Resume with `--conversation <id>` (aliases `--resume`, `-r`). It keeps context, including the interrupted request, and replays no history [V `resume`].
- An unknown ID fails cleanly with exit 1 [V `bad-conversation`].
- Avoid `--continue`: it picks the most recent conversation, which may be the user's own.

Costs of a process [V, this machine only, with one global hook installed]: about 4 s to `init`, 9 s from spawn to the first turn starting, and 270 MB RSS when idle. Keep a process warm while a thread is active and reap it when idle; resume is cheap to implement.

## 3. Permissions

### What each mode did

Same prompt each time: write a file, run `date +%Y`, run `curl -sI https://example.com`. Base `--settings`: `{"toolPermission":"request-review","allowNonWorkspaceAccess":false}`.

| Run | Write in workspace | `date` | `curl` | Outcome |
| --- | --- | --- | --- | --- |
| `perm-default` (`agentMode:""`) | denied | not reached | not reached | turn ended |
| `perm-accept-edits` | ran | denied | not reached | turn ended |
| `perm-auto` | ran | ran | **ran** | completed |
| `perm-plan` | wrote only a plan file | no | no | asked for confirmation in text |
| `perm-skip` (`--dangerously-skip-permissions`) | ran | ran | ran | completed |
| `perm-hook` (hook bridge) | approved | approved | declined by hook | **completed and reported it** |

- `--mode` accepts `accept-edits`, `auto` and `plan`. There is no `default` value; use `--settings '{"agentMode":""}'` [V].
- With no mode set, headless runs use `auto` where it is available [D].
- **In headless mode a permission denial ends the turn.** The docs say "the run continues". In every denial observed, the turn stopped at once with `status:"SUCCESS"`, `response:""`, exit 0, and `denied_actions` [V `perm-default`, `perm-accept-edits`, `mcp-denied`, `hook-crash`]. Treat non-empty `denied_actions` as "blocked", never as success.
- The denied step is not reliable evidence: it was `ERROR` in three runs and `DONE` with no output in `perm-accept-edits` [V].
- Plan mode writes `implementation_plan.md` under `~/.gemini/antigravity-cli/brain/<conversation>/`. The path appears in the `write_file` step [V `perm-plan`].

Static rules go in `--settings` as `{"permissions":{"allow":[…],"ask":[…],"deny":[…]}}`. Precedence is Deny > Ask > Allow. Actions: `read_file`, `write_file`, `read_url`, `execute_url`, `command`, `unsandboxed`, `mcp` [D <https://antigravity.google/docs/permissions>]. `mcp(hushdemo/*)` worked [V].

### The hook bridge

A `PreToolUse` hook runs synchronously before each tool. It gets JSON on stdin and returns a decision on stdout. Hooks are named as permitted in clause 6. Docs: <https://antigravity.google/docs/hooks>.

`<add-dir>/.agents/hooks.json`:

```json
{"hush-gate":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"/abs/hush-hook","timeout":600}]}]}}
```

Input (real sample, `hook-pretooluse.input.jsonl`): `toolCall{id,name,args}`, `stepIdx`, `conversationId`, `rootConversationId`, `cwd`, `workspacePaths`, `modelName`, `transcriptPath`, `lastUserInput`, `hookEventName`.

Output: `{"decision":"auto_approve"|"allow"|"deny"|"ask"|"force_ask"|"deny_unless_prior_grant","reason":"…","overwrite":{…}}`.

Verified in `perm-hook`, `ask-question-hook`, `subagent-hook`, `hook-crash`, `hook-slow-parallel` and `hook-interrupt`:

- With `timeout:600`, hooks held calls for 45 s and the turn waited [V `hook-slow-parallel`]. The default timeout is 30 s, so always set a long one. Waits of several minutes were not tested.
- **Parallel tool calls run their hooks at the same time, but the stream shows only the first step.** The second call's ACTIVE step appeared 45 s later, once the first had finished [V `hook-slow-parallel`]. So render approval cards from hook requests, support several at once, and do not wait for a matching stream step.
- SIGINT while a hook is waiting ends the turn and kills the hook process [V `hook-interrupt`]. hush must drop the pending card when the hook's connection closes.
- Use `auto_approve` to approve. `allow` only defers to normal checks, which deny in headless mode [D]. `ask` is also denied in headless mode [D changelog 1.5.27].
- **`deny` with a reason does not end the turn.** The model sees the reason and continues, unlike a built-in denial.
- Hook arguments are complete: `write_file` includes `Content`, and `edit_file` has `Target` and `Replacement` [V for write; D for edit]. This is the best source for diffs.
- `stepIdx` equals the stream's `step_index`, so the approval can be joined to its step.
- Subagent tool calls also reach the hook, with the child's `conversationId` and the parent's `rootConversationId`.
- `ask_question` reaches the hook with `questions[{question,options,is_multi_select}]`. Without a hook, headless mode answers it with an empty reply [V `ask-question`]. Returning `deny` with a reason such as "The user answered: tea" gets the answer to the model [V `ask-question-hook`]. It works, but it is a use of `deny` Google does not describe.

**The hook fails open** [D, V `hook-crash`]. On a crash, timeout, non-zero exit or bad JSON, the normal permission check applies. So:

- Keep `toolPermission:"request-review"` and `agentMode:""` underneath. A dead hook then becomes a denial (verified), not an execution.
- Never combine the bridge with `always-proceed`, `--dangerously-skip-permissions` or `auto`.
- Have the hook program catch every error and print `deny` with exit 0.

Untested: `overwrite`, and hook waits of several minutes.

## 4. Subagents

[V `subagent`, `subagent-hook`]

```json
{"step_type":"subagent","state":"DONE","tool_name":"invoke_subagent","subagent_info":{"subagents":[{"type_name":"research","role":"README Reader","initial_prompt":"…","conversation_id":"<child>","log_uri":"file:///…/brain/<child>/.system_generated/logs/transcript.jsonl","workspace_uris":["file:///…"]}]}}
```

- The ACTIVE step has `type_name`, `role` and `initial_prompt`. `conversation_id`, `log_uri` and `workspace_uris` come only with DONE.
- **DONE means launched, not finished.** The child reported back later as a `system_message` step with no content.
- **The child's steps never appear in the parent's stream.** For live child activity, use the hook (`conversationId` ≠ `rootConversationId`) or tail `log_uri`.
- `transcript.jsonl` lines have `step_index`, `source`, `type`, `status`, `created_at`, `content`, `tool_calls`, and on model steps `model`, `input_tokens`, `cache_read_tokens`, `output_tokens`. The path is handed over by the stream, but the file format is not documented as stable [I].
- **The child's tokens are not in the parent's `usage`.** The parent's `result` equals the sum of its own steps (23230+2312+2484 = 28026 input). To count children, sum their transcripts.
- The turn's `result` waited for the child here because the parent was told to wait. A fire-and-forget child was not tested.
- Custom agents: `.agents/agents/<name>.md`, listed by `agy agents`, selected with `--agent` [D]. An unknown name exits 1 [D changelog 1.3.4].

## 5. Limits view: `agy usage`

Docs: <https://antigravity.google/docs/cli/commands/usage>. Fixtures: `usage.json`, `usage.txt`, `usage-stream.ndjson`, `usage-after-reset.json`.

`agy usage --json` prints one line, makes no model call, starts no conversation and took 2.5 s [V]. The structured data is at `.command.data`; `.response` is a tab-separated copy for people.

```json
{"command":{"name":"usage","data":{"description":"Within each group, models share a weekly limit and a 5-hour limit. …",
 "groups":[
  {"name":"Gemini Models","description":"Models within this group: Gemini Neon, Gemini Carbon, Gemini Helium, Gemini Hydrogen, Orchestrator (Neon), Orchestrator (Carbon)",
   "buckets":[
    {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.9677,"reset_time":"2026-12-26T23:17:31Z","description":"You have used some of your weekly limit, it will fully refresh in 1 day, 20 hours."},
    {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.9609,"reset_time":"2026-12-25T03:00:15Z","description":"…"}]},
  {"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5",
   "buckets":[{"id":"3p-weekly","window":"weekly","remaining_fraction":1},{"id":"3p-5h","window":"5h","remaining_fraction":1}]}]}}}
```

How to render it:

- **Limits are per model group, not per model.** On this account there are two groups with two windows each. A thread is constrained by the lower of its group's two buckets.
- Values are **remaining**, not used, on a 0 to 1 scale. If other harnesses show "used", convert.
- `reset_time` is UTC RFC 3339. It is **absent on an untouched bucket**; show "not started" or nothing, not an error.
- The 5-hour window is fixed, not rolling. At 03:00:15Z the bucket reset and the next `reset_time` was 08:00:15Z, exactly 5 h later [V]. Compute the countdown from `reset_time`, not from `description`.
- After that reset, a poll 16 s later read 0.983 rather than 1.0, although the last test turn had finished minutes earlier. So usage may post late [I]; do not treat a post-reset value below 1 as a bug.
- `remaining_fraction` and `remaining_amount` (count-based plans) are both optional. When both are missing, show "unavailable", never 0% [D changelog 1.5.28, 1.5.29].
- `buckets` may be empty: some Workspace plans return informational groups only [D changelog 1.5.30]. Enterprise and Google Cloud accounts have no quota bars [D].
- Match models to groups by the model names inside the group's `description`. That is prose, so fall back to the slug prefix (`claude-` to `3p-*`, `gemini-` to `gemini-*`) [I].
- No plan name, no email, no used-token count and no dollar figure is included.
- Signed out: plain text "Error: Please sign in to view account usage…", **not JSON**, even with `--json` [V]. With a Gemini API key the command is unavailable [D].
- `--output-format stream-json` prints a `command_result` event and then a `result` [V].
- `/usage` cannot be sent into a running stream-json session (section 2). Run it as a separate process.

Refresh policy [I]: on opening the view, after each turn, at `reset_time`, and at most about once a minute otherwise. For scale, all test runs for this document, roughly 35 small turns, nearly all on Hydrogen Low, moved the weekly bucket from 100% to 95.7%.

AI credits: `agy -p /credits --output-format json` returns `.command.data = {"remaining_credits":N,"upgrade_uri":"…"}` [V]. `useG1Credits` (off by default) allows spending credits after quota runs out [D]; never turn it on for the user.

Hitting a limit was not reproduced. From the changelog, rate-limit waits of up to 4 minutes are retried inside the CLI, while weekly quota errors stop the turn. Expect `status:"ERROR"` with a message in `error`, and poll `agy usage` to find the reset time. T3 Code parses `quotaResetTimeStamp:` and `Resets in 4m42s` from native error text (`acp/AntigravityTurnOutcome.ts`); whether `result.error` contains those strings is unknown.

T3 Code has no Antigravity limits view (`docs/user/usage.md`: accounts for "Antigravity, are not read"), so there is nothing to port here.

## 6. Tokens, models and cost

### Token fields

`usage{input_tokens, output_tokens, thinking_tokens, cache_read_tokens, total_tokens}`. Checked against the fixtures [V]:

- `total_tokens = input_tokens + output_tokens`.
- `output_tokens` **includes** `thinking_tokens`. Do not add them.
- `input_tokens` **excludes** `cache_read_tokens`. In `two-turns`, turn 1 has 23191 input and turn 2 has 2283 input plus 21142 cached.
- Context in use ≈ `input_tokens + cache_read_tokens + output_tokens` of the latest `agent_response` step. The window size is not reported; docs give 512K for Neon and Helium [D].
- Per-turn tokens: subtract the conversation's previous `result.usage` from the new one, and persist the last value so this survives a respawn. Summing step `usage` gives the same number for finished turns, but **an interrupted `agent_response` never emits its `usage`**; only `result` has it [V `interrupt-text`]. Do not add up successive `result.usage` values.
- An empty prompt here already costs about 23K input tokens, which includes this user's own rules, skills and hooks.

### Models and effort

`agy models` prints `slug<TAB>label` and has no `--json` [V `models.txt`]. "Fetching available models..." goes to stderr. The list depends on the account, so load it at runtime.

- Slugs embed effort: `gemini-4-hydrogen-low`. A base slug plus `--effort` also works: `--model gemini-4-hydrogen --effort low` [V `effort-ok`].
- A suffixed slug plus a different `--effort` is an error, exit 1 [V `effort`].
- `--effort` accepts `none|low|medium|high|xhigh|max` [D help]; each model supports a subset. Build the picker by grouping slugs on their suffix.
- Orchestrator slugs (`gemini-pro-orchestrator`, `gemini-pro-orchestrator-neon`) take no effort [D], and use two models in one turn, so the cost cannot be attributed from the stream [I].
- `agy -p /model --output-format json` returns the user's saved default: `{id,label,effort,is_default}` [V].
- Model and effort are fixed per process. To change them, respawn with `--conversation <id> --model <new>` [V `resume-other-model`]. Context carries over, but the prompt cache does not: that turn paid for 33K uncached input tokens.

### Estimated dollars

The stream reports no cost. List prices per 1M tokens, standard tier, global, fetched 2026-12-25:

| Model | Input | Cache read | Output, incl. thinking |
| --- | --- | --- | --- |
| Gemini 4 Neon | $3.00 | $0.15 | $15.00 |
| Gemini 4 Carbon (from 2026-12-01; was half price before) | $4.00 | $0.20 | $20.00 |
| Gemini Helium | $1.50 | $0.075 | $7.50 |
| Gemini 4 Hydrogen | $1.50 | $0.075 | $7.50 |
| Claude Opus 5.5 | $4.00 | $0.20 | $20.00 |
| Claude Sonnet 5.5 | $2.00 | $0.10 | $10.00 |

Sources: <https://aistudio.google.com/docs/pricing> and <https://cloud.google.com/model-garden/pricing> (Gemini), <https://platform.claude.com/docs/en/about-claude/pricing> (Claude; Anthropic's own list price, not a Google quote).

`cost ≈ (input × in + cache_read × cache + output × out) / 1e6`. Label it "API-equivalent estimate": subscription users are not billed this, and the stream has no cache-write count, so Claude and explicit-cache costs are understated.

## 7. Session setup

### MCP, instructions and hooks without touching user files

```
<hush-state>/agy/<session>/
  AGENTS.md                  extra instructions, always on, no frontmatter
  .agents/mcp_config.json    {"mcpServers":{"hush":{"command":"/abs","args":[],"env":{}}}}
  .agents/hooks.json         section 3
```

```
agy --input-format stream-json --output-format stream-json \
    --model <slug> [--conversation <id>] \
    --settings '{"toolPermission":"request-review","agentMode":"","permissions":{"allow":["mcp(hush/*)"]}}' \
    --add-dir <hush-state>/agy/<session>
```

Run with the process cwd set to the project; there is no `--cwd` flag.

- MCP, `AGENTS.md` and hooks all load from an `--add-dir` folder [V `mcp-add-dir`, `perm-hook`]. The global `mcp_config.json` was not changed.
- `--add-dir` makes that folder part of the workspace, so the agent can see it and may edit it. Keep secrets out of it, rewrite it at each spawn, and add `deny` rules for `write_file` on it [I].
- `<repo>/.agents/mcp_config.json` also works [V `mcp-workspace`], but it writes into the user's repo.
- **MCP calls appear in two shapes**, in runs with the same server: lazy, `tool_name:"call_mcp_tool"` with `parameters{ServerName,ToolName,Arguments}` (often preceded by a `read_file` of a cached schema), and direct, `tool_name:"mcp_<server>_<tool>"` with bare parameters [V `mcp-add-dir`, `mcp-denied`]. Normalise both.
- MCP tools need an allow rule or hook approval; otherwise the call is denied and the turn ends [V `mcp-denied`].
- The client first sends `server/discover` (protocol `2026-07-28`) and falls back to `initialize` with `2025-11-25` [V]. A server must answer the unknown method with an error, not crash.
- Limits: 300 s to connect and 180 s per call; `timeoutSeconds` overrides both. Remote servers use `serverUrl` with Streamable HTTP [D].
- `agy mcp add|remove|enable|disable` edits the **global** config [D]. hush should not use it.
- `agy` leaves a tool-schema cache in `~/.gemini/antigravity-cli/mcp/<server>/` [V]. Use a stable server name.
- There is no system-prompt flag. Use `AGENTS.md` as above, or a custom agent with `--agent`.
- `--settings` takes inline JSON or a path, uses `settings.json` keys, and is never saved [D]. It does not accept hooks or MCP servers: a `hooks` key in settings is ignored [D].

**Security: headless mode does not ask for workspace trust.** A repo's own `.agents/mcp_config.json` was started in a folder that is not in the user's trusted list [V `mcp-workspace`]. Repo hooks load from the same place [I]. hush must show its own trust prompt before the first `agy` spawn in an unfamiliar repo.

The user's global hooks, skills, rules and MCP servers also load. That is expected, but global hooks run on every hush turn and add latency.

### Files

| What | Where |
| --- | --- |
| CLI settings | `~/.gemini/antigravity-cli/settings.json` |
| MCP servers | `~/.gemini/config/mcp_config.json`, `<repo>/.agents/mcp_config.json` |
| Hooks | `~/.gemini/config/hooks.json`, `<repo>/.agents/hooks.json` |
| Rules | `~/.gemini/{AGENTS,GEMINI}.md`, `~/.gemini/config/rules/*.md`, `<repo>/{AGENTS,GEMINI}.md`, `<repo>/.agents/rules/*.md` (these need `trigger` frontmatter or are silently dropped) |
| Skills | `~/.gemini/config/skills/`, `~/.gemini/antigravity-cli/skills/`, `~/.gemini/skills/`, `~/.agents/skills/`, `<repo>/.agents/skills/` |
| Agents, plugins | `~/.gemini/config/{agents,plugins}/`, `<repo>/.agents/{agents,plugins}/` |
| Conversations, artifacts, logs | `~/.gemini/antigravity-cli/{conversations,brain,log}/` |

All [D] <https://antigravity.google/docs/customization-discovery>, except the last row, which was seen on disk.

hush's sessions show up in the user's own `/resume` and Agent View, because `showHeadlessSessions` is on by default [D changelog 1.6.4].

### Install, update, login

| Task | Command |
| --- | --- |
| Install | `curl -fsSL https://antigravity.google/cli/install.sh \| bash`, or `irm https://antigravity.google/cli/install.ps1 \| iex` [D] |
| Version | `agy --version` prints `1.6.4` [V] |
| Update | `agy update`; it has no dry run or check flag [V help]. The CLI also updates itself in the background. `AGY_CLI_DISABLE_AUTO_UPDATE=true` turns that off [D troubleshooting page] |
| Login check | `agy login --status`: exit 0 signed in, 1 not [V both]. **stdout contains the account email**, so use only the exit code or redact it |
| Login | `agy login` opens a browser, `--no-browser` prints a URL. Let the user run it in a terminal; hush never handles the code |

A signed-out session returns a `result` with `error:"authentication failed or timed out"`, exit 1 [V `not-logged-in`]. This was tested with an empty `HOME`, not by signing out.

Minimum version: 1.5.30. That covers `agy usage`, `agy login --status`, errors for unknown conversations, headless `ask` handling, and hooks that omit `decision` [D changelog 1.5.20 to 1.5.30].

## 8. `agy acp`, for comparison

ACP v1 over stdio: a vendor feature, documented at <https://antigravity.google/docs/cli/acp> and named in clause 6. Only `initialize` was run here [V]; the rest is [D].

| | stream-json | `agy acp` |
| --- | --- | --- |
| Permission prompts | none; needs the hook bridge | native requests that pause the turn |
| `ask_question` | empty answer; needs the hook | elicitation form |
| Cancel | kills the process | `session/cancel`, process survives |
| Message during a turn | queued | steers the running turn |
| Diffs | none | streamed |
| Images, audio | no | yes |
| Change model or mode | respawn | session options |
| MCP per session | `--add-dir` folder | `session/new` parameter; not saved to config |
| Extra instructions | `AGENTS.md` | `_meta.antigravity.systemPrompt.append` (advertised in `initialize`) |
| Quota | separate `agy usage` | `/usage` in session, as text |
| Final per-turn tokens | yes | capability `turnUsage` advertised, not examined |

stream-json is workable and matches the user's preference. The honest trade-off is that ACP is the vendor's intended interface for UIs and covers natively what sections 2 and 3 work around. If the hook bridge proves fragile, `agy acp` is a supported fallback rather than a hack.

T3 Code (`be5b14d8`) uses only `agy acp`, with its own managed binary and private profile, and reads Antigravity's SQLite conversation files to recover errors and subagent work (`acp/AntigravityTurnOutcome.ts`, `acp/AntigravityChildWork.ts`). hush should not copy the database reading: the schema is private protobuf.

## 9. Not covered

- Hitting a real quota limit, and the exact `result.error` text.
- `checkpoint` steps and auto-compaction in a long session.
- `--sandbox`, `--json-schema`, `--agent`, Orchestrator, and Claude models in the stream.
- Windows and Linux.
- Hook waits longer than 45 s.
- Whether headless denials always end the turn; four of four did.
