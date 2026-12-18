#!/usr/bin/env bash
# Make a git worktree for one agent, with the local state a fresh checkout lacks.
#
# Two agents in one checkout share uncommitted files, one cargo lock and one
# release binary, so a gate run judges a mix of both. A worktree each fixes all
# three; this script makes one that can run the gates straight away.
#
# Usage: bash scripts/dev/new_worktree.sh <name> [<base ref>]
#   Creates <wt root>/<name> on branch wip/<name>, from <base ref> (default: the
#   main checkout's HEAD). If wip/<name> exists it is checked out instead.
#   <wt root> is HD_WORKTREE_ROOT, else a `wt` folder beside the main checkout.
#
# What a fresh worktree lacks, and this copies from the main checkout:
#   examples/react-native/v*/      the compiled round trip corpus (gitignored; the
#                                  round trip fails without it)
#   scripts/measure/node_modules/  what the output ratchets run on (gitignored)
#   .claude/settings*.json         this project's Claude Code hooks (gitignored);
#                                  if the main checkout has none, the tracked
#                                  template scripts/dev/claude-settings.json
#
# Builds: each worktree has its own target/ (expect tens of GB once the release
# gates have run). <wt root>/.cargo/config.toml sets sccache as the rustc
# wrapper when sccache is installed, so dependencies compile once for every
# worktree. It sits above the worktrees, not in the repo, so the main checkout's
# builds are untouched: changing a target dir's wrapper rebuilds all of it.
#
# Remove one with: git worktree remove <path> (its target/ goes with it).
set -euo pipefail

name="${1:-}"
if [ -z "$name" ]; then
  sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'
  exit 2
fi
case "$name" in *[!A-Za-z0-9._-]*) echo "new_worktree: name may hold letters, digits, . _ - only" >&2; exit 2 ;; esac

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
common="$(git -C "$here" rev-parse --path-format=absolute --git-common-dir)"
main="$(dirname "$common")"
root="${HD_WORKTREE_ROOT:-$(dirname "$main")/wt}"
dest="$root/$name"
branch="wip/$name"
base="${2:-$(git -C "$main" rev-parse HEAD)}"

[ -e "$dest" ] && { echo "new_worktree: $dest already exists" >&2; exit 1; }
mkdir -p "$root"

# sccache for every worktree under $root, and only for them.
if command -v sccache >/dev/null 2>&1 && [ ! -f "$root/.cargo/config.toml" ]; then
  mkdir -p "$root/.cargo"
  cat > "$root/.cargo/config.toml" <<'EOF'
# Written by hermes-decomp's scripts/dev/new_worktree.sh. Cargo reads config from
# the directory it runs in and every parent, so this applies to the worktrees
# below and not to the main checkout. Dependencies compile once for all of them.
[build]
rustc-wrapper = "sccache"
EOF
  echo "wrote $root/.cargo/config.toml (sccache as rustc wrapper)"
elif ! command -v sccache >/dev/null 2>&1; then
  echo "note: sccache not on PATH; each worktree builds everything itself (winget install Mozilla.sccache)"
fi

if git -C "$main" show-ref --verify --quiet "refs/heads/$branch"; then
  git -C "$main" worktree add "$dest" "$branch"
else
  git -C "$main" worktree add -b "$branch" "$dest" "$base"
fi

# The gitignored local state.
copied=()
for vdir in "$main"/examples/react-native/v*/; do
  [ -d "$vdir" ] || continue
  cp -r "${vdir%/}" "$dest/examples/react-native/"
  copied+=("examples/react-native/$(basename "$vdir")")
done
if [ -d "$main/scripts/measure/node_modules" ]; then
  cp -r "$main/scripts/measure/node_modules" "$dest/scripts/measure/"
  copied+=("scripts/measure/node_modules")
fi
mkdir -p "$dest/.claude"
if compgen -G "$main/.claude/settings*.json" >/dev/null; then
  cp "$main"/.claude/settings*.json "$dest/.claude/"
  copied+=(".claude/settings*.json")
elif [ -f "$dest/scripts/dev/claude-settings.json" ]; then
  cp "$dest/scripts/dev/claude-settings.json" "$dest/.claude/settings.json"
  copied+=(".claude/settings.json (from the template)")
fi

echo
echo "worktree  $dest"
echo "branch    $branch"
if [ ${#copied[@]} -gt 0 ]; then
  printf 'copied    %s\n' "${copied[@]}"
fi
[ -d "$dest/examples/react-native/v96" ] || echo "warning: no corpus copied; the round trip gate will fail (fetch_hermesc.sh, then build_corpus.sh)"
echo
echo "start an agent there:  cd \"$dest\" && claude"
