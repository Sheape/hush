# file, servers and tree each print one line about a path:
#   KIND <tab> LINK <tab> REAL <tab> CONTENT
# KIND is - (nothing there), f, d, t or ! (unreadable). LINK is the link's text if the path
# is one, REAL the path behind all links. All but KIND are base64.
export COPYFILE_DISABLE=1
b64() { base64 | tr -d '\n'; }
look() {
  link=
  [ ! -L "$1" ] || link=$(readlink "$1")
  real=$1
  n=0
  while [ -L "$real" ] && [ $n -lt 40 ]; do
    to=$(readlink "$real")
    case $to in /*) real=$to ;; *) real=$(dirname "$real")/$to ;; esac
    n=$((n + 1))
  done
  dir=$real
  rest=
  while [ ! -d "$dir" ]; do
    rest=/$(basename "$dir")$rest
    dir=$(dirname "$dir")
  done
  dir=$(cd "$dir" && pwd -P)
  real=${dir%/}$rest
  head=$(printf %s "$link" | b64)$(printf '\t')$(printf %s "$real" | b64)$(printf '\t')
}
file() {
  look "$1"
  if [ -f "$real" ]; then
    if [ -r "$real" ]; then printf 'f\t%s' "$head"; b64 <"$real"; echo
    else printf '!\t%s\n' "$head"; fi
  elif [ -d "$real" ]; then printf 'd\t%s\n' "$head"
  else printf -- '-\t%s\n' "$head"; fi
}
# Only the servers leave the machine: the rest of this file is the user's account. Claude
# Code always indents it alike, which makes the servers easy to cut out.
servers() {
  look "$1"
  if [ ! -f "$real" ]; then printf -- '-\t%s\n' "$head"
  elif [ -r "$real" ] && case $(head -n 2 "$real") in '{
  "'*) ;; {}) ;; *) false ;; esac; then
    printf 'f\t%s' "$head"
    sed -n -e '/^  "mcpServers": {$/,/^  }/p' -e '/^  "mcpServers": {}/p' "$real" | b64
    echo
  else printf '!\t%s\n' "$head"; fi
}
tree() {
  look "$1"
  if [ ! -d "$real" ]; then printf -- '-\t%s\n' "$head"
  elif [ "$(du -sk "$real" | cut -f 1)" -gt 40960 ]; then printf '!\t%s\n' "$head"
  else printf 't\t%s' "$head"; tar cf - -C "$real" . 2>/dev/null | b64; echo; fi
}
