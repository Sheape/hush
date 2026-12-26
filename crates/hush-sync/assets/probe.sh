# Prints facts about this machine, one per line, fields separated by tabs. Changes nothing.
# Set before: BINS, VARS (printed) and NAMES (only whether they are set), as words.
line() { head -n 1 | tr '\t\r' '  '; }

printf 'hush\nos\t%s\n' "$(uname -s)"
for n in $VARS; do
  eval "v=\${$n-}"
  [ -z "$v" ] || printf 'var\t%s\t%s\n' "$n" "$v"
done
for n in $NAMES; do
  eval "v=\${$n:+1}"
  [ -z "$v" ] || printf 'set\t%s\n' "$n"
done
for b in $BINS; do
  p=$(command -v "$b") || continue
  case $p in /*) ;; *) continue ;; esac
  r=$(readlink -f "$p" 2>/dev/null)
  v=$("$p" --version </dev/null 2>/dev/null | line)
  # What the path alone does not tell.
  x=
  case $p:$r in
    */mise/*) x=$(mise which "$b" --plugin </dev/null 2>/dev/null | line) ;;
    */uv/tools/*)
      grep -Eq '[ {](git|path|directory|editable|url) = ' "${r%/bin/*}/uv-receipt.toml" && x=source ;;
  esac
  printf 'bin\t%s\t%s\t%s\t%s\t%s\n' "$b" "$p" "$r" "$v" "$x"
done
echo end
