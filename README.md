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

Status: the library and command line work. Both clients run the same public
fixtures with small capture patches (`patches/`), and statesyn reports no
difference on them. Measuring it on planted faults is in progress. See [PROGRESS.md](PROGRESS.md) and
[DESIGN.md](DESIGN.md).

## License

No license has been chosen yet. Until a LICENSE file is added, all rights are
reserved by the author.
