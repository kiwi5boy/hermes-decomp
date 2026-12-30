# The per-row ratchets' commands (check, lower, accept, init), shared by
# bad_variables.sh, recompile_losses.sh, work_counts.sh and out_of_order.sh, which source this after setting:
#   SCRIPT  the script's own path, for its usage and the commands it prints
#   DIR     where the committed lists are, one <label>.tsv per bundle
#   RUN     the suffix of a run's rows, target/ratchets/<label>.<RUN>.tsv
#   KEYS    how many leading columns name a row; the next one is its count
#   KEYDOC  those columns, as `accept` takes them
#   TITLE   what the report line is headed with
#   ROWS    what a row is called
#   MEANS   what a new row says, for the failure message
#
# A list holds `key...<TAB>count` rows. A run fails on a row the list does not
# have and on one whose count rose; rows gone or lower are reported. A column
# after the count is a note, not part of the key: it is shown with the row, and
# `lower` takes it from the run.

name="scripts/build/$(basename "$SCRIPT")"
cmd="${1:-}"
label="${2:-}"
[ -n "$cmd" ] && [ -n "$label" ] || { sed -n '2,/^set /p' "$SCRIPT" | sed '$d; s/^# \{0,1\}//'; exit 2; }
base="$DIR/$label.tsv"
last="$ROOT/target/ratchets/$label.$RUN.tsv"

csort() { LC_ALL=C sort -t $'\t' -k1,1 -k2,2 -k3,3 "$@"; }
# A row's key, and the key as a message shows it. A list git checked out can end
# its lines in CRLF.
keys='{ sub(/\r$/, "") }
  function key(  i, k) { k = $1; for (i = 2; i <= K; i++) k = k "\t" $i; return k }
  function shown(k) { gsub(/\t/, " ", k); return k }
  function note() { return NF > K + 1 ? "\t" $(K + 2) : "" }
  function told(  t) { t = note(); sub(/^\t/, ": ", t); return t }'

case "$cmd" in
  check)
    run="${3:?pairs.tsv}"
    if [ ! -f "$base" ]; then
      printf '     %s: no list for %s yet; start one with: bash %s init %s %s\n' "$TITLE" "$label" "$name" "$label" "$run"
      exit 0
    fi
    # NEW / MORE fail; GONE / FEWER are reported so the list can be lowered.
    awk -F'\t' "$keys"'
      FILENAME == BASE { b[key()] = $(K + 1) + 0; was[key()] = note(); next }
      { k = key(); n = $(K + 1) + 0
        if (!(k in b)) { new++; nl[new] = shown(k) " (" n ")" told() }
        else {
          if (n > b[k]) { more++; ml[more] = shown(k) " (" b[k] " -> " n ")" told() }
          else if (n < b[k]) fewer++
          else if (note() != was[k]) other++
          delete b[k]
        }
      }
      END {
        for (k in b) gone++
        printf "     %s: %d new, %d more, %d fewer, %d gone", TITLE, new, more, fewer, gone
        if (other) printf ", %d the same under another name", other
        printf "\n"
        for (i = 1; i <= new; i++) print "     NEW  " nl[i]
        for (i = 1; i <= more; i++) print "     MORE " ml[i]
        if (fewer + gone + other > 0) print "     lower the list: bash " NAME " lower " LABEL
        if (new + more > 0) { print "     each is " MEANS "; if deliberate: bash " NAME " accept " LABEL " " KEYDOC; exit 1 }
      }' K="$KEYS" LABEL="$label" NAME="$name" TITLE="$TITLE" MEANS="$MEANS" KEYDOC="$KEYDOC" BASE="$base" "$base" "$run"
    ;;
  lower)
    run="${3:-$last}"
    [ -f "$base" ] || { echo "no list $base" >&2; exit 1; }
    [ -f "$run" ] || { echo "no run $run (run the ratchet first)" >&2; exit 1; }
    tmp="$(mktemp)"
    awk -F'\t' "$keys"'
      FILENAME == RUN { r[key()] = $(K + 1) + 0; as[key()] = note(); next }
      { k = key() }
      k in r { n = $(K + 1) + 0; print k "\t" (r[k] < n ? r[k] : n) as[k] }' K="$KEYS" RUN="$run" "$run" "$base" | csort > "$tmp"
    printf 'lowered %s: %d -> %d %s\n' "$label" "$(wc -l < "$base")" "$(wc -l < "$tmp")" "$ROWS"
    mv "$tmp" "$base"
    ;;
  accept)
    shift 2
    [ $# -ge "$KEYS" ] && [ $(( $# % KEYS )) -eq 0 ] || { echo "accept wants $KEYDOC, repeated" >&2; exit 2; }
    [ -f "$last" ] || { echo "no run $last (run the ratchet first)" >&2; exit 1; }
    touch "$base"
    tmp="$(mktemp)"
    cp "$base" "$tmp"
    while [ $# -ge "$KEYS" ]; do
      want="$1"
      for i in $(seq 2 "$KEYS"); do want="$want"$'\t'"${!i}"; done
      shift "$KEYS"
      # Through the environment: awk would read escapes in a -v value.
      c="$(WANT="$want" awk -F'\t' "$keys"'key() == ENVIRON["WANT"] { print $(K + 1) note() }' K="$KEYS" "$last")"
      [ -n "$c" ] || { echo "the last run of $label has no ${want//$'\t'/ }" >&2; rm -f "$tmp"; exit 1; }
      WANT="$want" awk -F'\t' "$keys"'key() != ENVIRON["WANT"]' K="$KEYS" "$tmp" > "$tmp.2"
      printf '%s\t%s\n' "$want" "$c" >> "$tmp.2"
      mv "$tmp.2" "$tmp"
      printf 'accepted %s: %s x%s\n' "$label" "${want//$'\t'/ }" "${c//$'\t'/: }"
    done
    csort "$tmp" > "$base"
    rm -f "$tmp"
    ;;
  init)
    run="${3:-$last}"
    [ -f "$run" ] || { echo "no run $run" >&2; exit 1; }
    mkdir -p "$DIR"
    csort "$run" > "$base"
    printf 'wrote %s: %d %s, %d references\n' "$base" "$(wc -l < "$base")" "$ROWS" "$(awk -F'\t' '{ s += $(K + 1) } END { print s + 0 }' K="$KEYS" "$base")"
    ;;
  *)
    echo "unknown command $cmd (check, lower, accept, init)" >&2
    exit 2
    ;;
esac
