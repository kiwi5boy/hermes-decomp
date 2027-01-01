#!/usr/bin/env bash
# The ratchet on generators printed though no rebuild of them was seen to run the app's
# `finally`s where the app does, against a committed list per bundle
# (scripts/build/unfit_machines/<label>.tsv, `function<TAB>1`). The lifter tries the ways a
# v98 or v99 machine can be read and takes the one whose `.return` sides and `return`s come
# out right (`ir/builder/finally_match.rs`); where none does it prints its best guess, which
# may skip a cleanup.
#
# A row is a function to read beside its bytecode, not a bug by itself: the listed ones were
# read and are right. A v96 generator has one reading, so it is asked of what prints: a row is
# one where a `.return` side does something no `finally` does, or where a `finally` a side runs
# prints as a `catch`.
#
# Usage:
#   bash scripts/build/unfit_machines.sh check  <label> <rows.tsv>
#       compare a run against the list. Exit 1 on a new row. Called by output_ratchets.sh,
#       which keeps each run's rows in target/ratchets/<label>.unfit.tsv.
#   bash scripts/build/unfit_machines.sh lower  <label> [<rows.tsv>]
#       a fix removed rows: drop the gone ones. Never adds anything.
#       Default <rows.tsv>: the last ratchet run's.
#   bash scripts/build/unfit_machines.sh accept <label> <function> [...]
#       a new row was read and is right (say why in the commit).
#   bash scripts/build/unfit_machines.sh init   <label> [<rows.tsv>]
#       write the list wholesale from a run. Say why in the commit.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/build/unfit_machines.sh"
DIR="$ROOT/scripts/build/unfit_machines"
RUN=unfit
KEYS=1
KEYDOC='<function>'
TITLE='unmatched cleanups'
ROWS=rows
MEANS='a generator whose cleanups we could not match: read it beside its bytecode'
# shellcheck source=row_ratchet.sh
. "$ROOT/scripts/build/row_ratchet.sh"
