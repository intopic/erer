# Progress

**Phase:** 3. GATE 0, 1 and 2 passed. GATE 3 has not run yet.

## Done

- Machine and Actions limits checked.
- Current sources read: Agave, Firedancer, protosol, test-vectors,
  solcap-tools, solfuzz-agave (archived), SIMD-0215.
- Existing tools found and probed (D1). Account hash fields found (D2).
  Pins (D3). Scope narrowed by the maintainer (D1). DESIGN.md written.
- GATE 0, MEASURED in Actions (`results/phase0/gate0.txt`): both clients pass
  the same 570 block and 7,594 transaction fixtures.
- Library and CLI. GATE 1, MEASURED locally (`results/phase1/gate1-local.txt`):
  10,000 of 10,000 random planted differences located exactly (slot, accounts,
  first transaction) against an independent brute-force check; 10,000 pairs
  with equal state and different listings give no difference, with and without
  `--strict`; 200,000 mutated files give no panic; 8,000 accounts take 39 ms
  (solcap, 16 MB per side) or 87 ms (JSON against solcap), files in memory.
  Rerun after the `at_latest` fix (`gate1-local-2.txt`): same numbers, and
  without `--base` no transaction is wrongly called exact.
- Coverage-guided fuzzing, MEASURED in Actions (`results/phase1/fuzz-ci.txt`):
  13.7 and 8.2 million runs, no crash. It runs only in CI.
- LtHash code matches the known answers that both clients test against.
- GATE 2, MEASURED in Actions (`results/phase2/gate2.txt`): 55,236 public
  fixtures compared (569 blocks, 7,594 transactions, 47,073 instructions), one
  block rejected by both clients, 0 false alarms with and without `--strict`.
  For all 569 blocks the accounts hash recomputed from the capture equals the
  one each client computed.

## What GATE 2 does and does not show

- The 569 blocks are the strong part: real captures, written during execution.
- Transactions and instructions are weaker evidence. The clients' harnesses
  return lists of changed accounts there, and statesyn compares those lists.

## Next step

Phase 3: `patches/firedancer-faults.patch` plants the faults and logs the truth.
First count which faults the public blocks reach, without running statesyn on
them. Then freeze the list of 50 with its 15 hold-out faults, and only then
measure.

## Commands

GATE 0 on Ubuntu or WSL 2 (needs git, build-essential, rustup, libudev-dev,
libclang-dev, pkg-config, protobuf-compiler):

    scripts/gate0.sh

GATE 1 on any system with Rust:

    scripts/gate1.sh

GATE 2 on Ubuntu or WSL 2 (same packages as GATE 0; needs sudo once, to allow
large memory reservations):

    scripts/gate2.sh

Probe of existing tools (needs Python 3 and Rust):

    git clone https://github.com/firedancer-io/solcap-tools
    git -C solcap-tools checkout 44dc8e2a5c65435daf57b009c108234f316224f7
    cargo build --manifest-path solcap-tools/Cargo.toml
    python3 scripts/probe_existing_tools.py solcap-tools/target/debug/solcap-tools /tmp/statesyn-probe

The probe deletes and recreates its output directory (the second argument).

## Limits

- Development machine: 2 cores, 8 GB RAM, about 20 GB free disk, WSL 2 enabled
  but no distribution installed. Neither client will be built there.
- Actions, public repository, standard Linux runner: 4 cores, 16 GB RAM, 14 GB
  disk, 6 hours per job, 20 jobs at once, 10 GB cache, 500 MB artifacts (GitHub
  Free, plan ASSUMED).
- Public fixtures at the pinned commit: 72,488 in `stable/`, of which 570 are
  blocks and 7,594 are transactions.

## Open problems

None known.
