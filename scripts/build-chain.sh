#!/usr/bin/env bash
# build-chain.sh <agave|firedancer>: what Phase 3B needs from one client, into
# work/out/chain-<client>. Agave is not changed.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$ROOT/chain/pins.env"
client=$1
out="$OUT/chain-$client"
log="$WORK/logs/build-chain-$client.log"
mkdir -p "$out"
if [[ $client == agave ]]; then
  checkout "$AGAVE_REPO" "$CHAIN_AGAVE_COMMIT" "$WORK/chain-agave"
  cd "$WORK/chain-agave"
  # The plugin is a Rust library that Agave loads: same compiler, or nothing.
  diff <(grep channel rust-toolchain.toml) <(grep channel "$ROOT/chain/rust-toolchain.toml")
  export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_INCREMENTAL=0
  export CARGO_TARGET_DIR="$WORK/chain-agave-target"
  {
    ./cargo stable build --release --locked -j "$JOBS" --package agave-validator --bin solana-test-validator
    ./cargo stable build --release --locked -j "$JOBS" --manifest-path dev-bins/Cargo.toml --bin agave-ledger-tool
    (cd "$ROOT/chain" && cargo build --release --locked --package statesyn-geyser)
  } > "$log" 2>&1 || { tail -n 60 "$log"; exit 1; }
  built="$CARGO_TARGET_DIR/release"
  cp "$built"/{solana-test-validator,agave-ledger-tool,libstatesyn_geyser.so} "$out/"
  strip --strip-debug "$out"/{solana-test-validator,agave-ledger-tool,libstatesyn_geyser.so}
  # RocksDB exactly as Agave uses it, for Firedancer's shred converter.
  mkdir -p "$out/rocksdb"
  find "$built/build" \( -name librocksdb.a -o -name liblz4.a \) -exec cp {} "$out/rocksdb/" \;
  header=$(find "${CARGO_HOME:-$HOME/.cargo}/git/checkouts" -path '*/include/rocksdb/c.h' -print -quit)
  cp "$header" "$out/rocksdb/c.h"
else
  checkout "$FIREDANCER_REPO" "$FIREDANCER_COMMIT" "$WORK/chain-firedancer"
  cd "$WORK/chain-firedancer"
  git checkout -q --force .
  git clean -qf src/flamenco/runtime
  git apply "$ROOT/patches/firedancer-chain.patch"
  export MACHINE=linux_gcc_x86_64
  built=$(make -s objdir | tail -n 1)/bin/firedancer-dev
  make -j"$JOBS" "$built" > "$log" 2>&1 || { grep -m 20 -B2 -A8 "error" "$log" || tail -n 60 "$log"; exit 1; }
  cp "$built" contrib/blockstore/blockstore2shredcap.c "$out/"
  strip --strip-debug "$out/firedancer-dev"
fi
ls -la "$out"
