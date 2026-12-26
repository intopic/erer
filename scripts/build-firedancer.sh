#!/usr/bin/env bash
# Builds Firedancer's fixture runner and test library at the pinned commit.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
checkout "$FIREDANCER_REPO" "$FIREDANCER_COMMIT" "$WORK/firedancer"
cd "$WORK/firedancer"
export MACHINE=linux_gcc_x86_64
obj=$(make -s objdir | tail -n 1)
make -j"$JOBS" "$obj/unit-test/test_sol_compat" "$obj/lib/libfd_exec_sol_compat.so" \
  > "$WORK/logs/build-firedancer.log" 2>&1 || { tail -n 60 "$WORK/logs/build-firedancer.log"; exit 1; }
mkdir -p "$OUT/firedancer"
cp "$obj/unit-test/test_sol_compat" "$obj/lib/libfd_exec_sol_compat.so" "$OUT/firedancer/"
ls -la "$OUT/firedancer"
