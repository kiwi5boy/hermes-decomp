#!/usr/bin/env bash
# The sample modules of one bundle (scripts/build/sample_modules.tsv): their
# undeclared names, and, given a reference output, how their text changed.
#
# Usage: bash scripts/measure/sample_check.sh <label> <out.js> [<ref.js>] [--save <dir>]
#   <label>   bundle label, as in output_baseline.tsv
#   <out.js>  a whole decompiled output of that bundle
#   <ref.js>  another output of the same bundle (say a snapshot's): each sample
#             module is diffed against its text there
#   --save    write each module's text to <dir>/<id>.js (and <id>.diff)
#
# Prints one line per module: `same`, or how many lines changed, and the
# module's undeclared names. With --save, read the .diff files for the detail.
# Reports only; the gate that fails on names is the bad-variable ratchet.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LIST="$ROOT/scripts/build/sample_modules.tsv"
label="${1:?label}"
out="${2:?out.js}"
ref=
save=
shift 2
while [ $# -gt 0 ]; do
  case "$1" in
    --save) save="$2"; shift ;;
    *) ref="$1" ;;
  esac
  shift
done

ids="$(awk -F'\t' -v l="$label" '$1 == l { print $2 }' "$LIST" | paste -sd, -)"
[ -n "$ids" ] || { echo "samples: none listed for $label"; exit 0; }

tmp="$(mktemp -d -t samples_XXXXXX)"
trap 'rm -rf "$tmp"' EXIT

# Split the wanted modules out of an output, one file per id.
extract() { # <out.js> <dir>
  mkdir -p "$2"
  awk -v ids=",$ids," -v dir="$2" '
    /^\/\/ === (Module|Orphan)/ {
      if (f) close(f); f = ""
      if (match($0, /^\/\/ === Module -?[0-9]+:/)) {
        id = substr($0, 15, RLENGTH - 15)
        if (index(ids, "," id ",")) f = dir "/" id ".js"
      }
    }
    f { print > f }' "$1"
}
extract "$out" "$tmp/new"
[ -n "$ref" ] && extract "$ref" "$tmp/ref"

IFS=',' read -ra want <<< "$ids"
for id in "${want[@]}"; do
  why="$(awk -F'\t' -v l="$label" -v i="$id" '$1 == l && $2 == i { print $3 }' "$LIST" | cut -c1-60)"
  f="$tmp/new/$id.js"
  if [ ! -f "$f" ]; then printf 'module %-6s missing from the output  (%s)\n' "$id" "$why"; continue; fi
  names="$(node "$ROOT/scripts/measure/undeclared.mjs" "$f" --per-module --dump "$tmp/$id.names" >/dev/null 2>&1; \
    awk -F'\t' 'NF >= 2 { printf "%s%s x%s", (n++ ? ", " : ""), $1, $2 }' "$tmp/$id.names" 2>/dev/null)"
  change=
  if [ -n "$ref" ]; then
    if [ ! -f "$tmp/ref/$id.js" ]; then change="not in the reference"
    elif cmp -s "$tmp/ref/$id.js" "$f"; then change=same
    else
      git -c core.autocrlf=false -c core.safecrlf=false diff --no-index -U2 "$tmp/ref/$id.js" "$f" > "$tmp/$id.diff"
      change="$(awk '/^\+[^+]/ { a++ } /^-[^-]/ { d++ } END { printf "+%d -%d lines", a, d }' "$tmp/$id.diff")"
    fi
  fi
  printf 'module %-6s %s  undeclared: %s  (%s)\n' "$id" "${change:-}" "${names:-none}" "$why"
  if [ -n "$save" ]; then
    mkdir -p "$save"
    cp "$f" "$save/$id.js"
    [ -f "$tmp/$id.diff" ] && cp "$tmp/$id.diff" "$save/$id.diff"
  fi
done
