#!/usr/bin/env bash
# PreToolUse guard: nothing this checkout does may write to SymbioticSec/hermes-decomp.
#
# CLAUDE.md states the rule; this enforces it. Upstream issue #19 was filed from
# here by mistake, and `git push upstream` was the only route with a mechanical
# block (its push URL). Refused, with the reason on stderr (exit 2):
#   - a `gh` command naming SymbioticSec that is not a known read
#     (view/list/diff/checks/status/download/watch, `gh search`, or `gh api`
#     without a method or field flag),
#   - `gh repo set-default` other than --view: the fork default is what keeps a
#     bare `gh issue create` off upstream,
#   - `git push` to the upstream remote or to a SymbioticSec URL,
#   - a GitHub MCP tool whose owner is SymbioticSec, unless its name reads
#     (get_/list_/search_/*_read).
# Everything else passes (exit 0). Fetching and reading upstream stay allowed.
set -uo pipefail

input="$(cat)"
field() { printf '%s' "$input" | jq -r "$1 // empty" 2>/dev/null | tr -d '\r'; }

deny() {
  printf 'Blocked by scripts/dev/hooks/guard_upstream.sh: %s\n' "$1" >&2
  printf 'This fork never writes to SymbioticSec/hermes-decomp (CLAUDE.md, "Never contribute upstream"). If it looks worth sending upstream, say so and stop: that is the user'"'"'s call.\n' >&2
  exit 2
}

tool="$(field .tool_name)"

case "$tool" in
  Bash|PowerShell)
    cmd="$(field .tool_input.command)"
    [ -n "$cmd" ] || exit 0
    # Judge each simple command of a compound one on its own.
    while IFS= read -r seg; do
      seg="${seg%$'\r'}" # a native sed on PATH writes CRLF
      seg="$(printf '%s' "$seg" | sed 's/^[[:space:]]*//')"
      [ -n "$seg" ] || continue
      if printf '%s' "$seg" | grep -Eq '(^|[[:space:]/])gh(\.exe)?[[:space:]]+repo[[:space:]]+set-default' \
        && ! printf '%s' "$seg" | grep -Eq '[[:space:]](-v|--view)([[:space:]]|$)'; then
        deny "gh repo set-default (the default must stay the fork)"
      fi
      if printf '%s' "$seg" | grep -Eq '(^|[[:space:]/])git(\.exe)?([[:space:]]+-C[[:space:]]+[^[:space:]]+)?[[:space:]]+push([[:space:]]|$)' \
        && printf '%s' "$seg" | grep -Eiq '[[:space:]]upstream([[:space:]]|$)|symbioticsec'; then
        deny "git push to upstream"
      fi
      if printf '%s' "$seg" | grep -Eq '(^|[[:space:]/])gh(\.exe)?[[:space:]]' \
        && printf '%s' "$seg" | grep -Eiq 'symbioticsec'; then
        if printf '%s' "$seg" | grep -Eq 'gh(\.exe)?[[:space:]]+api([[:space:]]|$)'; then
          if printf '%s' "$seg" | grep -Eq '[[:space:]](-X|--method)[[:space:]=]*[A-Za-z]' \
            && ! printf '%s' "$seg" | grep -Eiq '[[:space:]](-X|--method)[[:space:]=]*get([[:space:]]|$)'; then
            deny "gh api with a write method against SymbioticSec"
          fi
          if printf '%s' "$seg" | grep -Eq '[[:space:]](-f|-F|--field|--raw-field|--input)([[:space:]=]|$)'; then
            deny "gh api with fields against SymbioticSec (fields make it a POST)"
          fi
        elif ! printf '%s' "$seg" | grep -Eq 'gh(\.exe)?[[:space:]]+(search[[:space:]]|[a-z-]+[[:space:]]+(view|list|diff|checks|status|download|watch)([[:space:]]|$))'; then
          deny "a gh command against SymbioticSec that is not a read"
        fi
      fi
    done < <(printf '%s\n' "$cmd" | sed -E 's/(&&|\|\||;|\|)/\n/g')
    ;;
  mcp__*github*)
    owner="$(field .tool_input.owner)"
    if printf '%s' "$owner" | grep -Eiq '^symbioticsec$'; then
      short="${tool##*__}"
      case "$short" in
        get_*|list_*|search_*|*_read) ;;
        *) deny "$short with owner $owner" ;;
      esac
    fi
    ;;
esac
exit 0
