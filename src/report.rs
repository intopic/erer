//! The result of a comparison, as JSON (serde) and as text (Display).

use {
    crate::{
        compare::TxnIndexing,
        model::{Bank, Key, State},
    },
    serde::Serialize,
    std::fmt,
};

/// Bytes of account data shown around the first differing byte.
const EXCERPT: usize = 32;

pub fn address(key: &Key) -> String {
    bs58::encode(key).into_string()
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub different: bool,
    pub first_slot: u64,
    pub last_slot: u64,
    pub compared_slots: usize,
    /// Slots of a and b before or after the common range. Not compared.
    pub slots_outside_range: [usize; 2],
    pub divergences: Vec<Divergence>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Divergence {
    pub slot: u64,
    pub reasons: Vec<Reason>,
    /// "a" or "b" if that side lacks the slot.
    pub missing_in: Option<&'static str>,
    pub hashes: Vec<HashDiff>,
    pub transaction: Option<TransactionHit>,
    pub accounts: Vec<AccountDiff>,
    /// Written by one side only, with an unknown earlier state.
    pub unverified: Vec<Unverified>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Accounts,
    /// Bank hash, parent hash, blockhash or signature count.
    BankFields,
    /// Accounts differed after a transaction but not after the slot.
    BetweenTransactions,
    MissingSlot,
}

#[derive(Debug, Serialize)]
pub struct HashDiff {
    pub field: &'static str,
    pub a: String,
    pub b: String,
}

#[derive(Debug, Serialize)]
pub struct TransactionHit {
    pub certainty: Certainty,
    pub stages: Vec<Stage>,
    /// Earlier stages in which one side alone wrote an account whose state on
    /// the other side is unknown. The first difference may be there.
    pub earlier_unchecked: Vec<Stage>,
    /// Accounts that differ at that point.
    pub accounts: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Certainty {
    /// The first difference is after this stage.
    Exact,
    /// There is a difference after this stage. An earlier one is possible,
    /// see `earlier_unchecked`.
    AtLatest,
    /// These stages wrote the accounts that differ or may differ.
    Candidates,
}

/// When in a slot a write happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Stage {
    SlotStart,
    Transaction {
        index: u64,
    },
    SlotEnd,
    /// Native indexing gives slot-start writes the index of the first transaction.
    SlotStartOrFirstTransaction,
    /// Native indexing gives slot-end writes the next free index.
    TransactionOrSlotEnd {
        index: u64,
    },
}

impl Stage {
    pub fn new(index: u64, last: u64, indexing: TxnIndexing) -> Self {
        match (indexing, index) {
            (TxnIndexing::Shifted, 0) => Self::SlotStart,
            (TxnIndexing::Shifted, u64::MAX) => Self::SlotEnd,
            (TxnIndexing::Shifted, i) => Self::Transaction { index: i - 1 },
            (TxnIndexing::Native, 0) => Self::SlotStartOrFirstTransaction,
            (TxnIndexing::Native, i) if i == last => Self::TransactionOrSlotEnd { index: i },
            (TxnIndexing::Native, i) => Self::Transaction { index: i },
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Unverified {
    pub pubkey: String,
    pub written_by: &'static str,
}

#[derive(Debug, Serialize)]
pub struct AccountDiff {
    pub pubkey: String,
    pub fields: Vec<FieldDiff>,
    /// Last write in this slot on each side, if recorded with an index.
    pub last_write: [Option<Stage>; 2],
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "field", rename_all = "snake_case")]
pub enum FieldDiff {
    /// The account exists on one side only.
    Existence {
        a: bool,
        b: bool,
    },
    Lamports {
        a: u64,
        b: u64,
    },
    Owner {
        a: String,
        b: String,
    },
    Executable {
        a: bool,
        b: bool,
    },
    Data(DataDiff),
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct DataDiff {
    pub a_len: usize,
    pub b_len: usize,
    pub first_difference: usize,
    /// Differing bytes in the common length.
    pub changed_bytes: usize,
    /// Hex, from the first difference on, at most 32 bytes.
    pub a_excerpt: String,
    pub b_excerpt: String,
}

impl DataDiff {
    fn new(a: &[u8], b: &[u8]) -> Self {
        let differs = |(x, y): (&u8, &u8)| x != y;
        let common = a.len().min(b.len());
        let first = a.iter().zip(b).position(differs).unwrap_or(common);
        let excerpt = |data: &[u8]| {
            let bytes = data[first..].iter().take(EXCERPT);
            bytes.map(|b| format!("{b:02x}")).collect()
        };
        Self {
            a_len: a.len(),
            b_len: b.len(),
            first_difference: first,
            changed_bytes: a.iter().zip(b).filter(|(x, y)| x != y).count(),
            a_excerpt: excerpt(a),
            b_excerpt: excerpt(b),
        }
    }
}

impl AccountDiff {
    pub fn new(key: &Key, a: &State, b: &State, last_write: [Option<Stage>; 2]) -> Self {
        let mut fields = Vec::new();
        if let (Some(a), Some(b)) = (a, b) {
            if a.lamports != b.lamports {
                fields.push(FieldDiff::Lamports {
                    a: a.lamports,
                    b: b.lamports,
                });
            }
            if a.owner != b.owner {
                fields.push(FieldDiff::Owner {
                    a: address(&a.owner),
                    b: address(&b.owner),
                });
            }
            if a.executable != b.executable {
                fields.push(FieldDiff::Executable {
                    a: a.executable,
                    b: b.executable,
                });
            }
            if a.data != b.data {
                fields.push(FieldDiff::Data(DataDiff::new(&a.data, &b.data)));
            }
        } else {
            fields.push(FieldDiff::Existence {
                a: a.is_some(),
                b: b.is_some(),
            });
        }
        Self {
            pubkey: address(key),
            fields,
            last_write,
        }
    }
}

/// The recorded bank hash parts that both sides have and that differ.
pub fn hash_diffs(a: &Bank, b: &Bank) -> Vec<HashDiff> {
    let mut diffs = Vec::new();
    for (field, a, b) in [
        ("bank_hash", a.bank_hash, b.bank_hash),
        ("parent_bank_hash", a.parent_bank_hash, b.parent_bank_hash),
        (
            "accounts_lt_hash_checksum",
            a.accounts_lt_hash_checksum,
            b.accounts_lt_hash_checksum,
        ),
        ("last_blockhash", a.last_blockhash, b.last_blockhash),
    ] {
        if let (Some(a), Some(b)) = (a, b)
            && a != b
        {
            let (a, b) = (address(&a), address(&b));
            diffs.push(HashDiff { field, a, b });
        }
    }
    if let (Some(a), Some(b)) = (a.signature_count, b.signature_count)
        && a != b
    {
        diffs.push(HashDiff {
            field: "signature_count",
            a: a.to_string(),
            b: b.to_string(),
        });
    }
    diffs
}

impl Divergence {
    pub fn missing_slot(slot: u64, missing_in: &'static str) -> Self {
        Self {
            slot,
            reasons: vec![Reason::MissingSlot],
            missing_in: Some(missing_in),
            hashes: Vec::new(),
            transaction: None,
            accounts: Vec::new(),
            unverified: Vec::new(),
        }
    }
}

impl Report {
    pub fn new(first_slot: u64, last_slot: u64, slots_outside_range: [usize; 2]) -> Self {
        Self {
            different: false,
            first_slot,
            last_slot,
            compared_slots: 0,
            slots_outside_range,
            divergences: Vec::new(),
            warnings: Vec::new(),
        }
    }

    pub fn push(&mut self, divergence: Divergence) {
        self.different = true;
        self.divergences.push(divergence);
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SlotStart => write!(f, "slot start"),
            Self::Transaction { index } => write!(f, "transaction {index}"),
            Self::SlotEnd => write!(f, "slot end"),
            Self::SlotStartOrFirstTransaction => write!(f, "slot start or transaction 0"),
            Self::TransactionOrSlotEnd { index } => write!(f, "transaction {index} or slot end"),
        }
    }
}

impl fmt::Display for FieldDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Existence { a, b } => write!(f, "exists: a={a} b={b}"),
            Self::Lamports { a, b } => write!(f, "lamports: a={a} b={b}"),
            Self::Owner { a, b } => write!(f, "owner: a={a} b={b}"),
            Self::Executable { a, b } => write!(f, "executable: a={a} b={b}"),
            Self::Data(d) => write!(
                f,
                "data: length a={} b={}, first difference at byte {}, {} byte(s) changed, a={} b={}",
                d.a_len, d.b_len, d.first_difference, d.changed_bytes, d.a_excerpt, d.b_excerpt
            ),
        }
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "compared {} slot(s), {} to {}: {}",
            self.compared_slots,
            self.first_slot,
            self.last_slot,
            if self.different { "DIFFERENT" } else { "same" }
        )?;
        for d in &self.divergences {
            writeln!(f, "\nslot {}", d.slot)?;
            if let Some(side) = d.missing_in {
                writeln!(f, "  missing in {side}")?;
            }
            for h in &d.hashes {
                writeln!(f, "  {}: a={} b={}", h.field, h.a, h.b)?;
            }
            if let Some(hit) = &d.transaction {
                let stages: Vec<_> = hit.stages.iter().map(Stage::to_string).collect();
                match hit.certainty {
                    Certainty::Exact => write!(f, "  first difference after: ")?,
                    Certainty::AtLatest => write!(f, "  first difference at the latest after: ")?,
                    Certainty::Candidates => write!(f, "  written in one of: ")?,
                }
                writeln!(
                    f,
                    "{} ({} account(s))",
                    stages.join(", "),
                    hit.accounts.len()
                )?;
                if !hit.earlier_unchecked.is_empty() {
                    let earlier = hit.earlier_unchecked.iter().map(Stage::to_string);
                    let earlier: Vec<_> = earlier.collect();
                    writeln!(
                        f,
                        "  could not be checked, use --base: {}",
                        earlier.join(", ")
                    )?;
                }
            }
            for account in &d.accounts {
                writeln!(f, "  account {}", account.pubkey)?;
                for field in &account.fields {
                    writeln!(f, "    {field}")?;
                }
            }
            for u in &d.unverified {
                writeln!(
                    f,
                    "  account {}: written only by {}, earlier state unknown",
                    u.pubkey, u.written_by
                )?;
            }
        }
        for warning in &self.warnings {
            writeln!(f, "\nwarning: {warning}")?;
        }
        Ok(())
    }
}
