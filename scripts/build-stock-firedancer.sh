#!/usr/bin/env bash
# Builds firedancer-dev without any patch, into work/out/stock-firedancer. It
# must accept the chain of Phase 3B too, or the patch would hide something.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
checkout "$FIREDANCER_REPO" "$FIREDANCER_COMMIT" "$WORK/stock-firedancer"
cd "$WORK/stock-firedancer"
[[ -z "$(git status --porcelain --untracked-files=no)" ]]
export MACHINE=linux_gcc_x86_64
built=$(make -s objdir | tail -n 1)/bin/firedancer-dev
log="$WORK/logs/build-stock-firedancer.log"
make -j"$JOBS" "$built" > "$log" 2>&1 || { tail -n 60 "$log"; exit 1; }
mkdir -p "$OUT/stock-firedancer"
cp "$built" "$OUT/stock-firedancer/"
strip --strip-debug "$OUT/stock-firedancer/firedancer-dev"
