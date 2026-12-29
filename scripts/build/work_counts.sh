#!/usr/bin/env bash
# The ratchet on work done more or less often than the app does it: a sum printed twice,
# a property asked for again, a test left out, against a committed list per bundle
# (scripts/build/work_counts/<label>.tsv, `module<TAB>function<TAB>fact<TAB>by how much
# <TAB>name: app N, ours M`). recompile_losses.sh sees text that is missing from a
# module; this one compares function by function, so it sees text that is there and used
# another number of times.
#
# The listed rows are what there was when the list was made, few of them read: a block the
# compiler copied, a constant it folded and two functions paired wrongly are there beside
# things we do print twice. It is there for the new ones. Read those before accepting.
#
# Usage:
#   bash scripts/build/work_counts.sh check  <label> <rows.tsv>
#       compare a run against the list. Exit 1 on a new row or a wider one. Called by
#       output_ratchets.sh, which keeps each run's rows in target/ratchets/<label>.work.tsv.
#   bash scripts/build/work_counts.sh lower  <label> [<rows.tsv>]
#       a fix removed rows: drop the gone ones. Never adds anything.
#       Default <rows.tsv>: the last ratchet run's.
#   bash scripts/build/work_counts.sh accept <label> <module> <function> <fact> [...]
#       a new row is no fault (say why in the commit).
#   bash scripts/build/work_counts.sh init   <label> [<rows.tsv>]
#       write the list wholesale from a run. Say why in the commit.
#
# The rows are work_check.py's --counts (scripts/measure).
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/build/work_counts.sh"
DIR="$ROOT/scripts/build/work_counts"
RUN=work
KEYS=3
KEYDOC='<module> <function> <fact>'
TITLE='work counts'
ROWS=rows
MEANS='something our function does more or less often than the app'"'"'s'
# shellcheck source=row_ratchet.sh
. "$ROOT/scripts/build/row_ratchet.sh"
