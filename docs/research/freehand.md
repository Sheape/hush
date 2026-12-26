# Freehand

macOS, ChatGPT Pro, 2026-12-25. The installed [build](https://github.com/microsoft/FreeHand/tree/9f33bc6)
reported 0.1.5 from 32 commits past that tag. [Recordings](../../crates/hush-harness/tests/fixtures/freehand)
used GPT-6 Luna low in an empty repo. Limit values and account IDs were replaced.

## Access and trust

- Source showed Freehand using its own [open-source ChatGPT sign-in](https://developers.openai.com/siwc/token-sharing-open-source).
  The [terms](https://openai.com/policies/sign-in-with-chatgpt-terms) effective 2026-11-04 restricted use to the connected
  app on a runtime the user controls. They required consent for background use and prohibited pooling, proxying and rotation.
  Coverage for a second app driving Freehand remained unclear. Leave sign-in to Freehand on each machine.
- `freehand status` exited 0 even signed out. The first line gives login state and may include an email. A second
  line can say plan usage is disabled. Keep the text private. Source says `check` spends plan usage and `models`
  may refresh the login. Interrupting a refresh can leave the user signed out.
- **Commands have full access.** The [security guide](https://github.com/microsoft/FreeHand/blob/9f33bc6/docs/security.md)
  described no sandbox or approval prompts. A global `pre_bash` hook affects every session and times out within 120 s.
  Folder trust only controls project instructions and skills. Headless mode warned on stderr and ran in an untrusted folder.
- Only Bash was available. MCP appeared as `freehand mcp tools` and `freehand mcp call` shell commands.
  `mcp_tool_call` used a separate `FREEHAND_HOME` only for MCP commands and included directions in the first prompt.
  Global servers remained visible. Moving the turn itself to a fresh home lost login. Never copy or link rotating credentials.

## Headless turns

- `freehand -p - --json` read stdin to EOF and ran one turn. The first `session` line carried the ID before a model call.
  `result.session` held a path. `model_call.turn` counted requests across the session. Headless mode offered no native
  steering, subagents, image attachments or system prompt flag.
- Resume with the full ID. A missing or ambiguous prefix exited 2 without JSON. **`--fork` silently continued the original
  session** with `-p`. `-c` can select unrelated work. Source says resume retains the saved workdir and provider settings.
- Model and effort apply per run. An invalid model failed only at the first request. Source says new sessions check
  effort and resumed sessions skip that check. `freehand models` printed a text list without supported efforts.
- Text deltas lacked message IDs and end markers. Source describes serial tool calls without IDs, one output string
  at `tool_end` and a final status line such as `[exit 0, 0.1s]`. Long results lose their middle at 40,000 characters.
- Source says `retry` can resend all text since `model_call`. Network retries can continue indefinitely by default.
  ACP rejected concurrent prompts too. It offered live command output and per-session MCP. The web API was undocumented.
- Wait for process exit. `done` and `replied` exited 0. A model error exited 1. Source also maps refusal, context
  exhaustion and turn or cost caps to exit 0. A busy session emitted `session`, then a traceback and exit 1 without a result.
- **Use SIGINT first.** It stopped streaming in 0.1 s and a command in 0.3 s, exited 130 without a result and preserved
  interruption on resume. SIGTERM left the command running and lost the unfinished call. The resumed model claimed success.
  Source starts the shell in a separate session, so killing Freehand's process group alone cannot guarantee cleanup.

## Usage and plan limits

- `result.usage` accumulated across processes. `resume_turn` showed two model calls. Subtract the previous totals.
  Interrupts reported no usage and the next difference included earlier work. Input includes cache hits and output includes reasoning.
- `cost_usd` estimates list prices. Source adds zero for unpriced models without a flag. This build lacked an Astra 6.3
  price. Context size was absent. Avoid using internal state or `stats`, which reads other tools' logs.
- Headless mode exposed no plan meter. Freehand's web UI used Codex `account/rateLimits/read`. Those numbers belong
  to the Codex login, which can differ. The observed Pro account had a single weekly `primary`. Label windows by duration.
- A per-app cap can stop Freehand with plan capacity left. Source maps `stopped_usage_limit` to exit 1.
  [OpenAI guidance](https://developers.openai.com/siwc/token-sharing-open-source/errors-and-recovery) warns against
  inferring plan exhaustion or reset time from this error. Avoid automatic retries. Link to [usage settings](https://chatgpt.com/settings/usage).

No recording covers real exhaustion, retries, context editing or compaction, signed-out prompting, login itself or Linux.
