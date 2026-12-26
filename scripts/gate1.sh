#!/usr/bin/env bash
# GATE 1 in one command: every test, then the time for 8,000 accounts.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
cargo test --locked --test cases --test cli --test gate1 --test parsers -- --nocapture
cargo test --locked --release --test timing -- --nocapture
