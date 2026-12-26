//! Time for one slot with 8,000 written accounts. Run with `--release` and
//! `--nocapture`. It only fails if the answer is wrong, not if it is slow.

mod common;

use {
    common::*,
    statesyn::{
        bhd,
        compare::{Options, TxnIndexing, compare},
        model::{Account, Bank, Capture, Slot},
        report::address,
        solcap,
    },
    std::{collections::BTreeMap, time::Instant},
};

#[test]
fn eight_thousand_accounts() {
    let mut rng = Rng(8);
    let writes = (0..8000u64).map(|i| {
        // Mostly token accounts, some larger ones.
        let len = [165, 165, 165, 165, 82, 200, 3762, 10_240][rng.below(8)];
        let account = Account {
            lamports: 1 + rng.next() % 1_000_000_000,
            owner: [3; 32],
            executable: false,
            data: (0..len).map(|_| rng.next() as u8).collect(),
        };
        write(1 + i / 4, rng.key(), account.into_state())
    });
    let slot = Slot {
        bank: Bank::default(),
        writes: writes.collect(),
    };
    let mut a = Capture {
        slots: BTreeMap::from([(9, slot)]),
    };
    let mut b = a.clone();
    let target = &mut b.slots.get_mut(&9).unwrap().writes[6001];
    let mut changed = (**target.state.as_ref().unwrap()).clone();
    changed.lamports += 1;
    target.state = changed.into_state();
    let key = address(&target.key);
    seal(&mut a, &World::new());
    seal(&mut b, &World::new());

    let options = Options {
        txn_indexing: TxnIndexing::Shifted,
        ..Options::default()
    };
    type Parse = fn(&[u8]) -> Capture;
    let parse_solcap: Parse = |bytes| solcap::parse(bytes).unwrap();
    let parse_json: Parse = |bytes| bhd::parse(bytes).unwrap();
    let solcap_b = solcap::write(&b).unwrap();
    for (name, bytes, parse) in [
        ("solcap", solcap::write(&a).unwrap(), parse_solcap),
        ("bank hash details", to_json(&a), parse_json),
    ] {
        let mut times = Vec::new();
        for _ in 0..11 {
            let start = Instant::now();
            let (a, b) = (parse(&bytes), solcap::parse(&solcap_b).unwrap());
            let parsed = start.elapsed();
            let report = compare(&a, &b, &options).unwrap();
            times.push((start.elapsed(), parsed));
            let found: Vec<_> = report.divergences[0]
                .accounts
                .iter()
                .map(|d| &d.pubkey)
                .collect();
            assert_eq!(found, [&key]);
        }
        times.sort();
        let (total, parsed) = times[5];
        println!(
            "8000 accounts, {name} ({:.1} MB) against solcap ({:.1} MB): median {:.1} ms, \
             of which parsing {:.1} ms",
            bytes.len() as f64 / 1e6,
            solcap_b.len() as f64 / 1e6,
            total.as_secs_f64() * 1e3,
            parsed.as_secs_f64() * 1e3
        );
    }
}
