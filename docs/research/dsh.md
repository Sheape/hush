# DeepSeek Harness

`@deepseek-ai/dsh` 0.3.0-rc.4, commit `22a53e17`, macOS with Node 26.15.0, 2026-12-25.
[Recordings](../../crates/hush-harness/tests/fixtures/dsh) used the real SDK runtime with a local mock model.
Model output, usage and provider errors are synthetic. Long frames and tool schemas were shortened.

## Scope and safety

- The [tagged source](https://github.com/deepseek-ai/deepseek-harness/tree/dsh-v0.3.0-rc.4) described an MIT developer
  preview with no wire compatibility promise. [SAFETY.md](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/SAFETY.md)
  warned against relying on it as the only control for untrusted work. `dsh --version` identified the build.
  The `serverInfo.version` reply was fixed at `0.0.1`. The package required Node `^24.22.3 || >=26.13.1`.
- [Open Platform Terms](https://cdn.deepseek.com/policies/en-US/deepseek-open-platform-terms-of-service.html) effective
  2026-04-29 allowed downstream API integration and prohibited exposing keys. Third-party GUI use of account sign-in
  remained unclear. Leave authentication to dsh. `deepseek-official` and `deepseek-account` have separate credentials.
- **Source showed default session log uploads** to DeepSeek endpoints with plugin inventory and a stable anonymous ID.
  `DSH_TELEMETRY_MODE` controls OTel only. The separate `session-log-deepseek` opt-out needs live verification.
- Profile patches precede home patches and then command-line patches. Each row replaces the whole `config`.
  A persona suffix can displace user settings. A process patch loaded stdio MCP. Web and Desktop have separate profiles.
  MCP servers run outside the file sandbox. Treat them as unguarded even in read-only mode.

## SDK sessions

- `--profile sdk` exposed questions, background agents and step usage. Stock events are committed facts.
  `assistant/message.stream` delivered timed deltas only after the step. ACP cancellation worked in a separate probe.
- Stdio carried newline-delimited JSON-RPC 2.0. Bad lines were ignored. Concurrent requests could reply out of order.
  All observed RPC errors used `-32603`, including unknown methods. Real header and system frames were tens of KB.
- Initialization took 4.2–4.7 s. It rejected unknown providers and efforts and accepted unknown models and missing
  credentials. A keyless first turn failed with `MISSING_CREDENTIAL`. Mock HTTP 402, 401 and 400 produced `QUOTA`,
  `AUTH` and `INVALID_REQUEST`. ACP `session/new` listed models and created a stored session even as a probe.
  Without a key it still listed the default model. A catalog entry alone cannot confirm sign-in.
- The client chose `sessionId`. First prompt created it. A new process had to call `session/resume` for an existing ID.
  Resume replayed nothing and a second active writer failed. Restore `permissionMode` explicitly on resume.
- A second initialize affected only later sessions. Changing model or effort required restart and resume.
  Effort values were `off`, `low`, `high` and `max`. `high` was the default.
- `session/prompt` acknowledged queueing. A busy session queued an irrevocable next turn. Slash text stayed literal.
  Commands used `session/query` and `session.query.completed`. `/plan <text>` steered and enabled plan mode.
- `subagent` and `subagent_fork` launched background work. Child events used their own session ID. A `subagent-settled`
  message started another parent turn after `idle`. Wait for `session/wait` after prompt acknowledgment and inspect
  the final `turn/end`. The wait returned an empty object even on failure. Source says child questions are withheld.

## Permissions and interruption

- Enable `approvalRequests` and `capabilities.userQuestions` at initialization. Without them approvals resolved
  `unavailable` and questions failed with `NO_PROVIDER`. Plan review came as a question with Markdown in `detail`
  and choices `Approve` and `Keep planning`. `user-question.cancelled` dismisses the corresponding prompt.
- **Approvals cover sandbox escalation.** Commands and writes inside the sandbox ran without prompting.
  The adapter warns that read-only allows commands and network. Workspace write includes some temp paths. Full access disables the sandbox.
  A denied command had to retry with `sandbox_permissions` and justification to trigger `approval/request`.
- The request omitted command text. Join `callId` to `tool/call`, whose arguments are a raw JSON string.
  Grants last one call. A nonzero shell exit still gave `isError` false. Inspect the final `[exit code: N]` line.
- Stock `session/cancel` and `session/interrupt` failed as unknown methods. Shutdown mid-turn sent no partial text,
  `turn/end` or `idle`. The stored session retained interrupted text and dropped queued prompts. End the turn locally.
- Shutdown or SIGTERM took 0.2–0.3 s. SIGTERM reaped the command. SIGKILL orphaned it. Source allows 5 s for disposal.
  `plugin-stream-cancel` used a probe plugin with internal events. Its live deltas and in-process cancel are nonstandard.

## Usage

Each `assistant/message` reported one call. Add input, cache reads and cache writes for prompt size. Include children
separately. `request/context` reported 1,048,576 for Flash. Interrupted and failed calls lacked usage. Compaction can
report its own. No money was reported. [API pricing](https://api-docs.deepseek.com/quick_start/pricing) varied by time
and omitted a cache-write rate. Treating writes as misses is an assumption. Account billing was never measured.

Still unverified are live sign-in, cache figures and quotas, HTTP MCP, images, goals, later versions and other platforms.
