#!/usr/bin/env bash
# GATE 3B in one command: a real local chain, replayed from genesis by each
# client on its own, first without a fault and then with planted faults.
# Builds and fetches what is missing. Everything stays on this machine.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
cd "$ROOT"
min_slots=150 # the gate asks for 100
step() { echo "== $* (after $SECONDS s)"; }
[[ -f "$OUT/chain-agave/agave-ledger-tool" ]] || scripts/build-chain.sh agave
[[ -f "$OUT/chain-firedancer/firedancer-dev" ]] || scripts/build-chain.sh firedancer
[[ -f "$OUT/stock-firedancer/firedancer-dev" ]] || scripts/build-stock-firedancer.sh
[[ -x "$OUT/solcap-tools" ]] || scripts/build-solcap-tools.sh
ag="$OUT/chain-agave" fd="$OUT/chain-firedancer"
cargo build -q --release --locked
(cd chain && cargo build -q --release --locked --package statesyn-chain)
statesyn="$ROOT/target/release/statesyn" tool="$ROOT/chain/target/release/statesyn-chain"
if [[ ! -x "$fd/blockstore2shredcap" ]]; then
  mkdir -p "$fd/include/rocksdb"
  cp "$ag/rocksdb/c.h" "$fd/include/rocksdb/c.h"
  gcc -O2 -I"$fd/include" "$fd/blockstore2shredcap.c" "$ag"/rocksdb/lib{rocksdb,lz4}.a \
    -lzstd -lstdc++ -lpthread -ldl -lm -o "$fd/blockstore2shredcap"
fi
allow_large_reservations
sudo prlimit --pid $$ --nofile=1048576:1048576

# A new directory for every run, so nothing old has to be removed.
dir="$WORK/chain-$(date +%Y%m%d-%H%M%S)" logs="$WORK/logs"
mkdir -p "$dir"
ledger="$dir/ledger"

step "Agave produces the chain"
port=18899
off=()
while read -r feature _; do
  [[ $feature == "#"* ]] || off+=(--deactivate-feature "$feature")
done < chain/deactivated-features.txt
"$ag/solana-test-validator" --ledger "$ledger" --reset --log --bind-address 127.0.0.1 \
  --rpc-port $port --faucet-port 19900 --mint "$("$tool" address mint)" \
  --limit-blockstore-size 1000000000 --slots-per-epoch 64 "${off[@]}" > "$logs/validator.log" 2>&1 &
validator=$!
trap 'kill $validator 2>/dev/null || true' EXIT
last=$(timeout 600 "$tool" drive $port $min_slots "$dir/blocks.json") || {
  grep -E "ERROR|panicked" "$logs/validator.log" | tail -n 20
  tail -n 5 "$logs/validator.log"
  exit 1
}
# Not INT: bash makes background programs ignore it.
kill $validator
wait $validator || true
trap - EXIT

step "Agave replays it from genesis, up to slot $last"
verify() { # <copy of the ledger> <arguments>
  cp -r "$ledger" "$dir/$1"
  timeout 300 "$ag/agave-ledger-tool" --ledger "$dir/$1" verify --no-snapshot --halt-at-slot "$last" \
    --abort-on-invalid-block "${@:2}" > "$logs/$1.log" 2>&1 || { tail -n 20 "$logs/$1.log"; return 1; }
}
echo "{\"libpath\": \"$ag/libstatesyn_geyser.so\"}" > "$dir/plugin.json"
STATESYN_WRITES="$dir/writes" verify ledger-writes --geyser-plugin-config "$dir/plugin.json" &
writes=$!
verify ledger-slots --record-slots "$dir/slots.json" --record-slots-config accounts
wait $writes
"$tool" describe "$dir/slots.json" "$dir/blocks.json" $min_slots
"$tool" capture "$dir/writes" "$dir/slots.json" "$dir/blocks.json" "$dir/agave.solcap" "$dir/base.solcap"

step "The blocks are converted for Firedancer"
timeout 300 "$fd/blockstore2shredcap" --rocksdb "$ledger/rocksdb" --out "$dir/shreds.pcapng.zst" --zstd \
  > "$logs/shredcap.log" 2>&1 || { tail -n 20 "$logs/shredcap.log"; exit 1; }

# replay <name> [VARIABLE=value]...: Firedancer replays the chain from genesis.
# Its log says where hashes differ, so it is shown only if the replay never began.
replay() {
  local name=$1 run="$dir/firedancer-$1" ok=0 binary="$fd/firedancer-dev"
  shift
  mkdir -m 700 "$run"
  cat > "$run/config.toml" <<TOML
name = "statesyn"
user = "$(id -un)"
telemetry = false
[paths]
    base = "$run"
    snapshots = "$run"
    accounts = "$run/accounts.db"
    genesis = "$ledger/genesis.bin"
[log]
    path = "$run/log"
    level_stderr = "ERR"
[layout]
    mode = "efficient"
    affinity = "f9"
    execrp_tile_count = 1
[hugetlbfs]
    max_page_size = "huge"
[accounts]
    max_accounts = 1000000
    cache_size_gib = 4
[runtime]
    max_live_slots = 32
    bank_cache_cnt = 4
    stake_delegation_cache_cnt = 100000
    program_cache_size_mib = 512
[tiles.gui]
    enabled = false
[tiles.rpc]
    enabled = false
[development]
    fixed_fec_sets = false
    [development.genesis]
        validate_genesis_hash = false
        max_file_size_mib = 64
    [development.accdb]
        partition_size_gib = 1
    [development.ledger_input]
        path = "$dir/shreds.pcapng.zst"
        end_slot = $last
    [development.backtest]
        root_distance = 2
TOML
  if [[ $name == stock ]]; then
    binary="$OUT/stock-firedancer/firedancer-dev"
  else
    cat >> "$run/config.toml" <<TOML
[capture]
    capture_start_slot = 1
    solcap_capture = "$dir/$name.solcap"
TOML
  fi
  sudo env FD_BACKTEST_SHARED_HOST=1 "$@" timeout 300 "$binary" backtest \
    --config "$run/config.toml" --no-watch > "$run/stderr" 2>&1 || ok=$?
  sudo chown -R "$(id -u):$(id -g)" "$dir"
  if ((ok)); then
    echo "Firedancer stopped with exit code $ok."
    if grep -q "replaying from slot" "$run/log"; then
      echo "The replay had begun. Details are only in the local log files."
      # Shown: errors of the input files and of starting the program. Those do
      # not come from executing a block.
      grep -h "^ERR" "$run/log" | grep -E "No bank hash available|no slots to replay|from backtest source| src/(util|app|disco)/|\[(un)?privileged_init\]" || true
    else
      grep -hv "^INFO" "$run/log" "$run/stderr" | tail -n 40
    fi
    return 1
  fi
}

# check <name>: only pass or fail.
check() {
  "$tool" clean "$dir" "$dir/$1.solcap" "$statesyn" "$OUT/solcap-tools" "$dir/$1-details.json" ||
    { echo "Stopped. Details are only in local files in the work directory."; exit 1; }
}
# The unpatched client compares every bank hash with Agave's and stops at the
# first one that differs.
step "The chain without a fault, Firedancer without any patch"
stock=PASS
replay stock || stock=FAIL
echo $stock
step "The chain without a fault"
replay clean
check clean
[[ $stock == PASS ]]
step "The same, with the settings of the faulted runs and no fault"
replay none STATESYN_FAULT=none
check none

step "Planted faults"
"$tool" plan "$dir"
while IFS=$'\t' read -r fault key slot; do
  replay "$fault" STATESYN_FAULT="$fault" STATESYN_FAULT_KEY="$key" STATESYN_FAULT_SLOT="$slot" \
    STATESYN_FAULT_LOG="$dir/$fault.log" < /dev/null
done < "$dir/plan.tsv"
step "One example: the wrong token amount"
"$statesyn" first-divergence "$dir/agave.solcap" "$dir/token_amount.solcap" --strict \
  --base "$dir/base.solcap" --txn-index shifted || (($? == 1))
step "All faults"
if "$tool" measure "$dir" "$statesyn" "$OUT/solcap-tools"; then
  echo "GATE 3B passed"
else
  echo "GATE 3B did not pass"
  exit 1
fi
