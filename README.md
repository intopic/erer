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

## Example

A local chain of 150 slots, made by Agave and replayed from genesis by each
client. In this copy of Firedancer a fault was planted: in one transaction it
stores one token unit too many, but hashes the right amount. So the bank hashes
still agree in slot 8. They differ from slot 23, when the account is used again.

    $ statesyn first-divergence agave.solcap firedancer.solcap --strict \
        --base base.solcap --txn-index shifted
    compared 8 slot(s), 1 to 150: DIFFERENT

    slot 8
      first difference after: transaction 4 (1 account(s))
      account DXZJRjHnqQRmwvXDN9suK4ZbU8ArCxpk3UNcy9v2zpfR
        data: length a=165 b=165, first difference at byte 64, 1 byte(s) changed, a=40420f00... b=41420f00...

The bytes at the end are shortened here. They are the token amounts, 1,000,000
and 1,000,001. `--strict` compares the accounts in every slot, also where the bank hashes
agree. Without it, statesyn says slot 23 here.

## Measured

On the same chain (`scripts/gate3b.sh`, raw output in `results/phase3b/`):

| | no fault | 7 planted silent faults, each visible 15 slots later |
|---|---|---|
| statesyn `--strict` | no difference | start slot, transaction and account right in 7 |
| statesyn | no difference | names the later slot, where the hash differs |
| solcap-tools, first mismatch it prints | prints a mismatch | start slot and account right in 7, names no transaction |
| solcap-tools, bank hashes read first | no difference in the hashes | names the later slot |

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

## Limits

- All faults were planted by the author of the tool. This is not evidence of how
  it does on a difference nobody has seen before.
- It sees only what the captures hold. Firedancer's own capture records what was
  hashed, so a fault that stores something else is invisible in it. The example
  needs `patches/firedancer-chain.patch`, which reads the accounts back.
- The chain is small and calm: one validator, no forks, no failed transactions,
  613 of the 644 instructions are plain transfers. It was built so that some
  accounts rest for 15 slots, which gives a silent fault time to stay hidden.
- Both clients must follow the same rules. The chain uses Agave v4.5.2, not the
  commit of the other tests, and 15 features are off
  ([DECISIONS.md](DECISIONS.md) D6).
- Everything ran on Ubuntu in GitHub Actions. WSL 2 has not been tested.

More: [HANDOFF.md](HANDOFF.md) to use or continue it, [DESIGN.md](DESIGN.md)
for the rules of comparison, [PROGRESS.md](PROGRESS.md) for every result.

## License

No license has been chosen yet. Until a LICENSE file is added, all rights are
reserved by the author.
