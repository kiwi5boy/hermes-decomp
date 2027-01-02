#!/usr/bin/env bash
# Every gate this project has, in one command.
#
# The bytecode round trip proves the decoder reads a file and runs what it
# produced. It says nothing about whether the emitted JavaScript even parses,
# which is how 2987 modules of one build were unparsable while every gate was
# green. So the parse check runs here too, against a recorded ceiling per
# bundle rather than against zero, and fails on the way up.
#
# Usage: bash scripts/build/gates.sh [--quick] [--bundles] [--serial] [--nextest]
#   --quick    skip the parse check and the output ratchets, which decompile
#              whole bundles
#   --bundles  run the output ratchets on the large bundles too
#   --serial   one gate at a time with output streamed, the way this script used
#              to run; for reading a failure as it happens
#   --nextest  run the tests with cargo-nextest (plus `cargo test --doc`, which
#              nextest does not run)
#   --only=L1,L2  ratchet only these bundles (labels in output_baseline.tsv); the
#              run then ends "partial", never "all gates passed"
#   --sample   after the ratchets, show the sample modules of each bundle they
#              decompiled (scripts/build/sample_modules.tsv) against the latest
#              feat-s3 snapshot (scripts/measure/snapshot.sh): which changed, and
#              their undeclared names. Reads the ratchets' own outputs, so it adds
#              seconds, not a decompile. Report only; the diffs are kept in
#              <log dir>/samples/<label>/. SAMPLE_AGAINST names another snapshot.
#
# Gates run in two lanes. Cargo holds one lock per profile (target/debug,
# target/release), so the debug lane and the release lane build side by side:
#
#   debug lane    clippy -> tests
#   release lane  release build -> { v99 whole-program tests, round trip,
#                                    parse check, output ratchets }   (together)
#
# Everything after the release build reads the binary it made, so none of it
# starts until that build passes; if it fails, they are reported as not run
# rather than judging whatever binary was built last.
#
# Each gate writes target/gates/<commit>-<time>/<gate>.log (GATES_LOG_DIR
# overrides). The console gets a line as each gate starts and ends, then a
# summary in a fixed order with the tail of every failing log.
#
# RATCHET_JOBS (default 3) and ROUNDTRIP_JOBS (default: cores) cap the fan-out
# inside those two gates. Cores are what limits the ratchets: six bundles, three at once,
# peak at 15 GB together.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

QUICK=0
BUNDLES=
SERIAL=0
NEXTEST=0
ONLY=
SAMPLE=0
for arg in "$@"; do
  case "$arg" in
    --quick) QUICK=1 ;;
    --bundles) BUNDLES=--bundles ;;
    --serial) SERIAL=1 ;;
    --nextest) NEXTEST=1 ;;
    --only=*) ONLY="${arg#--only=}" ;;
    --sample) SAMPLE=1 ;;
    *) printf 'gates: unknown argument %s\n' "$arg" >&2; exit 2 ;;
  esac
done

DECOMP="${DECOMP:-$ROOT/target/release/hermes-decomp}"
BASELINE="$ROOT/scripts/build/syntax_baseline.tsv"
STAMP="$(git rev-parse --short HEAD 2>/dev/null || echo nogit)$(git diff --quiet HEAD 2>/dev/null || echo -dirty)"
LOGDIR="${GATES_LOG_DIR:-$ROOT/target/gates/$STAMP-$(date +%Y%m%d-%H%M%S)}"
mkdir -p "$LOGDIR"
START=$SECONDS

# The HBC 99 bundle tests (tests/v99_bundle.rs) read the bench copy when this
# machine has one; elsewhere they print [skip].
if [ -z "${HBC_V99_BUNDLE:-}" ] && [ -f "C:/apks/bench/coachrx-2.1.233.hbc" ]; then
  export HBC_V99_BUNDLE="C:/apks/bench/coachrx-2.1.233.hbc"
fi

ORDER=() # gate names in summary order

clock() { # seconds since start, as m:ss
  local s=$((SECONDS - START))
  printf '%d:%02d' $((s / 60)) $((s % 60))
}

# gate <name> <command...>: run one gate, log to $LOGDIR/<name>.log, record its
# exit code in <name>.rc and its duration in <name>.time.
gate() {
  local name="$1"; shift
  local log="$LOGDIR/$name.log" t0=$SECONDS rc
  printf '[%s] start %s\n' "$(clock)" "$name"
  if [ "$SERIAL" -eq 1 ]; then
    printf '\n=== %s ===\n' "$name"
    "$@" 2>&1 | tee "$log"
    rc=${PIPESTATUS[0]}
  else
    "$@" > "$log" 2>&1
    rc=$?
  fi
  echo "$rc" > "$LOGDIR/$name.rc"
  echo $((SECONDS - t0)) > "$LOGDIR/$name.time"
  if [ "$rc" -eq 0 ]; then
    printf '[%s] ok    %s\n' "$(clock)" "$name"
  else
    printf '[%s] FAIL  %s (exit %s)\n' "$(clock)" "$name" "$rc"
  fi
  return "$rc"
}

# not_run <name> <why>: record a gate that could not run as a failure.
not_run() {
  printf 'not run: %s\n' "$2" > "$LOGDIR/$1.log"
  echo 125 > "$LOGDIR/$1.rc"
  echo 0 > "$LOGDIR/$1.time"
  printf '[%s] FAIL  %s (not run: %s)\n' "$(clock)" "$1" "$2"
}

# Run in the background unless --serial.
lane() {
  if [ "$SERIAL" -eq 1 ]; then "$@"; else "$@" & fi
}

# --- the gates ---------------------------------------------------------------

run_tests() {
  python -I "$ROOT/scripts/measure/order_test.py" || return $?
  python -I "$ROOT/scripts/measure/loader_test.py" || return $?
  python -I "$ROOT/scripts/measure/module_test.py" || return $?
  python -I "$ROOT/scripts/measure/input_test.py" || return $?
  python -I "$ROOT/scripts/measure/work_test.py" || return $?
  python -I "$ROOT/scripts/measure/repeated_props_test.py" || return $?
  if [ "$NEXTEST" -eq 1 ]; then
    cargo nextest run --workspace --no-fail-fast || return $?
    cargo test --workspace --doc
  else
    cargo test --workspace
  fi
}

run_parse_check() {
  local status=0 bundle flags ceiling out
  if [ ! -x "$DECOMP" ] && [ ! -x "$DECOMP.exe" ]; then
    printf 'skip: decompiler not found at %s\n' "$DECOMP"
    return 1
  fi
  while IFS=$'\t' read -r bundle flags ceiling; do
    case "$bundle" in ''|'#'*) continue ;; esac
    if [ ! -f "$ROOT/$bundle" ]; then
      printf 'skip: %s is not on this machine\n' "$bundle"
      continue
    fi
    out="$(mktemp -t gates_syntax_XXXXXX)"
    rm -f "$ROOT/$bundle.hdcache"
    # shellcheck disable=SC2086
    "$DECOMP" decompile "$ROOT/$bundle" $flags -o "$out" >/dev/null 2>&1
    if node --experimental-vm-modules "$ROOT/scripts/build/syntax_check.mjs" "$out" --max "$ceiling"; then
      printf 'OK   parse %s (ceiling %s)\n' "$bundle" "$ceiling"
    else
      printf 'FAIL parse %s (ceiling %s)\n' "$bundle" "$ceiling"
      status=1
    fi
    rm -f "$out"
  done < "$BASELINE"
  return "$status"
}

# The sample modules of every bundle the ratchets kept, against the latest
# snapshot's output of the same bundle when there is one.
run_samples() {
  local kept="$LOGDIR/kept" snap ref label d
  snap="$(ROOT="$ROOT"; . "$ROOT/scripts/measure/large_lock.sh"; large_lock_root)"
  ref=
  [ -f "$snap/${SAMPLE_AGAINST:-feat-s3}.latest" ] && ref="$snap/$(cat "$snap/${SAMPLE_AGAINST:-feat-s3}.latest")"
  printf 'against: %s\n' "${ref:-no snapshot (texts not compared)}"
  for d in "$kept"/*/; do
    [ -f "$d/out.js" ] || continue
    label="$(basename "$d")"
    printf '%s\n' "$label"
    # shellcheck disable=SC2046
    bash "$ROOT/scripts/measure/sample_check.sh" "$label" "$d/out.js" \
      $([ -n "$ref" ] && [ -f "$ref/$label/out.js" ] && echo "$ref/$label/out.js") \
      --save "$LOGDIR/samples/$label" | sed 's/^/  /'
    rm -f "$d/out.js"
  done
}

debug_lane() {
  gate clippy cargo clippy --workspace --all-targets -- -D warnings
  gate tests run_tests
}

release_lane() {
  # The round trip and the parse check run the release binary; build it from the
  # code under test first, otherwise they judge whatever was built last.
  if ! gate release-build cargo build --release -p hbc-decomp-cli; then
    [ -n "${HBC_V99_BUNDLE:-}" ] && not_run v99-whole-program "release build failed"
    not_run round-trip "release build failed"
    if [ "$QUICK" -eq 0 ]; then
      not_run parse-check "release build failed"
      not_run output-ratchets "release build failed"
    fi
    return
  fi
  # The whole-program HBC 99 checks are #[ignore]d for `cargo test`: in a debug
  # build one module of the bundle takes minutes. Run them optimised.
  if [ -n "${HBC_V99_BUNDLE:-}" ]; then
    lane gate v99-whole-program cargo test --release -p hbc-decomp --test v99_bundle -- --include-ignored
  fi
  lane gate round-trip bash "$ROOT/scripts/build/roundtrip.sh"
  if [ "$QUICK" -eq 0 ]; then
    lane gate parse-check run_parse_check
    # A value that is wrong but defined passes the parse check; these count the
    # classes the identity work met (IDENTITY_PLAN.md §3).
    # shellcheck disable=SC2086
    if [ "$SAMPLE" -eq 1 ]; then
      lane sh_ratchets_then_samples
    else
      lane gate output-ratchets bash "$ROOT/scripts/build/output_ratchets.sh" $BUNDLES ${ONLY:+--only "$ONLY"}
    fi
  fi
  wait
}

# --sample: the ratchets keep their outputs, then the samples read them.
sh_ratchets_then_samples() {
  # shellcheck disable=SC2086
  RATCHET_KEEP="$LOGDIR/kept" gate output-ratchets bash "$ROOT/scripts/build/output_ratchets.sh" $BUNDLES ${ONLY:+--only "$ONLY"}
  gate samples run_samples
}

# --- run ---------------------------------------------------------------------

printf 'gates: logs in %s\n' "$LOGDIR"

# The lanes run in the background: an interrupt stops them too, not just this shell.
trap 'printf "\ngates: interrupted\n"; trap - INT TERM; kill 0' INT TERM

ORDER+=(fmt clippy tests release-build)
[ -n "${HBC_V99_BUNDLE:-}" ] && ORDER+=(v99-whole-program)
ORDER+=(round-trip)
[ "$QUICK" -eq 0 ] && ORDER+=(parse-check output-ratchets)
[ "$QUICK" -eq 0 ] && [ "$SAMPLE" -eq 1 ] && ORDER+=(samples)

# fmt takes seconds and fails most often; it runs first and alone.
gate fmt cargo fmt --all -- --check

lane debug_lane
lane release_lane
wait

# --- summary -----------------------------------------------------------------

printf '\n=== summary (%s) ===\n' "$(clock)"
failed=0
for name in "${ORDER[@]}"; do
  rc="$(cat "$LOGDIR/$name.rc" 2>/dev/null || echo missing)"
  t="$(cat "$LOGDIR/$name.time" 2>/dev/null || echo 0)"
  if [ "$rc" = 0 ]; then
    printf 'OK   %-20s %4ss\n' "$name" "$t"
  else
    printf 'FAIL %-20s %4ss (exit %s)\n' "$name" "$t" "$rc"
    failed=1
  fi
done

if [ "$SERIAL" -eq 0 ]; then
  # The two gates whose output is the result, not just a pass/fail.
  for name in round-trip output-ratchets samples; do
    [ -f "$LOGDIR/$name.log" ] || continue
    printf '\n--- %s ---\n' "$name"
    if [ "$name" = round-trip ]; then tail -n 6 "$LOGDIR/$name.log"; else cat "$LOGDIR/$name.log"; fi
  done
  for name in "${ORDER[@]}"; do
    rc="$(cat "$LOGDIR/$name.rc" 2>/dev/null || echo missing)"
    [ "$rc" = 0 ] && continue
    case "$name" in round-trip|output-ratchets|samples) continue ;; esac
    printf '\n--- %s (last 40 lines of %s) ---\n' "$name" "$LOGDIR/$name.log"
    tail -n 40 "$LOGDIR/$name.log" 2>/dev/null
  done
fi

printf '\n'
if [ "$failed" -eq 0 ] && [ -n "$ONLY" ]; then
  printf 'passed, partial: ratchets ran only on %s\n' "$ONLY"
elif [ "$failed" -eq 0 ]; then
  printf 'all gates passed\n'
else
  printf 'at least one gate failed\n'
fi
exit "$failed"
