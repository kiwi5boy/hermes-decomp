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
# And the out-of-order ratchet, from the same compile (--order): the stretches of code whose
# calls and stores are the app's in another order, against scripts/build/out_of_order/<label>.tsv
# (out_of_order.sh).
#
# And the work-count ratchet, from the same compile, function by function
# (recompile_check.py --counts, scripts/measure/work_check.py): how often each does a sum, a test or a read, against
# scripts/build/work_counts/<label>.tsv (work_counts.sh). Bundles only, not samples.
# What each operation works on, against scripts/build/inputs/<label>.tsv (inputs.sh): the same.
#
# And the generators no rebuild was seen to fit, against scripts/build/unfit_machines/<label>.tsv
# (unfit_machines.sh): none listed means none allowed.
# And the modules loaded through another of Metro's loaders than the app's (loader_check.py): none allowed.
# And what a function does with another module than the app's function (module_check.py): none allowed. Bundles only.
#
# RATCHET_KEEP=<dir> keeps what each row measured in <dir>/<label>/: the output
# (out.js), its bad variables (bad.tsv), undeclared names (pairs.tsv) and wrong ones (wrong.tsv), the recompile report (recompile.tsv), the B2 copy census (census.tsv, from the
# planb log) and the result line (ratchet.txt). snapshot.sh and
# compare_snapshot.sh read these. A run with large rows holds the large-run lock
# (scripts/measure/large_lock.sh) until they are done.
#
# Usage: bash scripts/build/output_ratchets.sh [--bundles] [--jobs N] [--only L1,L2]
#   --bundles  also the `large` rows (each takes 10-25 minutes)
#              (`paused` rows run only when --only names them)
#   --only     just these labels (the first column of the baseline), large or not:
#              re-check the bundle a fix was aimed at without waiting on the rest.
#              Not a gate result: a fix that moves one bundle can move another.
#   --jobs N   measure up to N bundles at once (default $RATCHET_JOBS, else 3).
#              Three at once peak at 15 GB (Discord's decompile takes 5, a node 2.4),
#              and fill 24 cores.
#
# Rows run concurrently, the biggest bundle first, but print in baseline order, one
# line each, so the output reads the same whatever the job count. The checks of one
# row run together too, each over the whole output, and the samples beside the bundles; how long each step took is in
# target/ratchets/<label>.times.tsv (seconds from the row's start, then its length).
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
trap 'rm -rf "$WORK"; large_lock_release' EXIT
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

# A check's own output on stdout, and a line in the row's times.
timed() { # <times file> <row start> <name> <command...>
  local times="$1" from="$2" name="$3" t0=$SECONDS rc
  shift 3
  "$@"
  rc=$?
  printf '%s\t%s\t%s\n' "$name" $((t0 - from)) $((SECONDS - t0)) >> "$times"
  return "$rc"
}

# Measure one row. Writes its report to $WORK/<n>.out and, when the row fails,
# touches $WORK/<n>.fail. Nothing it does is shared with another row: its own
# temp files, and --no-cache so no .hdcache is written beside the bundle.
measure() { # <n> <label> <path> <parse_max> <consts_max> <raw_max> <lost_max> <enum_max> <early_max> <never_max> <hidden_max> <size>
  local n="$1" label="$2" path="$3" parse_max="$4" consts_max="$5" raw_max="$6" lost_max="$7" enum_max="$8" early_max="$9" never_max="${10}" hidden_max="${11}" size="${12}"
  local res="$WORK/$n.out" out="$WORK/$n.js" trace="$WORK/$n.trace" pairs="$WORK/$n.pairs"
  local work worked worked_on counts=() times="$ROOT/target/ratchets/$label.times.tsv" from=$SECONDS soon
  local node=(node --max-old-space-size=12000) rows="$ROOT/target/ratchets/$label"
  local lost unprinted parse consts chained repeated raw enum early called never hidden moved status names wrong bad covered losses recompiled keep=
  [ -n "$KEEP" ] && { keep="$KEEP/$label"; mkdir -p "$keep"; }
  # A native path: the decompiler opens it.
  wrong="$ROOT/target/ratchets/$label.wrong.tsv"
  bad="$ROOT/target/ratchets/$label.bad.tsv"
  rm -f "$wrong" "$wrong.vars" "$bad" "$times"
  HD_BINDCHECK_DUMP="$wrong" RUST_LOG=structure=trace,planb=debug,bindcheck=debug,unfit_machine=debug timed "$times" "$from" decompile "$DECOMP" decompile --no-cache "$path" -o "$out" >/dev/null 2>"$trace"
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
  # A function built twice says so twice: the last is the one printed.
  grep -a 'unfit_machine\] F' "$trace" | tr -d '\r' | sed 's/.*unfit_machine\] F//' |
    awk '{ f = $1; $1 = ""; last[f] = $0 } END { for (f in last) if (last[f] ~ /not/) print f "\t1" }' | sort -n > "$rows.unfit.tsv"
  rm -f "$trace"
  work="$ROOT/target/ratchets/$label.work.tsv"
  worked_on="$ROOT/target/ratchets/$label.inputs.tsv"
  rm -f "$work" "$worked_on" "$rows.loaders.tsv" "$rows.modules.tsv"
  # A bundle's work counts come from the same compile as its lost text.
  case "$label" in sample-*) ;; *) counts=(--counts "$work" --inputs "$worked_on") ;; esac
  # Each reads the whole output on its own, and writes only its own files.
  timed "$times" "$from" undeclared "${node[@]}" "$MEASURE/undeclared.mjs" "$out" --per-module --module-dump "$pairs" >"$WORK/$n.c.parse" &
  timed "$times" "$from" const_assign "${node[@]}" "$MEASURE/const_assign.mjs" "$out" >"$WORK/$n.c.consts" &
  timed "$times" "$from" tdz "${node[@]}" "$MEASURE/tdz.mjs" "$out" "$rows.early.tsv" >"$WORK/$n.c.early" &
  # And those a call reaches: a nested function that reads the name, run above it.
  timed "$times" "$from" early_calls "${node[@]}" "$MEASURE/early_calls.mjs" "$out" "$rows.early_calls.tsv" >"$WORK/$n.c.called" &
  # And the module's exports used above the `export` that sets them.
  timed "$times" "$from" early_exports "${node[@]}" "$MEASURE/early_exports.mjs" "$out" "$rows.early_exports.tsv" >"$WORK/$n.c.soon" &
  { timed "$times" "$from" never "${node[@]}" "$MEASURE/never.mjs" "$out" "$rows.never.tsv" >/dev/null && : >"$WORK/$n.c.never"; } &
  { timed "$times" "$from" hidden "${node[@]}" "$MEASURE/hidden.mjs" "$out" "$rows.hidden.tsv" >/dev/null && : >"$WORK/$n.c.hidden"; } &
  timed "$times" "$from" loaders python -I "$MEASURE/loader_check.py" "$path" "$out" --decomp "$DECOMP" --rows "$rows.loaders.tsv" >"$WORK/$n.c.loaders" 2>&1 </dev/null &
  [ -n "${counts[*]-}" ] && timed "$times" "$from" modules python -I "$MEASURE/module_check.py" "$path" "$out" --decomp "$DECOMP" --jobs 5 --rows "$rows.modules.tsv" >"$WORK/$n.c.modules" 2>&1 </dev/null &
  losses="$rows.recompile.tsv"
  rm -f "$losses" "$rows.order.tsv" "$rows.moved.tsv"
  timed "$times" "$from" recompile_check python -I "$MEASURE/recompile_check.py" "$path" "$out" --decomp "$DECOMP" --jobs 12 \
    --report "$WORK/$n.recompile" --losses "$losses" \
    --order "$rows.order.tsv" ${counts[@]+"${counts[@]}"} >"$WORK/$n.recompiled" 2>&1 </dev/null &
  raw=$(grep -c 'Generator functions may not be called on executing generators' "$out")
  enum=$(grep -c '__forInKeys(' "$out")
  wait
  parse=$(head -1 "$WORK/$n.c.parse" | sed -n 's/.*"unparsedChunks":\([0-9]*\).*/\1/p')
  consts=$(sed -n 's/.*"constsWritten":\([0-9]*\).*/\1/p' "$WORK/$n.c.consts")
  chained=$(sed -n 's/.*"chainedComparisons":\([0-9]*\).*/\1/p' "$WORK/$n.c.consts")
  repeated=$(sed -n 's/.*"repeatedProps":\([0-9]*\).*/\1/p' "$WORK/$n.c.consts")
  early=$(sed -n 's/.*"uses":\([0-9]*\).*/\1/p' "$WORK/$n.c.early")
  called=$(sed -n 's/.*"variables":\([0-9]*\).*/\1/p' "$WORK/$n.c.called")
  soon=$(sed -n 's/.*"uses":\([0-9]*\).*/\1/p' "$WORK/$n.c.soon")
  if [ -n "$early" ] && [ -n "$called" ] && [ -n "$soon" ]; then early=$((early + called + soon)); else early=; fi
  enum_max=${enum_max:-0}
  early_max=${early_max:-0}
  never_max=${never_max:-0}
  # Only the reads that throw: the rest are often the app's own `undefined`.
  never= hidden=
  [ -f "$WORK/$n.c.never" ] && never=$(awk -F'\t' '$5 == "called" || $5 == "property"' "$rows.never.tsv" | wc -l | tr -d ' ')
  # An inner variable read where the outer one of its name is meant, reads above the only write
  # that throw, and variables named as a value.
  [ -f "$WORK/$n.c.hidden" ] && hidden=$(wc -l < "$rows.hidden.tsv" | tr -d ' ')
  recompiled="$(tr -d '\r' < "$WORK/$n.recompiled")"
  [ -n "$keep" ] && [ -f "$WORK/$n.recompile" ] && cp "$WORK/$n.recompile" "$keep/recompile.tsv"
  worked="$(printf '%s\n' "$recompiled" | grep -E '^(counted apart|inputs): ' | sed '2,$s/^/     /')"
  [ -n "$keep" ] && [ -f "$work" ] && cp "$work" "$keep/work.tsv"
  [ -n "$keep" ] && [ -f "$worked_on" ] && cp "$worked_on" "$keep/inputs.tsv"
  if [ -n "$keep" ]; then mv "$out" "$keep/out.js"; else rm -f "$out"; fi
  [ -f "$pairs" ] && LC_ALL=C sort -t $'\t' -k1,1 -k2,2 "$pairs" > "$ROOT/target/ratchets/$label.undeclared.tsv"
  [ -n "$keep" ] && [ -f "$pairs" ] && cp "$ROOT/target/ratchets/$label.undeclared.tsv" "$keep/pairs.tsv"
  [ -f "$pairs" ] && [ -f "$wrong.vars" ] && python -I "$MEASURE/bad_variables.py" "$pairs" "$wrong.vars" "$bad"
  [ -n "$keep" ] && [ -f "$bad" ] && cp "$bad" "$keep/bad.tsv"
  rm -f "$pairs" "$wrong.vars"
  if [ -z "$parse" ] || [ -z "$consts" ] || [ -z "$chained" ] || [ -z "$repeated" ] || [ -z "$early" ] || [ -z "$never" ] || [ -z "$hidden" ] || [ ! -f "$wrong" ] || [ ! -f "$bad" ]; then
    printf 'FAIL %s: could not measure\n' "$label" > "$res"
    : > "$WORK/$n.fail"
    return
  fi
  status=OK
  names="$(bash "$ROOT/scripts/build/bad_variables.sh" check "$label" "$bad")" || status=FAIL
  names="$names
     $covered"
  if [ -s "$rows.unfit.tsv" ] && [ ! -f "$ROOT/scripts/build/unfit_machines/$label.tsv" ]; then
    status=FAIL
    names="$names
     unmatched cleanups: $(cut -f1 "$rows.unfit.tsv" | tr '\n' ' ')new, none listed"
  elif [ -f "$ROOT/scripts/build/unfit_machines/$label.tsv" ]; then
    names="$names
$(bash "$ROOT/scripts/build/unfit_machines.sh" check "$label" "$rows.unfit.tsv")" || status=FAIL
  fi
  if [ ! -f "$rows.loaders.tsv" ] || [ -s "$rows.loaders.tsv" ]; then
    status=FAIL
    names="$names
     $(tail -1 "$WORK/$n.c.loaders" | tr -d '\r') (none allowed; $rows.loaders.tsv)"
  fi
  if [ -n "${counts[*]-}" ] && { [ ! -f "$rows.modules.tsv" ] || [ -s "$rows.modules.tsv" ]; }; then
    soon="$(tail -1 "$WORK/$n.c.modules" | tr -d '\r')"
    case "$soon" in
      *'no hermesc'*) ;;
      *) status=FAIL ;;
    esac
    names="$names
     $soon (none allowed; $rows.modules.tsv)"
  fi
  # `a === b === c`: the parentheses that say which two are compared first were lost.
  if [ "$chained" -gt 0 ]; then
    status=FAIL
    names="$names
     comparisons without their parentheses: $chained (none allowed; const_assign.mjs --list names them)"
  fi
  # `({ a: f() }); return <V a={f()} />`: props copied into an element and left behind, so `f` runs twice.
  if [ "$repeated" -gt 0 ]; then
    status=FAIL
    names="$names
     props left behind whose calls run twice: $repeated (none allowed; const_assign.mjs --list names them)"
  fi
  if [ -f "$losses" ]; then
    names="$names
$(bash "$ROOT/scripts/build/recompile_losses.sh" check "$label" "$losses")
     ${recompiled%%$'\n'*}" || status=FAIL
    awk -F'\t' '$1 == "effect" { print $2 "\t" $3 "\t" $4 "\t1\t" $5 }' "$rows.order.tsv" > "$rows.moved.tsv"
    moved="$(bash "$ROOT/scripts/build/out_of_order.sh" check "$label" "$rows.moved.tsv")" || status=FAIL
    # No list, nothing listed.
    if [ ! -f "$ROOT/scripts/build/out_of_order/$label.tsv" ]; then
      moved="     out of order: $(wc -l < "$rows.moved.tsv" | tr -d ' ') new, none listed"
      [ -s "$rows.moved.tsv" ] && status=FAIL
    fi
    names="$names
$moved"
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
    [ -f "$ROOT/scripts/build/inputs/$label.tsv" ] && [ -f "$worked_on" ] || status=FAIL
    names="$names
$(bash "$ROOT/scripts/build/inputs.sh" check "$label" "$worked_on")" || status=FAIL
    names="$names
$(bash "$ROOT/scripts/build/work_counts.sh" check "$label" "$work")
     $worked" || status=FAIL
  elif [ -n "${counts[*]-}" ]; then
    case "$recompiled" in
      *'no hermesc'*) ;;
      *) status=FAIL ;;
    esac
    names="$names
     work counts: not checked, ${recompiled##*$'\n'}"
  fi
  if [ "$parse" -gt "$parse_max" ] || [ "$consts" -gt "$consts_max" ] || [ "$raw" -gt "$raw_max" ] || [ "$lost" -gt "$lost_max" ] || [ "$enum" -gt "$enum_max" ] || [ "$early" -gt "$early_max" ] ||
    [ "$never" -gt "$never_max" ] || [ "$hidden" -gt "$hidden_max" ]; then
    status=FAIL
  fi
  [ "$status" = FAIL ] && : > "$WORK/$n.fail"
  {
    printf '%-4s %s: unparsable %s (ceiling %s), consts written %s (ceiling %s), raw machines %s (ceiling %s), lost blocks %s (ceiling %s), unrecovered for-in %s (ceiling %s), used before declared %s (ceiling %s), never set %s (ceiling %s), hidden %s (ceiling %s)\n' \
      "$status" "$label" "$parse" "$parse_max" "$consts" "$consts_max" "$raw" "$raw_max" "$lost" "$lost_max" "$enum" "$enum_max" "$early" "$early_max" "$never" "$never_max" "$hidden" "$hidden_max"
    if [ "$status" = OK ] && { [ "$parse" -lt "$parse_max" ] || [ "$consts" -lt "$consts_max" ] || [ "$raw" -lt "$raw_max" ] || [ "$lost" -lt "$lost_max" ] || [ "$enum" -lt "$enum_max" ] || [ "$early" -lt "$early_max" ] ||
      [ "$never" -lt "$never_max" ] || [ "$hidden" -lt "$hidden_max" ]; }; then
      printf '     below the ceiling: lower it in %s\n' "$BASELINE"
    fi
    [ "$unprinted" -gt 0 ] && printf '     lost blocks in the first pass, not printed: %s\n' "$unprinted"
    [ -n "$names" ] && printf '%s\n' "$names"
  } > "$res"
  [ -n "$keep" ] && cp "$res" "$keep/ratchet.txt"
}

n=0
matched=
rows=()
while IFS=$'\t' read -r label size bundle parse_max consts_max raw_max lost_max enum_max early_max never_max hidden_max; do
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
  rows+=("$(wc -c < "$path" | tr -d ' ')"$'\t'"$n"$'\t'"$path"$'\t'"$label"$'\t'"$size"$'\t'"$parse_max $consts_max $raw_max $lost_max $enum_max ${early_max:-0} ${never_max:-0} ${hidden_max:-0}")
done < "$BASELINE"
# Up to <jobs> of the rows on stdin at once.
pool() { # <jobs>
  local jobs="$1" running=0 i path label size ceilings
  while IFS=$'\t' read -r _ i path label size ceilings; do
    [ -n "$i" ] || continue
    if [ "$running" -ge "$jobs" ]; then
      wait -n
      running=$((running-1))
    fi
    # shellcheck disable=SC2086
    measure "$i" "$label" "$path" $ceilings "$size" </dev/null &
    running=$((running+1))
  done
  wait
}
# The small samples do not wait for a bundle to finish: each takes little memory.
sorted="$(printf '%s\n' ${rows[@]+"${rows[@]}"} | LC_ALL=C sort -t $'\t' -k1,1nr -k2,2n)"
# One run at a time over the large bundles, across worktrees; its own go side by side.
large=
for row in ${rows[@]+"${rows[@]}"}; do case "$row" in *$'\tlarge\t'*) large=1 ;; esac; done
[ -n "$large" ] && large_lock_acquire "output_ratchets ($ROOT)"
printf '%s\n' "$sorted" | grep -v $'\tsample-' | pool "$JOBS" &
printf '%s\n' "$sorted" | grep $'\tsample-' | pool 3 &
wait
[ -n "$large" ] && large_lock_release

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
