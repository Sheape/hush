# Pi

`@earendil-works/pi-coding-agent` 1.11.0 on macOS arm64, 2026-12-25.
[Recordings](../../crates/hush-harness/tests/fixtures/pi) mostly used `openai-codex/gpt-6-luna`, low thinking,
and only explicitly named extensions. `extension-noise` preserves request shapes with invented text and keys.

## 1. Terms

These conclusions combine the shipped provider source with public pages dated or cached in December 2026.
Only the Codex route was exercised. Pi's MIT license grants no rights to a provider subscription.

- [Sign in with ChatGPT](https://learn.chatgpt.com/docs/sign-in-with-chatgpt) listed Pi. That listing supports
  `openai`. The tested `openai-codex` path identified Pi and used the Codex client ID. Its coverage remained unclear.
- [Anthropic's login guidance](https://support.claude.com/en/articles/13189465-log-in-to-your-claude-account) prohibited
  client misrepresentation and routing third-party traffic against subscription limits. Pi's `anthropic` OAuth route
  presented itself as Claude Code. Its extra-usage billing warning was interactive only. Prefer an API key or Claude Code.
- [Google's pilot](https://aistudio.google.com/docs/google-ai-plan-in-other-apps) listed `google-ai-ultra` through
  2027-01-09 with possible prompt logging and training. Recheck eligibility. [Antigravity terms](https://antigravity.google/terms)
  prohibited external credential use even in eligible apps. Pi removed built-in Antigravity and Gemini CLI support in 0.71.0.
  Avoid extensions reusing those logins or rotating accounts.
- `github-copilot` identified as VS Code Copilot Chat. Login code could enable unconfigured model policies.
  No GitHub endorsement of Pi was found. [Kimi guidelines](https://www.kimi.com/code/docs/en/kimi-code/community-guidelines.html)
  restricted plan use to interactive work. Exclude scheduled and batch jobs.
- `pi auth check --provider <id> --json --no-refresh` returned `authType` without refreshing credentials.
  Exit 0 meant ready, 1 unavailable and 2 invalid. Extension providers can be invisible here. Never request credentials
  or read auth files. Leave login to Pi in a terminal.

## RPC boundaries

- `--mode rpc` had no greeting. `get_state` answered in about 1 s clean and 6–7 s with user extensions.
  Use separate flag arguments. Pi treats `--flag=value` as an extension flag. Shipped docs require splitting on LF only.
  Unicode line separators can occur in strings. Full messages and inline images can make records large.
- Match replies by string ID. A malformed line returned an uncorrelated parse error. A `prompt` reply acknowledged
  acceptance. `handled` can mean an extension consumed it with no later settlement. Missing credentials failed immediately.
- **`agent_settled` ends the run.** Each model call had a separate `turn_end`. `agent_end` can precede retries.
  `bad-model-turn` accepted the prompt, then reported `stopReason` `error` at assistant `message_end` and settled with
  `aborted` false. A failed provider call can look successful if only the prompt and settlement are checked.
- `message_update` streamed deltas by `contentIndex`. Use the final `message_end` once. Keep signatures opaque.
  `tool_execution_end` supplied complete results. The recordings cannot establish how repeated partial tool updates combine.
- While busy, plain prompt failed without `streamingBehavior`. Steering waited for the current tool batch. Follow-ups
  ran later within the same settlement. `queue_update` replaced both text queues. Delivery produced the user message.
- `abort-queued` consumed a pending steer into history without answering it. Clear queues first. `clear_queue` returns
  text only. On abort, settlement preceded the command reply. An aborted tool produced an extra empty assistant turn.
- EOF exited 0 in about 0.03 s idle. SIGTERM exited 143. SIGINT killed Pi. The 1.5.1 changelog described lost logins
  from killing a refresh before the rotated token was saved. Use offline probes and allow orderly shutdown.

## Trust, approvals and MCP

- **Pi has no native approvals or sandbox.** A `tool_call` extension can block a call. Other extensions run in-process
  and can replace tools. The RPC `bash` command bypasses the hook per docs. Subagents and plan mode depend on extensions.
- RPC silently skipped an untrusted project prompt template until `--approve`. Trust also loads project code and MCP.
  Docs say `AGENTS.md` and `CLAUDE.md` load regardless. `--no-extensions` removed built-ins too. Explicitly restoring
  `builtin:mcp` still started user-configured servers.
- `tool_execution_start` preceded the confirmation dialog. A declined call ended with `isError` true and no duration.
  UI requests lacked a tool-call ID of their own. `hush-gate` recorded a denied shell command and an allowed MCP call.
- Dialog replies received no acknowledgment. Abort left an open dialog without a cancellation event. Expire prompts
  locally on timeout or settlement. A dialog in `session_start` printed before stdin was read and Pi exited 0.
- `registerMcpServer` with direct exposure worked in isolation. Default Code Mode hid the individual tools.
  With `pi-mcp-adapter` installed the direct server disappeared even with `builtin:mcp`. This explains the need for
  independent tool registration. `--append-system-prompt` reads a file if its argument names an existing one.

## Sessions, models and usage

- `sessionFile` was reported before the file existed. Unused sessions could fail to resume. `--session` kept the ID.
  `fork` copied history before the selected user entry and returned its text. `clone` copied the branch. Both switched
  sessions silently. Refresh `get_state` and check for extension vetoes even on successful replies.
- Model IDs can contain slashes and recur across providers. Unknown `--model` could fail only on first use. `set_model`
  rejected it. Setting thinking to `ultra` succeeded and selected `off`. Check `get_available_thinking_levels` after switches.
- Count usage per assistant `message_end`. Turn and agent endings repeat it. Input excludes cache reads and writes.
  Output includes reasoning. Aborted and failed streams reported zeros. Subscription costs were list-price estimates.
- `get_session_stats` includes abandoned branches, compaction and nested tool work. `contextUsage` measures current fill.
  Docs described idle cache warming for up to 30 minutes with usage only in session stats. RPC exposed no plan limits.

Missing evidence includes successful compaction, automatic retries, non-confirmation dialogs, provider logins beyond
`openai-codex`, older releases and Windows.
