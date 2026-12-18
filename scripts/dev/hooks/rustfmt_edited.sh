#!/usr/bin/env bash
# PostToolUse: rustfmt a .rs file Claude just wrote or edited, so the fmt gate
# (the first one gates.sh runs, and CI's Lint job) never fails on formatting.
#
# Formats with the workspace edition. Says nothing when the file was already
# formatted or does not parse yet (half of a multi-step edit; the build will say
# so). When it does reformat, it tells Claude so (additionalContext): the file on
# disk then differs from what Claude last read or wrote, and an exact-match edit
# made from memory would miss.
set -uo pipefail

input="$(cat)"
file="$(printf '%s' "$input" | jq -r '.tool_input.file_path // empty' 2>/dev/null | tr -d '\r')"
case "$file" in *.rs) ;; *) exit 0 ;; esac
[ -f "$file" ] || exit 0
command -v rustfmt >/dev/null 2>&1 || exit 0

root="${CLAUDE_PROJECT_DIR:-$(git -C "$(dirname "$file")" rev-parse --show-toplevel 2>/dev/null)}"
edition="$(sed -n 's/^edition[[:space:]]*=[[:space:]]*"\([0-9]*\)".*/\1/p' "$root/Cargo.toml" 2>/dev/null | tr -d '\r' | head -1)"

before="$(sha1sum "$file" | cut -c1-40)"
rustfmt --edition "${edition:-2021}" "$file" >/dev/null 2>&1 || exit 0
after="$(sha1sum "$file" | cut -c1-40)"

if [ "$before" != "$after" ]; then
  name="$(basename "$file")"
  jq -cn --arg msg "rustfmt reformatted $name after this edit. Read the changed region again before another exact-match edit to it." \
    '{hookSpecificOutput: {hookEventName: "PostToolUse", additionalContext: $msg}}'
fi
exit 0
