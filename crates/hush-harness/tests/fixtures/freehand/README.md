# Freehand fixtures

Raw stdout of `freehand` 0.1.5 (commit 9f33bc6, macOS, ChatGPT sign-in), recorded 2026-12-25 in an empty git repo.
Sanitised: home and scratch paths became `/Users/dev/...`. Nothing else in the `.ndjson` files was changed.
Semantics are in `docs/research/freehand.md`.

All `.ndjson` runs used `--json --model gpt-6-luna --effort low` unless the row says otherwise.

| File | Arguments | stdin | Exit | stderr |
|---|---|---|---|---|
| `text_turn` | `-p "Reply with exactly: hello from freehand"` | none | 0 | empty |
| `tool_turn` | `-p "Run this one bash command: printf 'alpha\nbeta\n' > notes.txt && wc -l notes.txt. Then reply with the line count only."` | none | 0 | empty |
| `resume_turn` | `--resume <id of text_turn> -p -` | `What exact phrase did I ask you to reply with? Answer with the phrase only.` | 0 | empty |
| `interrupt_sigint_tool` | `-p -`, SIGINT 1 s after `tool_start` | `Run exactly this bash command and nothing else: sleep 47 && echo finished` | 130 | empty |
| `interrupt_sigint_text` | `-p -`, SIGINT after reading the 20th `text` line (a few more were already in flight) | `Count from 1 to 300, one number per line, no tools.` | 130 | empty |
| `interrupt_sigterm_tool` | `-p -`, SIGTERM 1 s after `tool_start` | same as the first interrupt, with `sleep 53` | signal 15 | empty |
| `error_bad_model` | `-p "hi" --model gpt-0-nonexistent` | none | 1 | empty |
| `error_session_busy` | `--resume <id> -p "hi"` while another process ran a turn of that session | none | 1 | Python traceback ending in `SessionBusy: session <id> is already running in another Freehand process` |
| `mcp_tool_call` | `-p -` | see below | 0 | empty |

None of the interrupt files, nor `error_session_busy`, has a `result` line. That is what Freehand does, not a truncated
recording.

## `mcp_tool_call`

A separate home held only the MCP configuration, written by

    FREEHAND_HOME=/Users/dev/hush-mcp/session-1 freehand mcp add probe -- /usr/bin/python3 /Users/dev/hush-mcp/probe_server.py

The `freehand -p` process itself ran with the normal home. stdin was

    MCP servers for this session: probe. List a server's tools with
      FREEHAND_HOME=/Users/dev/hush-mcp/session-1 freehand mcp tools probe
    and call one with
      FREEHAND_HOME=/Users/dev/hush-mcp/session-1 freehand mcp call probe TOOL '{"key": 1}'
    Use the probe server's add tool to add 19 and 23, then reply with the number only.

`probe_server.py` is a throwaway stdio MCP server with one tool, `add(a: integer, b: integer)`.

## Plan limits

Structure as recorded; percentages, reset times and the account id were replaced.

- `limits_codex_app_server.json`: reply of `codex app-server` to `account/rateLimits/read`.
- `limits_freehand_web.json`: reply of `freehand web` to `GET /api/workbench/limits`.
