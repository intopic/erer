//! Agave's bank hash details: JSON, written by `ledger-tool` and by the block
//! harness. Layout from Agave's `runtime/src/bank/bank_hash_details.rs`.
//!
//! It holds the final state of each account written in the slot, and no
//! transaction index per account.

use {
    crate::model::{Account, Bank, Capture, Error, Key, Slot, Write},
    base64::{Engine, prelude::BASE64_STANDARD},
    serde::Deserialize,
    std::{collections::btree_map::Entry, path::Path},
};

#[derive(Deserialize)]
struct File {
    account_data_encoding: String,
    bank_hash_details: Vec<SlotDetails>,
}

#[derive(Deserialize)]
struct SlotDetails {
    slot: u64,
    bank_hash: String,
    parent_bank_hash: Option<String>,
    signature_count: Option<u64>,
    last_blockhash: Option<String>,
    accounts_lt_hash_checksum: Option<String>,
    accounts: Option<Vec<AccountDetails>>,
}

#[derive(Deserialize)]
struct AccountDetails {
    pubkey: String,
    owner: String,
    lamports: u64,
    executable: bool,
    data: String,
}

fn hash(text: &str) -> Result<Key, Error> {
    let mut key = [0; 32];
    match bs58::decode(text).onto(&mut key) {
        Ok(32) => Ok(key),
        _ => Err(Error::new(format!(
            "not a base58 hash or address: {text:?}"
        ))),
    }
}

pub fn parse(bytes: &[u8]) -> Result<Capture, Error> {
    let mut capture = Capture::default();
    parse_into(bytes, &mut capture)?;
    Ok(capture)
}

fn parse_into(bytes: &[u8], capture: &mut Capture) -> Result<(), Error> {
    let file: File = serde_json::from_slice(bytes)
        .map_err(|e| Error::new(format!("not a bank hash details file: {e}")))?;
    if file.account_data_encoding != "base64" {
        return Err(Error::new(format!(
            "unknown account data encoding {:?}",
            file.account_data_encoding
        )));
    }
    for details in file.bank_hash_details {
        let number = details.slot;
        let in_slot = |e: Error| Error::new(format!("slot {number}: {e}"));
        let Entry::Vacant(entry) = capture.slots.entry(number) else {
            return Err(Error::new(format!("slot {number} was recorded twice")));
        };
        let accounts = details.accounts.ok_or_else(|| {
            in_slot(Error::new(
                "no accounts recorded; use --record-slots-config accounts",
            ))
        })?;
        let optional = |text: Option<String>| text.as_deref().map(hash).transpose();
        let mut slot = Slot {
            bank: Bank {
                bank_hash: Some(hash(&details.bank_hash).map_err(in_slot)?),
                parent_bank_hash: optional(details.parent_bank_hash).map_err(in_slot)?,
                accounts_lt_hash_checksum: optional(details.accounts_lt_hash_checksum)
                    .map_err(in_slot)?,
                last_blockhash: optional(details.last_blockhash).map_err(in_slot)?,
                signature_count: details.signature_count,
            },
            writes: Vec::with_capacity(accounts.len()),
        };
        for account in accounts {
            slot.writes.push(write(account).map_err(in_slot)?);
        }
        entry.insert(slot);
    }
    Ok(())
}

fn write(account: AccountDetails) -> Result<Write, Error> {
    let key = hash(&account.pubkey)?;
    let data = BASE64_STANDARD
        .decode(&account.data)
        .map_err(|e| Error::new(format!("account {}: bad data: {e}", account.pubkey)))?;
    let state = Account {
        lamports: account.lamports,
        owner: hash(&account.owner)?,
        executable: account.executable,
        data,
    }
    .into_state();
    Ok(Write {
        txn_index: None,
        key,
        state,
    })
}

/// Loads every `.json` file of a directory, as Agave writes one per slot.
pub fn load_dir(dir: &Path) -> Result<Capture, Error> {
    let io = |e: std::io::Error| Error::new(e.to_string());
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let path = entry.map_err(io)?.path();
        if path.extension().is_some_and(|e| e == "json") {
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return Err(Error::new("no .json files in the directory"));
    }
    paths.sort();
    let mut capture = Capture::default();
    for path in paths {
        let in_file = |e: Error| Error::new(format!("{}: {e}", path.display()));
        let bytes = std::fs::read(&path).map_err(|e| in_file(io(e)))?;
        parse_into(&bytes, &mut capture).map_err(in_file)?;
    }
    Ok(capture)
}
