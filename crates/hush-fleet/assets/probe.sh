#!/bin/sh
# hush-probe, wire version 1. Agentless per-core / memory / process sampler.
#
#   ssh HOST sh -s -- [WHEN] [COUNT] < probe.sh          WHEN defaults to 1
#
# WHEN   a number of seconds (sampler sleeps between samples), or `tick`: one
#        sample per newline received on stdin, exit on stdin EOF. In tick mode the
#        client must not send a tick before it has read the first `E` line, because
#        some shells read ahead while loading the script.
# COUNT  stop after this many samples, 0 = never (default).
#
# Needs only sh, awk (gawk, mawk, busybox), grep, /proc and /sys on Linux, and only
# /usr/bin/osascript, ps and ioreg on macOS. Never needs root, writes no files.
#
# OUTPUT: one record per line, fields separated by one space, ASCII only. Every
# string that came from the machine is percent-encoded (anything outside
# [A-Za-z0-9._+@/-]), so a field never holds a space, newline or escape sequence.
# `-` = unknown. Readers must ignore unknown record letters, unknown m/l keys and
# extra trailing fields. Command lines are never read: argv can hold secrets.
#
#   H 1 OS WHEN HZ PAGE ARCH PID BOOT NODE
#        first line. OS linux|darwin. HZ = ticks per second for every tick field.
#        PAGE bytes. PID = the probe itself. BOOT = boot id, changes on reboot.
#   C CPU ONLINE KIND CORE CLUSTER PKG NODE MAXKHZ
#        one per present CPU, sent before the first sample and sent again in full
#        whenever the online set changes. ONLINE 0|1. KIND P|E|L (L = low-power
#        E core), or `-` if all cores are alike. CORE = SMT sibling list,
#        CLUSTER = CPUs sharing the cluster/L2, both in cpulist syntax (0,5 or 8-11).
#   S SEQ UPTIME_CS            opens a sample; UPTIME_CS = monotonic centiseconds
#   c CPU USER NICE SYSTEM IDLE IOWAIT IRQ SOFTIRQ STEAL    cumulative ticks
#   m KEY=VALUE ...            KiB unless named otherwise. total and avail always
#   l ONE FIVE FIFTEEN         load averages
#   N PID PPID START UID TAG COMM
#        process is new, or its parent/comm changed. START distinguishes reused
#        pids. TAG = its hush-*.scope/.service cgroup unit, else `-`.
#   X PID                      process is gone
#   p PID TICKS CHILD RSS_KB WHERE
#        CPU used since the previous sample, only for processes that used any.
#        CHILD = ticks of children that exited and were reaped in the interval.
#        WHERE = CPU:TICKS,... Linux: ticks are booked on the CPU each thread was
#        last seen on; `?` = threads that already exited. macOS: no per-CPU data
#        exists, so CPU is P or E (cluster type), or `?` for other users' processes.
#   E SEQ                      closes a sample; only complete samples count
#   ! CODE TEXT                warning (10 other users' processes are hidden,
#                              20 unsupported OS, 21 missing tool, 22 bad argument)

main() {
LC_ALL=C; export LC_ALL
PATH=$PATH:/usr/bin:/bin:/usr/sbin:/sbin; export PATH
when=${1:-1} count=${2:-0}
case $when in
  tick) ;;
  *[!0-9.]*|*.*.*|.|'') echo "! 22 bad-interval"; exit 22 ;;
  *[1-9]*) ;;
  *) echo "! 22 bad-interval"; exit 22 ;;
esac
case $count in *[!0-9]*|'') echo "! 22 bad-count"; exit 22 ;; esac
case $(uname -s) in
  Linux) linux "$when" "$count" ;;
  Darwin) darwin "$when" "$count" ;;
  *) echo "! 20 unsupported-os"; exit 20 ;;
esac
}

linux() {
for tool in awk grep; do
  command -v $tool >/dev/null 2>&1 || { echo "! 21 $tool"; exit 21; }
done
# HUSH_PROC / HUSH_SYS exist so tests can point the probe at a recorded tree.
HUSH_PROC=${HUSH_PROC:-/proc} HUSH_SYS=${HUSH_SYS:-/sys}
HUSH_NODE=$(uname -n)
export HUSH_PROC HUSH_SYS HUSH_NODE
# exec: $$ becomes awk, so no wrapper shell can be left behind.
exec awk -v when="$1" -v count="$2" -v self="$$" -v arch="$(uname -m)" \
  -v hz="$(getconf CLK_TCK 2>/dev/null || echo 100)" \
  -v page="$(getconf PAGESIZE 2>/dev/null || echo 4096)" '
function enc(s,   i, c, o) {
  if (s in memo) return memo[s]
  for (i = 1; i <= length(s); i++) {
    c = substr(s, i, 1)
    o = o (c ~ /[A-Za-z0-9._+@\/-]/ ? c : (c in hex ? hex[c] : "%3F"))
  }
  return memo[s] = (o == "" ? "-" : o)
}
function slurp(f,   l, s, n) {
  while ((getline l < f) > 0) s = (n++ ? s "\n" l : l)
  close(f)
  return s
}
function val(f,   s) { s = slurp(f); return s == "" ? "-" : s }
# "0-3,5" -> set["0"].. ; returns how many
function expand(list, set,   n, a, i, b, j, k) {
  split("", set)
  if (list == "-") return 0
  n = split(list, a, ",")
  for (i = 1; i <= n; i++) {
    if (split(a[i], b, "-") < 2) b[2] = b[1]
    for (j = b[1] + 0; j <= b[2] + 0; j++) { set[j] = 1; k++ }
  }
  return k
}
# Files of processes are read by grep, never by awk: mawk quits when a process ends
# between the open and the read. This makes a command that prints PATH:LINE.
function reader(pattern, files) {
  return "cd \"$HUSH_PROC\" && exec grep -sH " pattern " " files " 2>/dev/null"
}
# Takes one such line of a stat file. Returns 1 when the file is complete, with its
# path in "path" and the fields after comm in F: F[n] is field n+2 of proc(5) stat.
# comm may hold spaces, newlines and ")", so anchor on the LAST ")". It is too short
# to pass for the 37 fields that must follow.
function stat(l,   i, p) {
  i = index(l, ":"); p = substr(l, 1, i - 1); l = substr(l, i + 1)
  held = p == path ? held "\n" l : l
  path = p
  if (!match(held, /\)[^)]*$/)) return 0
  comm = substr(held, 1, RSTART - 1)
  sub(/^[^(]*\(/, "", comm)
  return split(substr(held, RSTART + 2), F, " ") >= 37
}
# Print the N records of processes met for the first time.
function introduce(nn,   i, cmd, l, pid, files) {
  for (i = 1; i <= nn; i++) {
    pid = new[i]; files = files " " pid "/status " pid "/cgroup"
    if (i % 500 && i < nn) continue
    cmd = reader("-e \"^Uid:\" -e hush-", files); files = ""
    while ((cmd | getline l) > 0) {
      pid = l; sub(/\/.*/, "", pid)
      if (l ~ /^[0-9]+\/status:Uid:/) { sub(/^[^:]*:Uid:[ \t]*/, "", l); sub(/[^0-9].*/, "", l); uid[pid] = l }
      else if (l ~ /^[0-9]+\/cgroup:/ && !(pid in tag) && match(l, /hush-[A-Za-z0-9_.:-]*\.(scope|service)/))
        tag[pid] = substr(l, RSTART, RLENGTH)
    }
    close(cmd)
  }
  for (i = 1; i <= nn; i++) {
    pid = new[i]; split(id[pid], a, " ")
    print "N", pid, a[2], a[1], (pid in uid) ? uid[pid] : "-", (pid in tag) ? tag[pid] : "-", name[pid]
  }
  split("", new); split("", uid); split("", tag); split("", name)
}
function topology(   n, i, d, on, kind, cap, best, low, l3any, k) {
  online = val(S "/online")
  expand(val(S "/present"), present)
  expand(online, on)
  expand(val(SYS "/devices/cpu_core/cpus"), core)
  expand(val(SYS "/devices/cpu_atom/cpus"), atom)
  expand(val(SYS "/devices/cpu_lowpower/cpus"), low)
  best = 0; k = 0
  for (i in present) {
    k = i + 0 > k ? i + 0 : k
    l3[i] = val(S "/cpu" i "/cache/index3/shared_cpu_list")
    if (l3[i] != "-") l3any = 1
    cap[i] = val(S "/cpu" i "/cpu_capacity")
    if (cap[i] + 0 > best) best = cap[i] + 0
    if (cap[i] != "-" && cap[i] + 0 < best) mixed = 1
  }
  for (i in present) if (cap[i] != "-" && cap[i] + 0 < best) mixed = 1
  for (i = 0; i <= k; i++) {
    if (!(i in present)) continue
    d = S "/cpu" i
    kind = "-"
    # Intel hybrid: PMU cpu lists. LP-E cores sit on the SoC tile without L3.
    if (i in core) kind = "P"
    else if (i in low) kind = "L"
    else if (i in atom) kind = (l3any && l3[i] == "-" && (i in on)) ? "L" : "E"
    else if (mixed && cap[i] != "-") kind = cap[i] + 0 == best ? "P" : "E"
    n = val(d "/topology/cluster_cpus_list")
    if (n == "-" || n == "") n = val(d "/cache/index2/shared_cpu_list")
    print "C", i, (i in on) ? 1 : 0, kind, val(d "/topology/thread_siblings_list"), n, \
      val(d "/topology/physical_package_id"), numa(i), val(d "/cpufreq/cpuinfo_max_freq")
  }
}
function numa(i,   n, a, j, set) {
  if (!numadone) {
    numadone = 1
    if (expand(val(SYS "/devices/system/node/online"), set) > 0)
      for (j in set) {
        n = val(SYS "/devices/system/node/node" j "/cpulist")
        expand(n, a)
        for (n in a) nodeof[n] = j
      }
  }
  return (i in nodeof) ? nodeof[i] : "-"
}
function psi(f,   s) {
  s = slurp(f)
  return match(s, /some avg10=[0-9.]+/) ? substr(s, RSTART + 11, RLENGTH - 11) : "-"
}
function sample(first,   l, a, n, i, up, cmd, pid, t, tid, busy, nb, nn, d, dc, dt, left, key, files, sum, k) {
  up = slurp(PROC "/uptime"); sub(/ .*/, "", up)
  if (val(S "/online") != online) topology()
  print "S", seq, int(up * 100 + 0.5)
  while ((getline l < (PROC "/stat")) > 0)
    if (l ~ /^cpu[0-9]/) {
      n = split(l, a, " ")
      print "c", substr(a[1], 4), a[2], a[3], a[4], a[5], a[6] + 0, a[7] + 0, a[8] + 0, a[9] + 0
    }
  close(PROC "/stat")
  split("", M)
  while ((getline l < (PROC "/meminfo")) > 0) { split(l, a, /:? +/); M[a[1]] = a[2] }
  close(PROC "/meminfo")
  print "m total=" M["MemTotal"] + 0 " avail=" (("MemAvailable" in M) ? M["MemAvailable"] : M["MemFree"] + M["Buffers"] + M["Cached"]) \
    " free=" M["MemFree"] + 0 " buffers=" M["Buffers"] + 0 " cached=" M["Cached"] + 0 " sreclaimable=" M["SReclaimable"] + 0 \
    " shmem=" M["Shmem"] + 0 " swap_total=" M["SwapTotal"] + 0 " swap_free=" M["SwapFree"] + 0 \
    " psi_mem_some10=" psi(PROC "/pressure/memory") " psi_cpu_some10=" psi(PROC "/pressure/cpu")
  split(slurp(PROC "/loadavg"), a, " ")
  print "l", a[1], a[2], a[3]

  cmd = reader("\"\"", "[0-9]*/stat")
  nb = 0; nn = 0; path = ""
  while ((cmd | getline l) > 0) {
    if (!stat(l)) continue
    pid = path; sub(/\/.*/, "", pid)
    seen[pid] = seq
    t = F[12] + F[13]
    key = F[20] " " F[2] " " comm
    if (id[pid] != key) {
      if (!(pid in id) || start[pid] != F[20]) { cpu[pid] = 0; kid[pid] = 0; start[pid] = F[20] }
      id[pid] = key; new[++nn] = pid; name[pid] = enc(comm)
    }
    d = t - cpu[pid]; dc = F[14] + F[15] - kid[pid]
    cpu[pid] = t; kid[pid] = F[14] + F[15]
    if (first) {
      # baseline every thread once; later an unseen tid is known to be new
      if (F[18] > 1) { busy[++nb] = pid; D[pid] = 0; continue }
      T[pid] = t; own[pid] = pid
      continue
    }
    if (d <= 0 && dc <= 0) continue
    D[pid] = d; K[pid] = dc; R[pid] = int(F[22] * page / 1024)
    if (F[18] > 1 && d > 0) busy[++nb] = pid
    else { W[pid] = d > 0 ? F[37] ":" d : "-"; T[pid] = t; own[pid] = pid; order[++no] = pid }
  }
  close(cmd)
  if (nn) introduce(nn)
  if (nb) {
    split("", sum); split("", left)
    for (i = 1; i <= nb; i++) {
      files = files " " busy[i] "/task/[0-9]*/stat"; if (!first) order[++no] = busy[i]
      # In batches, as a command line has a maximal length
      if (i % 200 && i < nb) continue
      cmd = reader("\"\"", files); files = ""; path = ""
      while ((cmd | getline l) > 0) {
        if (!stat(l)) continue
        split(path, a, "/"); pid = a[1]; tid = a[3]
        t = F[12] + F[13]
        dt = t - T[tid]; if (dt < 0) dt = t
        T[tid] = t; own[tid] = pid
        if (first || dt <= 0) continue
        sum[pid " " F[37]] += dt; left[pid] += dt
      }
      close(cmd)
    }
    if (!first) {
      for (l in sum) { split(l, a, " "); W[a[1]] = W[a[1]] (W[a[1]] == "" ? "" : ",") a[2] ":" sum[l] }
      for (i = 1; i <= nb; i++) {
        pid = busy[i]; dt = D[pid] - left[pid]
        if (dt > 0) W[pid] = W[pid] (W[pid] == "" ? "" : ",") "?:" dt
      }
    }
  }
  for (i = 1; i <= no; i++) { pid = order[i]; print "p", pid, D[pid], K[pid], R[pid], W[pid] == "" ? "-" : W[pid] }
  no = 0; split("", W); split("", D); split("", K); split("", R); split("", order)
  for (pid in id) if (seen[pid] != seq) {
    print "X", pid
    delete id[pid]; delete cpu[pid]; delete kid[pid]; delete start[pid]; delete seen[pid]; gone[pid] = 1; k = 1
  }
  if (k || seq % 30 == 0) {
    for (tid in own) if ((own[tid] in gone) || !(own[tid] in id)) { delete own[tid]; delete T[tid] }
    split("", gone)
  }
  print "E", seq
  fflush()
  seq++
}
BEGIN {
  for (i = 1; i < 256; i++) hex[sprintf("%c", i)] = sprintf("%%%02X", i)
  PROC = ENVIRON["HUSH_PROC"]; SYS = ENVIRON["HUSH_SYS"]; S = SYS "/devices/system/cpu"
  print "H 1 linux", when, hz, page, enc(arch), self, val(PROC "/sys/kernel/random/boot_id"), enc(ENVIRON["HUSH_NODE"])
  topology()
  if (slurp(PROC "/1/stat") == "") print "! 10 processes-hidden"
  seq = 0
  sample(1)
  while (count == 0 || seq < count) {
    # system() so that the shell reads exactly one line; awk itself may read ahead
    if (system(when == "tick" ? "read -r x" : "sleep " when) != 0) break
    sample(0)
  }
}'
}

darwin() {
[ -x /usr/bin/osascript ] || { echo "! 21 osascript"; exit 21; }
HUSH_WHEN=$1 HUSH_COUNT=$2 HUSH_NODE=$(uname -n) HUSH_ARCH=$(uname -m) HUSH_PID=$$
# logical-cpu-id -> cluster-type (P/E/...) and cluster id. perflevel order is NOT
# logical CPU order (on M1 Pro CPUs 0-1 are the E cores), so ask the device tree.
HUSH_CPUS=$(ioreg -p IODeviceTree -r -n cpus -l -w 0 2>/dev/null | awk '
  function put() { if (id != "") print id ":" t ":" cl; id = ""; t = "-"; cl = "-" }
  /\+-o cpu[0-9]/ { put() }
  /"logical-cpu-id"/ { id = $NF }
  /"logical-cluster-id"/ { cl = $NF }
  /"cluster-type"/ { t = $NF; gsub(/[^A-Za-z]/, "", t) }
  END { put() }')
export HUSH_WHEN HUSH_COUNT HUSH_NODE HUSH_ARCH HUSH_PID HUSH_CPUS
exec /usr/bin/osascript -l JavaScript -e '
ObjC.import("Foundation");
[["mach_host_self", "unsigned int", []], ["task_self_trap", "unsigned int", []],
 ["host_processor_info", "int", ["unsigned int", "int", "unsigned int *", "int **", "unsigned int *"]],
 ["host_statistics64", "int", ["unsigned int", "int", "int *", "int *"]],
 ["vm_deallocate", "int", ["unsigned int", "void *", "unsigned long"]],
 ["proc_pid_rusage", "int", ["int", "int", "int *"]],
 ["sysctlbyname", "int", ["char *", "int *", "int *", "void *", "unsigned long"]],
 ["clock_gettime_nsec_np", "unsigned long", ["int"]],
 ["malloc", "int *", ["unsigned long"]], ["getuid", "unsigned int", []],
 ["popen", "void *", ["char *", "char *"]], ["pclose", "int", ["void *"]], ["fileno", "int", ["void *"]],
 ["read", "long", ["int", "int *", "unsigned long"]], ["write", "long", ["int", "char *", "unsigned long"]],
 ["usleep", "int", ["unsigned int"]], ["_exit", "void", ["int"]]
].forEach(function (f) { ObjC.bindFunction(f[0], [f[1], f[2]]); });
var env = $.NSProcessInfo.processInfo.environment;
function E(k) { return ObjC.unwrap(env.objectForKey(k)) || ""; }
var buf = $.malloc(4096), len = $.malloc(8), out = [];
function u32(i) { return buf[i] >>> 0; }
function u64(i) { return u32(i) + u32(i + 1) * 4294967296; }
function ctl(name, words) {
  len[0] = 4096; len[1] = 0; buf[0] = 0; buf[1] = 0;
  if ($.sysctlbyname(name, buf, len, $(), 0) !== 0) return null;
  return words === 2 ? u64(0) : u32(0);
}
function enc(s) {
  if (!s) return "-";
  try { s = encodeURIComponent(s); } catch (e) { return "%3F"; }
  return s.replace(/%2F/g, "/").replace(/%40/g, "@").replace(/%2B/g, "+")
          .replace(/[!~*\x27()]/g, function (c) { return "%" + c.charCodeAt(0).toString(16).toUpperCase(); });
}
function flush() {
  var s = out.join("\n") + "\n"; out = [];
  while (s.length) { var n = $.write(1, s, s.length); if (n <= 0) $._exit(0); s = s.slice(n); }
}
function sh(cmd) {
  var f = $.popen(cmd, "r");
  var d = $.NSFileHandle.alloc.initWithFileDescriptor($.fileno(f)).readDataToEndOfFile;
  var s = ObjC.unwrap($.NSString.alloc.initWithDataEncoding(d, $.NSUTF8StringEncoding) );
  if (s === undefined) s = ObjC.unwrap($.NSString.alloc.initWithDataEncoding(d, $.NSISOLatin1StringEncoding));
  $.pclose(f);
  return s || "";
}
var host = $.mach_host_self(), task = $.task_self_trap(), uid = $.getuid();
var tb = ctl("hw.tbfrequency", 2) || 1e9, page = ctl("hw.pagesize", 2) || 4096, total = ctl("hw.memsize", 2);
var when = E("HUSH_WHEN"), count = +E("HUSH_COUNT"), seq = 0;
var kinds = {}, clusters = {};
E("HUSH_CPUS").split("\n").forEach(function (l) {
  var a = l.split(":"); if (a.length < 3) return;
  kinds[a[0]] = a[1] || "-";
  if (a[2] !== "-") (clusters[a[2]] = clusters[a[2]] || []).push(+a[0]);
});
function clusterOf(i) {
  for (var k in clusters) if (clusters[k].indexOf(i) >= 0) return clusters[k].sort(function (a, b) { return a - b; }).join(",");
  return "-";
}
function cpus() {
  var n = Ref(), p = Ref(), c = Ref(), r = [];
  if ($.host_processor_info(host, 2, n, p, c) !== 0) return r;
  for (var i = 0; i < n[0]; i++) {
    var a = []; for (var j = 0; j < 4; j++) a.push(p[0][i * 4 + j] >>> 0);
    r.push(a);
  }
  $.vm_deallocate(task, p[0], c[0] * 4);
  return r;
}
function mem() {
  len[0] = 40;                          // HOST_VM_INFO64_COUNT
  if ($.host_statistics64(host, 4, buf, len) !== 0) return "m total=" + total / 1024 + " avail=-";
  var k = page / 1024, free = u32(0) * k, wired = u32(3) * k, purgeable = u32(22) * k, spec = u32(23) * k;
  var comp = u32(32) * k, file = u32(34) * k, app = u32(35) * k - purgeable;
  var stored = u64(36) * k;
  var swap = null;
  len[0] = 4096; len[1] = 0;
  if ($.sysctlbyname("vm.swapusage", buf, len, $(), 0) === 0) swap = [u64(0) / 1024, u64(2) / 1024];
  return "m total=" + total / 1024 + " avail=" + Math.max(0, total / 1024 - app - wired - comp) + " free=" + free +
    " app=" + app + " wired=" + wired + " compressed=" + comp + " compressed_from=" + stored + " file=" + file +
    (swap ? " swap_total=" + swap[0] + " swap_free=" + swap[1] : "") +
    " pressure=" + ctl("kern.memorystatus_vm_pressure_level", 1) + " free_pct=" + ctl("kern.memorystatus_level", 1);
}
function load() {
  len[0] = 4096; len[1] = 0;
  if ($.sysctlbyname("vm.loadavg", buf, len, $(), 0) !== 0) return "l - - -";
  var s = u64(4);
  return "l " + [0, 1, 2].map(function (i) { return (u32(i) / s).toFixed(2); }).join(" ");
}
var procs = {}, starts = {};
var line = /^ *(\d+) +(\d+) +(\d+) +(\d+) +(\d+):(\d+)\.(\d+) +(\w+ +\w+ +\d+ [\d:]+ \d+) +(.*?) *$/;
function rusage(pid) {                  // own processes only; null otherwise
  if ($.proc_pid_rusage(pid, 6, buf) !== 0) return null;
  var f = 100 / tb;
  return { cpu: (u64(4) + u64(6)) * f, kid: (u64(24) + u64(26)) * f, p: (u64(PT) + u64(PT + 2)) * f, rss: Math.round(u64(18) / 1024) };
}
var PT = 76;                            // rusage_info_v6.ri_user_ptime, in 32-bit words
function sample(first) {
  var now = Math.round($.clock_gettime_nsec_np(4) / 1e7);
  out.push("S " + seq + " " + now);
  cpus().forEach(function (a, i) { out.push("c " + [i, a[0], a[3], a[1], a[2], 0, 0, 0, 0].join(" ")); });
  out.push(mem()); out.push(load());
  var active = [], psout = sh("ps -axo pid=,ppid=,uid=,rss=,time=,lstart=,ucomm=");
  psout.split("\n").forEach(function (l) {
    var a = line.exec(l); if (!a) return;
    var pid = a[1], t = (+a[5] * 60 + +a[6]) * 100 + +a[7], key = a[2] + a[8] + a[9];
    var q = procs[pid];
    if (!q || q.start !== a[8]) q = procs[pid] = { start: a[8], t: 0, cpu: 0, kid: 0, p: 0, own: +a[3] === uid };
    q.seq = seq;
    if (q.key !== key) {
      q.key = key;
      var s = starts[a[8]]; if (s === undefined) s = starts[a[8]] = Math.round(Date.parse(a[8].replace(/^\w+ /, "")) / 1000);
      out.push("N " + pid + " " + a[2] + " " + s + " " + a[3] + " - " + enc(a[9]));
    }
    var d = t - q.t; q.t = t;
    if (first ? !q.own : d <= 0) return;
    var r = q.own ? rusage(+pid) : null;
    if (r) {
      var c = Math.round(r.cpu - q.cpu), k = Math.round(r.kid - q.kid), pc = Math.min(c, Math.round(r.p - q.p));
      q.cpu = r.cpu; q.kid = r.kid; q.p = r.p;
      if (first || (c <= 0 && k <= 0)) return;
      active.push("p " + [pid, c, k, r.rss, hybrid ? "P:" + pc + ",E:" + (c - pc) : "P:" + c].join(" "));
    } else if (!first) active.push("p " + [pid, d, 0, a[4], "?:" + d].join(" "));
  });
  out = out.concat(active);
  for (var pid in procs) if (procs[pid].seq !== seq) { out.push("X " + pid); delete procs[pid]; }
  out.push("E " + seq);
  flush(); seq++;
}
function wait() {
  if (when !== "tick") { $.usleep(Math.round(when * 1e6)); return true; }
  while (true) { if ($.read(0, buf, 1) <= 0) return false; if ((buf[0] & 255) === 10) return true; }
}
len[0] = 4096; len[1] = 0;
var boot = $.sysctlbyname("kern.boottime", buf, len, $(), 0) === 0 ? u64(0) : "-";
out.push(["H 1 darwin", when, 100, page, enc(E("HUSH_ARCH")), E("HUSH_PID"), boot, enc(E("HUSH_NODE"))].join(" "));
var hybrid = false, ks = {};
for (var k in kinds) ks[kinds[k]] = 1;
hybrid = Object.keys(ks).length > 1;
for (var i = 0, n = ctl("hw.logicalcpu_max", 1); i < n; i++)
  out.push(["C", i, 1, hybrid ? kinds[i] || "-" : "-", i, clusterOf(i), 0, "-", "-"].join(" "));
sample(true);
while (count === 0 || seq < count) { if (!wait()) break; sample(false); }
$._exit(0);
'
}

# One line on purpose: bash reads stdin line by line, so anything after this line
# would stay in the pipe and be taken for the first tick.
main "$@"; exit
