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
