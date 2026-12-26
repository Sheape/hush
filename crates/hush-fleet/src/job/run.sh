# Runs one command and ends its whole process tree when stdin closes, whether hush
# cancelled, went away, or lost the connection. Defined before this text:
#   name    workspace below ~/.cache/hush/work, empty to run in place
#   folder  where to run: in the workspace's tree, or a full path without a workspace
#   unit    label of the process tree, and its name for systemd
#   cores   list for taskset, or empty
#   hush_env    exports the job's variables
#   "$@"    the command
#
# Prints `waiting` and `locked` lines, or `failed WHY`. Starts the command when it reads
# `run`; every other line only says that the client is still there.

fail() { echo "failed $*"; exit 1; }

lock() {
  if command -v flock >/dev/null; then
    case $1 in try) flock -n "$2" ;; *) flock "$2" ;; esac
  elif command -v lockf >/dev/null; then
    case $1 in try) lockf -s -t 0 "$2" ;; *) lockf -s "$2" ;; esac
  else
    fail "this machine has neither flock nor lockf"
  fi
}

# Process ids of the running command and everything it started.
members() {
  case $how in
  systemd)
    group=$(systemctl --user show --property=ControlGroup --value -- "$unit")
    [ -z "$group" ] || cat "/sys/fs/cgroup$group/cgroup.procs" ;;
  mark)
    grep -ls "HUSH_SCOPE=$unit" /proc/[0-9]*/environ | cut -d / -f 3 ;;
  ps)
    # Children of members, and whoever is in a process group a member was ever in.
    ps -A -o pid=,ppid=,pgid= | awk -v root="$(cat "$state/pid")" -v file="$state/groups" '
      BEGIN { while ((getline g < file) > 0) known[g]; close(file); known[root] }
      { parent[$1] = $2; group[$1] = $3 }
      END {
        do {
          more = 0
          for (p in parent) if (!(p in tree) && (p == root || parent[p] in tree || group[p] in known)) {
            tree[p]; known[group[p]]; more = 1
          }
        } while (more)
        for (p in tree) print p
        for (g in known) print g > file
      }' ;;
  esac 2>/dev/null
}

# TERM, then KILL for what is left after two seconds.
end_tree() {
  tell=TERM until=$(($(date +%s) + 2))
  while pids=$(members) && [ -n "$pids" ]; do
    [ -z "$tell" ] || kill -$tell $pids 2>/dev/null
    now=$(date +%s)
    if [ $now -gt $((until + 5)) ]; then return
    elif [ $now -gt $until ]; then tell=KILL
    else tell=
    fi
    sleep 0.1
  done
}

run() {
  [ -z "$cores" ] || set -- taskset -c "$cores" "$@"
  # In the scope before it looks for `stop`, so ending the scope cannot miss it.
  set -- sh -c '[ -e "$1" ] && exit 143; shift; exec "$@"' sh "$state/stop" "$@"
  # A shell makes what it starts with `&` ignore ^C, and so everything below that, unless
  # `set -m` is on.
  if env --default-signal=INT,QUIT true 2>/dev/null; then
    set -- env --default-signal=INT,QUIT "$@"
  fi
  case $how in
  systemd) set -- $systemd --description=hush -u "$unit" -- "$@" ;;
  mark) set -- env "HUSH_SCOPE=$unit" "$@" ;;
  ps) set -m ;;
  esac
  ( exec 2>&1; hush_env; exec "$@" ) &
  echo $! > "$state/pid"
  wait $!
  code=$?
  # Its pid can now go to somebody else. Its process group cannot while it has members.
  echo $! >> "$state/groups"; : > "$state/pid"
  # What it left in the background would keep running unseen, and hold the output open.
  end_tree
  : > "$state/over"
  hush_end $code
}

how=ps job= watch=
state=$(mktemp -d) || fail "cannot make a temporary folder"
# The parent of a command's process is this subshell, which `$$` does not name.
self=$(sh -c 'echo $PPID')

if [ "$(uname -s)" = Linux ]; then
  how=mark
  systemd="systemd-run --user --scope --quiet --collect --slice=hush.slice"
  # Newer versions replace `${X}` in arguments unless told not to.
  if $systemd --expand-environment=no -- true; then
    systemd="$systemd --expand-environment=no" how=systemd
  elif $systemd -- true; then
    how=systemd
  fi </dev/null >/dev/null 2>&1
  [ -z "$cores" ] || command -v taskset >/dev/null || { cores=; echo unbound; }
else
  cores=
  set -m
fi

if [ -n "$name" ]; then
  all=$HOME/.cache/hush/work
  mkdir -p "$HOME/.cache/hush" && mkdir -p -m 700 "$all" &&
    mkdir -p "$all/$name/tree" && cd "$all/$name" || fail "cannot make $all/$name"
  exec 9>> lock
  lock try 9 || { echo waiting; lock wait 9; } || fail "cannot lock $all/$name"
  folder=$all/$name/tree/$folder

  # A dead link closes stdin only after many minutes. Silence for two minutes is the end.
  : > "$state/seen"
  (
    while sleep 20; do
      [ -z "$(find "$state/seen" -mmin -2)" ] || continue
      : > "$state/stop"; end_tree
      kill -KILL "$self"
      rm -rf "$state"; exit
    done
  ) </dev/null >/dev/null 2>&1 9>&- &
  watch=$!

  # Copies nobody used for two weeks go, build cache and all.
  touch .
  find "$all" -mindepth 1 -maxdepth 1 -mtime +14 | while read -r old; do
    ( exec 8>> "$old/lock" && lock try 8 && rm -rf "$old" ) 2>/dev/null
  done
fi

echo locked

while read -r line; do
  : > "$state/seen"
  if [ "$line" = run ] && [ -z "$job" ]; then
    # What this shell itself says about jobs and signals is not the command's output.
    { cd "$folder" 2>&1 && run "$@" || hush_end 1; } </dev/null 2>/dev/null 9>&- &
    job=$!
  fi
done
: > "$state/stop"
[ -z "$job" ] || { [ -e "$state/over" ] || end_tree; wait "$job"; }
[ -z "$watch" ] || kill "$watch"
rm -rf "$state"
