#!/usr/bin/env bash
# The ratchet on variables that print badly: a name nothing declares, or one that
# JavaScript scoping resolves to another variable than the one the bytecode reads,
# against a committed list per bundle (scripts/build/bad_variables/<label>.tsv,
# `module<TAB>variable<TAB>count<TAB>printed as`).
#
# A row is a variable, not a name: `slot F1258:4` is slot 4 of function 1258's
# scope, whatever it prints as (scripts/measure/bad_variables.py); `slot around F9:4`
# is one of the helper or factory made around function 9. A total hides
# trades (ten fixed, three new ones broken), and a list of names calls an old fault
# new each time naming moves. This fails on a variable the list does not have, and
# on one with more bad references; one that is as bad under another name is only
# counted. A reference with no variable (a global, a worklet's own source) is
# listed by its name.
#
# "printed as" is each name with what is wrong: `undeclared`, or
# `<declaration><-<variable>`: what the name resolves to where it prints (self: a
# function expression's own name; param, local, loop, catch, class, module), and
# what it stands for (capture: an enclosing function's environment slot; slot: one
# of the declaring function's own; param, local; global). When the declaration is
# the right variable and another one's value is in it, the right side is that other
# variable.
#
# Usage:
#   bash scripts/build/bad_variables.sh check  <label> <rows.tsv>
#       compare a run against the list. Exit 1 on new or more. Called by
#       output_ratchets.sh, which keeps each run's rows in
#       target/ratchets/<label>.bad.tsv.
#   bash scripts/build/bad_variables.sh lower  <label> [<rows.tsv>]
#       a fix removed rows: drop the gone ones, lower the counts that fell, and write
#       the names as they print now. Never adds or raises anything.
#       Default <rows.tsv>: the last ratchet run's.
#   bash scripts/build/bad_variables.sh accept <label> <module> <variable> [...]
#       a new or higher row is deliberate (say why in the commit): take its count
#       from the last run. Quote the variable, it holds a space. Module is the Metro
#       id, or `orphan` / `prelude`.
#   bash scripts/build/bad_variables.sh init   <label> [<rows.tsv>]
#       write the list wholesale from a run. Say why in the commit.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/build/bad_variables.sh"
DIR="$ROOT/scripts/build/bad_variables"
RUN=bad
KEYS=2
KEYDOC='<module> <variable>'
TITLE='bad variables'
ROWS=rows
MEANS='a variable that prints undeclared or as another one'
# shellcheck source=row_ratchet.sh
. "$ROOT/scripts/build/row_ratchet.sh"
