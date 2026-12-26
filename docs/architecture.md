# How hush fits together

```
hush-app ──ws──▶ daemon (Mac)  ──▶ claude, codex, agy, …   one process per agent session
   │                 │  ▲
   │                 │  └── hush mcp ◀── the harness starts it: hush's tools for the agent
   │                 └──ssh──▶ worker without a daemon: samples, jobs, configuration
   └────ws─────▶ daemon (Linux box) ──▶ …
```

Each daemon owns its threads. Daemons do not talk to each other: the app connects to each and merges what they say. A
machine has one id, derived from the system's own, so one seen from two sides is still one machine.

## Crates

| Crate | Job | May not |
|---|---|---|
| `hush-core` | Domain types; how events change state; prices; orchestration modes | do I/O |
| `hush-protocol` | Messages between daemon and clients | |
| `hush-net` | Server and client: sockets, pairing, tokens, reconnecting, a live copy of the state | know what a request means |
| `hush-store` | SQLite: the event log, transcripts, usage, search | |
| `hush-harness` | One adapter per harness, all with the same interface | use vendor APIs or credentials |
| `hush-fleet` | Sampling machines, choosing and binding cores, jobs over ssh, finding tailnet peers | |
| `hush-sync` | The manifest: plan, show, apply | write without a plan |
| `hush-daemon` | The hub: owns the state and carries out modes | |
| `hush` | The command: `daemon`, `service`, `pair`, `mcp`, … | |
| `hush-avatar` | Faces and mascots as SVG | |
| `hush-app` | The GPUI app | hold state of its own beyond layout and pairings |
| `hush-android` | The same app on a phone: its own navigation, a service that stays connected, notifications | copy a screen of `hush-app` |

## State

There is one kind of change: an `Event` with the whole new value of a thing (`Event::Agent { agent }`). The daemon stores
it, applies it and sends it with a sequence number. Clients apply the same event with the same `State::apply`. Applying
one twice changes nothing, so catching up after a lost connection is only "send me everything after 4711".

Two things are not stored, because they would drown the rest: streamed text (`ItemDelta`, with an offset so that gaps are
noticed) and machine samples. Transcripts go only to clients that have the thread open.

## The hub

`hush-daemon/src/hub` is one thread that owns the database and the state and takes one message at a time. There are no
locks and no half-made changes. It never waits: anything slow runs as a task whose result comes back as another message
(`Hub::spawn`). Everything that changes goes through `Hub::commit`.

## A turn

1. `deliver` puts a message into the agent's queue. `pump` starts a turn if the agent is free, or steers the running one if
   its harness can.
2. `open` starts the harness if it has no session, inside a scope that names the agent and with its claimed cores.
3. The adapter turns what the harness prints into `hush_harness::Event`s. `check_contract` says what every adapter must
   keep to.
4. `finish` records the outcome, gives back claimed cores, and does what the thread's mode says comes next.

## What permission modes protect against

A permission mode is a guard against mistakes, not a wall against a hostile agent. hush passes it to the harness, which
decides what it asks about, and hush keeps to it for its own tools: an agent that has to ask cannot start a job without
the user's consent or give an agent it starts more freedom than it has. But agents run as the user, and the daemon's local
socket takes every process of that user for the user. An agent that can run commands can therefore talk to the daemon
itself, answer its own requests or start another agent with full access, unless the harness's own sandbox stops it.
Clients over the network need a paired device's token. For work you do not trust, use another user account or a virtual
machine.

## What lasts

Agents live as processes of the daemon and end with it. The harness keeps the conversation, hush keeps its id, so the next
message resumes it. Jobs hang on their ssh connection: if the daemon goes, so does the job. A daemon that crashed ends what
it left behind when it starts again.
