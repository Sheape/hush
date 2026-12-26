# hush app: design

The desktop app (macOS first) is a client. It holds no state of its own beyond window layout and paired machines: everything shown comes from daemons through `hush_net::client::Connection`.

## Feel

- Catppuccin Mocha, pastel, calm. Colour means something: green working, yellow waiting for you, red failed, blue done, overlay grey idle. Mauve is the accent for selection and the primary action only.
- Dense but not cramped: 13 px text, 4 px grid, hairline separators rather than boxes in boxes. No gradients, no glows, no emoji.
- The cute part is the people and animals: every agent has a face and a name, machines are Ferris (macOS) or the penguin (Linux), the hermit crab with a terminal shell is hush itself. They appear where something is (agents, machines) or where nothing is (empty, loading and error states). Never as decoration beside text that needs reading.
- Motion only where something changes: a soft pulse on a working agent, meters easing to a new value. Respect reduced motion.
- Every action is reachable from the keyboard and from a command palette (cmd-k).
- Words: plain, short, sentence case. Say what happened and what to do. No "oops".

## Performance

- The UI thread never waits: no I/O, no parsing of large text, no lock held across a frame.
- A frame with ten streaming agents stays under 8 ms on an M1 Pro (120 Hz). Machine samples re-render only the core grid.
- Lists are virtualised. Views are `.cached` and notified by `Topic`.
- Idle means idle: no timers or animation frames when nothing moves. Under 1% CPU with the window open and agents idle.

## Layout

```
┌ title bar: breadcrumb ················ palette, machines online, limits glance ┐
│ sidebar 260    │ main                                  │ side panel 320 (toggle) │
│ New thread     │ thread header: title, mode, branch,   │ Agents tree             │
│ Fleet          │   links, stop                         │ Tasks (team)            │
│ Usage          │ agents strip: faces, name, status     │ This thread: tokens,    │
│ Config         │ transcript                            │   cost, context         │
│ ─ projects ─   │                                       │ Limits (compact)        │
│ hush           │ requests waiting for an answer        │                         │
│   thread rows  │ composer                              │                         │
└────────────────┴───────────────────────────────────────┴─────────────────────────┘
```

### Sidebar
Projects, each with its threads, newest activity first. A thread row: up to three overlapping faces, title, and one quiet line: status in words ("2 working", "Needs you", "Done 5m"), branch or worktree with a glyph, linked PR/issue label. Threads that need the user get a yellow dot and sort to the top of their project. Search filters titles at once and then searches transcripts. Archived threads are behind a toggle. When more than one daemon is connected, projects say which machine they live on with its animal.

### Thread
- Header: title (click to edit), mode chip, branch/worktree indicator (display only: hush does no git), link chips (`owner/repo#12`; click opens the browser, a menu edits the title or removes, `+` adds by pasting a URL), stop button when anything runs.
- Agents strip: every agent of the thread as a face with its harness badge, name and a ring in its status colour; subagents sit behind their parent, collapsed to a count when many. Selecting one filters the transcript to it and makes it the composer's target. "Everyone" shows all, each message led by its author's face.
- Lanes mode shows the lanes side by side as columns, each with its own transcript; narrow windows page between them.
- Transcript: user prompts as quiet right-aligned blocks, agent text as full-width Markdown, reasoning collapsed to one line, tool calls as one-line rows (glyph by class, title, duration, status) that expand to input/output/diff, consecutive finished tool calls folded ("12 steps"). Delegation shows a card with the worker's face, task and live status; click goes to it. Messages between agents show both faces.
- Requests (approvals, questions) dock above the composer as cards, oldest first, each saying who asks. Keyboard: `y` allow, `a` always, `n` deny when the card is focused. They are also listed per thread in the sidebar state.
- Composer: grows to 8 lines, Enter sends, Shift-Enter newline, Escape interrupts, images by paste and drop. Below it: target agent, model, effort, permission for that agent, plan-limit glance of its harness. While the agent runs, sending steers or queues; queued messages show as removable chips.

### New thread
One sheet: project (with folder browser for remote machines), prompt, mode, agents. The mode picker is six small cards, each a diagram of faces and arrows and one line on when to use it: Solo, Orchestrator, Parallel lanes, Agent team, Pipeline, Review loop. Choosing one shows its slots (lead and workers; lanes; members with role and brief; stages; author and reviewer) where each slot is a harness, model, effort and permission. The last used setup per project is remembered. Harnesses that are missing or signed out are shown disabled with the reason and the command that fixes it. The first use of a harness shows its terms note once (see below).

### Fleet
- Header: total cores and how many are busy, claimed and free; total memory; machines online.
- One card per machine: animal, name, OS, how it is connected (daemon, ssh), load. The core grid is the heart: one cell per logical core, grouped by performance, efficiency and low-power, hyperthread pairs joined. A cell fills from the bottom with its load. A claimed core has its agent's colour as border and its face; hover says who, why, since when, and how much of the load is someone else. Where Linux says which agent runs on a core, the fill is split by agent. macOS cannot say: there the cells show load only, and agents are listed below with their total CPU. Say so once, in a tooltip, never fake it.
- Memory bar: stacked by agent, others grey, free hatched.
- Agents on this machine: face, name, CPU %, memory, processes. Jobs: command, agent, state, elapsed, cancel, output.
- Add machine: a list of tailnet peers (daemon found / ssh only), or an address by hand. Pairing takes the code from `hush pair`. A worker is added with a switch "accepts jobs".
- Claim cores for an agent by dragging over cells, release from the cell's menu.

### Usage
Opens as a large panel with tabs Limits, Cost, Tokens, and filters for machine, provider and period.
- Limits: per provider and account, one card per window: label, large "39% left", a pace glyph with its words, a wide bar where filled is what is left and hatched is used, a white tick at the share of the window's time that is left, reset in "5d 2h", banked resets, and the age of the reading. A window whose reset has passed since the last reading says "reset, not yet confirmed". Same account on two machines appears once.
- Cost and tokens: stacked bars per day by provider or project, totals, a table by model. Estimated costs are marked `≈`, and plan usage says it is covered by the plan.

### Config
Left the plan, right the manifest (editable, checked as you type). The plan is a matrix of everything in the manifest against all machines, then per machine a list of changes with diffs. Conflicts need a choice, and until then the machine keeps what it has.
- One daemon keeps the manifest and the page says which. The app hands it to the others, each of which plans and applies for its own machines. One that fails is named and does not stop the rest.
- Apply is explicit: a dialog says how many changes each machine gets. Then every change shows as waiting, running, done, failed or skipped, with the reason. The run belongs to the daemon, so it goes on without the app and shows on every device, and stays until dismissed.

### Settings
Machines and paired devices, harnesses (version, sign-in state, path), appearance, notifications.

## Harness badges
Original glyphs drawn for hush, one per harness, in a small rounded square at the avatar's lower right. Not vendor logos or lookalikes. The harness name is always available as text on hover and in lists.

## Terms notes
Shown once per harness at first use, stored as seen. Two sentences and a link: what the vendor's terms say about running its CLI from another program, and what the safest sign-in is. Texts live in one file, dated.
