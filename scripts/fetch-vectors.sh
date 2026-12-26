#!/usr/bin/env bash
# Fetches only the public fixture sets named as arguments (default: block txn).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
dir="$WORK/vectors"
sets=("$@"); [[ ${#sets[@]} -gt 0 ]] || sets=(block txn)
[[ -d "$dir/.git" ]] || { git init -q "$dir"; git -C "$dir" remote add origin "$VECTORS_REPO"; }
git -C "$dir" config extensions.partialClone origin
git -C "$dir" config remote.origin.promisor true
git -C "$dir" config remote.origin.partialclonefilter blob:none
git -C "$dir" sparse-checkout set --no-cone "${sets[@]/#//stable/}"
git -C "$dir" fetch -q --depth 1 --filter=blob:none origin "$VECTORS_COMMIT"
git -C "$dir" -c advice.detachedHead=false checkout -q --force --detach "$VECTORS_COMMIT"
for s in "${sets[@]}"; do echo "$s: $(find "$dir/stable/$s" -name '*.fix' | wc -l) fixtures"; done
