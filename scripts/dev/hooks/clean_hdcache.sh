#!/usr/bin/env bash
# SessionEnd: delete the analysis caches (*.hdcache) runs leave behind.
#
# A decompile writes <input>.hdcache beside its input, ~100-450 MB for a bench
# bundle, and the round trip leaves one per corpus snippet. Nothing reads them
# across sessions, and a stale one can only mislead.
#
# Two places, deliberately narrow:
#   - this checkout ($CLAUDE_PROJECT_DIR), outside target/;
#   - the shared bench folder (HD_BENCH_DIR, default C:/apks/bench), but only
#     caches untouched for HD_CACHE_MIN_AGE minutes (default 60). Other
#     worktrees' agents use the bench too, and a fresh cache may be theirs, in use.
# SessionEnd, not Stop: Stop fires after every turn, mid-task.
set -uo pipefail

cat >/dev/null # the hook input; not needed

root="${CLAUDE_PROJECT_DIR:-}"
[ -n "$root" ] || exit 0
# C:\x\y -> C:/x/y, so find's printed paths match the -path prune below.
root="$(cygpath -m "$root" 2>/dev/null || printf '%s' "$root")"
bench="${HD_BENCH_DIR:-C:/apks/bench}"
age="${HD_CACHE_MIN_AGE:-60}"

# /usr/bin/find explicitly: on this machine a native find.exe may precede it.
FIND=/usr/bin/find
[ -x "$FIND" ] || FIND=find

n=0
while IFS= read -r -d '' f; do
  rm -f "$f" 2>/dev/null && n=$((n+1))
done < <("$FIND" "$root" -path "$root/target" -prune -o -name '*.hdcache' -type f -print0 2>/dev/null)
if [ -d "$bench" ]; then
  while IFS= read -r -d '' f; do
    rm -f "$f" 2>/dev/null && n=$((n+1))
  done < <("$FIND" "$bench" -maxdepth 1 -name '*.hdcache' -type f -mmin +"$age" -print0 2>/dev/null)
fi
[ "$n" -gt 0 ] && printf 'clean_hdcache: removed %s cache file(s)\n' "$n" >&2
exit 0
