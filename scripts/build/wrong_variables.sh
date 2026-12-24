#!/usr/bin/env bash
# The per-name ratchet on wrong variables: printed names that JavaScript scoping
# resolves to another variable than the one the bytecode reads, against a
# committed list per bundle (scripts/build/wrong_variables/<label>.tsv,
# `module<TAB>name<TAB>kind<TAB>count`). undeclared_names.sh sees a name nothing
# declares; this one sees a name something else declares.
#
# The kind is `<declaration><-<variable>`: what the name resolves to where it
# prints (self: a function expression's own name; param, local, loop, catch,
# class, module), and what it stands for (capture: an enclosing function's
# environment slot; slot: one of the declaring function's own; param, local;
# global). When the declaration is the right variable and another one's value is
# in it, the right side is that other variable.
#
# Usage:
#   bash scripts/build/wrong_variables.sh check  <label> <rows.tsv>
#       compare a run against the list. Exit 1 on new or more. Called by
#       output_ratchets.sh, which keeps each run's rows in
#       target/ratchets/<label>.wrong.tsv.
#   bash scripts/build/wrong_variables.sh lower  <label> [<rows.tsv>]
#       a fix removed rows: drop the gone ones and lower the counts that fell.
#       Never adds or raises anything. Default <rows.tsv>: the last ratchet run's.
#   bash scripts/build/wrong_variables.sh accept <label> <module> <name> <kind> [...]
#       a new or higher row is deliberate (say why in the commit): take its count
#       from the last run. Quote the kind, it holds a `<`.
#   bash scripts/build/wrong_variables.sh init   <label> [<rows.tsv>]
#       write the list wholesale from a run. Say why in the commit.
#
# The rows come from the decompiler itself (analysis/closure/bindings.rs):
#   HD_BINDCHECK_DUMP=rows.tsv RUST_LOG=bindcheck=debug hermes-decomp decompile --no-cache ...
# With bindcheck=trace, rows.tsv.detail says which function and variable each is.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/build/wrong_variables.sh"
DIR="$ROOT/scripts/build/wrong_variables"
RUN=wrong
KEYS=3
KEYDOC='<module> <name> <kind>'
TITLE='wrong variables'
ROWS=rows
MEANS='a name that prints as another variable'
# shellcheck source=row_ratchet.sh
. "$ROOT/scripts/build/row_ratchet.sh"
