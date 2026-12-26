#!/usr/bin/env bash
# GATE 3 in one command: gate3.sh <reach [part/parts] | open | holdout | all>
# Runs a copy of Firedancer with planted faults over the public block and
# transaction fixtures.
#   reach    counts the fixtures each fault changes, without running statesyn
#   others   measures statesyn, solcap-tools and the bank hash alone on that
#            set of faults from harness/faults.tsv
# Builds and fetches what is missing.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
cd "$ROOT"
what=$1
[[ -f "$OUT/agave-capture/lib.so" ]] || scripts/build-patched.sh agave agave-capture agave-capture
[[ -f "$OUT/firedancer-faults/lib.so" ]] ||
  scripts/build-patched.sh firedancer firedancer-faults firedancer-capture firedancer-faults
cargo build -q --release --locked --manifest-path harness/Cargo.toml
harness="${CARGO_TARGET_DIR:-harness/target}/release/statesyn-harness"
scripts/fetch-vectors.sh block txn
allow_large_reservations
fixtures="$WORK/vectors/stable" agave="$WORK/captures/agave"
for set in block txn; do
  rm -rf "${agave:?}/$set"
  "$harness" run agave "$OUT/agave-capture/lib.so" "$set" "$fixtures/$set" "$agave/$set" \
    > "$WORK/logs/run-agave-$set-0.log" 2>&1 ||
    { echo "agave stopped early. Details are only in the local log file."; exit 1; }
done
common=("$OUT/firedancer-faults/lib.so" harness/faults.tsv "$fixtures" "$agave" "$WORK/faults")
if [[ $what == reach ]]; then
  "$harness" reach "${common[@]}" "${2:-0/1}"
  exit
fi
cargo build -q --release --locked
statesyn="${CARGO_TARGET_DIR:-target}/release/statesyn"
[[ -x "$OUT/solcap-tools" ]] || scripts/build-solcap-tools.sh
if "$harness" measure "${common[@]}" "$what" "$statesyn" "$OUT/solcap-tools"; then
  echo "GATE 3 passed on fault set $what"
else
  echo "GATE 3 did not pass on fault set $what"
  exit 1
fi
