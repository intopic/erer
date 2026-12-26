#!/usr/bin/env bash
# GATE 0 in one command (Ubuntu or WSL 2): build both clients at the pinned
# commits and run the same public fixtures through both.
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
set -euo pipefail
"$here/fetch-vectors.sh" block txn
"$here/build-firedancer.sh"
"$here/build-agave.sh"
for set in block txn; do
  "$here/run-client.sh" agave "$set"
  "$here/run-client.sh" firedancer "$set"
done
echo "GATE 0 passed"
