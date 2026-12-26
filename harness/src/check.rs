//! GATE 2: where both clients agree with the expected output of a fixture,
//! statesyn must find no difference.

use {
    crate::{Failure, fixtures, run::RawFixture},
    base64::{Engine, prelude::BASE64_STANDARD},
    prost::Message,
    protosol::protos::{
        AcctState, BlockContext, BlockEffects, InstrContext, InstrEffects, TxnResult,
        acct_state::DataRepr,
    },
    statesyn::{
        bhd,
        compare::{Options, TxnIndexing, compare},
        lthash::LtHash,
        model::{Account, Capture, Key, Slot, State, Write},
        report::{Report, Stage},
        solcap,
    },
    std::{
        collections::{BTreeMap, HashMap},
        io::Write as _,
        path::Path,
    },
};

#[derive(Default)]
struct Totals {
    fixtures: usize,
    /// Both clients reject the block, so there is no state to compare.
    rejected: usize,
    compared: usize,
    accounts: usize,
    /// A client did not give the expected output.
    unexpected: usize,
    /// Accounts hash recomputed from the capture, per client.
    hashes_confirmed: [usize; 2],
    /// Where the clients agree but statesyn, or the capture, says otherwise.
    /// Counted by kind, without naming the fixture.
    false_alarms: BTreeMap<String, usize>,
}

pub fn check(
    set: &str,
    fixture_dir: &str,
    a: &str,
    b: &str,
    details: &str,
) -> Result<bool, Failure> {
    let mut totals = Totals::default();
    let mut details = std::fs::File::create(details)?;
    for (name, path) in fixtures(Path::new(fixture_dir))? {
        totals.fixtures += 1;
        let fixture = RawFixture::decode(&std::fs::read(path)?[..])?;
        let read = |dir: &str, kind: &str| std::fs::read(Path::new(dir).join(name.clone() + kind));
        let outputs = [read(a, ".out"), read(b, ".out")];
        let [Ok(out_a), Ok(out_b)] = &outputs else {
            totals.unexpected += 1;
            writeln!(
                details,
                "{name}: no output, a={:?} b={:?}",
                outputs[0].is_ok(),
                outputs[1].is_ok()
            )?;
            continue;
        };
        let sides = match set {
            "block" => {
                let expected = BlockEffects::decode(&fixture.output[..])?;
                let agree = [out_a, out_b]
                    .map(|out| BlockEffects::decode(&out[..]).is_ok_and(|e| e == expected));
                if expected.has_error && agree == [true, true] {
                    totals.rejected += 1;
                    continue;
                }
                let captures = [read(a, ".solcap")?, read(b, ".solcap")?];
                (agree, Sides::block(&fixture.input, captures)?)
            }
            "txn" => {
                let expected = TxnResult::decode(&fixture.output[..])?;
                let [a, b] = [
                    TxnResult::decode(&out_a[..])?,
                    TxnResult::decode(&out_b[..])?,
                ];
                let agree = [a == expected, b == expected];
                let written = |r: TxnResult| match (r.executed, r.txn_error) {
                    (false, _) => Vec::new(),
                    (true, 0) => r.modified_accounts,
                    (true, _) => r.rollback_accounts,
                };
                (agree, Sides::effects(None, [written(a), written(b)])?)
            }
            "instr" => {
                let expected = InstrEffects::decode(&fixture.output[..])?;
                let [a, b] = [
                    InstrEffects::decode(&out_a[..])?,
                    InstrEffects::decode(&out_b[..])?,
                ];
                let agree = [a == expected, b == expected];
                let base = InstrContext::decode(&fixture.input[..])?.accounts;
                (
                    agree,
                    Sides::effects(Some(base), [a.modified_accounts, b.modified_accounts])?,
                )
            }
            _ => return Err(format!("unknown set {set}").into()),
        };
        let (agree, sides) = sides;
        let alarms = sides.alarms(&mut totals)?;
        if agree != [true, true] {
            totals.unexpected += 1;
            writeln!(
                details,
                "{name}: expected output from a={} b={}",
                agree[0], agree[1]
            )?;
        } else {
            for alarm in &alarms {
                *totals.false_alarms.entry(alarm.kind.clone()).or_default() += 1;
            }
        }
        for alarm in alarms {
            writeln!(details, "{name}: {}\n{}", alarm.kind, alarm.text)?;
        }
    }

    println!("{set}: {} fixtures", totals.fixtures);
    if totals.unexpected > 0 {
        println!("{set}: did not pass. Details are only in the local details file.");
        return Ok(false);
    }
    println!(
        "{set}: both clients give the expected output for all; {} rejected by both, {} compared, \
         {} account states",
        totals.rejected, totals.compared, totals.accounts
    );
    if set == "block" {
        println!(
            "{set}: accounts hash recomputed from the capture and equal to the client's: \
             agave {}, firedancer {}",
            totals.hashes_confirmed[0], totals.hashes_confirmed[1]
        );
    }
    let alarms: usize = totals.false_alarms.values().sum();
    println!("{set}: {alarms} false alarms, with and without --strict");
    for (kind, count) in &totals.false_alarms {
        println!("  {count} x {kind}");
    }
    Ok(alarms == 0 && totals.fixtures > 0)
}

struct Alarm {
    kind: String,
    text: String,
}

/// One fixture as statesyn sees it.
struct Sides {
    base: Option<Capture>,
    captures: [Capture; 2],
    /// Blocks only: the accounts hash before the slot.
    parent_hash: Option<LtHash>,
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
    fn block(input: &[u8], captures: [Vec<u8>; 2]) -> Result<Self, Failure> {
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
    fn effects(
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

    fn alarms(&self, totals: &mut Totals) -> Result<Vec<Alarm>, Failure> {
        let mut alarms = Vec::new();
        let [a, b] = &self.captures;
        totals.compared += 1;
        totals.accounts += a.slots.values().map(|s| s.writes.len()).sum::<usize>();
        for strict in [false, true] {
            let options = Options {
                base: self.base.as_ref(),
                strict,
                txn_indexing: TxnIndexing::Shifted,
                ..Options::default()
            };
            let report = compare(a, b, &options)?;
            if report.different || !report.warnings.is_empty() {
                alarms.push(Alarm {
                    kind: kind(strict, &report),
                    text: report.to_string(),
                });
            }
        }
        for (side, capture) in self.captures.iter().enumerate() {
            let Some(parent) = &self.parent_hash else {
                continue;
            };
            if self.recompute(parent, capture) {
                totals.hashes_confirmed[side] += 1;
            } else {
                let client = ["agave", "firedancer"][side];
                alarms.push(Alarm {
                    kind: format!("accounts hash of {client} does not follow from its capture"),
                    text: String::new(),
                });
            }
        }
        Ok(alarms)
    }

    /// Parent hash, minus old states, plus new states, against the recorded one.
    fn recompute(&self, parent: &LtHash, capture: &Capture) -> bool {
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

/// What a report says, without naming accounts or values.
fn kind(strict: bool, report: &Report) -> String {
    let mode = if strict { "strict" } else { "default" };
    let Some(d) = report.divergences.first() else {
        return format!("{mode}: warning only");
    };
    let hashes: Vec<_> = d.hashes.iter().map(|h| h.field).collect();
    let at = d.transaction.as_ref().map(|t| match t.stages[0] {
        Stage::SlotStart => "slot start",
        Stage::SlotEnd => "slot end",
        _ => "a transaction",
    });
    format!(
        "{mode}: {:?}, hashes {hashes:?}, first at {}",
        d.reasons,
        at.unwrap_or("none")
    )
}
