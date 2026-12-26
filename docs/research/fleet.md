# Fleet: cores, claims, agentless machines, config sync

Measured 2026-12-25 on **Mac** (M1 Pro 8P+2E, macOS 27, load 75 to 150 from other work the whole time) and **NUC** (Core Ultra 5 125H, 18 threads, Arch, kernel 7.3.8, systemd 262, idle).
Marks: **[V]** run here, **[D]** official docs or headers, **[I]** inferred, not tested.

Files: `crates/hush-fleet/assets/probe.sh` (the wire format is documented in its header), captures in `crates/hush-fleet/tests/fixtures/`.

## 0. Decisions

| Question | Answer |
|---|---|
| Which agent is on which core, Linux | Real, per thread, no root. Approximate for threads that migrate, exact for pinned ones |
| Same, macOS | **Not available without root.** Show per-core load, and per process the P versus E split. Never draw an agent on a numbered Mac core |
| Claiming cores, Linux | `taskset` inside a `systemd-run --user --scope`. `AllowedCPUs=` is accepted and **silently ignored** unless root has delegated cpuset |
| Claiming cores, macOS | Impossible. Offer "efficiency cores only" and a job budget |
| Build budget, both | A shared GNU jobserver FIFO plus `CARGO_BUILD_JOBS` and similar |
| Agentless machines | One ssh session running `probe.sh tick`: hush sends a newline, gets a sample |
| Remote compile | tar over ssh, run a wrapper in a scope, cancel by closing stdin |
| Tailnet trust | Per-node allowlist by StableID, plus ssh keys. Never "same login" |
| Config sync | Three-way merge per entry against a record of what hush last wrote |

## 1. Metrics

### Linux [V]

| Need | Source |
|---|---|
| Per-core load | `/proc/stat` `cpuN` lines, cumulative ticks of 1/`getconf CLK_TCK` s (100). Offline CPUs have no line |
| Present, online | `/sys/devices/system/cpu/{present,online}`, cpulist syntax. An offline CPU loses its `topology/` directory |
| P or E, Intel | `/sys/devices/cpu_core/cpus` = `0-7`, `/sys/devices/cpu_atom/cpus` = `8-17` |
| LP-E, Intel | This kernel has no `cpu_lowpower` and no `cpu/types`. CPUs 16-17 are atom CPUs **without `cache/index3`** (max 2.5 GHz against 3.6 GHz). The probe uses that rule |
| P or E, Arm | `cpuN/cpu_capacity`: highest is P, lower is E [V on a fake tree]. On the NUC it reads 1024 everywhere, so do not use it on Intel |
| SMT siblings, cluster | `topology/thread_siblings_list`, `topology/cluster_cpus_list`. **Siblings are not always neighbours: here CPU 0 pairs with 5**, then 1-2, 3-4, 6-7 |
| Memory | `MemTotal` and `MemAvailable`. Used = total - available. `MemFree` misleads (5.0 GB free, 12.6 GB available) |
| Pressure | `/proc/pressure/{cpu,memory}` `some avg10`; missing on some kernels |

Attribution: for each thread, `(utime+stime)` delta from `/proc/<pid>/task/<tid>/stat` (fields 14, 15) booked on field 39, the CPU it last ran on. `comm` can hold spaces, newlines and `)`, so parse after the **last** `)`.

Accuracy against `/proc/stat` at 1 Hz [V]:

| Load | Result |
|---|---|
| 3 pinned loops | each core within 1 or 2 ticks of 100 |
| 6 floating loops | total within 1%; 2 to 164 of ~620 ticks per second on the wrong core, because a migrating thread books its whole second on its last core |
| Loop of ~0.1 s processes | only 10 to 20% seen as `p` ticks: processes born and dead between samples are invisible |

The last row is what compiling looks like. Their time does reach the parent's `cutime+cstime` when reaped (99 of ~100 ticks in the test), so the probe reports it as `CHILD`. It has no core. For a claimed job, book it on the claimed cores; otherwise show "short-lived processes".

Process trees: PPID links break when a parent dies. Use the cgroup: jobs started in a `hush-*.scope` carry that name in `/proc/<pid>/cgroup`, and children keep it. The probe reports it as `TAG`.

Cost at 1 Hz, 340 processes and 600 threads: **0.69 CPU seconds per 30 samples, 2.3% of one core**, about 2 KB per sample after a 14 KB first sample [V]. A native daemon should be cheaper [I].

### macOS, no root [V]

| Need | Source |
|---|---|
| Per-core load | `host_processor_info(PROCESSOR_CPU_LOAD_INFO)`: user, system, idle, nice ticks at 100 Hz. `vm_deallocate` the result each time |
| Which CPU is P or E | `ioreg -p IODeviceTree -r -n cpus -l`: `logical-cpu-id`, `cluster-type`, `logical-cluster-id`. **CPUs 0-1 are the E cores here although `hw.perflevel0` is "Performance"**, so perflevel order is not CPU order |
| Memory | `host_statistics64`. Used as Activity Monitor counts it [I] = (internal - purgeable) + wired + compressor pages. Available = total - used. "Unused" (93 MB) means nothing |
| Pressure | `kern.memorystatus_vm_pressure_level`: 1 normal, 2 warning, 4 critical. Values 1 and 2 both seen. Swap: `vm.swapusage` |
| CPU of own processes | `proc_pid_rusage(RUSAGE_INFO_V6)`: `ri_{user,system}_time`, and **`ri_{user,system}_ptime`, the part spent on P cores**. Mach time units (`hw.tbfrequency`, 24 MHz) |
| CPU of others' processes | `proc_pid_rusage` and `PROC_PIDTASKINFO` fail (485 of 647 succeeded). `/bin/ps` is setuid root and shows everyone's cumulative time |

Blunt version: no public unprivileged API gives another process's current or last CPU. `proc_threadinfo` and `thread_extended_info` have no such field [D headers]; `pthread_cpu_number_np` only answers for the calling thread. `powermetrics` refuses without root [V]. kdebug tracing also needs root [I].

A sweep of 647 processes in C (rusage + taskinfo) took 4.3 ms [V]. The JXA probe costs about 36 ms per sample including `ps`, at load ~95, and 25 to 35 MB of memory that stayed flat over 400 samples. Attributed ticks covered 92 to 94% of busy ticks.

## 2. Claims and pinning

### Linux [V on the NUC, no root]

| Test | Result |
|---|---|
| `systemd-run --user --scope -p AllowedCPUs=8-9` | **Exit 0, no warning, `Cpus_allowed_list: 0-17`.** The property is stored but `EffectiveCPUs` is empty |
| Why | `user@UID.service/cgroup.controllers` = `cpu memory pids`. systemd delegates only those by default [D] |
| `taskset -c 8-9 CMD` | Works. `nproc` says 2. Children inherit |
| Child runs `taskset -c 0` | **Escapes.** Affinity is cooperative |
| Move a running tree | `taskset -a -cp LIST PID` per process moved both loops within 0.5 s. `-a` covers threads |
| Service form | `systemd-run --user --pipe --wait -p CPUAffinity=8-9 CMD` works. A scope rejects `CPUAffinity=` |
| `CPUQuota=`, `CPUWeight=`, `MemoryHigh=`, `TasksMax=` | All applied for real; quota and weight also changed live with `systemctl --user set-property --runtime` |
| Exit code | Passed through by both scope and `--pipe --wait` |
| Kill | `systemctl --user kill -s KILL X.scope` got processes that had called `setsid`. Killing the process group did not |

Launch line:

```sh
systemd-run --user --scope --quiet --collect --slice=hush.slice -u hush-<id> \
  -p MemoryHigh=8G -p TasksMax=4096 -- taskset -c 8-11 CMD
```

- **Read `/proc/<pid>/status` `Cpus_allowed_list` back** after every claim and show that, not what was asked for.
- To re-pin: read the scope's `cgroup.procs`, set every thread, repeat until a pass finds nothing new. Forks during the pass inherit the old mask [I].
- No systemd user session: `setsid taskset ...` and kill the group. Weaker, say so in the UI.
- A child may start its own scope and leave hush's [V]. Not a security boundary.

Hard enforcement needs root once. Offer the text, never run it:

```ini
# /etc/systemd/system/user@.service.d/hush.conf   then daemon-reload and a fresh user manager
[Service]
Delegate=cpu cpuset io memory pids
```

After that `AllowedCPUs=` works [D, not tried]. Detect it by looking for `cpuset` in `cgroup.controllers`.

**A claim is not exclusive.** Other programs may still run there; only a root-made cpuset partition prevents that. Show "claimed by A, 12% other use". Allocate whole physical cores by `CORE`, P and E separately, and leave at least one core free.

### macOS [V]

| Mechanism | Result (CPUs 0-1 are E) |
|---|---|
| `THREAD_AFFINITY_POLICY` | `KERN_NOT_SUPPORTED` (46). Even where it exists it is only an L2 hint [D] |
| `taskpolicy -c background`, `-c maintenance`, `-b`, or background QoS | 100% on CPUs 0-1, children included |
| `taskpolicy -c utility` | Spread over all 10 |
| `nice -n 20`, plain | All 10, mostly P |
| `taskpolicy -b -p PID`, then `-B -p PID` | Works on own running processes, and is undone |

So hush can promise only: "efficiency cores only" on or off, and how many jobs a build runs. It cannot promise particular cores, P cores only, or exclusivity. Background work is also starved under load: 16 loop rounds in 2 s against ~23,000 for a normal run at similar load, and I/O is throttled [D]. A demoted shell with a 3 s sleep took over 3 minutes to start its next child at load 80. Use it for work nobody waits for. Demoting a running parent does not move children that already exist, though later ones inherit it [V], so apply it to every process in the tree.

### Telling builds their budget

| Tool | Learns from affinity | From `CPUQuota` | Set explicitly |
|---|---|---|---|
| `nproc` | yes [V]; `--all` ignores it [V] | coreutils 9.8+ [D]; 250% gave 3 [V] | `OMP_NUM_THREADS` [V] |
| Rust `available_parallelism`, cargo | yes [D] | yes [D] | `CARGO_BUILD_JOBS` [V] |
| Node | `os.availableParallelism()` yes; `os.cpus().length` **no** [V] | yes, 250% gave 2 [V] | |
| Python | `os.process_cpu_count()` yes; `os.cpu_count()` **no** [V] | | `PYTHON_CPU_COUNT` [I] |
| make | no, serial by default | no | `MAKEFLAGS=-jN` |
| ninja, cmake | | | `CMAKE_BUILD_PARALLEL_LEVEL` |

**Best single mechanism, and the only good one on macOS: a jobserver.** hushd makes a FIFO holding one byte per spare slot and sets `MAKEFLAGS="-jN --jobserver-auth=fifo:/path"`. Everything under it draws from one pool. With 2 tokens, cargo peaked at 3 concurrent build scripts against 8 without; **two cargo builds sharing 2 tokens peaked at 4 together** [V]. Each client also gets one free slot.

- Cargo and rustc: yes. ninja: 1.13+, only without an explicit `-j` [D]. GNU make: 4.4+ for FIFOs [D]; **macOS ships 3.81**, so do not export this to it.
- Keep the FIFO open read-write in hushd. A killed client loses its tokens, so rebuild the pool when the holder's scope is empty [I].
- Set `CARGO_BUILD_JOBS` as well. An explicit `-j` in the agent's command overrides both [I].

## 3. Agentless probe

```sh
ssh -T -o BatchMode=yes HOST sh -s -- tick < pipe     # or: sh -s -- 1   for every 1 s
```

The remote command is a constant, so the login shell has nothing to misquote. The script arrives on stdin and `exec`s one long-lived awk (Linux) or `osascript` (macOS).

**Tick mode is the one to use.** Write `probe.sh`, keep stdin open, wait for the first `E` record, then send `\n` per sample. Rate is hush's choice (1 Hz visible, 0.1 Hz hidden), and a lost laptop leaves a blocked process that uses no CPU. The cost is one sleeping process until sshd notices the dead link. Set `ServerAliveInterval=15` on the client.

| Test [V] | Result |
|---|---|
| gawk+bash (NUC), mawk+dash (Debian), busybox (Alpine), osascript+ps (Mac) | Same format from all |
| `kill -9` on local ssh | Interval mode gone within 3 s, tick mode within 1 s, nothing left |
| Closing stdin | Clean exit 0 in ~20 ms on the NUC |
| Tick to complete sample | NUC 9 to 32 ms, Mac 40 to 220 ms under load |
| First sample | NUC 0.3 to 0.5 s with connect |
| Odd input | Comm `a) R 1\n2 é\x1b`, a node name with space, newline, ANSI escape, quotes and `$(id)`, sparse online list, CPU going offline mid-run: all correct |
| Bad arguments | `! 22 ...`, exit 22 |

macOS needs no compiler: `osascript -l JavaScript` can bind C functions, so `host_processor_info` and `proc_pid_rusage` are reachable with stock tools.

Reader rules: ignore unknown records; use only samples closed by `E`; compute load from `c` deltas and `S` uptime, not from the interval; drop everything when `BOOT` changes; discard the baseline (`S 0`). `?` ticks are threads that exited, plus rounding between process and thread counters.

Not tested: the Darwin branch through a real sshd (run as a local child instead), Intel Macs, `hidepid`, WSL, more than 18 CPUs. The script is 19 KB, sent on each connect.

Fixtures (hosts, users, boot ids and unlisted process names replaced): `linux-hybrid-idle`, `linux-hybrid-claimed` (a scope pinned to 8-9 starting and ending), `linux-odd-offline-mawk`, `linux-busybox`, `darwin-m1pro`.

## 4. Tailscale

**Finding the CLI.** Try `tailscale` on PATH, `/usr/bin`, `/usr/local/bin`, `/opt/homebrew/bin`, then `/Applications/Tailscale.app/Contents/MacOS/Tailscale` [V: only the last exists on this Mac]. The Mac binary is GUI and CLI in one. Standalone has bundle id `io.tailscale.ipn.macsys` and no `_MASReceipt` [V].

**Socket.** Linux: `/run/tailscale/tailscaled.sock`, mode 0666; `curl --unix-socket ... http://local-tailscaled.sock/localapi/v0/whois?addr=IP:PORT` works unprivileged [V]. Standalone Mac: TCP port in the symlink `/Library/Tailscale/ipnport`, token in `sameuserproof-PORT` (admin group) or `sameuserproof-ro-PORT` [V, contents not read]. That is internal; use the CLI there: 0.36 s per call under load.

**`status --json`.** Fixtures `tailscale-status-owner.json` (Mac's view) and `tailscale-status-shared-in.json` (NUC's view). Top: `BackendState`, `Self`, `Peer` (map by node key), `User` (map by id), `MagicDNSSuffix`, `CurrentTailnet`. Peer fields that matter: `ID` (the StableID), `HostName`, `DNSName` (trailing dot), `OS`, `UserID`, `TailscaleIPs`, `Online`, `Expired`, `Tags`, `ShareeNode`, `sshHostKeys`. Most optional fields are missing rather than false.

- `sshHostKeys` present means Tailscale SSH is on: two tagged servers here have it, the NUC does not [V].
- `OS` is empty for sharee nodes [V].
- Skip `ShareeNode`, `Expired` and phones when offering machines to add. Offline ones stay, greyed.
- `HostName` is user text: may hold spaces, may repeat. Key machines by `ID`; connect by IP or `DNSName`. `tailscale ip -4 NAME` failed for the ssh alias, which is not the tailnet name [V].

**Sharing, as seen here [V].** The NUC belongs to another login. From the Mac it is a normal peer with a different `UserID` and nothing marking it as shared. From the NUC, the Mac's machines appear with `ShareeNode: true`. Shared machines cannot open connections by default, only answer [D], so **a shared-in worker cannot dial hushd: hush must dial it.** Address shared machines by full DNS name [D].

**Authenticating inbound peers.** `tailscale whois --json IP:PORT` on the connection's source address returns `Node.StableID`, `Node.Tags`, `UserProfile.LoginName`; unknown addresses exit 1 with "peer not found" [V]. Fixtures `tailscale-whois-*.json`.

1. Bind to Tailscale addresses only, never `0.0.0.0`.
2. Allow by `StableID`, added by a pairing step on both ends. Login is for display. Tagged nodes all report `tagged-devices`.
3. Still require hush's own per-peer key. whois identifies a machine, not which local user or program on it.

**Tailscale SSH.** Server on Linux and open-source `tailscaled` only; the Mac apps cannot serve it [D]. Plain `ssh` works against it as a client. A policy in `check` mode wants a browser and would hang a daemon [I], so use `BatchMode=yes`, a timeout, and show the message.

**GCP VMs** (nothing created or contacted): with Tailscale on the VM they are ordinary peers. Otherwise use the aliases that `gcloud compute config-ssh` writes [D]. Treat any `Host` in ssh config as a machine, and let ssh handle users, keys and jumps.

## 5. Remote compile

| Tool | How | Verdict |
|---|---|---|
| [cargo-remote](https://github.com/sgeisler/cargo-remote) | rsync project, ssh cargo, rsync back; assumes same rustc and arch [D] | Right shape, but Rust only and needs rsync on both sides. The NUC has none [V]; macOS has openrsync [V] |
| [sccache-dist](https://github.com/mozilla/sccache/blob/main/docs/DistributedQuickstart.md) | Scheduler and server daemons, Linux servers, bubblewrap; Mac clients package toolchains by hand [D] | Needs a daemon |
| [distcc](https://github.com/distcc/distcc) | `distccd` on workers, C family only [D] | Needs a daemon |

**Chosen: ship the tree, run any command there.** Only `sh`, `tar`, `gzip` needed; rsync and zstd are optional speedups.

**Ship** [V: Mac to Debian and Alpine containers; NUC listed the archive]:

```sh
git ls-files -z --cached --others --exclude-standard --deduplicate   # drop entries missing on disk
  | COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata --null -T - -czf -
  | ssh HOST 'cd WORK && tar -xzf - --no-same-owner'
```

- Uncommitted and untracked files went, ignored ones (`.env`, `target/`) did not. Names with spaces, newlines, `é` and a file called `--` survived, as did symlinks, modes and mtimes (cargo needs mtimes).
- Without those two tar flags and the variable, GNU tar warned about xattrs and left a `._name` file beside every file.
- `git ls-files --cached` lists deleted files, and tar would then fail. Filter them.
- A tracked `.env` **is** sent. Warn on names like `.env*`, `*.pem`.
- Deletions: keep the last file list per workspace, send old minus new to `xargs -0 rm -f --` [V]. Never wipe the directory; the remote `target/` is the cache.
- Later runs: send only files whose size, mtime or mode changed [I]. Submodules need a pass each, and `.git` is not sent, so version-stamping build scripts may differ [I].
- Work directory: `~/.cache/hush/work/<repo id>-<worktree id>`, one lock each.

**Run** [V: exit code, streaming and pinning on the NUC and in a container; cancel on the NUC]:

```sh
# sent on stdin to `ssh -T HOST sh -s`; last line on one line, as in probe.sh
hush_scope() { u=$1; shift; exec 3<&0
systemd-run --user --scope --quiet --collect -u "$u" "$@" </dev/null 3<&- & child=$!
( while read -r x <&3; do :; done; systemctl --user kill -s TERM "$u.scope"; sleep 2
  systemctl --user kill -s KILL "$u.scope" ) >/dev/null 2>&1 & watch=$!
wait $child; code=$?; kill $watch 2>/dev/null; exit $code; }
cd "$HOME/.cache/hush/work/ID" && hush_scope hush-ID taskset -c 8-9 CMD ARGS; exit
```

- **Cancel is closing stdin.** `kill -9` on the local ssh ended the remote tree, including a child that had called `setsid`. Without a pty, sshd sends no signal; the stdin watcher is what makes this work.
- The `setsid` fallback without systemd missed that child [V].
- Exit codes 7, 9 and 42 came back through ssh; stdout and stderr stay separate. ssh's own failure is 255, so have the wrapper also write the code to a file in the work directory [I].
- Half-open links: nothing notices until sshd's TCP timeout. Send a newline every 15 s and stop after 60 s of silence [I].
- Artifacts: `tar -czf - -- PATH...` back the same way [V]. Refuse absolute paths and `..`. Mac and Linux binaries are not interchangeable, so for a Mac client this serves check, test, lint and Linux targets.
- Preflight and cache: `uname -sm`, `command -v`, `rustc -V`, free disk. Tools live in login-shell paths: the NUC's plain ssh PATH had no cargo, `bash -lc` did [V].

**Quoting.** The ssh command line is always the constant `sh -s`. Values go in the script body, each wrapped in `'...'` with `'` written as `'\''`. Ten hostile arguments round-tripped (`$(id)`, backticks, quotes, `;rm -rf x`, `*`, `-n`, newline) [V]. Reject NUL. Host names: reject a leading `-` and anything outside `[A-Za-z0-9._:@%-]`, and pass `--` first. Never put secrets in arguments, `ps` shows them.

**ControlMaster.** A fresh connection took ~240 ms, a reused one ~55 ms [V].

```
-o ControlMaster=auto -o ControlPersist=60 -o ControlPath=/tmp/hush-UID/%C -o ServerAliveInterval=15 -o ServerAliveCountMax=3
```

macOS limits socket paths to 104 bytes: a socket under a long temp directory failed with "too long for Unix domain socket" [V]. Use a short directory, mode 0700. Give the probe its own connection so a large upload cannot delay it [I]. Do not forward the agent. Leave host key checking on: show the fingerprint when adding a machine.

## 6. Config sync

Protocol details are in the per-harness files beside this one. Paths are the same on macOS and Linux unless noted.

### Where things are

| Harness | Skills | MCP servers | Global instructions |
|---|---|---|---|
| Claude Code | `~/.claude/skills/` only | `~/.claude.json` key `mcpServers` | `~/.claude/CLAUDE.md` |
| Codex | `~/.agents/skills/` | `~/.codex/config.toml` `[mcp_servers.X]` | `~/.codex/AGENTS.md` (`AGENTS.override.md` wins) |
| Antigravity | `~/.gemini/config/skills/`, `~/.agents/skills/`, two more | `~/.gemini/config/mcp_config.json` key `mcpServers` | `~/.gemini/AGENTS.md` or `GEMINI.md` |
| Freehand | `~/.freehand/skills/`; newer builds also `~/.agents/skills/` | `~/.freehand/config.json` key `mcp_servers` | `~/.freehand/AGENTS.md` |
| OpenCode | `~/.config/opencode/skills/`, `~/.claude/skills/`, `~/.agents/skills/` | `~/.config/opencode/opencode.json(c)` key `mcp.servers`, or v1 `mcp.X` | `~/.config/opencode/AGENTS.md`, else `~/.claude/CLAUDE.md` |
| pi | `~/.pi/agent/skills/`, `~/.agents/skills/` | `~/.pi/agent/mcp.json` key `mcpServers` | `~/.pi/agent/AGENTS.md` (`AGENTS.override.md` wins) |
| dsh | `~/.dsh/skills/`, `~/.agents/skills/` | `~/.dsh/cordis.patch.yml`, an `insert` of `@deepseek-ai/dsh-mcp-manager/server` | `~/.dsh/AGENTS.md`, `~/.agents/AGENTS.md` |

Homes move with `CLAUDE_CONFIG_DIR` (then `.claude.json` is **inside** it [V]), `CODEX_HOME`, `FREEHAND_HOME`, `OPENCODE_CONFIG_DIR`, `PI_CODING_AGENT_DIR`, `DSH_HOME`. Rows for skills and instructions are [D] or read from source by the per-harness researchers.

- **`~/.pi/mcp.json` is not pi's global file.** pi reads `~/.pi/agent/mcp.json`, plus `.pi/mcp.json` in a trusted project [D]. The one on this Mac applies only when pi runs in the home directory. Do not write it; report it.
- **`~/.agents/skills` serves all but Claude Code and older Freehand.** Claude Code needs a relative symlink `~/.claude/skills/X -> ../../.agents/skills/X`, which is how both machines already do it (47 such links on the Mac) [V]. **Freehand is the exception today:** the installed 0.1.5 source looks for `.agents/skills` only in trusted project folders [V, source], and only newer builds read the home one. Check `freehand skills` and link into `~/.freehand/skills/` if missing.
- Neither machine has global instructions beyond Claude's and Codex's [V].

### Version and update

| Harness | Version | Update | Pin |
|---|---|---|---|
| Claude Code | `claude --version` → `2.1.358 (Claude Code)` | `claude update`; brew: `brew upgrade claude-code` | `claude install X`; stop drift with `DISABLE_AUTOUPDATER=1` in settings `env` |
| Codex | `codex --version` → `codex-cli 0.180.0` | `codex update`; brew cask; npm; mise. May restart its shared server | npm or mise version |
| Antigravity | `agy --version` → `1.6.4` | `agy update` | none found; `AGY_CLI_DISABLE_AUTO_UPDATE=true` stops drift |
| Freehand | `freehand --version` → `freehand 0.1.5` | `freehand update` | the uv/pip spec. Version does not identify a git build |
| OpenCode | `opencode --version` → `opencode v2.6.7` | `opencode upgrade [X]` | same command |
| pi | `pi --version` → `1.11.0` | `pi update` | npm or mise version |
| dsh | `dsh --version` → `0.3.0-rc.4` | none: `npm i -g @deepseek-ai/dsh@X` | same |

Versions [V] except dsh; updates [D or `--help`], **none was run**.

**Update with the tool that installed it.** Here [V] Codex is a brew cask on the Mac and mise on the NUC; pi is vite-plus and mise; OpenCode is brew 2.6.7 and mise 2.5.1; Freehand is uv on both. Resolve the binary with `readlink -f`, classify by path (`Caskroom`, `Cellar`, `mise/shims`, `uv/tools`, `node_modules`, `~/.local/share/claude/versions`), and only report when unknown. Look binaries up through a login shell: plain ssh to the NUC found none. Never update a harness with a running session without asking.

### One MCP server, seven spellings

| Harness | stdio | Remote | Secret by reference |
|---|---|---|---|
| Claude Code | `type:"stdio", command, args, env` | `type:"http", url, headers` | `${VAR}` [D] |
| Codex | `command, args, env` | `url` | `env_vars=["X"]`, `bearer_token_env_var`, `env_http_headers` [D] |
| Antigravity | `command, args, env, disabled` | `serverUrl, headers` | **none documented**; `${VAR}` is stored as typed [V], expansion unknown |
| Freehand | `command, args, env` | `url`, headers | `${VAR}`, resolved per call |
| OpenCode | `type:"local", command:[all], environment` | `type:"remote", url, headers` | `{env:VAR}`; **unset becomes empty** [D] |
| pi | `command, args, env, cwd` | `url, headers` | `${VAR}` [D] |
| dsh | `transport: stdio, command, args` | `transport: streamable-http, url, headers` | `${credential:NAME}` |

Their own `mcp add` commands, tried in throwaway homes [V]: Codex kept comments and order and a second add changed nothing; Freehand and pi replaced by name; agy kept an unknown key but dropped an empty `args` and rewrote the file sorted; `claude mcp add` printed the file it changed. `claude mcp add-json NAME -` refuses stdin inside a Claude Code session, so hushd must not inherit one's environment. `pi mcp add web https://...` without `--url` silently stored the URL as a command.

**Write files directly, not through these commands:** they differ in flags, have no dry run, and put secrets in `argv`. Exception: Claude Code. `~/.claude.json` is its live state (79 top-level keys, 36 projects, account details) and running sessions rewrite it, so use `claude mcp add` / `remove -s user`, and never sync or copy that file.

### What may move

| Class | Items |
|---|---|
| **Sync** | Skills, instruction text, MCP entries with secrets by reference, wanted versions, chosen settings keys (`model`, effort) |
| **Per machine** | MCP commands with absolute paths, OS-only servers (`cua-driver`, `computer-use`, `anki`), hooks and `notify` commands, Codex `projects`, `marketplaces`, `hooks.state`, agy `trustedWorkspaces`, plugin caches, `host_id`, `installation_id`, `machineID`, `userID`, trust files |
| **Never read or send** | `~/.claude/.credentials.json`, macOS keychain, `~/.codex/auth.json`, `~/.gemini/**/antigravity-oauth-token*`, `mcp_oauth_tokens.json`, `~/.freehand/auth.json`, `~/.config/opencode/service.json` (holds a password), OpenCode's data directory, `~/.pi/agent/{auth,mcp-auth}.json`, `~/.dsh/.credentials.yaml`, any `.env`. Also `~/.pi/agent/models.json` and OpenCode `providers`: may hold keys |

Refresh tokens rotate, so a copied login breaks one of the two machines. Each machine signs in itself.

Skills can be links to places other machines lack: here into a plugin cache, `~/.cua-driver`, an app folder and a git checkout [V]. Copy the contents, not the link; refuse links that leave the skill once copied; keep the executable bit; limit size.

### Manifest (proposal)

`~/.config/hush/fleet.toml` beside `~/.config/hush/skills/<name>/SKILL.md`, and best kept in git.

```toml
version = 1

[harness.claude]
version = "2.1.358"            # exact, "latest", or omit for report only
targets = ["*"]

[harness.opencode]
version = "2.6.7"
targets = ["mac"]

[instructions]
file = "instructions.md"       # goes into a marked block, the user's text stays
harnesses = ["*"]

[skills]
include = ["*"]
[skills.override.chrome-extensions]
targets = ["os:macos"]

[mcp.context7]
url = "https://mcp.context7.com/mcp"

[mcp.tracker]
command = "npx"
args = ["-y", "tracker-mcp"]
env = { TOKEN = { secret = "TRACKER_TOKEN" } }   # a name, never a value
harnesses = ["claude", "codex"]
targets = ["tag:dev", "!nuc"]

[mcp.tracker.on.nuc]
command = "/opt/tracker/bin/mcp"
```

A literal that looks like a key (long, high entropy, `Bearer `, `sk-`, `ghp_`) is an error. Each machine resolves secret names from its own environment or keychain; a missing one is a drift item, not an empty string. For agy, which has no reference form, skip the server and say why, or use a small local launcher as `command`.

### Plan, apply, drift (design [I]; pieces above are tested, the whole is not)

State per machine, `~/.local/state/hush/applied.json`: for each managed item its id, target file, key path, and a hash of the normalised value last written. No secret values.

For each item compare **D** desired, **A** actual, **L** last applied:

| Case | Action |
|---|---|
| D = A | Nothing. If L is missing, record it |
| A missing, L missing | Create |
| A = L, D differs | Update |
| A = L, D gone | Delete |
| A missing, L present | Drift: the user removed it. Ask |
| A differs from L and D | **Conflict.** Show both; keep the user's unless told otherwise |
| A present, no L, D differs | **Conflict**: the user already had that name |
| A present, no L, no D | Unmanaged. Never touch; offer to import |

**Plan** only reads, and prints every file, key and command. **Apply**, per file:

1. Lock. Resolve symlinks and write the real file, so a dotfiles link survives.
2. Read bytes and hash them. If the file does not parse, stop with an error; never replace it.
3. Edit in place by key: `toml_edit` for TOML, an editing JSONC parser for JSON, text blocks for Markdown. Do not reserialise the whole file. dsh patches use YAML `!!js` tags [V], so generic YAML round-trips would break them: manage one marked block of text.
4. Unchanged bytes: do not write. This gives idempotence and keeps mtimes.
5. Copy the old file to `~/.local/state/hush/backups/<time>/<path>`, mode 0600; keep 20.
6. Temp file in the same directory, same mode, fsync, **re-hash the original and restart if it moved**, then rename. Never loosen a mode: most of these are 0600.
7. Parse the result, save L.

OpenCode: v2 accepts both shapes and prefers `mcp.servers` [D]. This Mac's file uses the v1 shape on 2.6.7 [V]. **Write whichever shape the file has**; v1 cannot read the new one [D].

Instruction block, everything outside is the user's:

```
<!-- hush:begin id=global -->
...
<!-- hush:end id=global -->
```

`~/.claude/CLAUDE.md` here is a one-line `@RTK.md` import, so appending is safe but rewriting is not. OpenCode falls back to Claude's file only while its own is missing: creating `~/.config/opencode/AGENTS.md` hides `~/.claude/CLAUDE.md` from it [D]. Warn in the plan.

Skills: write to `~/.agents/skills/<name>/` with a `.hush` marker holding the tree hash; stage beside it and swap by rename. A same-named directory without the marker is a conflict. Remove only what has the marker.

**Drift** is plan without apply: at start, after file events, and every 15 minutes. Report versions as wanted, installed and running, since sessions keep an old version after an update.

**Agentless machines** get plan and apply only on request, over the same ssh `sh -s` channel: read files, compute on hush's side, send back finished files with the expected old hash. Compile-only machines should normally get no harness config.

## 7. Open points

- macOS under real sshd, and M-series chips whose device tree uses other `cluster-type` letters. The probe passes on the first letters it finds.
- `Delegate=cpuset` on the NUC: needs its owner and root.
- No update command was run, and the merge algorithm has not been built.
- agy `${VAR}` expansion, and whether OpenCode deduplicates a skill reachable through both `~/.claude/skills` and `~/.agents/skills`.
- Jobserver token loss when a client is killed.
