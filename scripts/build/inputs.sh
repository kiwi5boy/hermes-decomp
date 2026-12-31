#!/usr/bin/env bash
# The ratchet on what an operation works on: a comparison, a sum, a call or a store our
# function does on another value than the app's does, against a committed list per bundle
# (scripts/build/inputs/<label>.tsv, `module<TAB>function<TAB>the app's operation<TAB>1
# <TAB>name: ours <operation>`). work_counts.sh sees that a function does a thing as often;
# this one that it does it to the same things: `=== arg0.kind "ok"`, not `=== arg1.kind "ok"`.
#
# The listed rows are what there was when the list was made. Their kinds were read and are
# hermesc's doing (a value read again or kept, a branch folded) or two functions of one
# shape paired wrongly. It is there for the new ones. Read those before accepting.
#
# Usage:
#   bash scripts/build/inputs.sh check  <label> <rows.tsv>
#       compare a run against the list. Exit 1 on a new row. Called by output_ratchets.sh,
#       which keeps each run's rows in target/ratchets/<label>.inputs.tsv.
#   bash scripts/build/inputs.sh lower  <label> [<rows.tsv>]
#       a fix removed rows: drop the gone ones. Never adds anything.
#       Default <rows.tsv>: the last ratchet run's.
#   bash scripts/build/inputs.sh accept <label> <module> <function> <operation> [...]
#       a new row is no fault (say why in the commit).
#   bash scripts/build/inputs.sh init   <label> [<rows.tsv>]
#       write the list wholesale from a run. Say why in the commit.
#
# The rows are input_check.py's (scripts/measure), from recompile_check.py --inputs.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/build/inputs.sh"
DIR="$ROOT/scripts/build/inputs"
RUN=inputs
KEYS=3
KEYDOC='<module> <function> <operation>'
TITLE='inputs'
ROWS=rows
MEANS='something our function does to another value than the app'"'"'s'
# shellcheck source=row_ratchet.sh
. "$ROOT/scripts/build/row_ratchet.sh"
