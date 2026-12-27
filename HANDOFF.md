# Handoff

What someone needs to use statesyn from another project, or to continue here.
Results and their raw files are in [PROGRESS.md](PROGRESS.md), reasons in
[DECISIONS.md](DECISIONS.md), rules of comparison in [DESIGN.md](DESIGN.md).

## What it is

A Rust library and command line tool. It takes one capture from Agave and one
from Firedancer of the same blocks, and names the first slot, the first
transaction, and the accounts and fields where the state differs. It says when
the captures do not allow an exact answer. It does not say which client is
right.

## Use it as a library

Depend on an exact commit. There is no release and no stable API:

    [dependencies]
    statesyn = { git = "https://github.com/intopic/erer", rev = "<full commit>" }

    let report = statesyn::compare::compare(
        &statesyn::load(path_a)?,
        &statesyn::load(path_b)?,
        &statesyn::compare::Options { first_only: true, ..Default::default() },
    )?;

- `Report.different` is the verdict. `divergences[0]` is the first one.
- `transaction.certainty`: `exact`, `at_latest` (see `earlier_unchecked`) or
  `candidates`. Only `exact` may be treated as a fact about the transaction.
- `unverified` accounts were written by one side only, and their earlier state
  is unknown. They are not differences. Pass `Options.base` with every account
  that exists before the first slot, and they disappear.
- `warnings` must not be ignored: they mean that a capture is incomplete or
  that hashes and accounts contradict each other.
- `strict` ignores the hashes in the captures and compares after every
  transaction. It also reports a difference that is gone at the end of the slot.
- Without `strict`, slots with equal bank hashes are not reported. A fault that
  stores something else than it hashes is then found only when the hash shows it.
- Use `TxnIndexing::Shifted` for captures made with the patches in `patches/`,
  and `Native` for Firedancer's own replay. Its counter does not restart in each
  slot, so statesyn counts from the smallest index in the slot.

## Capture from the clients

Both clients are pinned in `pins.env`. `scripts/build-patched.sh` builds their
test libraries with a capture patch, and `harness/` runs block fixtures through
them. A block fixture holds the state before one block and its transactions.

- `patches/agave-capture.patch` and `patches/firedancer-capture.patch` change
  only the test harness of each client, not how it executes blocks.
- Moving to other client commits: change `pins.env`, run `scripts/gate0.sh`,
  then `scripts/gate2.sh`. A patch that no longer applies stops the build.
- `patches/firedancer-faults.patch` is only for measuring statesyn. Never use
  that build for anything else.
- For a real chain see `scripts/gate3b.sh`. There Agave is not patched: the
  Geyser plugin in `chain/plugin` writes down every account write, and
  `statesyn-chain capture` turns that into a capture with transaction indices and
  the state before the first slot. `patches/firedancer-chain.patch` does the same
  for Firedancer's replay. Its planted faults do nothing unless `STATESYN_FAULT`
  is set. The chain has its own Agave release, `chain/pins.env`, see D6.
- One Firedancer process maps about 22 GB of address space and uses little of
  it. `vm.overcommit_memory=1` is needed.

## Check that everything still works

| Gate | Command | Time |
|---|---|---|
| 0, both clients pass the public fixtures | `scripts/gate0.sh` | 16 min, of which 15 building |
| 1, library alone | `scripts/gate1.sh` | 1 min |
| 2, no false alarms | `scripts/gate2.sh` | 12 min, of which 10 building |
| 3, planted faults | `scripts/gate3.sh all` | 5 min, after GATE 2 |
| 3B, a real chain | `scripts/gate3b.sh` | 25 min, of which 22 building |

Times are MEASURED on a standard Actions runner with 4 cores, for the first
run. Later runs reuse the builds in `work/`. Gates 0, 2, 3 and 3B need Ubuntu and
the packages listed in PROGRESS.md. They are written to run under WSL 2 too, but
that has NOT been tested: the development machine has no WSL distribution.

## Known limits

- The exact transaction needs indices from both clients, so the Agave capture
  patch or the Geyser plugin. With Agave's own JSON only slot and accounts are certain.
- Give `base` whenever you can. Without it an account that only one client wrote
  cannot be judged.
- At the pinned commits no transaction in the public block fixtures succeeds.
  Blocks therefore test slot start, slot end, fees and rollback, but not
  execution. Execution was tested on single public transactions and on the chain
  of Phase 3B, which is small and holds only ordinary transactions.
- Transaction and instruction effects hold a 64-bit hash in place of account
  data. statesyn then finds the account, but not the differing bytes.
- No LICENSE file yet. Nobody but the author may reuse the code until there is
  one.
- `harness/` is a test harness, not a stable interface.
