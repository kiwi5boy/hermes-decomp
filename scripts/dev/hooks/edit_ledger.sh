#!/usr/bin/env bash
# Edit ledger: notice when two Claude sessions edit the same file.
#
#   edit_ledger.sh record   PostToolUse on Edit|Write|MultiEdit|NotebookEdit:
#                           note <file, session, time> in the checkout's git dir.
#   edit_ledger.sh check    PreToolUse on the same tools: if another session last
#                           edited this file, and the file still has uncommitted
#                           changes, and that was within HD_LEDGER_HOURS (default
#                           24), ask the user before this edit goes ahead.
#
# Nothing to claim by hand: the ledger is what sessions actually edited. It is
# per checkout (<git dir>/claude-edit-ledger.tsv), so it catches two agents in
# one checkout; agents in separate worktrees never share a file on disk and meet
# only at merge. Once the other session's change is committed the file is clean
# and the ledger stops mattering for it. A gitignored file (a local PLAN*.md)
# never comes clean, so it counts as in progress for the whole window.
#
# Blind spot: an edit made through the shell (sed -i, a script, cargo fmt) never
# passes these hooks, so it is not recorded.
set -uo pipefail

mode="${1:-}"
input="$(cat)"
field() { printf '%s' "$input" | jq -r "$1 // empty" 2>/dev/null | tr -d '\r'; }

session="$(field .session_id)"
file="$(field .tool_input.file_path)"
[ -n "$file" ] || file="$(field .tool_input.notebook_path)"
[ -n "$session" ] && [ -n "$file" ] || exit 0

file="$(cygpath -m "$file" 2>/dev/null || printf '%s' "$file")"
dir="$(dirname "$file")"
while [ ! -d "$dir" ] && [ "$dir" != "$(dirname "$dir")" ]; do dir="$(dirname "$dir")"; done
gitdir="$(git -C "$dir" rev-parse --absolute-git-dir 2>/dev/null | tr -d '\r')" || exit 0
[ -n "$gitdir" ] || exit 0
ledger="$gitdir/claude-edit-ledger.tsv"
key="$(printf '%s' "$file" | tr 'A-Z' 'a-z')"
now="$(date +%s)"

case "$mode" in
  record)
    printf '%s\t%s\t%s\n' "$key" "$session" "$now" >> "$ledger"
    # Keep it small: past 5000 lines, keep each file's latest entry.
    if [ "$(wc -l < "$ledger" | tr -d ' \r')" -gt 5000 ]; then
      awk -F'\t' '{last[$1]=$0} END{for (k in last) print last[k]}' "$ledger" > "$ledger.tmp" \
        && mv -f "$ledger.tmp" "$ledger"
    fi
    ;;
  check)
    [ -f "$ledger" ] || exit 0
    last="$(awk -F'\t' -v k="$key" '$1==k {s=$2; t=$3} END {if (s != "") print s "\t" t}' "$ledger" | tr -d '\r')"
    [ -n "$last" ] || exit 0
    other="${last%%$'\t'*}"
    when="${last##*$'\t'}"
    [ "$other" != "$session" ] || exit 0
    hours="${HD_LEDGER_HOURS:-24}"
    [ $((now - when)) -lt $((hours * 3600)) ] || exit 0
    [ -e "$file" ] || exit 0
    dirty="$(git -C "$dir" status --porcelain --ignored=matching -- "$file" 2>/dev/null | tr -d '\r')"
    [ -n "$dirty" ] || exit 0
    mins=$(( (now - when) / 60 ))
    reason="$(basename "$file") has uncommitted changes from another Claude session (${other:0:8}, ${mins} min ago). Editing it now mixes the two sessions' work in one file."
    jq -cn --arg r "$reason" \
      '{hookSpecificOutput: {hookEventName: "PreToolUse", permissionDecision: "ask", permissionDecisionReason: $r}}'
    ;;
esac
exit 0
