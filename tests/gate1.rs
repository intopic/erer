//! GATE 1: random captures checked against a brute-force oracle.

mod common;

use {
    common::*,
    statesyn::{
        bhd,
        compare::{Options, TxnIndexing, compare},
        model::{Account, Capture, Key, Slot, State, Write},
        report::{Certainty, Reason, Stage, address},
        solcap,
    },
    std::collections::{BTreeMap, BTreeSet},
};

const TRIALS: u64 = 10_000;

/// A random starting state and a random run of a few slots on top of it.
fn random_run(rng: &mut Rng) -> (World, Capture, Vec<Key>) {
    let keys: Vec<Key> = (0..4 + rng.below(20)).map(|_| rng.key()).collect();
    let mut base = World::new();
    for key in &keys {
        if rng.chance(70) {
            base.insert(*key, rng.state());
        }
    }
    let mut slots = BTreeMap::new();
    let mut number = 100 + rng.next() % 1000;
    for _ in 0..1 + rng.below(5) {
        let mut writes = Vec::new();
        let transactions = rng.below(7) as u64;
        for index in (0..=transactions).chain([u64::MAX]) {
            for _ in 0..rng.below(4) {
                writes.push(write(index, keys[rng.below(keys.len())], rng.state()));
            }
        }
        let slot = Slot {
            writes,
            ..Slot::default()
        };
        slots.insert(number, slot);
        number += 1 + rng.next() % 3; // skipped slots
    }
    (base, Capture { slots }, keys)
}

/// Adds writes that do not change any state, and shuffles recording order
/// between transactions. The result describes exactly the same execution.
fn relist(capture: &Capture, base: &World, keys: &[Key], rng: &mut Rng) -> Capture {
    let mut world = base.clone();
    let mut out = Capture::default();
    for (number, slot) in &capture.slots {
        let mut groups: BTreeMap<u64, Vec<Write>> = BTreeMap::new();
        for w in &slot.writes {
            groups
                .entry(w.txn_index.unwrap())
                .or_default()
                .push(w.clone());
        }
        for extra in 0..rng.below(4) as u64 {
            groups.entry(extra).or_default();
        }
        for (index, group) in &mut groups {
            // An unchanged rewrite before the group's own writes.
            if rng.chance(50) {
                let key = keys[rng.below(keys.len())];
                let state: State = world.get(&key).cloned().flatten();
                group.insert(0, write(*index, key, state));
            }
            apply(&mut world, group);
        }
        let mut groups: Vec<_> = groups.into_values().collect();
        for i in (1..groups.len()).rev() {
            groups.swap(i, rng.below(i + 1));
        }
        let slot = Slot {
            writes: groups.concat(),
            ..Slot::default()
        };
        out.slots.insert(*number, slot);
    }
    out
}

/// Changes one thing in one slot. May turn out to have no effect.
fn plant(capture: &mut Capture, keys: &[Key], rng: &mut Rng) {
    let nth = rng.below(capture.slots.len());
    let slot = capture.slots.values_mut().nth(nth).unwrap();
    let kind = rng.below(8);
    if slot.writes.is_empty() || kind == 7 {
        let key = keys[rng.below(keys.len())];
        slot.writes.push(write(rng.next() % 4, key, rng.state()));
        return;
    }
    let at = rng.below(slot.writes.len());
    if kind == 6 {
        slot.writes.remove(at);
        return;
    }
    let target = &mut slot.writes[at];
    let mut changed: Account = match &target.state {
        Some(account) => (**account).clone(),
        None => account(5, &[1]),
    };
    match kind {
        0 => changed.lamports += 1,
        1 => changed.lamports = 0,
        2 => changed.owner[31] ^= 1,
        3 => changed.executable = !changed.executable,
        4 => changed.data.push(0),
        _ => match changed.data.last_mut() {
            Some(byte) => *byte ^= 0x80,
            None => changed.data.push(9),
        },
    }
    target.state = changed.into_state();
}

fn through_solcap(capture: &Capture) -> Capture {
    solcap::parse(&solcap::write(capture).unwrap()).unwrap()
}

fn stage(index: u64) -> Stage {
    Stage::new(index, 0, TxnIndexing::Shifted)
}

#[test]
fn planted_differences_are_located_exactly() {
    let mut rng = Rng(1);
    let (mut located, mut attempts) = (0, 0);
    let (mut exact_from_json, mut has_true_stage) = (0, 0);
    let mut exact_without_base = 0;
    while located < TRIALS {
        attempts += 1;
        assert!(
            attempts < 10 * TRIALS,
            "the generator plants too few faults"
        );
        let (world, run, keys) = random_run(&mut rng);
        let mut a = relist(&run, &world, &keys, &mut rng);
        let mut b = relist(&run, &world, &keys, &mut rng);
        plant(&mut b, &keys, &mut rng);
        if rng.chance(50) {
            std::mem::swap(&mut a, &mut b);
        }
        let Some(expected) = oracle(&a, &b, &world) else {
            continue; // no effect on any slot's final state
        };
        located += 1;
        seal(&mut a, &world);
        seal(&mut b, &world);
        let base = base_capture(&world);
        let expected_names: BTreeSet<String> = expected.accounts.iter().map(address).collect();
        let options = Options {
            base: Some(&base),
            first_only: true,
            txn_indexing: TxnIndexing::Shifted,
            ..Options::default()
        };

        // Both with transaction indices: everything must be exact.
        let report = compare(&through_solcap(&a), &through_solcap(&b), &options).unwrap();
        let found = &report.divergences[0];
        assert!(report.different);
        assert_eq!(report.divergences.len(), 1);
        assert_eq!(found.slot, expected.slot, "trial {located}");
        let names: BTreeSet<String> = found.accounts.iter().map(|d| d.pubkey.clone()).collect();
        assert_eq!(names, expected_names, "trial {located}");
        assert!(found.accounts.iter().all(|d| !d.fields.is_empty()));
        assert!(found.unverified.is_empty() && report.warnings.is_empty());
        let hit = found.transaction.as_ref().unwrap();
        assert_eq!(hit.certainty, Certainty::Exact);
        assert_eq!(hit.stages, [stage(expected.index)], "trial {located}");

        // Agave's format has no indices: slot and accounts stay exact.
        let json = bhd::parse(&to_json(&a)).unwrap();
        let report = compare(&json, &through_solcap(&b), &options).unwrap();
        let found = &report.divergences[0];
        assert_eq!(found.slot, expected.slot, "trial {located}");
        let names: BTreeSet<String> = found.accounts.iter().map(|d| d.pubkey.clone()).collect();
        assert_eq!(names, expected_names, "trial {located}");
        // If Agave wrote nothing in the slot, its state is constant and the
        // transaction is still exact. Otherwise the right one is a candidate.
        if let Some(hit) = &found.transaction {
            match hit.certainty {
                Certainty::Exact => assert_eq!(hit.stages, [stage(expected.index)]),
                Certainty::AtLatest => panic!("nothing is unknown with a base"),
                Certainty::Candidates => assert!(!hit.stages.is_empty()),
            }
            exact_from_json += usize::from(hit.certainty == Certainty::Exact);
            has_true_stage += usize::from(hit.stages.contains(&stage(expected.index)));
        }

        // Without a base the slot stays exact, and every account is either
        // located or marked unverified. None is wrongly accused.
        let options = Options {
            base: None,
            ..options
        };
        let report = compare(&a, &b, &options).unwrap();
        let found = &report.divergences[0];
        assert_eq!(found.slot, expected.slot, "trial {located}");
        let sure: BTreeSet<String> = found.accounts.iter().map(|d| d.pubkey.clone()).collect();
        let unsure: BTreeSet<String> = found.unverified.iter().map(|u| u.pubkey.clone()).collect();
        assert!(sure.is_subset(&expected_names), "trial {located}");
        assert!(
            expected_names.is_subset(&(&sure | &unsure)),
            "trial {located}"
        );
        // A transaction called exact is the right one. Otherwise the right one
        // is among those the report names.
        let hit = found.transaction.as_ref().unwrap();
        let named = [&hit.stages[..], &hit.earlier_unchecked[..]].concat();
        assert!(named.contains(&stage(expected.index)), "trial {located}");
        if hit.certainty == Certainty::Exact {
            assert_eq!(hit.stages, [stage(expected.index)], "trial {located}");
            exact_without_base += 1;
        }
    }
    println!("located {located} planted differences in {attempts} attempts");
    println!(
        "one side without indices: transaction exact in {exact_from_json}, \
         true transaction among the candidates in {has_true_stage}"
    );
    println!(
        "without a base: transaction exact in {exact_without_base}, named in the rest, \
         none wrongly called exact"
    );
}

#[test]
fn equal_states_with_different_listings_give_no_difference() {
    let mut rng = Rng(2);
    for trial in 0..TRIALS {
        let (world, run, keys) = random_run(&mut rng);
        let mut a = relist(&run, &world, &keys, &mut rng);
        let mut b = relist(&run, &world, &keys, &mut rng);
        seal(&mut a, &world);
        seal(&mut b, &world);
        let base = base_capture(&world);
        let json = bhd::parse(&to_json(&b)).unwrap();
        for strict in [false, true] {
            let options = Options {
                base: Some(&base),
                strict,
                txn_indexing: TxnIndexing::Shifted,
                ..Options::default()
            };
            for other in [&b, &json] {
                let report = compare(&through_solcap(&a), other, &options).unwrap();
                assert!(
                    !report.different,
                    "trial {trial}, strict {strict}\n{report}"
                );
                assert!(report.warnings.is_empty(), "trial {trial}\n{report}");
                assert_eq!(report.compared_slots, run.slots.len());
            }
        }
        let report = compare(&a, &b, &Options::default()).unwrap();
        assert!(
            !report.different && report.warnings.is_empty(),
            "trial {trial}"
        );
    }
}

#[test]
fn strict_finds_differences_that_vanish_within_the_slot() {
    let mut rng = Rng(3);
    let mut found = 0;
    for _ in 0..TRIALS {
        let (world, run, _) = random_run(&mut rng);
        let (mut a, mut b) = (run.clone(), run);
        // Change a write that a later transaction of the slot overwrites.
        let slot = b.slots.values_mut().next().unwrap();
        let overwritten = (0..slot.writes.len()).find(|&i| {
            let w = &slot.writes[i];
            let later = |x: &Write| x.key == w.key && x.txn_index > w.txn_index;
            w.state.is_some() && slot.writes[i..].iter().any(later)
        });
        let Some(i) = overwritten else { continue };
        let last_of_its_transaction = !slot.writes[i + 1..]
            .iter()
            .any(|x| x.key == slot.writes[i].key && x.txn_index == slot.writes[i].txn_index);
        if !last_of_its_transaction {
            continue;
        }
        let mut changed = (**slot.writes[i].state.as_ref().unwrap()).clone();
        changed.lamports += 1;
        slot.writes[i].state = changed.into_state();
        let index = slot.writes[i].txn_index.unwrap();
        seal(&mut a, &world);
        seal(&mut b, &world);
        found += 1;
        let base = base_capture(&world);
        let mut options = Options {
            base: Some(&base),
            txn_indexing: TxnIndexing::Shifted,
            ..Options::default()
        };
        assert!(!compare(&a, &b, &options).unwrap().different);
        options.strict = true;
        let report = compare(&a, &b, &options).unwrap();
        assert_eq!(report.divergences[0].reasons, [Reason::BetweenTransactions]);
        let hit = report.divergences[0].transaction.as_ref().unwrap();
        assert_eq!(hit.stages, [stage(index)]);
    }
    assert!(found > 1000, "only {found} usable trials");
}
