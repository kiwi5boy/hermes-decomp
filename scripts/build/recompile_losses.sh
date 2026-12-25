#!/usr/bin/env bash
# The ratchet on what our output lost: text the app's bytecode uses that is nowhere
# in the module we print for it, and modules hermesc refuses to compile again,
# against a committed list per bundle (scripts/build/recompile_losses/<label>.tsv,
# `module<TAB>kind<TAB>text<TAB>1`). The other per-row ratchets see a name that is
# wrong; this one sees code that is missing.
#
# The kind is str (a name or string), re (a regular expression) or refused (the
# text is then hermesc's message). Most listed rows are not defects: a property read
# whose value nothing uses, a condition the compiler folded, a require path. Read a
# new one against the bytecode before accepting it.
#
# Usage:
#   bash scripts/build/recompile_losses.sh check  <label> <rows.tsv>
#       compare a run against the list. Exit 1 on new. Called by output_ratchets.sh,
#       which keeps each run's rows in target/ratchets/<label>.recompile.tsv.
#   bash scripts/build/recompile_losses.sh lower  <label> [<rows.tsv>]
#       a fix removed rows: drop the gone ones. Never adds anything.
#       Default <rows.tsv>: the last ratchet run's.
#   bash scripts/build/recompile_losses.sh accept <label> <module> <kind> <text> [...]
#       a new row is no loss (say why in the commit). The text is quoted as the
#       rows file has it, its own quotes included.
#   bash scripts/build/recompile_losses.sh init   <label> [<rows.tsv>]
#       write the list wholesale from a run. Say why in the commit.
#
# The rows are recompile_check.py's --losses (scripts/measure).
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/build/recompile_losses.sh"
DIR="$ROOT/scripts/build/recompile_losses"
RUN=recompile
KEYS=3
KEYDOC='<module> <kind> <text>'
TITLE='lost text'
ROWS=rows
MEANS='text the app uses and our module does not hold'
# shellcheck source=row_ratchet.sh
. "$ROOT/scripts/build/row_ratchet.sh"
