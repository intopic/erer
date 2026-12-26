#!/usr/bin/env bash
# run-client.sh <agave|firedancer> <fixture set>
# Runs one client over one public fixture set. Client output stays in
# work/logs. Only totals are printed, and nothing else if a fixture fails.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
client=$1 set=$2
fixtures="$WORK/vectors/stable/$set"
total=$(find "$fixtures" -name '*.fix' | wc -l)
((total > 0)) || { echo "no fixtures in set $set"; exit 1; }
log="$WORK/logs/$client-$set.log"
start=$(date +%s)
case $client in
  agave)
    find "$fixtures" -name '*.fix' -print0 |
      xargs -0 -n 32 -P "$JOBS" "$OUT/agave/test_exec_$set" > "$log" 2>&1 || true
    passed=$(grep -c '^OK: ' "$log" || true) ;;
  firedancer)
    allow_large_reservations
    if FD_LOG_PATH="" "$OUT/firedancer/test_sol_compat" --tile-cpus "f,0-$((JOBS - 1))" "$fixtures" > "$log" 2>&1; then
      passed=$(sed -n 's/.*Processed \([0-9]*\) files$/\1/p' "$log" | tail -n 1)
    else
      passed=-1
    fi ;;
  *) echo "unknown client $client"; exit 1 ;;
esac
if [[ "${passed:-0}" != "$total" ]]; then
  echo "$client $set: did not pass. Details are only in the local log file."
  # Without any fixture result this is a start-up failure of the runner, which
  # says nothing about a fixture, so it is safe to show.
  grep -qE '\.fix|FAIL|OK' "$log" || tail -n 15 "$log"
  exit 1
fi
echo "$client $set: $passed/$total passed in $(($(date +%s) - start))s"
