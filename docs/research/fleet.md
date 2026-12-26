# Fleet measurements

Tested on 2026-12-25 on a loaded M1 Pro with eight performance and two efficiency cores, and an idle Linux Core Ultra 5 125H with 18 logical CPUs and systemd 262. See the [probe](../../crates/hush-fleet/assets/probe.sh) and [captured samples](../../crates/hush-fleet/tests/fixtures).

## Linux

- Use the last closing parenthesis in a thread's `stat` record. Command names can include spaces, newlines and closing parentheses. Fields 14 and 15 give ticks, 39 the last CPU.
- At one sample per second, three pinned loops landed within two ticks of full utilization per core. With six migrating loops the total was within 1%, but as many as 164 of about 620 ticks landed on the wrong core. Attribute samples accordingly.
- Only 10–20% of ticks from 100 ms processes were observed directly. Reaped child time accounted for 99 of about 100 ticks. The CPU is unknown. A scope identifies descendants even if a parent exits.
- Read SMT siblings from topology. CPU 0 paired with 5. Offline CPUs lost their topology directories. Intel core and atom lists distinguished core types. The low-power cores lacked L3. The Arm capacity rule was tested on a fixture only.
- At 340 processes and 600 threads, 30 shell samples cost 0.69 CPU seconds. After a 14 KB first sample, each update took about 2 KB.
- A user scope accepted `AllowedCPUs` and exited successfully while leaving all CPUs available. Check effective affinity. The host lacked delegated cpuset control. `taskset` inside the scope worked. Other programs can still use those cores.
- CPU quota, CPU weight, memory high and task limits took effect. Changing quota and weight on running scopes also worked.

## macOS

- The public unprivileged APIs tested could report per-core load and a process's time on performance cores. They could not identify the numbered core hosting another process. Processor indices and performance-level order differed.
- `THREAD_AFFINITY_POLICY` returned `KERN_NOT_SUPPORTED`. Background policy confined the observed work and its children to efficiency cores. Utility and nice alone spread work across all ten.
- A native sweep of 647 processes took 4.3 ms. The JXA probe took about 36 ms per sample including `ps`. Its memory stayed between 25 and 35 MB over 400 samples.
- The Darwin probe ran as a local child. Remote macOS over sshd, Intel Macs, WSL and hosts with hidden process tables were untested.

## Build budgets and remote jobs

- With two jobserver tokens a single Cargo process peaked at three build scripts, down from eight. Two Cargo processes sharing those tokens peaked at four together. Each client has its own implicit slot. A dying client can strand tokens. Reclaim them only after the holder's work has ended.
- A reused SSH connection took about 55 ms to start a command, versus 240 ms for a new connection. One newline on the persistent probe requested one sample. Linux replies took 9–32 ms. Closing stdin ended the probe in about 20 ms.
- Treat SSH access and paired daemon access as separate grants. Review effects on running jobs before removing a worker. See [configuration sync](../config-sync.md) for machine-specific changes and conflict handling.
