# Design

statesyn compares two captures of the same blocks and names the first place
where the state differs: slot, then transaction, then accounts and fields.

## Inputs

| Source | Format | Has transaction index |
|---|---|---|
| Agave `ledger-tool --record-slots` or block harness | bank hash details, JSON file or directory | no |
| Firedancer replay or block harness | solcap (pcapng) | yes |
| Agave block harness with statesyn's patch | solcap | yes |

An optional base capture gives the account state before the first slot.

## What counts as a difference

Only what the account hash commits to (DECISIONS.md D2): lamports, data,
executable, owner. An account with 0 lamports is "absent", whatever its other
fields say.

A capture lists writes, not changes, and the clients may list different writes
for the same result. So statesyn keeps the running state of each side and
compares states, not lists:

1. Start from the base capture, if given.
2. For each slot in order, apply each side's writes.
3. An account differs if its state differs after the slot. If only one side
   wrote it and its earlier state is unknown, the report marks it "unverified"
   and never counts it as a located difference on its own.
4. If both sides give the same accounts lattice hash checksum, the account
   states are equal. Accounts that still look different then point to an
   incomplete capture, so they become warnings, not differences.
   `--strict` turns this rule off, and also reports accounts that differ after
   a transaction but not after the slot. GATE 2 must pass both ways, or the
   rule could hide errors in statesyn itself.

Slots present on one side only are reported as such, not skipped.

## First transaction

Inside the first differing slot, apply writes in transaction order on both
sides. The first index after which any account differs is the answer, marked
"exact". Without `--base`, an earlier write that only one side made cannot be
checked: the answer is then marked "at_latest", and those earlier stages are
listed in `earlier_unchecked`. If only one side has indices, statesyn lists every transaction that
wrote a differing account, marked "candidates". A write that is missing on the
side with indices is then not in the list.

Firedancer's replay numbers transactions with a counter that goes up each time
one is sent to an execution tile. No new slot resets it, so statesyn counts from
the smallest index in the slot. Slot-start writes share the index of the first
transaction. The order of sending can differ from the order in the block, so
with stock captures the index is not always the place in the block. The patches
in `patches/` use 0 for slot start, i+1 for the transaction at place i of the
block and 2^64-1 for the end of the slot. `--txn-index native|shifted` selects
which.

## Output

`statesyn diff A B` and `statesyn first-divergence A B`, both with `--json`.
Exit code 0: no difference. 1: difference. 2: error.

## Client patches

- Agave block harness: write the account states after slot start, after each
  transaction and after the end of the slot, as solcap.
- Firedancer block harness: pass the capture context to transaction execution
  and set the transaction index. The capture code itself exists.

## Limits

- Agave's own bank hash details have no transaction indices. Against them
  statesyn finds slot and accounts, and lists transactions as "candidates".
- Without `--base`, an account that only one client wrote stays "unverified",
  also if it did not exist before. The transaction is then not called exact.
- Block fixtures hold one slot each. The sequences in Phase 3 are independent
  blocks one after the other, not a real chain.
- statesyn finds where state first differs in the captures it is given. It
  does not say which client is right.
