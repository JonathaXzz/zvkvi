#!/usr/bin/env bash
# Lists the LARP_* switches the source reads, with what the source says about
# each, so a repro can turn off or isolate the part of the layer a bug is in.
# Read from the code each time, so it is never out of date.
#
#   bash switches.sh                  every switch, one line each
#   bash switches.sh rt ray bvh       switches whose name, file or comment matches any word
#   bash switches.sh -v LARP_RT       one switch in full: every mention and the comments above its reads
#
# Output, per switch:  NAME  file:line  the nearest comment about it
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"

src=('crates/*.rs' 'apps/*.rs' 'launcher/src-tauri/*.rs')

if [[ "${1:-}" == "-v" ]]; then
  shift
  for name in "$@"; do
    echo "== $name: every mention"
    git grep -nE "\"$name\"|\`$name[\`= ]" -- "${src[@]}" README.md | head -60 || true
    echo
    git grep -nE "\"$name\"" -- 'crates/*.rs' 'apps/*.rs' | grep -v 'manifest.rs' | head -6 |
      while IFS=: read -r file line _; do
        start=$(( line > 30 ? line - 30 : 1 ))
        echo "-- comments above $file:$line"
        # The comment lines just above the read (its function's doc comment included).
        sed -n "${start},$(( line - 1 ))p" "$file" | grep -E '^[[:space:]]*//' || true
        sed -n "${line}p" "$file"
      done
    echo
  done
  exit 0
fi

# A word matches at the start of a word of the name (split at `_`), the file
# or the comment: `rt` finds LARP_RT and LARP_RT_FAST_TRACE, not "start".
words=$(IFS='|'; echo "$*" | tr '_' ' ')

# The first place that reads each switch, preferring a real read over the
# cache manifest's list of names and over tests.
git grep -nE '"LARP_[A-Z0-9_]+"' -- "${src[@]}" | awk '
  {
    split($0, f, ":"); file = f[1]; line = f[2]
    text = substr($0, length(file) + length(line) + 3)
    weak = (file ~ /manifest\.rs|process\.rs/ || text ~ /assert/)
    while (match(text, /"LARP_[A-Z0-9_]+"/)) {
      name = substr(text, RSTART + 1, RLENGTH - 2)
      text = substr(text, RSTART + RLENGTH)
      if (!(name in where) || (isweak[name] && !weak)) { where[name] = file ":" line; isweak[name] = weak }
    }
  }
  END { for (n in where) print n "\t" where[n] }
' | sort | while IFS=$'\t' read -r name site; do
  file=${site%:*}; line=${site##*:}
  start=$(( line > 12 ? line - 12 : 1 ))
  note=$(sed -n "${start},${line}p" "$file" | grep -E '^[[:space:]]*//' | tail -1 |
    sed -E 's#^[[:space:]]*//[/!]?[[:space:]]*##' || true)
  if [[ -z "$note" ]]; then
    note=$(git grep -hE "^[[:space:]]*//.*\`$name[\`=]" -- 'crates/*.rs' 'apps/*.rs' | head -1 |
      sed -E 's#^[[:space:]]*//[/!]?[[:space:]]*##' || true)
  fi
  if [[ -z "$words" ]] || grep -qiE "(^|[^a-z0-9])($words)" <<<"$(tr '_/.' '   ' <<<"$name $file $note")"; then
    printf '%-34s %-50s %s\n' "$name" "$site" "${note:0:160}"
  fi
done
