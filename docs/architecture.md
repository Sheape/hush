# How hush fits together

The app connects to each daemon independently. Each daemon owns its threads and runs harness sessions locally. An SSH worker can run jobs without a daemon. A machine seen through several connections keeps one identity.

| Crate | Responsibility |
|---|---|
| `hush-core` | Domain types, event application, orchestration and pricing. No I/O. |
| `hush-protocol` | Wire types and compatibility between versions |
| `hush-net` | Local sockets, pairing, network connections, subscriptions and replay |
| `hush-store` | SQLite transactions, transcripts, search, usage and page revisions |
| `hush-harness` | Adapters for the [official programs](design/adapter-guide.md) |
| `hush-fleet` | Machine samples, core claims, SSH jobs and discovery |
| `hush-sync` | [Configuration plans](config-sync.md) and reviewed changes |
| `hush-daemon` | The hub, sessions, watches, jobs and agent tools |
| `hush` | CLI, daemon entry point and MCP bridge |
| `hush-avatar` | Agent portraits and machine mascots |
| `hush-app` | [GPUI workspace](design/app.md), merged fleet view and local preferences |
| `hush-android` | Shared views, mobile navigation, background service and notifications |

## State and ownership

The hub serializes decisions on one thread so each request sees a complete state. Slow work runs outside it and returns a message. The hub rechecks mutable inputs before applying a result. A worker removal is tied to the owner, endpoint and jobs the user saw. Configuration selections include the machine.

A commit writes sequenced events, applies them to state and publishes them to subscribers. Clients use the same `State::apply`. Reconnecting clients replay metadata. Open threads fetch bounded transcript pages, then receive live changes. Stream offsets expose missing text. Samples and partial text bypass the event log. Dropping the last viewer releases its subscription.

Peers can update independently. Default new fields, return `Unsupported` for unknown requests and ignore unknown pushes. Bump `PROTOCOL` for changes that an older peer could misread, including new variants in snapshots or events.

Thread focus owns the active view, selected agent and pending message. Direct links open Chat. Visiting a thread without a destination restores the last view. With Everyone selected, the lead receives the next prompt.

## A turn

`deliver` queues a message. `pump` starts a turn or steers one already running. User text stays separate from harness instructions so taking a prompt back returns what was typed. The adapter converts the program's output to events. `finish` records the outcome, releases claims and advances the mode. A saved harness session ID lets a later turn resume after daemon restart.

A delegated worker is an agent started by hush. A native subagent belongs to the harness that started it. An SSH worker is a machine that can run build jobs.

## Pages

The thread's daemon compares the submitted base revision with the current revision before writing. Markdown, authorship and attachment references commit together. Other readers receive a change notice. Clients rebase independent edits and keep conflicting drafts for review. Attachments travel in chunks and stay outside replay and application state. History keeps the last 50 revisions.

A harness starts `hush mcp` for its agent. The daemon checks thread membership, project trust, sharing and permission mode on each tool call. Plan mode can only read a shared Page. The user can revoke access while a session is running.

## Trust

The local socket trusts the operating system user. An agent able to run arbitrary commands as that user can also access the socket. For untrusted work, use a separate account or virtual machine. Remote devices pair with the daemon and rely on the tailnet for transport encryption.
