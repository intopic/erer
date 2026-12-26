//! One fixture as statesyn sees it: a capture per client, and the state
//! before it.

use {
    crate::Failure,
    base64::{Engine, prelude::BASE64_STANDARD},
    prost::Message,
    protosol::protos::{AcctState, BlockContext, TxnResult, acct_state::DataRepr},
    statesyn::{
        bhd,
        lthash::LtHash,
        model::{Account, Capture, Key, Slot, State, Write},
        solcap,
    },
    std::collections::{BTreeMap, HashMap},
    xxhash_rust::xxh64::xxh64,
};

/// One fixture as statesyn sees it.
pub struct Sides {
    pub base: Option<Capture>,
    pub captures: [Capture; 2],
    /// Blocks only: the accounts hash before the slot.
    pub parent_hash: Option<LtHash>,
}

fn key(bytes: &[u8]) -> Result<Key, Failure> {
    Ok(bytes
        .try_into()
        .map_err(|_| "an address is not 32 bytes long")?)
}

/// Effects hold a hash in place of the account data. It then stands for it.
fn account(state: &AcctState) -> Result<Account, Failure> {
    Ok(Account {
        lamports: state.lamports,
        owner: key(&state.owner).unwrap_or_default(),
        executable: state.executable,
        data: match &state.data_repr {
            Some(DataRepr::Data(data)) => data.clone(),
            Some(DataRepr::DataHash(hash)) => hash.to_le_bytes().to_vec(),
            None => Vec::new(),
        },
    })
}

/// The accounts that a transaction leaves changed.
pub fn written(result: TxnResult) -> Vec<AcctState> {
    match (result.executed, result.txn_error) {
        (false, _) => Vec::new(),
        (true, 0) => result.modified_accounts,
        (true, _) => result.rollback_accounts,
    }
}

/// The state with a hash in place of the data, as transaction effects have it.
pub fn hashed_state(state: &AcctState) -> Result<(Key, State), Failure> {
    let hash = match &state.data_repr {
        Some(DataRepr::Data(data)) if !data.is_empty() => xxh64(data, 0),
        Some(DataRepr::DataHash(hash)) => *hash,
        _ => 0,
    };
    let account = Account {
        data: hash.to_le_bytes().to_vec(),
        ..account(state)?
    };
    Ok((key(&state.address)?, account.into_state()))
}

fn one_slot(number: u64, accounts: &[AcctState]) -> Result<Capture, Failure> {
    let mut slot = Slot::default();
    for state in accounts {
        slot.writes.push(Write {
            txn_index: Some(1),
            key: key(&state.address)?,
            state: account(state)?.into_state(),
        });
    }
    Ok(Capture {
        slots: BTreeMap::from([(number, slot)]),
    })
}

/// The accounts in Agave's bank hash details format.
fn json(accounts: &[AcctState]) -> Result<Vec<u8>, Failure> {
    let mut list = Vec::new();
    for state in accounts {
        let a = account(state)?;
        list.push(serde_json::json!({
            "pubkey": bs58::encode(&state.address).into_string(),
            "owner": bs58::encode(a.owner).into_string(),
            "lamports": a.lamports,
            "executable": a.executable,
            "data": BASE64_STANDARD.encode(&a.data),
        }));
    }
    let zero = bs58::encode([0; 32]).into_string();
    Ok(serde_json::to_vec(&serde_json::json!({
        "account_data_encoding": "base64",
        "bank_hash_details": [{"slot": 1, "bank_hash": zero, "accounts": list}],
    }))?)
}

impl Sides {
    pub fn block(input: &[u8], captures: [Vec<u8>; 2]) -> Result<Self, Failure> {
        let context = BlockContext::decode(input)?;
        let bank = context.bank.ok_or("a block fixture has no bank")?;
        let parent: &[u8; statesyn::lthash::BYTES] = bank.parent_lt_hash[..].try_into()?;
        let [a, b] = captures;
        Ok(Self {
            base: Some(one_slot(0, &context.acct_states)?),
            captures: [solcap::parse(&a)?, solcap::parse(&b)?],
            parent_hash: Some(LtHash::from_bytes(parent)),
        })
    }

    /// Agave's effects go through the JSON reader and Firedancer's through the
    /// solcap reader, so both see real account data. The input holds full data
    /// and transaction effects hold hashes, so those have no usable base.
    pub fn effects(
        base: Option<Vec<AcctState>>,
        written: [Vec<AcctState>; 2],
    ) -> Result<Self, Failure> {
        let base = base.filter(|_| {
            let mut states = written.iter().flatten();
            states.all(|s| !matches!(s.data_repr, Some(DataRepr::DataHash(_))))
        });
        Ok(Self {
            base: base.map(|accounts| one_slot(0, &accounts)).transpose()?,
            captures: [
                bhd::parse(&json(&written[0])?)?,
                solcap::parse(&solcap::write(&one_slot(1, &written[1])?)?)?,
            ],
            parent_hash: None,
        })
    }

    /// The state before the block, as writes at slot start.
    pub fn before(&self) -> Vec<Write> {
        let base = self.base.iter().flat_map(|c| c.slots.values());
        base.flat_map(|s| &s.writes)
            .map(|w| Write {
                txn_index: Some(0),
                ..w.clone()
            })
            .collect()
    }

    /// Parent hash, minus old states, plus new states, against the recorded one.
    pub fn recompute(&self, parent: &LtHash, capture: &Capture) -> bool {
        let base = self.base.iter().flat_map(|c| c.slots.values());
        let mut states: HashMap<Key, State> = HashMap::new();
        for write in base.flat_map(|s| &s.writes) {
            states.insert(write.key, write.state.clone());
        }
        let mut hash = parent.clone();
        let mut recorded = None;
        for slot in capture.slots.values() {
            let mut writes: Vec<&Write> = slot.writes.iter().collect();
            writes.sort_by_key(|w| w.txn_index);
            for write in writes {
                let old = states.insert(write.key, write.state.clone()).flatten();
                hash.update(&write.key, &old, &write.state);
            }
            recorded = slot.bank.accounts_lt_hash_checksum;
        }
        recorded == Some(hash.checksum())
    }
}

/// A capture as Agave writes it: bank hash details with final states.
pub fn bank_hash_details(capture: &Capture) -> Result<Vec<u8>, Failure> {
    let b58 = |key: Option<Key>| bs58::encode(key.unwrap_or_default()).into_string();
    let mut slots = Vec::new();
    for (number, slot) in &capture.slots {
        let mut last: BTreeMap<Key, &State> = BTreeMap::new();
        let mut writes: Vec<&Write> = slot.writes.iter().collect();
        writes.sort_by_key(|w| w.txn_index);
        for write in writes {
            last.insert(write.key, &write.state);
        }
        let accounts: Vec<_> = last
            .into_iter()
            .map(|(key, state)| {
                let state = state.as_deref();
                serde_json::json!({
                    "pubkey": b58(Some(key)),
                    "owner": b58(state.map(|a| a.owner)),
                    "lamports": state.map_or(0, |a| a.lamports),
                    "executable": state.is_some_and(|a| a.executable),
                    "data": BASE64_STANDARD.encode(state.map_or(&[][..], |a| &a.data)),
                })
            })
            .collect();
        slots.push(serde_json::json!({
            "slot": number,
            "bank_hash": b58(slot.bank.bank_hash),
            "parent_bank_hash": b58(slot.bank.parent_bank_hash),
            "signature_count": slot.bank.signature_count.unwrap_or(0),
            "last_blockhash": b58(slot.bank.last_blockhash),
            "accounts_lt_hash_checksum": b58(slot.bank.accounts_lt_hash_checksum),
            "accounts": accounts,
        }));
    }
    Ok(serde_json::to_vec(&serde_json::json!({
        "version": "statesyn-harness",
        "account_data_encoding": "base64",
        "bank_hash_details": slots,
    }))?)
}
