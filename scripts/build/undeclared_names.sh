#!/usr/bin/env bash
# The per-name ratchet on undeclared references: which names each module reads
# that nothing declares, against a committed list per bundle
# (scripts/build/undeclared/<label>.tsv, `module<TAB>name<TAB>count`).
#
# A total hides trades: a fix that removes ten broken names and breaks three new
# ones lowers the count and passes. This fails on any (module, name) pair the
# list does not have, and on any pair whose count rose, so each new broken
# reference is named the run it appears.
#
# Usage:
#   bash scripts/build/undeclared_names.sh check  <label> <pairs.tsv>
#       compare a run against the list. Exit 1 on new or more. Called by
#       output_ratchets.sh, which keeps each run's pairs in
#       target/ratchets/<label>.undeclared.tsv.
#   bash scripts/build/undeclared_names.sh lower  <label> [<pairs.tsv>]
#       a fix removed names: drop the gone pairs and lower the counts that fell.
#       Never adds or raises anything. Default <pairs.tsv>: the last ratchet run's.
#   bash scripts/build/undeclared_names.sh accept <label> <module> <name> [<module> <name> ...]
#       a new or higher pair is deliberate (say why in the commit): take its count
#       from the last run. Module is the Metro id, or `orphan` / `prelude`.
#   bash scripts/build/undeclared_names.sh init   <label> [<pairs.tsv>]
#       write the list wholesale from a run: a new bundle, or a list rebuilt after
#       the decompiler changed how it names modules. Say why in the commit.
#
# The pairs come from `node scripts/measure/undeclared.mjs out.js --per-module
# --module-dump pairs.tsv` (see there for how a module is keyed).
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/build/undeclared_names.sh"
DIR="$ROOT/scripts/build/undeclared"
RUN=undeclared
KEYS=2
KEYDOC='<module> <name>'
TITLE=names
ROWS=pairs
MEANS='a reference nothing declares'
# shellcheck source=row_ratchet.sh
. "$ROOT/scripts/build/row_ratchet.sh"
