//! Finds where two captures differ. Compares states, not lists of writes.

use {
    crate::{
        model::{Capture, Error, Key, Slot, State, Write},
        report::{
            AccountDiff, Certainty, Divergence, Reason, Report, Stage, TransactionHit, Unverified,
            address, hash_diffs,
        },
    },
    std::collections::{BTreeMap, BTreeSet, HashMap},
};

/// How a capture numbers transactions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TxnIndexing {
    /// Firedancer's replay: a counter that goes up by one for each transaction
    /// sent to an execution tile, and that no new slot resets. statesyn counts
    /// from the smallest index in the slot. Slot-start writes share the index
    /// of the first transaction, slot-end writes have the one after the last.
    /// The order of sending can differ from the order in the block.
    #[default]
    Native,
    /// statesyn's patched harnesses: 0 is slot start, i+1 is transaction i,
    /// `u64::MAX` is slot end.
    Shifted,
}

#[derive(Clone, Copy, Default)]
pub struct Options<'a> {
    /// All accounts that exist before the first slot. Without it, an account's
    /// state is unknown until it is written.
    pub base: Option<&'a Capture>,
    /// Ignore the recorded hashes and compare the accounts after every
    /// transaction, also in slots where the hashes agree.
    pub strict: bool,
    /// Stop at the first differing slot.
    pub first_only: bool,
    pub txn_indexing: TxnIndexing,
}

/// What is known about one side's state.
#[derive(Clone, Default)]
struct Known {
    states: HashMap<Key, State>,
    /// Accounts not in `states` are known not to exist.
    complete: bool,
}

impl Known {
    /// `None` if unknown.
    fn get(&self, key: &Key) -> Option<State> {
        match self.states.get(key) {
            Some(state) => Some(state.clone()),
            None => self.complete.then_some(None),
        }
    }
}

pub fn compare(a: &Capture, b: &Capture, options: &Options) -> Result<Report, Error> {
    let range = |c: &Capture| {
        let first = c.slots.keys().next().copied();
        first.zip(c.slots.keys().next_back().copied())
    };
    let overlap = range(a).zip(range(b)).and_then(|((a0, a1), (b0, b1))| {
        let (first, last) = (a0.max(b0), a1.min(b1));
        (first <= last).then_some((first, last))
    });
    let Some((first, last)) = overlap else {
        return Err(Error::new("the captures have no slots in common"));
    };

    let ordered = |slot| in_order(slot, options.txn_indexing);
    let mut start = Known::default();
    if let Some(base) = options.base {
        start.complete = true;
        for write in base.slots.values().flat_map(ordered) {
            start.states.insert(write.key, write.state.clone());
        }
    }
    let mut known = [start.clone(), start];
    // Earlier slots of one side still tell what that side's state is.
    for (side, capture) in known.iter_mut().zip([a, b]) {
        for write in capture.slots.range(..first).flat_map(|(_, s)| ordered(s)) {
            side.states.insert(write.key, write.state.clone());
        }
    }

    let outside = |c: &Capture| c.slots.keys().filter(|s| **s < first || **s > last).count();
    let mut report = Report::new(first, last, [outside(a), outside(b)]);
    let numbers: BTreeSet<u64> = [a, b]
        .iter()
        .flat_map(|c| c.slots.range(first..=last).map(|(n, _)| *n))
        .collect();
    for number in numbers {
        let sides = [a.slots.get(&number), b.slots.get(&number)];
        let divergence = match sides {
            [Some(sa), Some(sb)] => {
                report.compared_slots += 1;
                compare_slot(number, [sa, sb], &mut known, options, &mut report.warnings)
            }
            _ => {
                for (side, slot) in known.iter_mut().zip(sides) {
                    for write in slot.into_iter().flat_map(ordered) {
                        side.states.insert(write.key, write.state.clone());
                    }
                }
                let missing = if sides[0].is_none() { "a" } else { "b" };
                Some(Divergence::missing_slot(number, missing))
            }
        };
        if let Some(divergence) = divergence {
            report.push(divergence);
            if options.first_only {
                break;
            }
        }
    }
    Ok(report)
}

/// A write with its index inside its slot.
struct Placed<'a> {
    index: Option<u64>,
    key: Key,
    state: &'a State,
}

/// A slot's writes in execution order. The sort is stable, so writes with the
/// same index, or with none, keep their recording order.
fn in_order(slot: &Slot, indexing: TxnIndexing) -> Vec<Placed<'_>> {
    let first = match indexing {
        TxnIndexing::Native => slot.writes.iter().filter_map(|w| w.txn_index).min(),
        TxnIndexing::Shifted => None,
    };
    let first = first.unwrap_or(0);
    let place = |w: &'_ Write| w.txn_index.map(|i| i - first);
    let mut writes: Vec<Placed> = slot
        .writes
        .iter()
        .map(|w| Placed {
            index: place(w),
            key: w.key,
            state: &w.state,
        })
        .collect();
    writes.sort_by_key(|w| w.index);
    writes
}

fn compare_slot(
    number: u64,
    slots: [&Slot; 2],
    known: &mut [Known; 2],
    options: &Options,
    warnings: &mut Vec<String>,
) -> Option<Divergence> {
    let writes = slots.map(|s| in_order(s, options.txn_indexing));
    let hashes = hash_diffs(&slots[0].bank, &slots[1].bank);
    let checksums = slots.map(|s| s.bank.accounts_lt_hash_checksum);
    let same_accounts_hash = match checksums {
        [Some(a), Some(b)] => Some(a == b),
        _ => None,
    };

    let mut transaction = first_transaction(known, &writes, options);

    // Per account, the last write on each side.
    let mut touched: BTreeMap<Key, [Option<&Placed>; 2]> = BTreeMap::new();
    for (side, writes) in writes.iter().enumerate() {
        for write in writes {
            known[side].states.insert(write.key, write.state.clone());
            touched.entry(write.key).or_default()[side] = Some(write);
        }
    }

    let (mut accounts, mut unverified) = (Vec::new(), Vec::new());
    let last = last_index(&writes);
    for (key, wrote) in &touched {
        let last_write = wrote.map(|write| {
            let index = write?.index?;
            Some(Stage::new(index, last, options.txn_indexing))
        });
        match [known[0].get(key), known[1].get(key)] {
            [Some(a), Some(b)] if a == b => {}
            [Some(a), Some(b)] => accounts.push(AccountDiff::new(key, &a, &b, last_write)),
            _ => unverified.push((*key, wrote[0].is_some())),
        }
    }

    let hashes_agree = same_accounts_hash == Some(true);
    if hashes_agree && !options.strict {
        // Equal hashes prove equal states, so what looks different is a gap in
        // a capture. The states are now known on both sides.
        if !accounts.is_empty() {
            let names: Vec<_> = accounts.iter().take(3).map(|d| d.pubkey.as_str()).collect();
            warnings.push(format!(
                "slot {number}: the accounts hashes agree but {} account(s) were recorded \
                 differently, for example {}; a capture is incomplete",
                accounts.len(),
                names.join(", ")
            ));
        }
        accounts.clear();
        transaction = None;
        for (key, from_a) in unverified.drain(..) {
            let (from, to) = if from_a { (0, 1) } else { (1, 0) };
            let state = known[from].states[&key].clone();
            known[to].states.insert(key, state);
        }
    }

    let mut reasons = Vec::new();
    if same_accounts_hash == Some(false) || !accounts.is_empty() {
        reasons.push(Reason::Accounts);
    }
    // A different accounts hash also changes the bank hash. That alone is not
    // a second reason.
    let follows = |field| field == "accounts_lt_hash_checksum" || field == "bank_hash";
    if hashes
        .iter()
        .any(|h| !follows(h.field) || reasons.is_empty())
    {
        reasons.push(Reason::BankFields);
    }
    let transaction = match transaction {
        // A difference that is gone by the end of the slot.
        Some(hit) if !reasons.is_empty() => Some(hit),
        Some(hit) if options.strict => {
            reasons.push(Reason::BetweenTransactions);
            Some(hit)
        }
        _ if !accounts.is_empty() => {
            let differing = accounts.iter().map(|d| d.pubkey.clone()).collect();
            candidates(differing, &writes, options)
        }
        // The hashes differ, and only these accounts can explain it.
        _ if same_accounts_hash == Some(false) => {
            let suspects = unverified.iter().map(|(key, _)| address(key)).collect();
            candidates(suspects, &writes, options)
        }
        _ => None,
    };
    if reasons.is_empty() {
        if !unverified.is_empty() {
            warnings.push(format!(
                "slot {number}: {} account(s) were written by one side only and their earlier \
                 state is unknown; use --base to check them",
                unverified.len()
            ));
        }
        return None;
    }
    if same_accounts_hash == Some(false) && accounts.is_empty() && unverified.is_empty() {
        warnings.push(format!(
            "slot {number}: the accounts hashes differ but no recorded account explains it; the \
             state differed earlier, or a capture is incomplete"
        ));
    }
    Some(Divergence {
        slot: number,
        reasons,
        missing_in: None,
        hashes,
        transaction,
        accounts,
        unverified: unverified
            .into_iter()
            .map(|(key, from_a)| Unverified {
                pubkey: address(&key),
                written_by: if from_a { "a" } else { "b" },
            })
            .collect(),
    })
}

fn last_index(writes: &[Vec<Placed>; 2]) -> u64 {
    let last = writes.iter().filter_map(|w| w.last()?.index);
    last.max().unwrap_or(0)
}

/// The first index after which an account differs. Needs indices on both sides.
fn first_transaction(
    known: &[Known; 2],
    writes: &[Vec<Placed>; 2],
    options: &Options,
) -> Option<TransactionHit> {
    if !writes
        .iter()
        .all(|side| side.iter().all(|w| w.index.is_some()))
    {
        return None;
    }
    let mut now: [HashMap<Key, State>; 2] = Default::default();
    let mut rest = [writes[0].as_slice(), writes[1].as_slice()];
    let mut unchecked = BTreeSet::new();
    loop {
        let index = rest.iter().filter_map(|r| r.first()?.index).min()?;
        let mut touched = BTreeSet::new();
        for side in 0..2 {
            while let Some((write, tail)) = rest[side].split_first() {
                if write.index != Some(index) {
                    break;
                }
                now[side].insert(write.key, write.state.clone());
                touched.insert(write.key);
                rest[side] = tail;
            }
        }
        let state = |side: usize, key: &Key| match now[side].get(key) {
            Some(state) => Some(state.clone()),
            None => known[side].get(key),
        };
        let mut accounts = Vec::new();
        let mut one_side_unknown = false;
        for key in &touched {
            match (state(0, key), state(1, key)) {
                (Some(a), Some(b)) if a != b => accounts.push(address(key)),
                (Some(_), Some(_)) => {}
                _ => one_side_unknown = true,
            }
        }
        if !accounts.is_empty() {
            let stage = |i| Stage::new(i, last_index(writes), options.txn_indexing);
            return Some(TransactionHit {
                certainty: if unchecked.is_empty() {
                    Certainty::Exact
                } else {
                    Certainty::AtLatest
                },
                stages: vec![stage(index)],
                earlier_unchecked: unchecked.into_iter().map(stage).collect(),
                accounts,
            });
        }
        if one_side_unknown {
            unchecked.insert(index);
        }
    }
}

/// Every stage that wrote one of these accounts.
fn candidates(
    accounts: BTreeSet<String>,
    writes: &[Vec<Placed>; 2],
    options: &Options,
) -> Option<TransactionHit> {
    let indices: BTreeSet<u64> = writes
        .iter()
        .flatten()
        .filter(|w| accounts.contains(&address(&w.key)))
        .filter_map(|w| w.index)
        .collect();
    if indices.is_empty() {
        return None;
    }
    let last = last_index(writes);
    Some(TransactionHit {
        certainty: Certainty::Candidates,
        stages: indices
            .into_iter()
            .map(|i| Stage::new(i, last, options.txn_indexing))
            .collect(),
        earlier_unchecked: Vec::new(),
        accounts: accounts.into_iter().collect(),
    })
}
