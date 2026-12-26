//! Shared test helpers: a small deterministic random generator, a JSON writer
//! and a brute-force oracle that is independent of the code under test.
#![allow(dead_code)]

use {
    base64::{Engine, prelude::BASE64_STANDARD},
    statesyn::model::{Account, Bank, Capture, Key, Slot, State, Write},
    std::collections::{BTreeMap, BTreeSet},
};

pub struct Rng(pub u64);

impl Rng {
    /// splitmix64
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    pub fn key(&mut self) -> Key {
        std::array::from_fn(|_| self.next() as u8)
    }

    pub fn state(&mut self) -> State {
        if self.chance(15) {
            return None;
        }
        let len = [0, 1, 8, 40, 165][self.below(5)];
        Account {
            lamports: 1 + self.next() % 1_000_000,
            owner: [self.below(3) as u8 + 1; 32],
            executable: self.chance(5),
            data: (0..len).map(|_| self.next() as u8).collect(),
        }
        .into_state()
    }
}

pub fn account(lamports: u64, data: &[u8]) -> Account {
    Account {
        lamports,
        owner: [7; 32],
        executable: false,
        data: data.to_vec(),
    }
}

pub fn write(txn_index: u64, key: Key, state: State) -> Write {
    Write {
        txn_index: Some(txn_index),
        key,
        state,
    }
}

pub type World = BTreeMap<Key, State>;

/// A stand-in for the accounts hash: any injective function of the state.
pub fn fake_checksum(world: &World) -> Key {
    let mut hasher = blake3::Hasher::new();
    for (key, state) in world {
        if let Some(a) = state {
            hasher.update(key).update(&a.lamports.to_le_bytes());
            hasher.update(&(a.data.len() as u64).to_le_bytes());
            hasher.update(&a.data).update(&a.owner);
            hasher.update(&[u8::from(a.executable)]);
        }
    }
    *hasher.finalize().as_bytes()
}

/// Applies writes in execution order, whatever order they were recorded in.
pub fn apply(world: &mut World, writes: &[Write]) {
    let mut writes: Vec<&Write> = writes.iter().collect();
    writes.sort_by_key(|w| w.txn_index);
    for w in writes {
        world.insert(w.key, w.state.clone());
    }
}

/// Fills in consistent bank hash parts from the states the writes give.
pub fn seal(capture: &mut Capture, base: &World) {
    let mut world = base.clone();
    let mut parent = [0; 32];
    for (number, slot) in &mut capture.slots {
        apply(&mut world, &slot.writes);
        let checksum = fake_checksum(&world);
        let bank_hash = *blake3::hash(&[parent, checksum].concat()).as_bytes();
        slot.bank = Bank {
            bank_hash: Some(bank_hash),
            parent_bank_hash: Some(parent),
            accounts_lt_hash_checksum: Some(checksum),
            last_blockhash: Some([*number as u8; 32]),
            signature_count: Some(number % 5),
        };
        parent = bank_hash;
    }
}

pub fn base_capture(base: &World) -> Capture {
    let writes = base.iter().map(|(k, s)| write(0, *k, s.clone())).collect();
    let slot = Slot {
        bank: Bank::default(),
        writes,
    };
    Capture {
        slots: BTreeMap::from([(0, slot)]),
    }
}

/// The capture as Agave's bank hash details: final states, no indices.
pub fn to_json(capture: &Capture) -> Vec<u8> {
    let b58 = |k: &Key| bs58::encode(k).into_string();
    let slots: Vec<_> = capture
        .slots
        .iter()
        .map(|(number, slot)| {
            let mut last = World::new();
            apply(&mut last, &slot.writes);
            let accounts: Vec<_> = last
                .iter()
                .map(|(key, state)| {
                    let empty = Account {
                        owner: [0; 32],
                        ..account(0, &[])
                    };
                    let a = state.as_deref().unwrap_or(&empty);
                    serde_json::json!({
                        "pubkey": b58(key), "owner": b58(&a.owner), "lamports": a.lamports,
                        "executable": a.executable, "data": BASE64_STANDARD.encode(&a.data),
                    })
                })
                .collect();
            let bank = &slot.bank;
            serde_json::json!({
                "slot": number,
                "bank_hash": b58(&bank.bank_hash.unwrap()),
                "parent_bank_hash": b58(&bank.parent_bank_hash.unwrap()),
                "signature_count": bank.signature_count.unwrap(),
                "last_blockhash": b58(&bank.last_blockhash.unwrap()),
                "accounts_lt_hash_checksum": b58(&bank.accounts_lt_hash_checksum.unwrap()),
                "accounts": accounts,
            })
        })
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "version": "test", "account_data_encoding": "base64", "bank_hash_details": slots,
    }))
    .unwrap()
}

#[derive(Debug, PartialEq, Eq)]
pub struct Expected {
    pub slot: u64,
    pub accounts: BTreeSet<Key>,
    /// Raw index of the first stage after which the full states differ.
    pub index: u64,
}

/// Compares complete states after every stage. `None` if every slot ends equal.
pub fn oracle(a: &Capture, b: &Capture, base: &World) -> Option<Expected> {
    let (mut wa, mut wb) = (base.clone(), base.clone());
    let differing = |x: &World, y: &World| -> BTreeSet<Key> {
        let keys: BTreeSet<Key> = x.keys().chain(y.keys()).copied().collect();
        keys.into_iter()
            .filter(|k| x.get(k).cloned().flatten() != y.get(k).cloned().flatten())
            .collect()
    };
    for (number, sa) in &a.slots {
        let sb = &b.slots[number];
        let indices: BTreeSet<u64> = sa
            .writes
            .iter()
            .chain(&sb.writes)
            .map(|w| w.txn_index.unwrap())
            .collect();
        let mut first = None;
        for index in indices {
            for (world, slot) in [(&mut wa, sa), (&mut wb, sb)] {
                for w in slot.writes.iter().filter(|w| w.txn_index == Some(index)) {
                    world.insert(w.key, w.state.clone());
                }
            }
            if first.is_none() && !differing(&wa, &wb).is_empty() {
                first = Some(index);
            }
        }
        let accounts = differing(&wa, &wb);
        if !accounts.is_empty() {
            return Some(Expected {
                slot: *number,
                accounts,
                index: first.unwrap(),
            });
        }
    }
    None
}
