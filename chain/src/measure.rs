//! Compares the two clients over the chain, first without a fault and then
//! with each planted fault.

use {
    crate::{Failure, drive::address},
    serde_json::{Value, json},
    statesyn::{
        compare::TxnIndexing,
        load,
        model::{Capture, Key, State},
        report::Stage,
        solcap,
    },
    std::{collections::HashSet, fmt::Write as _, fs, path::Path, process::Command, time::Instant},
};

/// A fault must rest for this many slots before the bank hash can show it.
const DELAY: u64 = 10;

/// The faults of `fd_statesyn.h`, with the account that each one hits.
const FAULTS: [(&str, &str); 7] = [
    ("extra_lamport", "receiver"),
    ("token_amount", "holder-a"),
    ("stake_amount", "stake-1"),
    ("vote_withdrawer", "vote-1"),
    ("created_owner", "token-new"),
    ("close_lost", "reopened"),
    ("write_lost", "sender"),
];

/// Whether the write from `old` to `new` is one that the fault can spoil.
fn suits(fault: &str, old: &State, new: &State) -> bool {
    let data = |state: &State, range: std::ops::Range<usize>| -> Option<Vec<u8>> {
        Some(state.as_ref()?.data.get(range)?.to_vec())
    };
    match fault {
        "extra_lamport" | "write_lost" => match (old, new) {
            (Some(old), Some(new)) => old.lamports != new.lamports,
            _ => false,
        },
        "token_amount" => old.is_some() && data(old, 64..72) != data(new, 64..72),
        // The account becomes a delegated stake.
        "stake_amount" => data(old, 0..1) == Some(vec![1]) && data(new, 0..1) == Some(vec![2]),
        "vote_withdrawer" => old.is_some() && data(old, 36..68) != data(new, 36..68),
        "created_owner" => old.is_none() && new.is_some(),
        "close_lost" => old.is_some() && new.is_none(),
        _ => false,
    }
}

fn hex(key: &Key) -> String {
    key.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// Chooses, from Agave's record alone, the write that each fault spoils: the
/// first one that suits it and is followed by a long rest of the account.
pub fn plan(dir: &str) -> Result<(), Failure> {
    let agave = load(&Path::new(dir).join("agave.solcap"))?;
    let mut lines = String::new();
    for (fault, label) in FAULTS {
        let key = address(label).to_bytes();
        let (mut old, mut candidate) = (None, None);
        let mut chosen = None;
        for (&slot, record) in &agave.slots {
            for write in record.writes.iter().filter(|w| w.key == key) {
                if let Some(found) = candidate.filter(|c| slot >= c + DELAY) {
                    chosen = chosen.or(Some((found, slot)));
                }
                candidate = suits(fault, &old, &write.state).then_some(slot);
                old = write.state.clone();
            }
        }
        let (slot, next) = chosen.ok_or_else(|| format!("no write suits {fault}"))?;
        writeln!(lines, "{fault}\t{}\t{slot}", hex(&key))?;
        println!("{fault}: {label} written in slot {slot}, next written in slot {next}");
    }
    fs::write(Path::new(dir).join("plan.tsv"), lines)?;
    Ok(())
}

struct Files<'a> {
    dir: &'a Path,
    statesyn: &'a str,
    solcap_tools: &'a str,
}

struct Answer {
    report: Value,
    ms: u128,
}

impl Files<'_> {
    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    /// Runs the command line tool on Agave's record `agave` and `firedancer`.
    fn ask(&self, agave: &str, firedancer: &str, more: &[&str]) -> Result<Answer, Failure> {
        let start = Instant::now();
        let output = Command::new(self.statesyn)
            .args(["diff", &self.path(agave), firedancer, "--json"])
            .args([
                "--base",
                &self.path("base.solcap"),
                "--txn-index",
                "shifted",
            ])
            .args(more)
            .output()?;
        let ms = start.elapsed().as_millis();
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err("statesyn did not finish".into());
        }
        Ok(Answer {
            report: serde_json::from_slice(&output.stdout)?,
            ms,
        })
    }

    /// The first slot that solcap-tools calls a mismatch, and the first one
    /// where it shows different bank hashes. Each with what it says there.
    ///
    /// It reads Agave's JSON from a directory. Of several writes with the same
    /// index it keeps the first, which is not the final state, so it gets a
    /// copy of Firedancer's capture with only the last of them.
    fn ask_solcap_tools(
        &self,
        mut firedancer: Capture,
    ) -> Result<([Option<String>; 2], u128), Failure> {
        for record in firedancer.slots.values_mut() {
            let mut seen = HashSet::new();
            record.writes.reverse();
            record.writes.retain(|w| seen.insert((w.txn_index, w.key)));
            record.writes.reverse();
        }
        let copy = self.path("for-solcap-tools.solcap");
        fs::write(&copy, solcap::write(&firedancer)?)?;
        let start = Instant::now();
        let output = Command::new(self.solcap_tools)
            .args(["diff", "-v", "5", &self.path("agave"), &copy])
            .output()?;
        let ms = start.elapsed().as_millis();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        if !text.contains("Slot ") && !output.status.success() {
            return Err("solcap-tools did not finish".into());
        }
        let sections = || text.split("\nSlot ").skip(1).map(str::to_owned);
        let mismatch = |s: &String| s.lines().next().is_some_and(|l| l.contains("MISMATCH"));
        let bank_hash = |s: &String| mismatch(s) && s.contains("  Bank Hash:");
        Ok(([sections().find(mismatch), sections().find(bank_hash)], ms))
    }
}

/// The first slot in which the two banks differ, and the slots in both.
fn first_bank_difference(a: &Capture, b: &Capture) -> Option<u64> {
    let both = a
        .slots
        .iter()
        .filter_map(|(n, s)| Some((n, s, b.slots.get(n)?)));
    let mut different = both.filter(|(_, a, b)| a.bank != b.bank);
    different.next().map(|(n, _, _)| *n)
}

/// The chain without a fault. Prints only pass or fail: everything else goes
/// to the details file.
pub fn clean(
    dir: &str,
    firedancer: &str,
    statesyn: &str,
    solcap_tools: &str,
    details: &str,
) -> Result<bool, Failure> {
    let files = Files {
        dir: Path::new(dir),
        statesyn,
        solcap_tools,
    };
    let agave = load(&files.dir.join("agave.solcap"))?;
    let other = match load(Path::new(firedancer)) {
        Ok(capture) => capture,
        Err(e) => {
            fs::write(details, format!("Firedancer's capture: {e}\n"))?;
            println!("FAIL");
            return Ok(false);
        }
    };
    let missing: Vec<&u64> = agave
        .slots
        .keys()
        .filter(|n| !other.slots.contains_key(n))
        .collect();
    let bank = first_bank_difference(&agave, &other);
    let plain = files.ask("agave.solcap", firedancer, &[])?.report;
    let strict = files.ask("agave.solcap", firedancer, &["--strict"])?.report;
    let silent = |r: &Value| r["different"] == json!(false) && r["warnings"] == json!([]);
    let pass = missing.is_empty() && bank.is_none() && silent(&plain) && silent(&strict);
    println!("{}", if pass { "PASS" } else { "FAIL" });
    if !pass {
        let details_text = json!({
            "missing_slots": missing, "first_bank_difference": bank,
            "plain": plain, "strict": strict,
        });
        fs::write(details, serde_json::to_string_pretty(&details_text)?)?;
        return Ok(false);
    }
    let alarm = files.ask_solcap_tools(other)?.0[0].is_some();
    println!(
        "solcap-tools on the same files: {}",
        if alarm { "FAIL" } else { "PASS" }
    );
    Ok(true)
}

struct Found {
    slot: bool,
    account: bool,
    transaction: bool,
}

/// Each planted fault: where it started, when the bank hash first shows it,
/// and what each tool says.
pub fn measure(dir: &str, statesyn: &str, solcap_tools: &str) -> Result<bool, Failure> {
    let files = Files {
        dir: Path::new(dir),
        statesyn,
        solcap_tools,
    };
    let agave = load(&files.dir.join("agave.solcap"))?;
    println!(
        "fault\tstart slot\tstart transaction\tbank hash differs from slot\tslots later\t\
         statesyn --strict\tms\tstatesyn, bank hashes read first\t\
         statesyn --strict on Agave's JSON\tsolcap-tools\tsolcap-tools, bank hash first\tms"
    );
    let mut passed = 0;
    for (fault, _) in FAULTS {
        let log = fs::read_to_string(files.dir.join(format!("{fault}.log")))?;
        let fields: Vec<&str> = log.split_whitespace().collect();
        let [start, stage, key] = fields[..] else {
            return Err(format!("{fault}: the fault did not fire exactly once").into());
        };
        let (start, stage) = (start.parse::<u64>()?, stage.parse::<u64>()?);
        let (_, label) = FAULTS.iter().find(|(f, _)| *f == fault).expect("listed");
        if key != hex(&address(label).to_bytes()) {
            return Err(format!("{fault}: the fault hit another account").into());
        }
        let account = address(label).to_string();
        let firedancer = files.path(&format!("{fault}.solcap"));
        let capture = load(Path::new(&firedancer))?;
        let visible = first_bank_difference(&agave, &capture);

        let exact = files.ask("agave.solcap", &firedancer, &["--strict"])?;
        let plain = files.ask("agave.solcap", &firedancer, &[])?;
        let json = files.ask("agave/slots.json", &firedancer, &["--strict"])?;
        let right = Stage::new(stage, 0, TxnIndexing::Shifted);
        let judge = |report: &Value| {
            let first = &report["divergences"][0];
            let hit = &first["transaction"];
            let named: Vec<&str> = first["accounts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| a["pubkey"].as_str())
                .collect();
            Found {
                slot: first["slot"] == json!(start),
                account: named == [account.as_str()],
                transaction: hit["certainty"] == "exact"
                    && hit["stages"] == json!([right])
                    && hit["accounts"] == json!([account]),
            }
        };
        let words = |found: &Found, report: &Value| {
            let first = &report["divergences"][0];
            match (found.slot, found.transaction, found.account) {
                (true, true, true) => "slot, transaction, account".into(),
                (true, false, true) => "slot, account".into(),
                (true, ..) => "slot".to_owned(),
                _ if first.is_null() => "nothing".into(),
                _ => format!("slot {}", first["slot"]),
            }
        };
        let found = judge(&exact.report);
        let (answers, tool_ms) = files.ask_solcap_tools(capture)?;
        let tool = answers.map(|answer| {
            let Some(answer) = answer else {
                return "nothing".to_owned();
            };
            let slot = answer.split(' ').next().unwrap_or_default().to_owned();
            match (slot == start.to_string(), answer.contains(&account)) {
                (true, true) => "slot, account".into(),
                (true, false) => "slot".into(),
                (false, _) => format!("slot {slot}"),
            }
        });
        let delay = visible.map(|v| v - start.min(v));
        println!(
            "{fault}\t{start}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{tool_ms}",
            stage - 1,
            visible.map_or("never".into(), |v| v.to_string()),
            delay.map_or("-".into(), |d| d.to_string()),
            words(&found, &exact.report),
            exact.ms,
            words(&judge(&plain.report), &plain.report),
            words(&judge(&json.report), &json.report),
            tool[0],
            tool[1],
        );
        let delayed = delay.is_some_and(|d| d >= DELAY);
        passed += usize::from(delayed && found.slot && found.transaction && found.account);
    }
    println!(
        "{passed} of {} faults became visible {DELAY} or more slots later and were located \
         exactly by statesyn",
        FAULTS.len()
    );
    Ok(passed == FAULTS.len())
}
