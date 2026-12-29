#!/usr/bin/env bash
# Output defects no other gate sees, against per-bundle ceilings
# (scripts/build/output_baseline.tsv, IDENTITY_PLAN.md §3): modules that do not
# parse, `const`s the program assigns, and generator state machines left raw
# (GENERATOR_LIFT_PLAN.md G0: each keeps its executing-generator guard), and blocks
# reached again with no structured form (`structure` trace, "lost block"; printed code
# only, the first pass is reported without a ceiling), and for-in
# loops left unrecovered (`__forInKeys(`, LATER_FIXES_PLAN.md L1c). Fails on the way up.
# Also the bad-variable ratchet: each variable of a module that prints undeclared
# (undeclared.mjs) or as another variable (the decompiler's own check of the same
# run, `bindcheck`), against scripts/build/bad_variables/<label>.tsv
# (bad_variables.sh), so a new broken one fails even when the total falls. Each run's
# rows are kept in target/ratchets/<label>.bad.tsv, which `bad_variables.sh lower`
# reads, and what they are made of beside it (.undeclared.tsv, .wrong.tsv).
#
# And the lost-text ratchet: the output compiled again with the bundle's own hermesc
# (scripts/measure/recompile_check.py), each text of the app's bytecode that its
# module no longer holds against scripts/build/recompile_losses/<label>.tsv
# (recompile_losses.sh). Skipped, and says so, without a hermesc for the bundle's
# bytecode version.
#
# And the work-count ratchet, on the same recompiled output, function by function
# (scripts/measure/work_check.py): how often each does a sum, a test or a read, against
# scripts/build/work_counts/<label>.tsv (work_counts.sh). Bundles only, not samples.
#
# RATCHET_KEEP=<dir> keeps what each row measured in <dir>/<label>/: the output
# (out.js), its bad variables (bad.tsv), undeclared names (pairs.tsv) and wrong ones (wrong.tsv), the recompile report (recompile.tsv), the B2 copy census (census.tsv, from the
# planb log) and the result line (ratchet.txt). snapshot.sh and
# compare_snapshot.sh read these. Large rows take the large-run lock
# (scripts/measure/large_lock.sh) for their decompile.
#
# Usage: bash scripts/build/output_ratchets.sh [--bundles] [--jobs N] [--only L1,L2]
#   --bundles  also the `large` rows (each takes 10-25 minutes)
#              (`paused` rows run only when --only names them)
#   --only     just these labels (the first column of the baseline), large or not:
#              re-check the bundle a fix was aimed at without waiting on the rest.
#              Not a gate result: a fix that moves one bundle can move another.
#   --jobs N   measure up to N bundles at once (default $RATCHET_JOBS, else 3).
#              Each one holds a decompile and a node heap of up to 12 GB, so
#              memory sets the ceiling, not cores. --jobs 1 is the old serial run.
#
# Rows run concurrently but print in baseline order, one line each, so the
# output reads the same whatever the job count.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DECOMP="${DECOMP:-$ROOT/target/release/hermes-decomp}"
BASELINE="$ROOT/scripts/build/output_baseline.tsv"
MEASURE="$ROOT/scripts/measure"
LARGE=0
ONLY=
JOBS="${RATCHET_JOBS:-3}"
while [ $# -gt 0 ]; do
  case "$1" in
    --bundles) LARGE=1 ;;
    --jobs) JOBS="$2"; shift ;;
    --jobs=*) JOBS="${1#--jobs=}" ;;
    --only) ONLY="$2"; shift ;;
    --only=*) ONLY="${1#--only=}" ;;
  esac
  shift
done
case "$JOBS" in ''|*[!0-9]*|0) printf 'ratchets: --jobs wants a positive number, got %s\n' "$JOBS" >&2; exit 2 ;; esac

if [ ! -d "$MEASURE/node_modules" ]; then
  printf 'skip: %s has no node_modules (npm ci there)\n' "$MEASURE"
  exit 0
fi

WORK="$(mktemp -d -t ratchets_XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$ROOT/target/ratchets"
# shellcheck source=../measure/large_lock.sh
. "$MEASURE/large_lock.sh"
KEEP="${RATCHET_KEEP:-}"

# The B2 copy census from a planb log: `total<TAB>replaced<TAB>copies`, then one
# `original<TAB><Fn name><TAB>called<TAB>copies` row per original, sorted.
census() { # <planb log>
  sed -n 's/.*B2: CallCensus { helpers: [0-9]*, copies: \([0-9]*\), replaced: \([0-9]*\),.*/total\t\2\t\1/p' "$1" | head -1
  sed -n 's/.*B2   \[.*\]: original \(F[0-9]* [^,]*\), \([0-9]*\) of \([0-9]*\) copies called.*/original\t\1\t\2\t\3/p' "$1" | LC_ALL=C sort
}

# Measure one row. Writes its report to $WORK/<n>.out and, when the row fails,
# touches $WORK/<n>.fail. Nothing it does is shared with another row: its own
# temp files, and --no-cache so no .hdcache is written beside the bundle.
measure() { # <n> <label> <path> <parse_max> <consts_max> <raw_max> <lost_max> <enum_max> <early_max> <never_max> <order_max> <hidden_max> <size>
  local n="$1" label="$2" path="$3" parse_max="$4" consts_max="$5" raw_max="$6" lost_max="$7" enum_max="$8" early_max="$9" never_max="${10}" order_max="${11}" hidden_max="${12}" size="${13}"
  local res="$WORK/$n.out" out="$WORK/$n.js" trace="$WORK/$n.trace" pairs="$WORK/$n.pairs"
  local work worked= worker=
  local lost unprinted parse consts raw enum early called never hidden order status names wrong bad covered losses recompiled keep=
  [ -n "$KEEP" ] && { keep="$KEEP/$label"; mkdir -p "$keep"; }
  [ "$size" = large ] && large_lock_acquire "output_ratchets $label ($ROOT)"
  # A native path: the decompiler opens it.
  wrong="$ROOT/target/ratchets/$label.wrong.tsv"
  bad="$ROOT/target/ratchets/$label.bad.tsv"
  rm -f "$wrong" "$wrong.vars" "$bad"
  HD_BINDCHECK_DUMP="$wrong" RUST_LOG=structure=trace,planb=debug,bindcheck=debug "$DECOMP" decompile --no-cache "$path" -o "$out" >/dev/null 2>"$trace"
  [ "$size" = large ] && large_lock_release
  # `F?` is the first pass, which reads each function for its closure variables and
  # prints nothing: reported on its own line, with no ceiling.
  unprinted=$(grep -a 'lost block' "$trace" | grep -ac ': F?: ')
  lost=$(grep -a 'lost block' "$trace" | grep -avc ': F?: ')
  covered=$(sed -n 's/.*bindcheck\] wrong variables: //p' "$trace" | head -1)
  if [ -n "$keep" ]; then
    [ -f "$wrong" ] && cp "$wrong" "$keep/wrong.tsv"
    grep -a 'planb' "$trace" > "$keep/planb.log"
    census "$keep/planb.log" > "$keep/census.tsv"
  fi
  rm -f "$trace"
  # Beside the checks below: it compiles the output twice.
  work="$ROOT/target/ratchets/$label.work.tsv"
  rm -f "$work"
  case "$label" in
    sample-*) ;;
    *)
      python -I "$MEASURE/work_check.py" "$path" "$out" --decomp "$DECOMP" --counts "$work" --jobs 3 \
        >"$WORK/$n.worked" 2>&1 </dev/null &
      worker=$!
      ;;
  esac
  parse=$(node --max-old-space-size=12000 "$MEASURE/undeclared.mjs" "$out" --per-module --module-dump "$pairs" \
    | head -1 | sed -n 's/.*"unparsedChunks":\([0-9]*\).*/\1/p')
  consts=$(node --max-old-space-size=12000 "$MEASURE/const_assign.mjs" "$out" \
    | sed -n 's/.*"constsWritten":\([0-9]*\).*/\1/p')
  raw=$(grep -c 'Generator functions may not be called on executing generators' "$out")
  enum=$(grep -c '__forInKeys(' "$out")
  enum_max=${enum_max:-0}
  early_max=${early_max:-0}
  early=$(node --max-old-space-size=12000 "$MEASURE/tdz.mjs" "$out" "$ROOT/target/ratchets/$label.early.tsv" \
    | sed -n 's/.*"uses":\([0-9]*\).*/\1/p')
  # And those a call reaches: a nested function that reads the name, run above it.
  called=$(node --max-old-space-size=12000 "$MEASURE/early_calls.mjs" "$out" "$ROOT/target/ratchets/$label.early_calls.tsv" \
    | sed -n 's/.*"variables":\([0-9]*\).*/\1/p')
  # And the module's exports used above the `export` that sets them.
  soon=$(node --max-old-space-size=12000 "$MEASURE/early_exports.mjs" "$out" "$ROOT/target/ratchets/$label.early_exports.tsv" \
    | sed -n 's/.*"uses":\([0-9]*\).*/\1/p')
  if [ -n "$early" ] && [ -n "$called" ] && [ -n "$soon" ]; then early=$((early + called + soon)); else early=; fi
  never_max=${never_max:-0}
  order_max=${order_max:-0}
  # Only the reads that throw: the rest are often the app's own `undefined`.
  never=$(node --max-old-space-size=12000 "$MEASURE/never.mjs" "$out" "$ROOT/target/ratchets/$label.never.tsv" >/dev/null \
    && awk -F'\t' '$5 == "called" || $5 == "property"' "$ROOT/target/ratchets/$label.never.tsv" | wc -l | tr -d ' ')
  # An inner variable read where the outer one of its name is meant, reads above the only write
  # that throw, and variables named as a value.
  hidden=$(node --max-old-space-size=12000 "$MEASURE/hidden.mjs" "$out" "$ROOT/target/ratchets/$label.hidden.tsv" >/dev/null \
    && wc -l < "$ROOT/target/ratchets/$label.hidden.tsv" | tr -d ' ')
  losses="$ROOT/target/ratchets/$label.recompile.tsv"
  rm -f "$losses"
  recompiled="$(python -I "$MEASURE/recompile_check.py" "$path" "$out" --decomp "$DECOMP" \
    --report "$WORK/$n.recompile" --losses "$losses" \
    --order "$ROOT/target/ratchets/$label.order.tsv" 2>&1 </dev/null | tr -d '\r')"
  # Empty with no hermesc for the bundle's version: not checked, as the lost text.
  order=$(printf '%s\n' "$recompiled" | sed -n 's/.*in another order: \([0-9]*\) .*/\1/p')
  [ -n "$keep" ] && [ -f "$WORK/$n.recompile" ] && cp "$WORK/$n.recompile" "$keep/recompile.tsv"
  if [ -n "$worker" ]; then
    wait "$worker"
    worked="$(tr -d '\r' < "$WORK/$n.worked")"
  fi
  [ -n "$keep" ] && [ -f "$work" ] && cp "$work" "$keep/work.tsv"
  if [ -n "$keep" ]; then mv "$out" "$keep/out.js"; else rm -f "$out"; fi
  [ -f "$pairs" ] && LC_ALL=C sort -t $'\t' -k1,1 -k2,2 "$pairs" > "$ROOT/target/ratchets/$label.undeclared.tsv"
  [ -n "$keep" ] && [ -f "$pairs" ] && cp "$ROOT/target/ratchets/$label.undeclared.tsv" "$keep/pairs.tsv"
  [ -f "$pairs" ] && [ -f "$wrong.vars" ] && python -I "$MEASURE/bad_variables.py" "$pairs" "$wrong.vars" "$bad"
  [ -n "$keep" ] && [ -f "$bad" ] && cp "$bad" "$keep/bad.tsv"
  rm -f "$pairs" "$wrong.vars"
  if [ -z "$parse" ] || [ -z "$consts" ] || [ -z "$early" ] || [ -z "$never" ] || [ -z "$hidden" ] || [ ! -f "$wrong" ] || [ ! -f "$bad" ]; then
    printf 'FAIL %s: could not measure\n' "$label" > "$res"
    : > "$WORK/$n.fail"
    return
  fi
  status=OK
  names="$(bash "$ROOT/scripts/build/bad_variables.sh" check "$label" "$bad")" || status=FAIL
  names="$names
     $covered"
  if [ -f "$losses" ]; then
    names="$names
$(bash "$ROOT/scripts/build/recompile_losses.sh" check "$label" "$losses")
     ${recompiled%%$'\n'*}" || status=FAIL
  else
    case "$recompiled" in
      *'no hermesc'*) ;;
      *) status=FAIL ;;
    esac
    names="$names
     lost text: not checked, ${recompiled##*$'\n'}"
  fi
  if [ -f "$work" ]; then
    # A list left out of a commit reads as nothing to check against.
    [ -f "$ROOT/scripts/build/work_counts/$label.tsv" ] || status=FAIL
    names="$names
$(bash "$ROOT/scripts/build/work_counts.sh" check "$label" "$work")
     ${worked%%$'\n'*}" || status=FAIL
  elif [ -n "$worker" ]; then
    case "$worked" in
      *'no hermesc'*) ;;
      *) status=FAIL ;;
    esac
    names="$names
     work counts: not checked, ${worked##*$'\n'}"
  fi
  if [ "$parse" -gt "$parse_max" ] || [ "$consts" -gt "$consts_max" ] || [ "$raw" -gt "$raw_max" ] || [ "$lost" -gt "$lost_max" ] || [ "$enum" -gt "$enum_max" ] || [ "$early" -gt "$early_max" ] ||
    [ "$never" -gt "$never_max" ] || [ "${order:-0}" -gt "$order_max" ] || [ "$hidden" -gt "$hidden_max" ]; then
    status=FAIL
  fi
  [ "$status" = FAIL ] && : > "$WORK/$n.fail"
  {
    printf '%-4s %s: unparsable %s (ceiling %s), consts written %s (ceiling %s), raw machines %s (ceiling %s), lost blocks %s (ceiling %s), unrecovered for-in %s (ceiling %s), used before declared %s (ceiling %s), never set %s (ceiling %s), out of order %s (ceiling %s), hidden %s (ceiling %s)\n' \
      "$status" "$label" "$parse" "$parse_max" "$consts" "$consts_max" "$raw" "$raw_max" "$lost" "$lost_max" "$enum" "$enum_max" "$early" "$early_max" "$never" "$never_max" "${order:-unchecked}" "$order_max" "$hidden" "$hidden_max"
    if [ "$status" = OK ] && { [ "$parse" -lt "$parse_max" ] || [ "$consts" -lt "$consts_max" ] || [ "$raw" -lt "$raw_max" ] || [ "$lost" -lt "$lost_max" ] || [ "$enum" -lt "$enum_max" ] || [ "$early" -lt "$early_max" ] ||
      [ "$never" -lt "$never_max" ] || [ "${order:-$order_max}" -lt "$order_max" ] || [ "$hidden" -lt "$hidden_max" ]; }; then
      printf '     below the ceiling: lower it in %s\n' "$BASELINE"
    fi
    [ "$unprinted" -gt 0 ] && printf '     lost blocks in the first pass, not printed: %s\n' "$unprinted"
    [ -n "$names" ] && printf '%s\n' "$names"
  } > "$res"
  [ -n "$keep" ] && cp "$res" "$keep/ratchet.txt"
}

n=0
running=0
matched=
while IFS=$'\t' read -r label size bundle parse_max consts_max raw_max lost_max enum_max early_max never_max order_max hidden_max; do
  case "$label" in ''|'#'*) continue ;; esac
  n=$((n+1))
  if [ -n "$ONLY" ]; then
    case ",$ONLY," in
      *",$label,"*) ;;
      *) continue ;;
    esac
    matched="$matched,$label"
  elif [ "$size" = "paused" ]; then
    printf 'skip: %s (paused; --only %s)\n' "$label" "$label" > "$WORK/$n.out"
    continue
  elif [ "$size" = "large" ] && [ "$LARGE" -eq 0 ]; then
    printf 'skip: %s (large; --bundles)\n' "$label" > "$WORK/$n.out"
    continue
  fi
  case "$bundle" in /*|[A-Za-z]:/*) path="$bundle" ;; *) path="$ROOT/$bundle" ;; esac
  if [ ! -f "$path" ]; then
    printf 'skip: %s is not on this machine\n' "$label" > "$WORK/$n.out"
    continue
  fi
  if [ "$running" -ge "$JOBS" ]; then
    wait -n
    running=$((running-1))
  fi
  measure "$n" "$label" "$path" "$parse_max" "$consts_max" "$raw_max" "$lost_max" "$enum_max" "${early_max:-0}" "${never_max:-0}" "${order_max:-0}" "${hidden_max:-0}" "$size" &
  running=$((running+1))
done < "$BASELINE"
wait

failed=0
if [ -n "$ONLY" ]; then
  IFS=',' read -ra wanted <<< "$ONLY"
  for w in "${wanted[@]}"; do
    case "$matched," in *",$w,"*) ;; *) printf 'FAIL --only %s: no such label in %s\n' "$w" "$BASELINE"; failed=1 ;; esac
  done
fi
for i in $(seq 1 "$n"); do
  [ -f "$WORK/$i.out" ] && cat "$WORK/$i.out"
  [ -f "$WORK/$i.fail" ] && failed=1
done
exit "$failed"
