# Shared settings, sourced by the other scripts.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="${STATESYN_WORK:-$ROOT/work}"
OUT="$WORK/out"
JOBS="${JOBS:-$(nproc)}"
source "$ROOT/pins.env"
mkdir -p "$OUT" "$WORK/logs"

# checkout <repo> <commit> <dir>: shallow checkout of one exact commit.
checkout() {
  local repo=$1 commit=$2 dir=$3
  if [[ "$(git -C "$dir" rev-parse -q --verify HEAD 2>/dev/null || true)" != "$commit" ]]; then
    git init -q "$dir"
    git -C "$dir" fetch -q --depth 1 "$repo" "$commit"
    git -C "$dir" -c advice.detachedHead=false checkout -q --force --detach FETCH_HEAD
    # Fixed old timestamps let cargo and make reuse a restored build directory.
    git -C "$dir" ls-files -z | (cd "$dir" && xargs -0 touch -h -d '2020-01-01 00:00:00Z')
  fi
  [[ "$(git -C "$dir" rev-parse HEAD)" == "$commit" ]]
}

# Firedancer reserves 22 GB of address space per worker and uses little of it.
# Linux refuses that by default. The setting lasts until the next restart.
allow_large_reservations() {
  [[ "$(cat /proc/sys/vm/overcommit_memory)" == 1 ]] || sudo sysctl -q vm.overcommit_memory=1
  # It also locks memory. This limit is for this shell and what it starts.
  [[ "$(ulimit -l)" == unlimited ]] || sudo prlimit --pid $$ --memlock=-1:-1
}
