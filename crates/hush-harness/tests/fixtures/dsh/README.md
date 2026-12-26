# dsh fixtures

Recorded 2026-12-25 from `@deepseek-ai/dsh@0.3.0-rc.4` (`dsh --profile sdk`), macOS, Node 26.15.0.
One JSON object per line: `{"dir":"in"|"out","msg":<JSON-RPC frame>}`. `in` is client to dsh stdin, `out` is dsh stdout.

**Every file here was mock-backed.** The dsh process and its frames are real; the model behind it was a local
Anthropic-Messages SSE mock (`DEEPSEEK_BASE_URL=http://127.0.0.1:…`, dummy key). So assistant text, token counts,
`toolu_mock_*` ids, `mock-sig` and provider error messages are the mock's. No DeepSeek account was used.
`missing-credential` and `handshake` never reached the mock.

| File | Shows |
|---|---|
| `handshake` | `initialize` with approvals and questions enabled, `shutdown` |
| `text-turn` | One prompt, reasoning + text, `session/wait` |
| `tool-turn` | A `bash` call and its result across two steps |
| `approval` | Read-only preset; sandbox denial, then escalation answered `allowed-once`, `rejected`, `cancelled` |
| `user-question` | `ask_user_question` answered, then dismissed |
| `plan-review` | `/plan` through `session/query`; plan approval arrives as a question |
| `subagent` | Background child; the parent goes idle, then runs again when the child settles |
| `interrupt` | `session/cancel` does not exist; `shutdown` mid-turn. No `turn/end` or `idle` reaches the wire |
| `resume` | New process after `interrupt`: prompting a stored id fails, `session/resume` works |
| `error` | Uninitialised prompt, bad provider, bad effort, HTTP 402 turn, unknown sessions |
| `missing-credential` | `initialize` succeeds with no key; the turn fails with `MISSING_CREDENTIAL` |
| `plugin-stream-cancel` | **Not stock dsh.** A probe plugin loaded with `--patch` adds `hush.stream` frames and cancels on SIGUSR2 |

Edits after recording: paths, UUIDs, request, job and command ids, and timestamps were replaced (consistently within a
file, not across files); strings over 600 characters were cut and marked `…[trimmed N chars]`; `request/header` keeps
only its first two tool schemas. Real `request/header` and `system/message` frames are tens of kilobytes, so do not size
line buffers from these files.
