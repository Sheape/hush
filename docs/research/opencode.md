# OpenCode v2

OpenCode 2.6.7, Homebrew tap build on macOS arm64, 2026-12-24 to 2026-12-25.
[Recordings](../../crates/hush-harness/tests/fixtures/opencode) pair HTTP exchanges with ordered SSE payloads.
Runs used an isolated home, no login and `opencode/deepseek-v4.1-flash-free`. A local stub supplied the 401.

## Provider and data boundaries

- OpenCode's MIT license covers the runtime. Provider terms govern each login. [OpenCode's hosted terms](https://opencode.ai/legal/terms-of-service)
  effective 2026-11-25 barred sharing, resale and multiple accounts to evade limits. Signed-out sessions could use free
  models by default. [Console docs](https://opencode.ai/docs/console) described training use or sensitive-data restrictions on some models.
- [GitHub](https://github.blog/changelog/2026-01-16-github-copilot-now-supports-opencode) supported Copilot in OpenCode.
  [OpenAI](https://learn.chatgpt.com/docs/sign-in-with-chatgpt) listed it for ChatGPT. The separate [Google AI Ultra pilot](https://aistudio.google.com/docs/google-ai-plan-in-other-apps)
  listed personal Gmail accounts through 2027-01-09 with prompt logging and possible human review. Recheck eligibility.
- [Anthropic](https://code.claude.com/docs/en/legal-and-compliance) and [Google](https://antigravity.google/terms)
  restricted third-party use of Claude subscription and Antigravity credentials. Avoid OAuth plugins for these logins.
  `claude-agent` ran the installed Claude Code through the SDK with OpenCode tools. Subscription eligibility remained unclear.
- `GET /api/integration` exposed connection methods and labels without test key values. Labels can contain emails.
  Never read `/api/credential`, auth files or the database. `auth list` attempted to use the user's shared service.
  Leave v1 migration to the user. T3's adapter warned of irreversible database conversion.

## Server ownership and events

- `serve --stdio` printed a loopback URL as JSON. Port 0 chose an unused port. HTTP Basic with username `opencode`
  covered every request including SSE. `OPENCODE_PASSWORD` won over the legacy name. Use a private server and password.
- EOF on stdin stopped the server in 0.27 s idle and 0.09 s mid-turn. Without `--stdio` a server could outlive its parent.
  `--stdio` appeared in help. OpenAPI described the HTTP surface as experimental.
- `/api/info` answered immediately. Agents appeared after about 0.5 s and models after 2.6 s. MCP could start empty too.
  v1 paths such as `/global/health` returned HTML with status 200. Verify JSON and the running server's version.
- **SSE can lose events.** The contract allows dropping slow readers and has no replay on reconnect. Source allocated
  4,096 events per reader. `/api/experimental/session/{id}/log` returned only `log.synced` for past activity.
  Wait for `server.connected` before prompting. Keep draining and recheck activity, messages, inbox, permissions and forms after gaps.
- A second server could read sessions from the shared database and saw no events from the first. Active lists were
  process-local. Resume retained context after SIGKILL. In-flight work never resumed by itself. After EOF the database
  could still show the previous turn's success with no terminal event for the interrupted turn.

## Sessions and children

- Use absolute directories. Missing directories failed at prompt with HTTP 404 and no events. Unknown models and agents
  passed setup and then failed execution before a step. Variants represent effort. Model IDs can contain slashes.
- Prompt IDs starting with `msg_` deduplicated requests. Reusing an ID with changed text silently kept the old text.
  HTTP 200 meant queued. Steering waited for the running shell command. Even `queue` could join the same execution.
- Only terminal `session.execution.*` events settled an execution. Reasoning could end after text started.
  Match blocks by assistant message ID and ordinal. End events supplied full text. Tool calls had their own IDs.
- `subagent` reported tool success at launch. The parent finished while its child ran. A synthetic background result
  then started a second parent execution. Child requests and usage belonged to the child session.
- Interrupting an idle parent returned false and left its child running. Interrupting the child woke the parent again.
  A fork also carried `parentID` in `session.forked`. Its response used `fork`, new message IDs and zero initial usage.

## Permissions and MCP

- Permissions provide no sandbox. Documented defaults allowed most actions including external directories. Last match
  wins and an unmatched action asks. A session wildcard allow overrode a configured shell prompt. Preserve user denials.
  Children inherited session rules. Scheduled automations can outlive a turn and retain session permissions.
- **`always` persisted a project-wide grant** that applied in another session. Use `once` plus a session rule for
  session-scoped grants. A repeated reply returned 404. Source says rejection can settle sibling requests too.
- `permission-denied` sent feedback and the model continued. `permission-denied-bare` omitted feedback and interrupted
  the whole execution. Questions used `form.created` with nested `form.sessionID`. Already settled forms returned 409.
- `OPENCODE_CONFIG_CONTENT` applied process-wide. Runtime MCP changes applied directory-wide. Neither isolates sessions
  sharing the same server and directory. Experimental instruction entries were session-scoped.
- Default Code Mode exposed `execute` with nested calls in `toolCalls` metadata. `codemode` false exposed the direct
  `server_tool` name. A deny rule on the tool prefix hid it.

## Usage

`session.step.ended` carried per-step tokens and cost. `session.usage.updated` accumulated session totals.
`text-turn` used 3,798 input tokens plus 218 for automatic title generation. Supply a title to avoid that call.
Parent and child inputs were separate at 752 and 2,249 tokens. Aborted steps omitted counts. Every cost was zero.
`/api/experimental/usage/limits` returned null signed out. Docs also describe zero cost on some subscriptions.
Treat plan pricing as unknown without provider confirmation.

Unverified here are signed-in providers, real quotas and 429s, retries, compaction, files and images, remote MCP and
OAuth, sustained loads, SSE overflow and platforms beyond macOS.
