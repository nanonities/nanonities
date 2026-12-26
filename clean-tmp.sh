#!/usr/bin/env bash
# Removes cargo's build folders left in /tmp, which cargo can make again: the
# user's own, with cargo's marker, not written for a day and used by no running
# program. Nothing else there is touched. build.sh runs it first.
# clean-tmp.sh [folder] looks there instead.
set -uo pipefail
where=$(readlink -f "${1:-/tmp}") || exit 0
me=$(id -u)

# Whether a program of the user's has it open, runs from it or stands in it.
used() {
  local p link
  for p in /proc/[0-9]*; do
    [ -O "$p" ] || continue
    while IFS= read -r link; do
      case "$link" in "$1" | "$1"/*) return 0 ;; esac
    done < <(readlink "$p/cwd" "$p/exe" "$p"/fd/* 2>/dev/null)
    grep -qsF " $1/" "$p/maps" && return 0
  done
  return 1
}

while IFS= read -r -d '' tag; do
  dir=${tag%/*}
  [ "$dir" != "$where" ] && [ -O "$dir" ] || continue
  grep -qs 'created by cargo' "$tag" || continue
  # What cannot be read whole is left alone.
  new=$(find "$dir" \( -mmin -1440 -o -cmin -1440 \) -print -quit 2>&1) || continue
  [ -z "$new" ] || continue
  if used "$dir"; then continue; fi
  size=$(du -xsh "$dir" 2>/dev/null | cut -f1)
  if rm -rf --one-file-system -- "$dir"; then echo "removed $dir ($size)"; fi
done < <(find "$where" -xdev -type f -user "$me" -name CACHEDIR.TAG -print0 2>/dev/null)
exit 0
