#!/usr/bin/env bash
# Builds Agave's fixture runners and test library at the pinned commit.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
checkout "$AGAVE_REPO" "$AGAVE_COMMIT" "$WORK/agave"
cd "$WORK/agave"
# LTO and debug info only cost build time and disk here.
export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_INCREMENTAL=0
./cargo stable build --release --locked -j "$JOBS" --manifest-path dev-bins/Cargo.toml \
  --package agave-conformance --lib \
  --bin test_exec_block --bin test_exec_txn --bin test_exec_instr
mkdir -p "$OUT/agave"
rel="${CARGO_TARGET_DIR:-dev-bins/target}/release"
cp "$rel"/test_exec_{block,txn,instr} "$rel/libagave_conformance.so" "$OUT/agave/"
strip --strip-debug "$OUT"/agave/*
ls -la "$OUT/agave"
