#!/usr/bin/env bash
# GATE 2 in one command: gate2.sh [set]... (default: block txn instr)
# Runs both patched clients over public fixtures and lets statesyn compare
# them. Builds and fetches what is missing.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
cd "$ROOT"
sets=("$@"); [[ ${#sets[@]} -gt 0 ]] || sets=(block txn instr)
[[ -f "$OUT/agave-capture/lib.so" ]] || scripts/build-patched.sh agave agave-capture agave-capture
[[ -f "$OUT/firedancer-capture/lib.so" ]] || scripts/build-patched.sh firedancer firedancer-capture firedancer-capture
cargo build -q --release --locked --manifest-path harness/Cargo.toml
harness="${CARGO_TARGET_DIR:-harness/target}/release/statesyn-harness"
scripts/fetch-vectors.sh "${sets[@]}"
allow_large_reservations
# Firedancer maps a large workspace per process, so fewer of them.
declare -A shards=([agave]=$JOBS [firedancer]=$(((JOBS + 1) / 2)))
for set in "${sets[@]}"; do
  for client in agave firedancer; do
    dir="$WORK/captures/$client/$set"
    rm -rf "$dir"
    start=$(date +%s) pids=() failed=0
    for ((i = 0; i < shards[$client]; i++)); do
      "$harness" run "$client" "$OUT/$client-capture/lib.so" "$set" "$WORK/vectors/stable/$set" \
        "$dir" "$i/${shards[$client]}" > "$WORK/logs/run-$client-$set-$i.log" 2>&1 &
      pids+=($!)
    done
    for pid in "${pids[@]}"; do
      wait "$pid" || failed=1
    done
    if ((failed)); then
      echo "$client stopped early on set $set. Details are only in the local log files."
      # Before the first output it is a start-up failure, which is safe to show.
      [[ -n "$(find "$dir" -name '*.out' -print -quit 2>/dev/null)" ]] || tail -qn 5 "$WORK/logs/run-$client-$set-"*.log
      exit 1
    fi
    echo "$client $set: $(find "$dir" -name '*.out' | wc -l) outputs in $(($(date +%s) - start))s"
  done
  "$harness" check "$set" "$WORK/vectors/stable/$set" "$WORK/captures/agave/$set" \
    "$WORK/captures/firedancer/$set" "$WORK/logs/check-$set.txt"
done
