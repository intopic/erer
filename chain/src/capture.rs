//! Turns what the unchanged Agave recorded into one capture with the writes of
//! each transaction, and checks it against Agave's own records. Firedancer has
//! no part in this step.

use {
    crate::{Failure, drive::SLOTS_PER_EPOCH},
    serde::Deserialize,
    serde_json::Value,
    statesyn::{
        bhd,
        lthash::LtHash,
        model::{Account, Capture, Key, Slot, State, Write},
        solcap,
    },
    std::{
        collections::{BTreeMap, BTreeSet, HashMap},
        fs,
    },
};

const SLOT_START: u64 = 0;
const SLOT_END: u64 = u64::MAX;

#[derive(Deserialize)]
struct SlotsFile {
    bank_hash_details: Vec<SlotDetails>,
}

#[derive(Deserialize)]
struct SlotDetails {
    slot: u64,
    #[serde(default)]
    transactions: Vec<TransactionDetails>,
}

#[derive(Deserialize)]
struct TransactionDetails {
    signature: String,
    index: u64,
    instructions: Vec<Value>,
    commit_details: Option<Value>,
}

fn sysvar(address: &str) -> Key {
    let mut key = [0; 32];
    bs58::decode(address)
        .onto(&mut key)
        .expect("a valid address");
    key
}

fn read_slots(path: &str) -> Result<(Capture, BTreeMap<u64, Vec<TransactionDetails>>), Failure> {
    let bytes = fs::read(path)?;
    let file: SlotsFile = serde_json::from_slice(&bytes)?;
    let transactions = file.bank_hash_details.into_iter();
    let transactions = transactions.map(|s| (s.slot, s.transactions)).collect();
    Ok((bhd::parse(&bytes)?, transactions))
}

/// Prints what the chain holds. True if at least `at_least` slots follow each
/// other without a gap, each on the state of the one before it, and every
/// transaction succeeded.
pub fn describe(path: &str, at_least: &str) -> Result<bool, Failure> {
    let (chain, transactions) = read_slots(path)?;
    let (mut run, mut longest, mut previous) = (0usize, 0, None);
    for (number, slot) in &chain.slots {
        let follows = previous.is_some_and(|(before, hash)| {
            before + 1 == *number && hash == slot.bank.parent_bank_hash
        });
        run = if follows { run + 1 } else { 1 };
        longest = longest.max(run);
        previous = Some((*number, slot.bank.bank_hash));
    }
    let (mut failed, mut count, mut empty) = (0, 0, 0);
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for list in transactions.values() {
        empty += usize::from(list.is_empty());
        for transaction in list {
            count += 1;
            let status = transaction.commit_details.as_ref().map(|d| &d["status"]);
            failed += usize::from(status.is_none_or(|s| s.get("Ok").is_none()));
            for instruction in &transaction.instructions {
                let program = instruction["program"].as_str().unwrap_or("other");
                let kind = instruction["parsed"]["type"].as_str().unwrap_or("?");
                *kinds.entry(format!("{program} {kind}")).or_default() += 1;
            }
        }
    }
    println!(
        "chain: {} slots, the longest run without a gap is {longest}, {} epochs of \
         {SLOTS_PER_EPOCH} slots, {empty} slots without a transaction",
        chain.slots.len(),
        chain.slots.keys().next_back().unwrap_or(&0) / SLOTS_PER_EPOCH + 1,
    );
    println!("transactions: {count}, failed: {failed}");
    for (kind, count) in kinds {
        println!("  {count}\t{kind}");
    }
    Ok(longest >= at_least.parse()? && failed == 0 && count > 0)
}

struct Recorded {
    /// `None` outside of transactions.
    signature: Option<String>,
    key: Key,
    state: State,
}

/// Reads the plugin's file: the writes of each slot, in recording order.
fn read_writes(path: &str) -> Result<BTreeMap<u64, Vec<Recorded>>, Failure> {
    let bytes = fs::read(path)?;
    let mut rest = bytes.as_slice();
    let mut take = |n: usize| -> Result<&[u8], Failure> {
        let (head, tail) = rest.split_at_checked(n).ok_or("the file ends early")?;
        rest = tail;
        Ok(head)
    };
    let mut slots: BTreeMap<u64, Vec<Recorded>> = BTreeMap::new();
    while let Ok(slot) = take(8) {
        let slot = u64::from_le_bytes(slot.try_into()?);
        let signature = take(64)?;
        let signature = (signature != [0; 64]).then(|| bs58::encode(signature).into_string());
        let key = take(32)?.try_into()?;
        let lamports = u64::from_le_bytes(take(8)?.try_into()?);
        let owner = take(32)?.try_into()?;
        let executable = take(1)? != [0];
        let len = u64::from_le_bytes(take(8)?.try_into()?);
        let account = Account {
            lamports,
            owner,
            executable,
            data: take(len.try_into()?)?.to_vec(),
        };
        slots.entry(slot).or_default().push(Recorded {
            signature,
            key,
            state: account.into_state(),
        });
    }
    Ok(slots)
}

/// Where the writes that end a slot begin. Agave sets the slot number in the
/// clock when a slot starts. At its end it sets the time in the clock, and it
/// updates the recent block hashes and the slot history.
fn slot_end(writes: &[Recorded]) -> usize {
    let clock = sysvar("SysvarC1ock11111111111111111111111111111111");
    let last = [
        sysvar("SysvarRecentB1ockHashes11111111111111111111"),
        sysvar("SysvarS1otHistory11111111111111111111111111"),
    ];
    let mut clocks = 0;
    let ends = |w: &Recorded| {
        clocks += usize::from(w.key == clock);
        w.signature.is_none() && (last.contains(&w.key) || w.key == clock && clocks == 2)
    };
    writes.iter().position(ends).unwrap_or(writes.len())
}

pub fn capture(writes: &str, slots: &str, out: &str, base: &str) -> Result<(), Failure> {
    let recorded = read_writes(writes)?;
    let (chain, transactions) = read_slots(slots)?;
    let mut capture = Capture::default();
    let mut known: HashMap<Key, State> = HashMap::new();
    let mut lt_hash = LtHash::default();
    // The accounts of the genesis file. The hash of slot 1 covers them too.
    let mut genesis = Slot::default();
    for write in recorded
        .get(&0)
        .ok_or("the plugin saw no genesis accounts")?
    {
        let old = known.insert(write.key, write.state.clone()).flatten();
        lt_hash.update(&write.key, &old, &write.state);
        genesis.writes.push(Write {
            txn_index: Some(SLOT_START),
            key: write.key,
            state: write.state.clone(),
        });
    }
    let genesis = Capture {
        slots: BTreeMap::from([(0, genesis)]),
    };
    for (&number, slot) in chain.slots.range(1..) {
        let in_slot = |what: &str| -> Failure { format!("slot {number}: {what}").into() };
        let recorded = recorded.get(&number).ok_or_else(|| in_slot("no writes"))?;
        let list = &transactions[&number];
        let index: HashMap<&str, u64> = list.iter().map(|t| (&*t.signature, t.index)).collect();
        let is_transaction = |w: &Recorded| w.signature.is_some();
        let end = slot_end(recorded);
        // Where there are transactions, they must be between the two groups.
        let first = recorded.iter().position(is_transaction);
        let last = recorded.iter().rposition(is_transaction);
        if let (Some(first), Some(last)) = (first, last) {
            let mixed = recorded[first..=last].iter().any(|w| !is_transaction(w));
            if mixed || last + 1 != end {
                return Err(in_slot("the writes are not start, transactions, end"));
            }
        }
        let mut merged = Slot {
            bank: slot.bank.clone(),
            writes: Vec::new(),
        };
        let mut states: BTreeMap<Key, State> = BTreeMap::new();
        for (position, write) in recorded.iter().enumerate() {
            let stage = match &write.signature {
                Some(signature) => {
                    let index = index.get(signature.as_str());
                    index.ok_or_else(|| in_slot("a write of an unknown transaction"))? + 1
                }
                None if position < end => SLOT_START,
                None => SLOT_END,
            };
            merged.writes.push(Write {
                txn_index: Some(stage),
                key: write.key,
                state: write.state.clone(),
            });
            states.insert(write.key, write.state.clone());
        }

        // Agave's own list of the accounts written in the slot must agree.
        let listed: BTreeMap<Key, State> = slot
            .writes
            .iter()
            .map(|w| (w.key, w.state.clone()))
            .collect();
        let keys: BTreeSet<&Key> = listed.keys().chain(states.keys()).collect();
        let differs = |key: &&&Key| {
            let old = known.get(**key).cloned().flatten();
            listed.get(**key).unwrap_or(&old) != states.get(**key).unwrap_or(&old)
        };
        if let Some(key) = keys.iter().find(differs) {
            return Err(in_slot(&format!(
                "the plugin and the ledger tool recorded {} differently",
                bs58::encode(key).into_string()
            )));
        }
        // And so must its hash of all accounts.
        for (key, state) in states {
            let old = known.insert(key, state.clone()).flatten();
            lt_hash.update(&key, &old, &state);
        }
        if slot.bank.accounts_lt_hash_checksum != Some(lt_hash.checksum()) {
            return Err(in_slot(
                "the recorded writes do not give Agave's accounts hash",
            ));
        }
        capture.slots.insert(number, merged);
    }
    println!(
        "capture: {} writes in {} slots; Agave's own account lists and accounts hashes agree \
         with it in every slot",
        capture
            .slots
            .values()
            .map(|s| s.writes.len())
            .sum::<usize>(),
        capture.slots.len()
    );
    fs::write(out, solcap::write(&capture)?)?;
    fs::write(base, solcap::write(&genesis)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_ends_at_the_second_clock_or_at_the_block_hashes() {
        let clock = "SysvarC1ock11111111111111111111111111111111";
        let slot_hashes = "SysvarS1otHashes111111111111111111111111111";
        let block_hashes = "SysvarRecentB1ockHashes11111111111111111111";
        let write = |address: &str| Recorded {
            signature: None,
            key: sysvar(address),
            state: None,
        };
        let end = |list: &[&str]| slot_end(&list.iter().map(|a| write(a)).collect::<Vec<_>>());
        assert_eq!(end(&[slot_hashes, clock, clock, block_hashes]), 2);
        assert_eq!(end(&[slot_hashes, clock, block_hashes]), 2);
        assert_eq!(end(&[slot_hashes, clock]), 2);
        let mut with_transaction: Vec<Recorded> =
            [slot_hashes, clock, slot_hashes, clock].map(write).into();
        with_transaction[2].signature = Some("x".into());
        assert_eq!(slot_end(&with_transaction), 3);
    }
}
