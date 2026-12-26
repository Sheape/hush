# Config sync

One manifest says which harness versions, skills, MCP servers, instructions and tools your machines should have. hush compares it with each machine, shows a plan, and changes only what you accept.

Everything lives in `~/.config/hush/`, best kept in git:

```
fleet.toml          the manifest
skills/NAME/        one folder per skill, with a SKILL.md
instructions.md     any name; the manifest points to it
```

**Import** writes a first `fleet.toml` and `skills/` from a machine you have already set up. It leaves secrets out and lists what it could not take over. It never overwrites an existing manifest.

## The manifest

```toml
version = 1

[machines.nuc]
tags = ["dev"]                     # for tag:dev below

[harness.claude]                   # claude, codex, agy, freehand, opencode, pi, dsh
version = "2.1.358"                # or "latest"; leave it out to change nothing

[harness.codex]
version = "latest"
installer = "npm"                  # only used where Codex is missing: brew, npm, mise, uv, vite-plus
[harness.codex.on."os:macos"]
installer = "brew"

[instructions]
file = "instructions.md"
harnesses = ["claude", "codex"]    # leave it out for all

[skills]
include = ["*"]                    # or names
[skills.override.chrome-extensions]
targets = ["os:macos"]

[mcp.context7]
url = "https://mcp.context7.com/mcp"

[mcp.tracker]
command = "npx"
args = ["-y", "tracker-mcp"]
env = { TRACKER_TOKEN = { secret = "TRACKER_TOKEN" }, MODE = "fast" }
harnesses = ["claude", "codex"]
targets = ["tag:dev", "!old-laptop"]
[mcp.tracker.on.nuc]
command = "/opt/tracker/bin/mcp"   # replaces this field on that machine

[mcp.search]
url = "https://search.example.com/mcp"
headers = { Authorization = { bearer = "SEARCH_TOKEN" } }

[tool.ripgrep]
check = "rg --version"             # prints the version; fails if missing
version = "14.1"                   # also accepts 14.1.1; leave it out for any
install = { macos = "brew install ripgrep", linux = "sudo pacman -S ripgrep" }
update = { macos = "brew upgrade ripgrep" }   # defaults to install
```

**Targets** are `*`, a machine name, `os:macos`, `os:linux` or `tag:NAME`, and `!` in front excludes. Left out, everything matches. In `on`, a machine name beats a tag, and a tag beats a system.

**Secrets** are never written in the manifest, and text that looks like a key is refused. `{ secret = "NAME" }` stands for a variable that you set on each machine, `{ bearer = "NAME" }` for the same after `Bearer `. The plan says which variables are missing on a machine. Exceptions:

- Antigravity cannot refer to variables, so it does not get servers that need a secret.
- Codex passes a secret to a server only under its own name: `TOKEN = { secret = "TOKEN" }`.
- dsh takes secrets from its own credentials.

## Several daemons

Keep the configuration on one machine. Daemons do not talk to each other, so the app takes it from there and hands it to the others along with the request for a plan: the manifest, the skills it includes and the instructions. Each daemon then plans and changes its own machine and the ones it reaches over ssh.

- The other daemons do not store the configuration, only the names, targets and results of the changes they last applied. Their machines only get what every synced machine gets, and the records listed below.
- A machine with a daemon of its own is configured by that one, also if another daemon knows it.
- `[machines.NAME]` and targets go by the name a machine has in the daemon that configures it. Name it there as in the manifest.
- Together the files may take up to 8 MB. If they take more, hush names the largest skill.
- What arrives is checked: a skill whose name or paths lead out of its folder is refused, and with it the whole plan.

## What a plan can say

| Situation | What hush does |
|---|---|
| Missing, or unchanged since hush wrote it | Creates, updates or removes it |
| Yours, but the same as the manifest in the last plan you saw | Follows the manifest from then on. Asks before removing it |
| You edited or removed something hush wrote | Asks. Yours stays unless you pick the change |
| You already had something of that name | Asks |
| You added settings of your own to a server that is to be removed | Asks, and names them |
| You have something the manifest does not mention | Leaves it alone and does not mention it |

If you drop an entry from the manifest and decline its removal, hush forgets it and it is yours again.

**Looking at a plan writes one thing.** Once the app has a plan, hush notes on each machine what already agrees with the manifest, in its own record (`applied.json`, see below) and nowhere else. So the next change to the manifest is not mistaken for a conflict, even if there was nothing to apply. If the app is gone before it has the plan, nothing is noted.

## While a plan is applied

The daemon does the work, so you can close the app, or watch from another one. It shows each change as waiting, running, done, failed or skipped, with the reason, until the next plan is applied. An update can take up to 15 minutes. Only one plan is applied at a time, and only the latest one.

If hush stops in the middle, the rest is not carried out later. What it was doing is shown as failed, though it may have been finished, and what was still waiting as skipped. Make a new plan to see what is left.

## What is written where

- **MCP servers**: into each harness's own global file, one entry at a time. Comments, order and your other settings stay, including extra settings such as timeouts on a server hush manages. Claude Code's are changed through `claude mcp`.
- **Skills**: into `~/.agents/skills`, with links for Claude Code and Freehand. A skill whose links lead out of its folder is not handed out.
- **Instructions**: into a block between `hush:begin` and `hush:end` in each harness's file. The rest is yours. OpenCode is skipped while it reads Claude Code's file.
- **Versions**: with whatever installed the harness (Homebrew, mise, npm, uv, Vite+, or Claude Code's own installer). If hush cannot tell, it says so and does nothing. Homebrew only installs its newest version. A harness with a running session is not updated.

On each machine, `~/.local/state/hush/applied.json` records hashes of what hush wrote or found to agree, and `backups/` beside it keeps what the last 20 syncs replaced. Backups are complete copies, so they can contain keys that were in the old files.

hush never reads or copies logins. Sign in on each machine yourself.
