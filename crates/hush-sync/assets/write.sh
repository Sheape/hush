# Replaces what is at P. Prints done, changed (P was not as expected, nothing was done), or
# an error on stderr.
# Set before: P, STATE, BACKUP, KEEP, OLD and NEW (none, file, dir or link), and the
# functions old and new, printing the content: a file's bytes, a tar or a link's text.
set -eu
[ -d "$STATE" ] || mkdir -p -m 700 "$STATE"
if command -v flock >/dev/null; then
  exec 9>"$STATE/lock"
  flock -w 20 9 || { echo "another sync is running" >&2; exit 1; }
fi

same() {
  case $OLD in
    none) [ ! -e "$P" ] && [ ! -L "$P" ] ;;
    file) [ ! -L "$P" ] && [ -f "$P" ] && old | cmp -s - "$P" ;;
    dir) [ ! -L "$P" ] && [ -d "$P" ] ;;
    link) [ -L "$P" ] && [ "$(readlink "$P")" = "$(old)" ] ;;
  esac
}
changed() { echo changed; exit 0; }
same || changed

dir=$(dirname "$P")
mkdir -p "$dir"
stage=$dir/.hush-stage-$(basename "$P")
rm -rf "$stage"
trap 'rm -rf "$stage"' EXIT
case $NEW in
  file)
    (umask 077 && : >"$stage")
    new | dd of="$stage" conv=fsync,notrunc 2>/dev/null || { new >"$stage"; sync; }
    new | cmp -s - "$stage" || { echo "could not write $stage" >&2; exit 1; }
    if [ $OLD = file ]; then
      chmod "$(stat -c %a "$P" 2>/dev/null || stat -f %Lp "$P")" "$stage"
    fi
    ;;
  dir) mkdir "$stage"; new | tar xf - -C "$stage"; sync ;;
  link) ln -s "$(new)" "$stage" ;;
esac

if [ $OLD != none ]; then
  (umask 077 && mkdir -p "$(dirname "$BACKUP")")
  # One sync can change a file more than once. The first copy is the user's.
  if [ $OLD = file ] && [ ! -e "$BACKUP" ]; then cp "$P" "$BACKUP"; chmod 600 "$BACKUP"; fi
  ls "$STATE/backups" | grep -E '^[0-9]+$' | sort -rn | tail -n +$((KEEP + 1)) |
    while read -r n; do rm -rf "$STATE/backups/$n"; done
  same || changed
fi
case $OLD:$NEW in
  none:file) ln "$stage" "$P" 2>/dev/null || changed ;;
  file:file) mv -f "$stage" "$P" ;;
  file:none) rm -f "$P" ;;
  *)
    # mv into place would follow a link, or go into a folder.
    if [ $OLD != none ]; then
      if [ -e "$BACKUP" ] || [ -L "$BACKUP" ]; then rm -rf "$P"; else mv "$P" "$BACKUP"; fi
    fi
    [ $NEW = none ] || mv "$stage" "$P"
    ;;
esac
echo done
