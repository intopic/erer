#!/usr/bin/env bash
# Builds solcap-tools, the baseline of GATE 3 and 3B, into work/out.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
checkout https://github.com/firedancer-io/solcap-tools \
  44dc8e2a5c65435daf57b009c108234f316224f7 "$WORK/solcap-tools"
# It has no lock file of its own.
cp "$ROOT/scripts/solcap-tools.Cargo.lock" "$WORK/solcap-tools/Cargo.lock"
cargo build -q --release --locked --manifest-path "$WORK/solcap-tools/Cargo.toml" --target-dir "$WORK/solcap-tools/target"
cp "$WORK/solcap-tools/target/release/solcap-tools" "$OUT/solcap-tools"
