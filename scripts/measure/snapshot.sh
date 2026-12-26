#!/usr/bin/env bash
# One baseline per merge: decompile every ratchet bundle with this checkout's
# release build and keep what each produced, under one directory per commit, so
# every branch compares against the same, current numbers.
#
# Usage: bash scripts/measure/snapshot.sh <name> [--only L1,L2] [--allow-dirty]
#   <name>     what this snapshot is the latest of, e.g. feat-s3. Run it after
#              each merge to that branch; compare_snapshot.sh compares against it.
#   --only     just these bundles (labels in scripts/build/output_baseline.tsv);
#              the snapshot then holds only those. Default: all of them, the
#              large ones included (about 15 min in all, Discord ~6 min).
#   --allow-dirty  snapshot a tree with uncommitted changes (the directory is
#              then <commit>-dirty, and never what <name> points to).
#
# Layout: $HD_SNAPSHOT_ROOT (default: hd-snapshots beside the main checkout,
# e.g. C:/src/hd-snapshots, outside every worktree):
#   <commit12>/meta.txt              commit, branch, date, bundles, binary
#   <commit12>/<label>/out.js        the output
#   <commit12>/<label>/bad.tsv       variables that print undeclared or as another (module, variable, count, names)
#   <commit12>/<label>/pairs.tsv     undeclared names per module (module, name, count)
#   <commit12>/<label>/wrong.tsv     names that print as another variable (module, name, kind, count)
#   <commit12>/<label>/census.tsv    B2 copies called: the total, then per original
#   <commit12>/<label>/planb.log     the planb debug log it came from
#   <commit12>/<label>/ratchet.txt   the ratchet line(s)
#   <name>.latest                    the directory name of <name>'s latest snapshot
# A snapshot of all bundles takes about 400 MB; the oldest beyond
# HD_SNAPSHOT_KEEP (default 6) that no .latest names are removed.
#
# Large bundles take the large-run lock (large_lock.sh), held for the whole run.
# Builds the release binary first (cargo build --release -p hbc-decomp-cli).
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
MEASURE="$ROOT/scripts/measure"
. "$MEASURE/large_lock.sh"

name=
ONLY=
DIRTY_OK=0
while [ $# -gt 0 ]; do
  case "$1" in
    --only) ONLY="$2"; shift ;;
    --only=*) ONLY="${1#--only=}" ;;
    --allow-dirty) DIRTY_OK=1 ;;
    -*) echo "unknown option $1" >&2; exit 2 ;;
    *) name="$1" ;;
  esac
  shift
done
[ -n "$name" ] || { sed -n '2,30p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }

SNAP="$(large_lock_root)"
commit="$(git -C "$ROOT" rev-parse --short=12 HEAD)"
dirty=
if [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]; then
  [ "$DIRTY_OK" -eq 1 ] || { echo "the tree has uncommitted changes; commit, or pass --allow-dirty" >&2; exit 1; }
  dirty=-dirty
fi
dir="$SNAP/$commit$dirty"
mkdir -p "$dir"

( cd "$ROOT" && cargo build --release -p hbc-decomp-cli ) >/dev/null 2>&1 \
  || { echo "release build failed" >&2; exit 1; }

# Large rows need the lock; take it once for the whole run if any will run.
need_lock=0
if [ -z "$ONLY" ]; then need_lock=1
else
  while IFS=$'\t' read -r label size _; do
    case ",$ONLY," in *",$label,"*) [ "$size" = large ] && need_lock=1 ;; esac
  done < <(grep -v '^#' "$ROOT/scripts/build/output_baseline.tsv")
fi
if [ "$need_lock" -eq 1 ]; then
  large_lock_acquire "snapshot $name $commit$dirty ($ROOT)"
  trap 'large_lock_release' EXIT
fi

start=$(date +%s)
{
  printf 'commit\t%s%s\n' "$(git -C "$ROOT" rev-parse HEAD)" "$dirty"
  printf 'branch\t%s\n' "$(git -C "$ROOT" rev-parse --abbrev-ref HEAD)"
  printf 'name\t%s\n' "$name"
  printf 'date\t%s\n' "$(date '+%F %T')"
  printf 'bundles\t%s\n' "${ONLY:-all}"
} > "$dir/meta.txt"

# One bundle at a time: the large ones would not fit side by side anyway.
RATCHET_KEEP="$dir" bash "$ROOT/scripts/build/output_ratchets.sh" --jobs 1 \
  ${ONLY:+--only "$ONLY"} $([ -z "$ONLY" ] && echo --bundles) | tee "$dir/ratchets.txt"
status=${PIPESTATUS[0]}
printf 'took\t%ss\nratchets\t%s\n' "$(( $(date +%s) - start ))" "$([ "$status" -eq 0 ] && echo pass || echo FAIL)" >> "$dir/meta.txt"

if [ -z "$dirty" ]; then
  printf '%s\n' "$commit" > "$SNAP/$name.latest"
fi
printf 'snapshot %s: %s\n' "$name" "$dir"

# Prune: keep the newest HD_SNAPSHOT_KEEP, and anything a .latest names.
keep_n="${HD_SNAPSHOT_KEEP:-6}"
named="$(cat "$SNAP"/*.latest 2>/dev/null)"
ls -1dt "$SNAP"/*/ 2>/dev/null | tail -n +"$((keep_n + 1))" | while read -r old; do
  b="$(basename "$old")"
  case "$b" in large.lock|runs) continue ;; esac
  printf '%s\n' "$named" | grep -qx "$b" && continue
  rm -rf "${old:?}"
  printf 'pruned %s\n' "$b"
done
exit "$status"
