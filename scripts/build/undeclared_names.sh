#!/usr/bin/env bash
# The per-name ratchet on undeclared references: which names each module reads
# that nothing declares, against a committed list per bundle
# (scripts/build/undeclared/<label>.tsv, `module<TAB>name<TAB>count`).
#
# A total hides trades: a fix that removes ten broken names and breaks three new
# ones lowers the count and passes. This fails on any (module, name) pair the
# list does not have, and on any pair whose count rose, so each new broken
# reference is named the run it appears.
#
# Usage:
#   bash scripts/build/undeclared_names.sh check  <label> <pairs.tsv>
#       compare a run against the list. Exit 1 on new or more. Called by
#       output_ratchets.sh, which keeps each run's pairs in
#       target/ratchets/<label>.undeclared.tsv.
#   bash scripts/build/undeclared_names.sh lower  <label> [<pairs.tsv>]
#       a fix removed names: drop the gone pairs and lower the counts that fell.
#       Never adds or raises anything. Default <pairs.tsv>: the last ratchet run's.
#   bash scripts/build/undeclared_names.sh accept <label> <module> <name> [<module> <name> ...]
#       a new or higher pair is deliberate (say why in the commit): take its count
#       from the last run. Module is the Metro id, or `orphan` / `prelude`.
#   bash scripts/build/undeclared_names.sh init   <label> [<pairs.tsv>]
#       write the list wholesale from a run: a new bundle, or a list rebuilt after
#       the decompiler changed how it names modules. Say why in the commit.
#
# The pairs come from `node scripts/measure/undeclared.mjs out.js --per-module
# --module-dump pairs.tsv` (see there for how a module is keyed).
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DIR="$ROOT/scripts/build/undeclared"

cmd="${1:-}"
label="${2:-}"
[ -n "$cmd" ] && [ -n "$label" ] || { sed -n '2,30p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }
base="$DIR/$label.tsv"
last="$ROOT/target/ratchets/$label.undeclared.tsv"

csort() { LC_ALL=C sort -t $'\t' -k1,1 -k2,2 "$@"; }

case "$cmd" in
  check)
    run="${3:?pairs.tsv}"
    if [ ! -f "$base" ]; then
      printf '     names: no list for %s yet; start one with: bash scripts/build/undeclared_names.sh init %s %s\n' "$label" "$label" "$run"
      exit 0
    fi
    # NEW / MORE fail; GONE / FEWER are reported so the list can be lowered.
    awk -F'\t' -v OFS='\t' '
      NR == FNR { b[$1 "\t" $2] = $3; next }
      { k = $1 "\t" $2
        if (!(k in b)) { new++; nl[new] = $1 " " $2 " (" $3 ")" }
        else {
          if ($3 > b[k]) { more++; ml[more] = $1 " " $2 " (" b[k] " -> " $3 ")" }
          else if ($3 < b[k]) fewer++
          delete b[k]
        }
      }
      END {
        for (k in b) gone++
        printf "     names: %d new, %d more, %d fewer, %d gone\n", new, more, fewer, gone
        for (i = 1; i <= new; i++) print "     NEW  " nl[i]
        for (i = 1; i <= more; i++) print "     MORE " ml[i]
        if (fewer + gone > 0) print "     lower the list: bash scripts/build/undeclared_names.sh lower " LABEL
        if (new + more > 0) { print "     each is a reference nothing declares; if deliberate: bash scripts/build/undeclared_names.sh accept " LABEL " <module> <name>"; exit 1 }
      }' LABEL="$label" "$base" "$run"
    ;;
  lower)
    run="${3:-$last}"
    [ -f "$base" ] || { echo "no list $base" >&2; exit 1; }
    [ -f "$run" ] || { echo "no run $run (run the ratchet first)" >&2; exit 1; }
    tmp="$(mktemp)"
    awk -F'\t' -v OFS='\t' 'NR == FNR { r[$1 "\t" $2] = $3; next }
      ($1 "\t" $2) in r { c = r[$1 "\t" $2]; print $1, $2, (c < $3 ? c : $3) }' "$run" "$base" | csort > "$tmp"
    printf 'lowered %s: %d -> %d pairs\n' "$label" "$(wc -l < "$base")" "$(wc -l < "$tmp")"
    mv "$tmp" "$base"
    ;;
  accept)
    shift 2
    [ $# -ge 2 ] && [ $(( $# % 2 )) -eq 0 ] || { echo "accept wants <module> <name> pairs" >&2; exit 2; }
    [ -f "$last" ] || { echo "no run $last (run the ratchet first)" >&2; exit 1; }
    touch "$base"
    tmp="$(mktemp)"
    cp "$base" "$tmp"
    while [ $# -ge 2 ]; do
      m="$1"; n="$2"; shift 2
      c="$(awk -F'\t' -v m="$m" -v n="$n" '$1 == m && $2 == n { print $3 }' "$last")"
      [ -n "$c" ] || { echo "the last run of $label has no $m $n" >&2; rm -f "$tmp"; exit 1; }
      awk -F'\t' -v OFS='\t' -v m="$m" -v n="$n" '!($1 == m && $2 == n)' "$tmp" > "$tmp.2"
      printf '%s\t%s\t%s\n' "$m" "$n" "$c" >> "$tmp.2"
      mv "$tmp.2" "$tmp"
      printf 'accepted %s: module %s, %s x%s\n' "$label" "$m" "$n" "$c"
    done
    csort "$tmp" > "$base"
    rm -f "$tmp"
    ;;
  init)
    run="${3:-$last}"
    [ -f "$run" ] || { echo "no run $run" >&2; exit 1; }
    mkdir -p "$DIR"
    csort "$run" > "$base"
    printf 'wrote %s: %d pairs, %d references\n' "$base" "$(wc -l < "$base")" "$(awk -F'\t' '{ s += $3 } END { print s + 0 }' "$base")"
    ;;
  *)
    echo "unknown command $cmd (check, lower, accept, init)" >&2
    exit 2
    ;;
esac
