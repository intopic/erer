//! The common in-memory form of a capture.

use std::{collections::BTreeMap, fmt, sync::Arc};

pub type Key = [u8; 32];

/// The account fields that the state hash commits to, apart from the address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub lamports: u64,
    pub owner: Key,
    pub executable: bool,
    pub data: Vec<u8>,
}

/// What the state holds for an address. `None` means no account. An account
/// with 0 lamports hashes to zero, so it is `None` too, whatever else it holds.
pub type State = Option<Arc<Account>>;

impl Account {
    pub fn into_state(self) -> State {
        (self.lamports > 0).then(|| Arc::new(self))
    }
}

/// One recorded write: the full account state after it.
#[derive(Clone, Debug)]
pub struct Write {
    /// Raw transaction index from the capture, if the format has one.
    pub txn_index: Option<u64>,
    pub key: Key,
    pub state: State,
}

/// The parts of a bank hash. A capture may lack some of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bank {
    pub bank_hash: Option<Key>,
    pub parent_bank_hash: Option<Key>,
    pub accounts_lt_hash_checksum: Option<Key>,
    pub last_blockhash: Option<Key>,
    pub signature_count: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct Slot {
    pub bank: Bank,
    /// Writes in recording order.
    pub writes: Vec<Write>,
}

#[derive(Clone, Debug, Default)]
pub struct Capture {
    pub slots: BTreeMap<u64, Slot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    pub fn new(what: impl Into<String>) -> Self {
        Self(what.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}
