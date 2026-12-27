# Progress

**Phase:** 3B, done. GATE 0, 1, 2, 3 and 3B passed.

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

- GATE 3, MEASURED in Actions (`results/phase3/gate3.txt`): 50 planted faults,
  15 of them held out until this run. A rerun from a clean checkout gave the
  same result for every fault (`gate3-rerun.txt`).
  - In a sequence of 30 slots without `--base`: right slot 50 of 50; slot,
    transaction and all accounts right 49 of 50 (98%), held-out faults 15 of 15.
  - Each changed fixture in a slot of its own, with the state before it: 7,941
    of 7,941 located. Slots the fault did not change: 84,877, no false alarm.
    Without `--base` no transaction was wrongly called exact.
  - The one miss: "fee payout: reward paid to an invalid collector" (fault 27).
    Only the faulted client wrote the account, and without `--base` statesyn
    cannot know that it did not exist before. It said "candidates" and named
    the right place among them. With the state before the block it is exact.
  - solcap-tools: the first mismatch it prints is the right slot in 31 of 50.
    It also prints mismatches in 20 of 20 block sequences without any fault,
    because it reports accounts that only one client lists although the bank
    hashes agree. If the bank hashes are read first, the slot is right in 50
    and the accounts in 48.
  - With Agave's own JSON on one side: slot 50, accounts 47, exact transaction
    0, because that format has no transaction indices. The right transaction is
    among the candidates in 48. How many candidates it lists was not measured.
  - Time to diagnosis, median: 23 ms, solcap-tools 283 ms.

- GATE 3B, MEASURED in Actions (`results/phase3b/gate3b.txt`): a local chain of
  150 consecutive slots and 3 epochs, 636 transactions, none failed. Each client
  replays it from genesis, from its own previous state.
  - No fault: zero differences, with and without `--strict`. The unpatched
    Firedancer also finds its bank hash equal to Agave's in every slot, and so
    does the patched one on the hashing path that the faulted runs use.
  - 7 planted silent faults, each visible in the bank hash 15 slots later:
    statesyn `--strict` names the slot, the transaction (exact) and the account
    in 7 of 7. Without `--strict` it names the later slot in 7 of 7.
  - With Agave's own JSON on one side: slot and account 7, exact transaction 0.
  - solcap-tools: the first mismatch it prints has the right slot and account in
    7 of 7. It names no transaction, and it prints a mismatch for the chain
    without a fault too, so its first mismatch alone does not prove a fault.
  - Time for 150 slots in two runs: statesyn about 85 and 48 ms, solcap-tools
    about 2.7 and 1.5 s.
- Clean rerun of all gates, MEASURED in Actions (`results/clean-rerun/`): all
  build caches deleted, everything built again from one commit. GATE 0, 1, 2, 3
  and 3B passed with the same results as before. The chain is made anew in each
  run, so some of its transactions have another place in the block.

## What GATE 3B does and does not show

- It is one chain from one validator: no forks, no skipped slots, no failed
  transactions. 613 of the 644 instructions are plain transfers, 31 are account
  creation, token, stake and vote program instructions.
- The votes of this protocol version are certificates in the block. The vote
  program is tested with five instructions of a separate vote account.
- The delay is 15 slots every time because the chain was built that way: after
  a chosen write the account rests for 15 slots.
- All seven faults are of one kind: the client stores something else than it
  hashes. They are visible only because the patch reads the accounts back.
- Why solcap-tools prints a mismatch without a fault was not examined here.
  ASSUMED: the same reason as in GATE 3, accounts that only one client lists.

## What GATE 3 does and does not show

- 13 of the 50 faults are measured on slots put together from public
  transactions, see DECISIONS.md D4. No transaction in the public blocks
  succeeds at the pinned commits, so the blocks alone cannot test execution.
- Some faults reach few fixtures: two of them one transaction, twelve of
  them two or three blocks or transactions.
- Fault 47 makes the client hang, so only 2 of 569 blocks were compared.
- The faults are simple and were planted by the same author as the tool. The
  fixed selection rule and the held-out set limit that bias, not remove it.

## What GATE 2 does and does not show

- The 569 blocks are the strong part: real captures, written during execution.
- Transactions and instructions are weaker evidence. The clients' harnesses
  return lists of changed accounts there, and statesyn compares those lists.

## Next step

None in this repository. The maintainer decides what comes next. For another
project that uses statesyn, see HANDOFF.md.

## Commands

GATE 0 on Ubuntu or WSL 2 (needs git, build-essential, rustup, libudev-dev,
libclang-dev, pkg-config, protobuf-compiler):

    scripts/gate0.sh

GATE 1 on any system with Rust:

    scripts/gate1.sh

GATE 2 on Ubuntu or WSL 2 (same packages as GATE 0; needs sudo once, to allow
large memory reservations):

    scripts/gate2.sh

GATE 3 on Ubuntu or WSL 2 (same needs as GATE 2):

    scripts/gate3.sh all

GATE 3B on Ubuntu or WSL 2 (same needs, and libzstd-dev):

    scripts/gate3b.sh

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
