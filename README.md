# hush

<img src="docs/design/avatars.png" alt="hush's agents and mascots" width="640">

One window for every coding agent on every machine you own. hush runs the coding harnesses you already have installed,
shows what each agent is doing, which CPU cores it uses and what it costs, and lets agents work together.

**Harnesses:** Claude Code, Codex, Antigravity, Freehand, OpenCode, pi, DeepSeek.

**What it does**

- **Threads with a way of working.** One agent, an orchestrator with workers, parallel lanes in their own worktrees, a
  team with a task board, a pipeline, or a review loop. Any mix of harnesses. Every agent has a name and a face.
- **The fleet.** Every core and all memory of all machines, and which agent uses what. Agents claim cores for their
  builds and send heavy jobs to other machines, which need nothing but ssh.
- **Limits, tokens and cost** per provider, project, thread and model.
- **One configuration** for harness versions, skills, MCP servers and tools on every machine. You see each change before
  it is made.
- **Links** to issues and pull requests on a thread. No other git features: only the branch or worktree is shown.

**What it does not do.** hush never touches a vendor's API or your logins. It starts the vendor's own program, unchanged,
through the interface the vendor documents, and says that it is hush. Whether a plan may be used this way is up to each
vendor: hush shows a dated note before first use, and [`docs/research`](docs/research) has the sources.

## Try it

You need Rust (the version is pinned in `rust-toolchain.toml`) and at least one harness, installed and signed in.

```sh
scripts/macos-app.sh && open dist/hush.app   # the macOS app
cargo run -p hush-app -- --demo              # a made-up fleet, to look around
cargo install --path crates/hush             # the `hush` command
```

On a machine that should run agents while the app is elsewhere, such as a Linux box on your tailnet:

```sh
hush service install     # runs the daemon from now on
hush pair                # prints a code to enter in the app
hush devices             # lists paired devices, --revoke ID removes one
```

### Android

See your machines and threads on your phone, write to agents, stop them and answer what they ask, also from the
notification. You need a JDK, the Android SDK with an NDK, and `rustup target add aarch64-linux-android`.

```sh
scripts/android-apk.sh && adb install -r dist/hush.apk
```

Turn on Tailscale on the phone, run `hush pair` on a machine, and open the link it prints or type the code. The first
build makes a signing key in `~/.config/hush/android.keystore`. Keep it: without it, updating means removing the app and
pairing again.

### Machines without a daemon

A machine that should only compile needs no installation. Add it in the app under Fleet, with an address that
`ssh ADDRESS` reaches without a password.

### Where hush keeps things

| | macOS | Linux |
|---|---|---|
| Database, logs, worktrees | `~/Library/Application Support/hush` | `~/.local/share/hush` |
| Configuration for all machines | `~/.config/hush/fleet.toml`, `skills/` | the same |

## Good to know

- **macOS cannot bind programs to cores**, nor say which core a program runs on. There a claim keeps other agents off
  the cores' share of build jobs, and the core grid shows load without names. On Linux both are real.
- **An agent with full access can do what you can do.** Choose "ask" for work you do not trust. Jobs on other machines ask
  under the same setting.
- **Traffic is only encrypted by the tailnet.** The daemon listens on this machine and on tailnet addresses, not on your
  other networks, unless you pass `--listen`.

## Working on hush

[`AGENTS.md`](AGENTS.md) has the rules and commands, [`docs/architecture.md`](docs/architecture.md) how it fits together.
