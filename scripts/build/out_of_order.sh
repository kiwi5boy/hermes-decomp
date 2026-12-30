#!/usr/bin/env bash
# The ratchet on code out of order: straight-line stretches whose calls and stores are the
# app's in another order, against a committed list per bundle
# (scripts/build/out_of_order/<label>.tsv, `module<TAB>function<TAB>the app's order<TAB>1
# <TAB>our order`). A ceiling on their number let a new one take the place of one a fix
# removed.
#
# Placement hermesc is free to choose shows too, so a row is a place to read, not a bug by
# itself. A stretch that stays wrong in another way is "the same under another name". A
# bundle without a list has none: every row of it is new.
#
# Usage:
#   bash scripts/build/out_of_order.sh check  <label> <rows.tsv>
#       compare a run against the list. Exit 1 on a new row. Called by output_ratchets.sh,
#       which keeps each run's rows in target/ratchets/<label>.moved.tsv.
#   bash scripts/build/out_of_order.sh lower  <label> [<rows.tsv>]
#       a fix removed rows: drop the gone ones. Never adds anything.
#       Default <rows.tsv>: the last ratchet run's.
#   bash scripts/build/out_of_order.sh accept <label> <module> <function> <the app's order> [...]
#       a new row is no fault (say why in the commit).
#   bash scripts/build/out_of_order.sh init   <label> [<rows.tsv>]
#       write the list wholesale from a run. Say why in the commit.
#
# The rows are the `effect` ones of recompile_check.py --order (scripts/measure).
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/build/out_of_order.sh"
DIR="$ROOT/scripts/build/out_of_order"
RUN=moved
KEYS=3
KEYDOC='<module> <function> <the app'"'"'s order>'
TITLE='out of order'
ROWS=rows
MEANS='code that runs in another order than the app'"'"'s'
# shellcheck source=row_ratchet.sh
. "$ROOT/scripts/build/row_ratchet.sh"
