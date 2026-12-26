//! Hand-written cases, including the ones existing tools get wrong.

mod common;

use {
    common::*,
    statesyn::{
        bhd,
        compare::{Options, TxnIndexing, compare},
        lthash::LtHash,
        model::{Account, Bank, Capture, Slot, State, Write},
        report::{Certainty, FieldDiff, Reason, Report, Stage},
        solcap,
    },
    std::{collections::BTreeMap, slice::from_ref},
};

const X: [u8; 32] = [1; 32];
const Y: [u8; 32] = [2; 32];

fn some(lamports: u64, data: &[u8]) -> State {
    account(lamports, data).into_state()
}

fn capture(slots: &[(u64, &[Write])]) -> Capture {
    let mut capture = Capture {
        slots: slots
            .iter()
            .map(|(number, writes)| {
                let slot = Slot {
                    bank: Bank::default(),
                    writes: writes.to_vec(),
                };
                (*number, slot)
            })
            .collect(),
    };
    seal(&mut capture, &World::new());
    capture
}

fn run(a: &Capture, b: &Capture) -> Report {
    compare(a, b, &Options::default()).unwrap()
}

/// Two slots; the second one writes X on both sides, with the given states.
fn one_field(a: Account, b: Account) -> Vec<FieldDiff> {
    let side = |account: Account| {
        let first = [write(0, X, some(9, b"start"))];
        capture(&[(5, &first), (6, &[write(1, X, account.into_state())])])
    };
    let mut report = run(&side(a), &side(b));
    assert!(report.different);
    assert_eq!(report.divergences.len(), 1);
    assert_eq!(report.divergences[0].slot, 6);
    assert_eq!(report.divergences[0].accounts.len(), 1);
    report.divergences.remove(0).accounts.remove(0).fields
}

#[test]
fn identical_captures() {
    let a = capture(&[(5, &[write(0, X, some(1, b"a"))]), (6, &[])]);
    let report = run(&a, &a);
    assert!(!report.different && report.warnings.is_empty());
    assert_eq!(report.compared_slots, 2);
}

#[test]
fn every_field() {
    let base = account(10, b"abcd");
    let with = |change: fn(&mut Account)| {
        let mut other = base.clone();
        change(&mut other);
        one_field(base.clone(), other)
    };
    assert_eq!(
        with(|a| a.lamports = 11),
        [FieldDiff::Lamports { a: 10, b: 11 }]
    );
    assert!(matches!(
        with(|a| a.owner = Y)[..],
        [FieldDiff::Owner { .. }]
    ));
    assert_eq!(
        with(|a| a.executable = true),
        [FieldDiff::Executable { a: false, b: true }]
    );
    let [FieldDiff::Data(same_length)] = &with(|a| a.data[2] = b'X')[..] else {
        panic!()
    };
    assert_eq!(
        (same_length.first_difference, same_length.changed_bytes),
        (2, 1)
    );
    assert_eq!(
        (&*same_length.a_excerpt, &*same_length.b_excerpt),
        ("6364", "5864")
    );
    let [FieldDiff::Data(longer)] = &with(|a| a.data.push(0))[..] else {
        panic!()
    };
    assert_eq!(
        (longer.a_len, longer.b_len, longer.first_difference),
        (4, 5, 4)
    );
    assert_eq!(longer.changed_bytes, 0);
    assert_eq!(
        with(|a| a.lamports = 0),
        [FieldDiff::Existence { a: true, b: false }]
    );
}

#[test]
fn deleted_account_with_leftover_data_is_not_a_difference() {
    let leftover = Account {
        lamports: 0,
        ..account(0, b"old data")
    };
    assert_eq!(leftover.into_state(), None);
    // The same through the parser: zero the lamports of a recorded account.
    let a = capture(&[(5, &[write(0, X, some(3, b"old data"))])]);
    let mut bytes = solcap::write(&a).unwrap();
    let at = bytes.windows(32).position(|w| w == X).unwrap() + 32;
    bytes[at..at + 8].fill(0);
    let parsed = solcap::parse(&bytes).unwrap();
    assert_eq!(parsed.slots[&5].writes[0].state, None);
}

#[test]
fn unchanged_rewrite_is_not_a_difference() {
    let first = write(0, X, some(1, b"a"));
    let a = capture(&[(5, from_ref(&first)), (6, from_ref(&first))]);
    let b = capture(&[(5, &[first]), (6, &[])]);
    let strict = Options {
        strict: true,
        ..Options::default()
    };
    for options in [Options::default(), strict] {
        let report = compare(&a, &b, &options).unwrap();
        assert!(!report.different && report.warnings.is_empty(), "{report}");
    }
}

#[test]
fn missing_write_is_located() {
    let start = write(0, X, some(1, b"a"));
    let a = capture(&[(5, from_ref(&start)), (6, &[write(2, X, some(2, b"a"))])]);
    let b = capture(&[(5, &[start]), (6, &[])]);
    let report = run(&a, &b);
    let found = &report.divergences[0];
    assert_eq!(found.slot, 6);
    assert_eq!(
        found.accounts[0].fields,
        [FieldDiff::Lamports { a: 2, b: 1 }]
    );
    assert!(found.accounts[0].last_write[1].is_none());
}

#[test]
fn slot_missing_on_one_side_is_reported() {
    let w = |i| [write(0, X, some(i, b"a"))];
    let a = capture(&[(5, &w(1)), (6, &w(2)), (7, &w(3))]);
    let mut b = a.clone();
    b.slots.remove(&6);
    let report = run(&a, &b);
    assert_eq!(report.divergences.len(), 1);
    assert_eq!(report.divergences[0].slot, 6);
    assert_eq!(report.divergences[0].reasons, [Reason::MissingSlot]);
    assert_eq!(report.divergences[0].missing_in, Some("b"));
}

#[test]
fn different_ranges_are_compared_where_they_overlap() {
    let w = |i| [write(0, X, some(i, b"a"))];
    let a = capture(&[(5, &w(1)), (6, &w(2)), (7, &w(3))]);
    let mut b = a.clone();
    b.slots.remove(&5);
    let report = run(&a, &b);
    assert!(!report.different);
    assert_eq!(
        (report.compared_slots, report.slots_outside_range),
        (2, [1, 0])
    );
    b.slots = BTreeMap::from([(99, Slot::default())]);
    assert!(compare(&a, &b, &Options::default()).is_err());
    assert!(compare(&a, &Capture::default(), &Options::default()).is_err());
}

#[test]
fn unknown_earlier_state_is_never_a_located_difference() {
    let mut a = capture(&[(5, &[write(1, X, some(1, b"a"))])]);
    let mut b = capture(&[(5, &[])]);
    // The hashes differ: a divergence, but the account is only a suspect.
    let report = run(&a, &b);
    assert!(report.different);
    assert!(report.divergences[0].accounts.is_empty());
    assert_eq!(report.divergences[0].unverified.len(), 1);
    let hit = report.divergences[0].transaction.as_ref().unwrap();
    assert_eq!(hit.certainty, Certainty::Candidates);
    // No hashes: not a divergence, but not silent either.
    a.slots.get_mut(&5).unwrap().bank = Bank::default();
    b.slots.get_mut(&5).unwrap().bank = Bank::default();
    let report = run(&a, &b);
    assert!(!report.different);
    assert_eq!(report.warnings.len(), 1);
}

#[test]
fn a_transaction_is_exact_only_if_all_earlier_writes_were_checked() {
    // X is written by one side first; its state on the other side is unknown.
    let y = |lamports| write(3, Y, some(lamports, b""));
    let a = capture(&[(5, &[write(1, X, some(1, b"")), y(1)])]);
    let b = capture(&[(5, &[y(2)])]);
    let hit = run(&a, &b).divergences.remove(0).transaction.unwrap();
    assert_eq!(hit.certainty, Certainty::AtLatest);
    assert_eq!(hit.earlier_unchecked.len(), 1);
    let base = capture(&[(0, &[write(0, X, some(1, b""))])]);
    let options = Options {
        base: Some(&base),
        ..Options::default()
    };
    let report = compare(&a, &b, &options).unwrap();
    let hit = report.divergences[0].transaction.as_ref().unwrap();
    assert_eq!(hit.certainty, Certainty::Exact);
}

#[test]
fn equal_hashes_turn_listing_gaps_into_a_warning() {
    let a = capture(&[(5, &[write(0, X, some(1, b"a"))])]);
    let mut b = capture(&[(5, &[write(0, X, some(2, b"a"))])]);
    b.slots.get_mut(&5).unwrap().bank = a.slots[&5].bank.clone();
    let report = run(&a, &b);
    assert!(!report.different);
    assert_eq!(report.warnings.len(), 1);
    let strict = Options {
        strict: true,
        ..Options::default()
    };
    assert!(compare(&a, &b, &strict).unwrap().different);
}

#[test]
fn bank_field_difference_without_account_difference() {
    let a = capture(&[(5, &[write(0, X, some(1, b"a"))])]);
    let mut b = a.clone();
    let bank = &mut b.slots.get_mut(&5).unwrap().bank;
    bank.signature_count = Some(77);
    bank.bank_hash = Some([9; 32]);
    let report = run(&a, &b);
    let found = &report.divergences[0];
    assert_eq!(found.reasons, [Reason::BankFields]);
    let fields: Vec<_> = found.hashes.iter().map(|h| h.field).collect();
    assert_eq!(fields, ["bank_hash", "signature_count"]);
}

#[test]
fn last_write_of_a_transaction_wins() {
    // Recording order differs between transactions, as with parallel execution.
    let a = [
        write(1, X, some(1, b"")),
        write(2, X, some(2, b"")),
        write(2, X, some(3, b"")),
    ];
    let b = [
        write(2, X, some(2, b"")),
        write(2, X, some(3, b"")),
        write(1, X, some(1, b"")),
    ];
    let report = run(&capture(&[(5, &a)]), &{
        let mut b = capture(&[(5, &b)]);
        b.slots.get_mut(&5).unwrap().bank = Bank::default();
        b
    });
    assert!(!report.different, "{report}");
}

#[test]
fn transaction_stages() {
    let start = [write(0, X, some(1, b"")), write(0, Y, some(1, b""))];
    let side = |x: u64, index: u64| {
        // Every slot starts with writes of its own.
        let writes = [
            write(0, [3; 32], some(7, b"")),
            write(index, X, some(x, b"")),
            write(9, Y, some(5, b"")),
        ];
        capture(&[(5, &start), (6, &writes)])
    };
    let at = |index: u64, txn_indexing| {
        let options = Options {
            txn_indexing,
            ..Options::default()
        };
        let report = compare(&side(2, index), &side(3, index), &options).unwrap();
        let hit = report
            .divergences
            .into_iter()
            .next()
            .unwrap()
            .transaction
            .unwrap();
        assert_eq!(hit.certainty, Certainty::Exact);
        hit.stages[0]
    };
    use TxnIndexing::{Native, Shifted};
    assert_eq!(at(0, Native), Stage::SlotStartOrFirstTransaction);
    assert_eq!(at(4, Native), Stage::Transaction { index: 4 });
    assert_eq!(at(9, Native), Stage::TransactionOrSlotEnd { index: 9 });
    assert_eq!(at(0, Shifted), Stage::SlotStart);
    assert_eq!(at(4, Shifted), Stage::Transaction { index: 3 });
    assert_eq!(at(u64::MAX, Shifted), Stage::SlotEnd);
}

/// Firedancer's replay never resets its transaction counter, and another run
/// may have started it in another slot.
#[test]
fn native_indices_count_from_the_start_of_each_slot() {
    let side = |x: u64, before: u64| {
        let start = [
            write(before, X, some(1, b"")),
            write(before, Y, some(1, b"")),
        ];
        let at = before + 3;
        let writes = [
            write(at, Y, some(2, b"")),
            write(at + 2, X, some(x, b"")),
            write(at + 5, Y, some(5, b"")),
        ];
        capture(&[(5, &start), (6, &writes)])
    };
    assert!(!run(&side(2, 0), &side(2, 30)).different);
    let stages = |a, b| {
        let hit = run(&a, &b).divergences.remove(0).transaction.unwrap();
        assert_eq!(hit.certainty, Certainty::Exact);
        hit.stages
    };
    let third = [Stage::Transaction { index: 2 }];
    assert_eq!(stages(side(2, 30), side(3, 30)), third);
    assert_eq!(stages(side(2, 0), side(3, 30)), third);
}

#[test]
fn one_side_without_indices_gives_candidates() {
    let start = [write(0, X, some(1, b""))];
    let a = capture(&[(5, &start), (6, &[write(3, X, some(2, b""))])]);
    let b = capture(&[
        (5, &start),
        (6, &[write(2, X, some(4, b"")), write(3, X, some(5, b""))]),
    ]);
    let a = bhd::parse(&to_json(&a)).unwrap();
    let report = run(&a, &b);
    let hit = report.divergences[0].transaction.as_ref().unwrap();
    assert_eq!(hit.certainty, Certainty::Candidates);
    assert_eq!(hit.stages.len(), 2);
}

#[test]
fn both_formats_read_back_the_same_states() {
    let writes = [
        write(0, X, some(1, b"abc")),
        write(1, Y, None),
        write(2, X, some(4, b"")),
    ];
    let a = capture(&[(5, &writes), (8, &[])]);
    let from_solcap = solcap::parse(&solcap::write(&a).unwrap()).unwrap();
    let from_json = bhd::parse(&to_json(&a)).unwrap();
    assert_eq!(from_solcap.slots[&5].bank, a.slots[&5].bank);
    assert_eq!(from_json.slots[&8].bank, a.slots[&8].bank);
    assert_eq!(from_solcap.slots[&5].writes.len(), 3);
    for other in [&from_solcap, &from_json] {
        assert!(!run(&a, other).different);
    }
}

/// Known answers that both clients test against: Agave in
/// `lattice-hash/src/lt_hash.rs`, Firedancer in `src/ballet/lthash/test_lthash.c`.
#[test]
fn lattice_hash_known_answers() {
    let hello = [
        79, 156, 26, 184, 156, 205, 94, 208, 182, 235, 33, 147, 111, 153, 229, 152, 207, 133, 75,
        109, 182, 198, 119, 61, 11, 81, 41, 70, 24, 87, 100, 85,
    ];
    let world = [
        171, 53, 185, 10, 179, 49, 48, 151, 87, 43, 141, 13, 43, 152, 121, 1, 144, 7, 120, 188,
        115, 248, 214, 220, 229, 210, 175, 134, 215, 231, 18, 245,
    ];
    for (input, expected) in [("hello", hello), ("world!", world)] {
        let mut out = [0; statesyn::lthash::BYTES];
        let mut hasher = blake3::Hasher::new();
        hasher
            .update(input.as_bytes())
            .finalize_xof()
            .fill(&mut out);
        assert_eq!(LtHash::from_bytes(&out).checksum(), expected);
    }
}

#[test]
fn lattice_hash_basics() {
    let (x1, x2, y) = (some(1, b"abc"), some(2, b"abc"), some(7, b""));
    let mut forward = LtHash::default();
    forward.update(&X, &None, &x1);
    forward.update(&Y, &None, &y);
    forward.update(&X, &x1, &x2);
    let mut direct = LtHash::default();
    direct.update(&Y, &None, &y);
    direct.update(&X, &None, &x2);
    assert!(forward == direct);
    assert_eq!(forward.checksum(), direct.checksum());
    direct.update(&X, &x2, &None);
    direct.update(&Y, &y, &None);
    assert!(direct == LtHash::default());
}

#[test]
fn report_is_valid_json_and_text() {
    let start = [write(0, X, some(1, b"a"))];
    let a = capture(&[(5, &start), (6, &[write(1, X, some(2, b"a"))])]);
    let b = capture(&[(5, &start), (6, &[write(1, X, some(2, b"b"))])]);
    let report = run(&a, &b);
    let json: serde_json::Value = serde_json::to_value(&report).unwrap();
    assert_eq!(json["different"], true);
    assert_eq!(
        json["divergences"][0]["accounts"][0]["fields"][0]["field"],
        "data"
    );
    assert_eq!(json["divergences"][0]["reasons"][0], "accounts");
    let text = report.to_string();
    assert!(
        text.contains("DIFFERENT") && text.contains("slot 6"),
        "{text}"
    );
}
