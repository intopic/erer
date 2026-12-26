# statesyn

A diagnostic tool. When two Solana validator clients (Agave and Firedancer)
execute the same blocks, it shows the first slot where their account state
differs, the first transaction, and which accounts and fields differ.

    cargo run --release -- first-divergence agave.json firedancer.solcap
    cargo run --release -- diff a.solcap b.solcap --json

It reads Agave bank hash details (`agave-ledger-tool verify --record-slots
--record-slots-config accounts`) and Firedancer solcap files. It compares
states, not lists of writes, so an account that one client writes back
unchanged is not reported. Exit code: 0 no difference, 1 difference, 2 error.

Without transaction indices on both sides it can only list the transactions
that may be the first one. Agave's own bank hash details have no indices, so
naming the exact transaction needs the small capture patch in `patches/`.
Without the patch, the right transaction was in the list for 48 of 50 faults.

## Measured

On public fixtures, with 50 faults planted in a copy of Firedancer. 15 of them
were held out until the end. Raw output in `results/`, method in
[DECISIONS.md](DECISIONS.md) D4.

| First difference in a sequence of 30 slots | right slot | right accounts | right transaction | median time |
|---|---|---|---|---|
| statesyn | 50 of 50 | 49 | 49 | 23 ms |
| solcap-tools, first mismatch it prints | 31 | 31 | names none | 283 ms |
| solcap-tools, bank hashes read first | 50 | 48 | names none | |
| bank hash only | 50 | names none | names none | |

False alarms: none in 55,236 fixtures where both clients agree.

The faults, the blocks and the transactions are known, public or planted. This
is not evidence of how the tool does on a difference nobody has seen before.

More: [HANDOFF.md](HANDOFF.md) to use or continue it, [DESIGN.md](DESIGN.md)
for the rules of comparison, [PROGRESS.md](PROGRESS.md) for every result.

## License

No license has been chosen yet. Until a LICENSE file is added, all rights are
reserved by the author.
