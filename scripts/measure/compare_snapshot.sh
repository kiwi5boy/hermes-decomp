#!/usr/bin/env bash
# Compare this checkout's build against the latest snapshot of a branch: per
# bundle, the ratchet numbers, every undeclared name and every name that prints as
# another variable (wrong_variables.sh) added or removed per module,
# the B2 copies called (in all and per original), and the sample modules' text.
#
# Usage:
#   bash scripts/measure/compare_snapshot.sh [--against <name>] [--only L1,L2]
#       build this checkout, decompile the bundles (default: those the snapshot
#       holds) into $HD_SNAPSHOT_ROOT/runs/<commit>[-dirty]/, then compare.
#       <name> defaults to feat-s3 (see snapshot.sh).
#   bash scripts/measure/compare_snapshot.sh --dirs <base dir> <new dir>
#       compare two kept runs (snapshot or runs/ directories) without decompiling.
#
# Read it in this order: `NEW`/`MORE` names first (each a reference the branch
# broke), then the copies an original lost, then the ratchet lines, then the
# sample diffs. Large bundles take the large-run lock.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
MEASURE="$ROOT/scripts/measure"
. "$MEASURE/large_lock.sh"
SNAP="$(large_lock_root)"

against=feat-s3
ONLY=
base_dir=
new_dir=
while [ $# -gt 0 ]; do
  case "$1" in
    --against) against="$2"; shift ;;
    --only) ONLY="$2"; shift ;;
    --only=*) ONLY="${1#--only=}" ;;
    --dirs) base_dir="$2"; new_dir="$3"; shift 2 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
  shift
done

if [ -z "$base_dir" ]; then
  [ -f "$SNAP/$against.latest" ] || { echo "no snapshot named $against in $SNAP (run snapshot.sh $against on that branch)" >&2; exit 1; }
  base_dir="$SNAP/$(cat "$SNAP/$against.latest")"
  if [ -z "$ONLY" ]; then
    ONLY="$(cd "$base_dir" && ls -1d */ 2>/dev/null | tr -d / | paste -sd, -)"
  fi
  commit="$(git -C "$ROOT" rev-parse --short=12 HEAD)"
  [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ] && commit="$commit-dirty"
  new_dir="$SNAP/runs/$commit"
  rm -rf "${new_dir:?}"
  mkdir -p "$new_dir"
  ( cd "$ROOT" && cargo build --release -p hbc-decomp-cli ) >/dev/null 2>&1 || { echo "release build failed" >&2; exit 1; }
  printf 'base %s (%s), new %s\n' "$base_dir" "$against" "$new_dir"
  RATCHET_KEEP="$new_dir" bash "$ROOT/scripts/build/output_ratchets.sh" --jobs 1 --only "$ONLY" > "$new_dir/ratchets.txt"
fi

# Rows added, raised, lowered and gone between two row files.
compare_rows() { # <key columns> <what the total counts> <row prefix> <base rows> <new rows>
  [ -f "$4" ] && [ -f "$5" ] || return 0
  awk -F'\t' '
    function key(  i, k) { k = $2; for (i = 3; i <= K; i++) k = k " " $i; return P "module " $1 ": " k }
    FILENAME == BASE { b[key()] = $(K + 1) + 0; tb += $(K + 1); next }
    { k = key(); n = $(K + 1) + 0; tn += n
      if (!(k in b)) print "  NEW   " k " x" n
      else { if (n > b[k]) print "  MORE  " k " " b[k] " -> " n
             else if (n < b[k]) print "  fewer " k " " b[k] " -> " n
             delete b[k] } }
    END { for (k in b) print "  gone  " k " x" b[k]
          printf "  %s: %d -> %d\n", T, tb, tn }' K="$1" T="$2" P="$3" BASE="$4" "$4" "$5" \
    | LC_ALL=C sort -k1,1 -s
}

for nd in "$new_dir"/*/; do
  label="$(basename "$nd")"
  bd="$base_dir/$label"
  printf '\n=== %s\n' "$label"
  [ -d "$bd" ] || { echo "  (not in the base)"; continue; }
  # Undeclared names, and names that print as another variable, per module.
  compare_rows 2 'undeclared references' '' "$bd/pairs.tsv" "$nd/pairs.tsv"
  if [ -f "$bd/wrong.tsv" ]; then
    compare_rows 3 'wrong variables' 'wrong ' "$bd/wrong.tsv" "$nd/wrong.tsv"
  elif [ -f "$nd/wrong.tsv" ]; then
    # A snapshot older than the check: the committed list stands in.
    compare_rows 3 'wrong variables (against the committed list)' 'wrong ' \
      "$ROOT/scripts/build/wrong_variables/$label.tsv" "$nd/wrong.tsv"
  fi
  # B2 copies called.
  if [ -f "$bd/census.tsv" ] && [ -f "$nd/census.tsv" ]; then
    awk -F'\t' '
      FNR == 1 { f++ }
      $1 == "total" { if (f == 1) bt = $2 " of " $3; else nt = $2 " of " $3; next }
      $1 == "original" { k = $2; if (f == 1) b[k] = $3 "/" $4; else n[k] = $3 "/" $4 }
      END {
        printf "  copies called: %s -> %s\n", bt, nt
        for (k in n) if (!(k in b)) printf "  copies %s: new, %s\n", k, n[k]
                     else if (b[k] != n[k]) printf "  copies %s: %s -> %s\n", k, b[k], n[k]
        for (k in b) if (!(k in n)) printf "  copies %s: %s -> gone\n", k, b[k]
      }' "$bd/census.tsv" "$nd/census.tsv"
  fi
  # Ratchet lines.
  [ -f "$bd/ratchet.txt" ] && sed -n '1s/^/  base: /p' "$bd/ratchet.txt"
  [ -f "$nd/ratchet.txt" ] && sed -n '1s/^/  new:  /p' "$nd/ratchet.txt"
  # Sample modules.
  if [ -f "$bd/out.js" ] && [ -f "$nd/out.js" ]; then
    bash "$MEASURE/sample_check.sh" "$label" "$nd/out.js" "$bd/out.js" | sed 's/^/  /'
  fi
done
