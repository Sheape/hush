# Claude Code

`claude` 2.1.358 on macOS with Max, 2026-12-25. Compared with Agent SDK TypeScript 0.3.358 and Python main.
[Recordings](../../crates/hush-harness/tests/fixtures/claude) pair stdout with `.stdin.ndjson` by `request_id`.
They preserve frame order within each stream. Sanitizing paths changed some JSON delta boundaries.
Most runs used Haiku low, project settings only and strict MCP configuration.

## Subscription and trust

**Third-party GUI use of Pro or Max remained unresolved.** The [legal page](https://code.claude.com/docs/en/legal-and-compliance)
allowed users to sign into the unmodified binary. It directed product developers to Console API keys or supported
cloud providers and set commercial conditions for running the binary in products. Check before distribution.
The [October SDK guidance](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan)
described `claude -p` drawing on subscription limits. The [December login guidance](https://support.claude.com/en/articles/13189465-log-in-to-your-claude-account)
prohibited routing third-party traffic against those limits and allowed discretionary usage-credit billing.

- Leave sign-in and credentials to Anthropic. Never offer Claude.ai login, impersonate a first-party client, pool access
  or call OAuth endpoints. `auth status` and `initialize.account` expose account details. Keep raw replies out of logs.
- The [headless docs](https://code.claude.com/docs/en/headless) warned that project hooks and MCP can run before trust.
  A `SessionStart` hook ran in a never-trusted folder. Establish trust before launch. `--setting-sources user` skips project settings and MCP.
- An inherited `ANTHROPIC_API_KEY` takes precedence in print mode per docs. Recheck defaults on upgrade. Docs announced
  a future `--bare` default disabling subscription login, hooks, skills, memory files and subagents. No `--no-bare` appeared in help.

## Stream and session boundaries

- The [SDK reference](https://code.claude.com/docs/en/agent-sdk/typescript) covers message shapes. Exact control
  envelopes and the literal `--permission-prompt-tool stdio` came from SDK types and source. An unknown subtype returned
  `unsupported_request` without ending the session. Malformed stdin exited 1 without a result.
- `initialize` worked before a turn in 0.5–1.6 s with no model call. `system/init` arrived anew on each turn.
  `initialize.models` exposed account-specific aliases and efforts. A failed `set_model` left the old model active.
  `apply_flag_settings` accepted effort changes. An acknowledgment alone gives no evidence the model used that effort.
- Give every send a UUID. In `queued_message` a send during a tool call joined the turn and both UUIDs appeared in
  `result.user_message_uuids`. Leading slashes invoked commands. Base64 image blocks worked in `image_turn`.
- `assistant` frames shared `message.id` across blocks and could precede `content_block_stop`. Avoid duplicating streamed
  text on completion. Thinking blocks here carried an empty string and a signature.
- `subagent_background` produced another init and result with `origin.kind` `task-notification` and no user UUIDs.
  Check `background_tasks_changed` before declaring the session idle. `local_bash` tasks are commands.
- `Agent` appeared as `Task` in the tool list. Link child frames by `parent_tool_use_id`. With `--forward-subagent-text`
  children sent complete blocks. Only the main loop emitted token deltas.
- Interrupt returned `still_queued`, partial text and an error result with `aborted_streaming`. An open approval
  received `control_cancel_request` before `aborted_tools`. Drop cancelled prompts without replying. A new turn worked after a text interrupt.
  EOF drained active work and could exit 1 after interruption. SIGTERM exited 143 without a result.
- Resume kept the ID without replay. `--fork-session` copied history under a new ID. A bad resume returned
  `resume_target_not_found` without answering initialize. Docs say prompt snapshots can defer changed appended instructions until compaction.

## Permissions

- Without the stdio permission flag a denial produced `system/permission_denied`, `result.permission_denials`,
  a success result and exit 0. Even with the flag some tools ran without a prompt.
- Match `can_use_tool` by request ID. Allow with the original input. Denial passed feedback to the model.
  Adding `interrupt` ended the turn. SDK permission suggestions can target `localSettings`, which writes into the repo.
  Limit grants to `session` and respect flags suppressing persistent approval.
- `AskUserQuestion` needed the original input plus answers keyed by full question text. Plan mode wrote a plan file
  without prompting. `ExitPlanMode` carried Markdown and its path. Only the denial path was recorded.
- `acceptEdits` does not cover MCP per docs. `mcp_tool` showed `ToolSearch` before the deferred tool.
  Keep server secrets out of argv. Managed MCP policy can prohibit strict configuration.

## Accounting and limits

- `result.usage` was main-loop only and zero on interrupt. `modelUsage` and `total_cost_usd` accumulated across agents
  and carried into resume and fork. `two_turns` reported 4 then 3 output tokens against cumulative 4 then 7.
  `model_usage_since_last_result` gave per-model increments in this build and was absent from SDK types.
- Input excludes cache reads and creation. Output includes thinking. Use main `message_delta.usage` once per message ID.
  `assistant.message.usage` showed 5 output tokens for an actual 100. Child task totals covered the last request only.
  Per-child output attribution is approximate. Max returned nonzero API-equivalent list prices without a per-token charge.
- Experimental `get_usage` with `skip_behaviors` took 50 ms before a turn. `/usage` took 47 s and zero tokens.
  Its breakdown can identify user tools. Both returned percentages 0–100 and ISO reset times. Hide unavailable meters.
- The `unifiedWindows` map in `rate_limit_event` used fractions 0–1 and epoch seconds. This map was absent from SDK types.
  Preserve scoped weekly rows from `limits[]`. Docs described a separate Fable window and no five-hour limit on Ultra.
  The usage endpoint can throttle independently of model use.

Unverified here are API and cloud login, actual warning and rejection events, approval persistence, parallel prompts,
compaction, nested agents, `stop_task`, bare CLI identity on the wire and platforms beyond macOS.
