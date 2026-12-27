# Decisions

## D1. Existing tools already do most of the job: scope narrowed

**Decision (maintainer, 2026-12-26):** build only what is missing: the first
differing transaction, no false alarms, and JSON output with an exit code. No
sketch.

Why: Phase 0 says to stop if existing tools do the whole job, and they do the
core of it.

Consequences: statesyn reads the two existing formats instead of inventing one.
The sketch, minisketch, capacity and overload parts of the gates no longer
apply. The other targets are unchanged. CLAUDE.md has the current gates.

What exists (read in source, 2026-12-26):

- Agave `ledger-tool verify --record-slots --record-slots-config accounts tx`
  writes, per slot, the bank hash parts, every account in the slot's hash with
  its data, and per-transaction results. Its block harness writes the same
  format when `AGAVE_SOLCAP_DIR` is set (`conformance/src/block.rs:290`).
- Firedancer writes a solcap file: every account write with slot and
  transaction index, plus the bank hash parts. Its block harness does so when
  `FD_SOLCAP` is set (`src/flamenco/runtime/tests/fd_sol_compat.c:33`).
- `firedancer-io/solcap-tools` reads both formats. `diff -v 5` lists differing
  slots, accounts and fields. `compare` is interactive and has a key that jumps
  to the first divergence.

MEASURED with `scripts/probe_existing_tools.py`, raw output in
`results/phase0/existing-tools-probe.txt`. Synthetic captures, not captures
from the real clients:

| Case | Result |
|---|---|
| 7 ordinary faults (lamports, owner, executable, data, length, missing write, extra write) | 7/7 correct slot, account and field |
| One side has no writes in the slot, or lacks the slot | 0/2, reports the next slot |
| Same state, but a deleted account keeps old data, or an account is rewritten unchanged | 2/2 false alarms, although bank hashes match |

What no existing tool does, as far as found:

- Name the first differing transaction. solcap has the index of each write;
  the Agave account list does not.
- Compare only what the state hash commits to, which removes those false alarms.
- Machine-readable output and an exit code. `diff` exits 0 on a mismatch.
- The 512-byte sketch. It only saves transfer between two machines. When both
  captures are on one machine it adds nothing over a direct comparison.

## D2. Fields that enter the account hash

Both clients, from source: BLAKE3 XOF, 2048 bytes, over
`lamports (u64 LE) || data || executable (1 byte) || owner || pubkey`.
If lamports is 0 the result is all zeros, whatever the other fields hold.
Rent epoch is not included. Matches SIMD-0215.
Agave: `accounts-db/src/accounts_db.rs:2821` and `:2862`.
Firedancer: `src/flamenco/runtime/fd_hashes.c:7` and `:26`.

Canonical content for statesyn is therefore those fields, and "absent" for any
account with 0 lamports.

## D3. Pins

Both clients pin the same test-vectors commit at these commits. The scripts read
them from `pins.env`.

| Repository | Commit |
|---|---|
| anza-xyz/agave (master, 2026-12-24) | f38fae587587ac14bff370ee8dd7155e4ebfa56b |
| firedancer-io/firedancer (main, 2026-12-24) | 4f0b9cee92f3d68f9efb16cd107e62779ecf6da6 |
| firedancer-io/test-vectors | 6255a657ab11f9ccdebd12888b14583be3621605 |
| firedancer-io/protosol | 6b7c57d4dda4f0f54a1309878d8224df06e1ebab |
| firedancer-io/solcap-tools | 44dc8e2a5c65435daf57b009c108234f316224f7 |

`solfuzz-agave` was archived in November 2026. Agave now has the harness in its
own tree (`conformance/`, `svm/src/conformance/`). `solfuzz` is not public.

## D4. How the planted faults are chosen and measured

Written before statesyn was run on any fault.

- `patches/firedancer-faults.patch` plants 78 candidate faults in a copy of
  Firedancer. `gate3.sh reach` counts how many public fixtures each one
  changes. It does not run statesyn on them.
- `scripts/freeze_faults.py` then chooses 50 by a fixed rule, spread over all
  categories, and holds 15 of them out. Nobody picks a fault by hand.
- The truth is what the faulted client logs about itself (account and stage),
  and whether the fixture's expected output changed. Neither uses statesyn.
- MEASURED (`results/phase3/reach.txt`): 67 of the 78 faults change the state,
  and every change is in the log. No transaction in the 569 public blocks
  succeeds, so 19 of the 67 change no block, all of them in execution or fees.
  Those are measured on the 5,564 public transaction fixtures that write
  accounts. Ten fixtures that write different accounts are put together as one
  slot, the wrong one at a random place. The clients ran each of these
  transactions on its own, not the slot as a whole.
- A fault counts as located only if statesyn names the right slot, calls the
  right transaction (or slot start or end) exact, and names every account that
  the fault wrote wrongly.

## D5. The chain of Phase 3B, and what counts as a silent fault

Written before Firedancer replayed the chain for the first time.

**The chain.** `solana-test-validator` (Agave, one node, loopback only) makes
the blocks. Then each client replays all of them from the genesis file on its
own: Agave with `agave-ledger-tool verify`, Firedancer with `firedancer-dev
backtest`. No state goes from one client to the other. The transactions are in
`chain/src/drive.rs`; all of them must succeed. Epochs have 64 slots, so the
chain also crosses epoch boundaries.

- Agave is not patched. A Geyser plugin (`chain/plugin`) writes down every
  account write with its transaction. The result must agree with the account
  lists and with the accounts hash that Agave itself records, in every slot.
- `patches/firedancer-chain.patch` changes three things in the capture. The
  index is the place of the transaction in the block, not the order in which it
  was sent to a tile. After each transaction the written accounts are read back
  from Firedancer's own account database. The stock capture records what was
  hashed, so it cannot show an account that was stored wrongly.
- Some runtime features are off (`chain/deactivated-features.txt`, see D6),
  because this Firedancer does not implement them. With them on, a difference
  would be expected and would say nothing.
- The votes of this protocol version (Alpenglow) are certificates in the block,
  not transactions. "Vote" means instructions of the vote program.

**A silent fault** stores something else than it hashes. At its start the bank
hash of the faulted client is still right. The fault shows only when a later
transaction uses the account again. Firedancer normally hashes accounts out of
band, from what it stored, so this kind of fault would show at once. While
`STATESYN_FAULT` is set, blocks use its other path, which hashes the result of
the transaction directly. Both paths are in the stock client. The chain must
pass with both of them, without a fault.

**The faults** (`fd_statesyn.h`), one build, chosen by environment variables:
one lamport too many, a wrong token amount, a wrong stake amount, a change of
the vote authority that is lost, a wrong owner of a new account, a closing that
is lost, a changed balance that is lost.

**Where a fault starts** is the first write, in Agave's record, that suits the
fault and whose account is not written again for 10 or more slots
(`statesyn-chain plan`). The faulted client logs the slot and the transaction
when the fault fires. That log is the truth, not statesyn's answer.

**When it becomes visible** is the first slot where the bank fields of the two
clients differ. A fault passes only if that is 10 or more slots after its start
and statesyn names the start slot, the transaction (as exact) and that one
account.

## D6. The chain needs matching client versions

Gates 0 to 3 use the Agave commit in `pins.env`, a later development version.
The pinned Firedancer refers to Agave v4.5.0 in its source. For the chain of
Phase 3B both clients must follow the same rules, so the chain is made and
replayed with the latest 4.5 release, v4.5.2 (`chain/pins.env`). The Firedancer
commit is the same everywhere.

The list of features that are off was made again for v4.5.2. It has 15: 2 that
this Firedancer does not know, 5 that it marks as not implemented, and 8 that it
marks as reverted. Reverted ones are off even if it says that they are
implemented, for example `enable_loader_v4`.

MEASURED: with this version and this list the unpatched Firedancer replays the
whole chain and finds its bank hash equal to Agave's in every slot. The version
and the list changed together, so this does not show which of them is needed.

The same holds for anyone who compares two clients with statesyn: a difference
between versions that do not match says nothing about a fault.

The order of the transactions in a block comes from `getBlock` of the local
validator. `capture` checks their number against Agave's record of every slot.
