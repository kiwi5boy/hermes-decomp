# One large decompile at a time, across worktrees and agents.
#
# Source this file, then wrap a large run in large_lock_acquire / large_lock_release.
# Discord takes ~50 minutes and up to 12 GB, Expensify ~15 minutes; two at once
# starve each other of memory, so every script that decompiles a large bundle
# takes this lock first.
#
# The lock is a directory, made atomically by mkdir: ${HD_LARGE_LOCK}, by default
# large.lock in the snapshot root (see snapshot.sh). Its `owner` file says who
# holds it and since when. A holder that died leaves it behind: check `owner`,
# and remove the directory by hand only when that run is gone.
#
# Reentrant: the holder exports HD_LARGE_LOCK_HELD=1, so a script it calls (say
# output_ratchets.sh under snapshot.sh) does not wait on its own lock. A hand
# run that holds the lock some other way should set HD_LARGE_LOCK_HELD=1 too.

large_lock_root() {
  local common
  common="$(git -C "${ROOT:-.}" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || common=
  if [ -n "${HD_SNAPSHOT_ROOT:-}" ]; then
    printf '%s\n' "$HD_SNAPSHOT_ROOT"
  elif [ -n "$common" ]; then
    # The main checkout's .git -> its parent's parent: beside the checkout, outside every worktree.
    printf '%s/hd-snapshots\n' "$(dirname "$(dirname "$common")")"
  else
    printf '%s/hd-snapshots\n' "${TMPDIR:-/tmp}"
  fi
}

large_lock_path() {
  printf '%s\n' "${HD_LARGE_LOCK:-$(large_lock_root)/large.lock}"
}

# large_lock_acquire <owner text>: wait for the lock, then hold it.
large_lock_acquire() {
  if [ "${HD_LARGE_LOCK_HELD:-0}" = 1 ]; then return 0; fi
  local lock said=0
  lock="$(large_lock_path)"
  mkdir -p "$(dirname "$lock")"
  until mkdir "$lock" 2>/dev/null; do
    if [ "$said" -eq 0 ]; then
      printf 'waiting for %s (held by: %s)\n' "$lock" "$(cat "$lock/owner" 2>/dev/null || echo '?')" >&2
      said=1
    fi
    sleep 60
  done
  printf '%s, since %s, pid %s\n' "${1:-?}" "$(date '+%F %T')" "$$" > "$lock/owner"
  export HD_LARGE_LOCK_HELD=1
  LARGE_LOCK_MINE=1
}

# large_lock_release: give it back, if this shell took it.
large_lock_release() {
  if [ "${LARGE_LOCK_MINE:-0}" = 1 ]; then
    local lock
    lock="$(large_lock_path)"
    rm -rf "${lock:?}"
    LARGE_LOCK_MINE=0
    export HD_LARGE_LOCK_HELD=0
  fi
}
