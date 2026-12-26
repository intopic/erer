#!/usr/bin/env bash
# build-patched.sh <agave|firedancer> <name> <patch>...
# Builds one client's test library with patches from patches/ applied, in its
# own checkout, into work/out/<name>.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
client=$1 name=$2
shift 2
if [[ $client == agave ]]; then repo=$AGAVE_REPO commit=$AGAVE_COMMIT; else repo=$FIREDANCER_REPO commit=$FIREDANCER_COMMIT; fi
checkout "$repo" "$commit" "$WORK/$name"
cd "$WORK/$name"
git checkout -q --force .
for patch in "$@"; do git apply "$ROOT/patches/$patch.patch"; done
log="$WORK/logs/build-$name.log"
mkdir -p "$OUT/$name"
if [[ $client == agave ]]; then
  export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_INCREMENTAL=0
  ./cargo stable build --release --locked -j "$JOBS" --manifest-path dev-bins/Cargo.toml \
    --package agave-conformance --lib > "$log" 2>&1 || { tail -n 60 "$log"; exit 1; }
  built=dev-bins/target/release/libagave_conformance.so
else
  export MACHINE=linux_gcc_x86_64
  built=$(make -s objdir | tail -n 1)/lib/libfd_exec_sol_compat.so
  make -j"$JOBS" "$built" > "$log" 2>&1 || { tail -n 60 "$log"; exit 1; }
fi
cp "$built" "$OUT/$name/lib.so"
strip --strip-debug "$OUT/$name/lib.so"
ls -la "$OUT/$name"
