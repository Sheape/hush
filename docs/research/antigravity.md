# Antigravity CLI

`agy` 1.6.4 on macOS arm64, 2026-12-25, personal Google login.
[Recordings](../../crates/hush-harness/tests/fixtures/antigravity) pair `.stdin.ndjson` with stdout `.ndjson` and optional `.stderr`.
The observations cover headless stream JSON. Only `initialize` ran under ACP. The adapter minimum of 1.5.30
comes from the changelog for usage, login status and resume errors. Only 1.6.4 was exercised.

## Terms and trust

[Terms](https://antigravity.google/terms) clause 6 and the [FAQ](https://antigravity.google/docs/faq) checked that day
permitted wrapping the unmodified runtime, headless calls, hooks and MCP. They prohibited external use of credentials,
runtime bypass, turning the harness into a raw model proxy and sharing or reselling entitlements.
Recheck before release. The text had recently changed and gave no threshold for automated fan-out.
Clause 5 allowed consumer interactions to reach human reviewers unless the user opted out.

- `agy login --status` exited 0 signed in and 1 signed out. Its output includes the email. Keep only the exit status.
- **Establish workspace trust before launch.** `mcp-workspace` started a repo server in an untrusted folder without asking.
- `--add-dir` loaded `AGENTS.md`, `.agents/hooks.json` and `.agents/mcp_config.json` together. The added folder
  becomes agent-visible workspace. Protect it from edits. The `agy mcp` management commands change global settings.
- The same server appeared as `call_mcp_tool` with `ServerName`, `ToolName`, `Arguments` and as `mcp_<server>_<tool>`.
  The client tried `server/discover` before falling back to `initialize`.

## Turns and tools

- [Headless input](https://antigravity.google/docs/cli/headless) accepts text only. `-p` prompts are dropped in stream input mode.
  `control_request` and CLI-handled slash commands such as `/usage` exited 2. Disabling slash commands also disables skills.
- `init` arrived before input, about 4 s after spawn. Startup failures could send only an error `result`.
  `init.tools` used legacy names. `permission_mode` tracked `toolPermission` across several different agent modes.
- `burst` queued a second message for the next turn. Closing stdin drained the queue. One `result` ended each turn.
- Key by conversation and `step_index`, which kept increasing across resume. Append even the final `DONE` text delta.
  Tool-only responses still carried usage. Steps included `ERROR` as well as the documented `ACTIVE` and `DONE`.
- `tools-misc` showed only paths for writes and edits. Commands returned output once at completion.
  A nonzero command exit still yielded `DONE`. The exit code was in the output prefix.
- `invoke_subagent` reached `DONE` when the child launched and supplied its ID. Child steps stayed out of the parent stream.
  The later system message had no content. Parent usage matched its own steps alone. Child log format is undocumented.
- SIGINT and SIGTERM returned partial text with `status` `ERROR` and `finished_reason` `interrupted`, then exited 1.
  Active steps stayed open. SIGINT returned a result in under 0.1 s and ended the process in 0.2–0.6 s.
- `--conversation <id>` retained context without replay. `--continue` can pick an unrelated session.
  Model changes required a restart. `resume-other-model` retained context and paid 33K uncached input tokens.
  `agy models` printed tab-separated slugs and labels. Conflicting slug suffix and `--effort` failed at startup.

## Permissions

- With `request-review` and empty `agentMode`, a workspace write was denied. `accept-edits` wrote and then blocked
  `date`. `auto` ran the write, `date` and `curl`. Plan mode wrote an implementation plan and asked in text.
- In four built-in denials the turn stopped with `SUCCESS`, empty response, exit 0 and `denied_actions`.
  Even the denied step could say `DONE`. The stream never asked for permission.
- [PreToolUse hooks](https://antigravity.google/docs/hooks) carry full arguments including write content.
  Join `stepIdx` to the step index and check `rootConversationId` for child calls. Parallel hooks waited 45 s
  together while only one step was visible. SIGINT killed the waiting hook. Drop its pending question on disconnect.
- `auto_approve` approved. Documented `allow` defers to ordinary checks. `deny` with a reason let the model continue.
  `ask_question` received an empty answer by default. Returning the answer in a denial reason worked once and is undocumented.
- **Hook errors fall back to ordinary permissions.** A crash blocked execution under `request-review` with empty
  `agentMode`. Keep that fallback. Combining the hook with `auto`, `always-proceed` or skipped checks is unsafe.

## Usage and plan limits

- `result.response` covered one turn. Tokens, turn count and duration accumulated across processes, including idle time
  in duration. Save a baseline per conversation. Interrupted steps could report tokens only in the final result.
- Input excludes cache reads. Output includes thinking. `total_tokens` equalled input plus output. No cost was reported.
- The separate [agy usage --json](https://antigravity.google/docs/cli/commands/usage) command took 2.5 s without a turn.
  `command.data.groups` held weekly and five-hour buckets shared by each model group. `remaining_fraction` runs from 0 to 1.
  Untouched buckets lacked `reset_time`. The observed UTC reset advanced exactly five hours. A poll 16 s later read
  0.983 remaining. Delayed posting could explain that value.
- Docs allow count-based `remaining_amount`, missing values and informational groups without buckets.
  Missing usage is unknown. Signed out, the CLI printed plain text even with `--json`. Never enable credit spending for the user.

Still unverified on this version are quota exhaustion, checkpoints and compaction, waits beyond 45 s,
interrupted write rollback, detached children, Orchestrator accounting and other platforms.
