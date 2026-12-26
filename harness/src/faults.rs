//! Phase 3: runs a copy of Firedancer with planted faults over the public
//! block fixtures and measures whether statesyn finds each fault.
//!
//! The truth comes from the faulted client itself: it logs each account it
//! wrote wrongly, and when (`patches/firedancer-faults.patch`). Whether the
//! state really changed comes from its bank hash. Neither uses statesyn.

use {
    crate::{
        Failure, fixtures,
        run::RawFixture,
        sides::{self, Sides},
    },
    prost::Message,
    protosol::protos::BlockEffects,
    statesyn::{
        compare::{Options, TxnIndexing, compare},
        model::{Capture, Key, Write},
        report::{Certainty, Stage, address},
        solcap,
    },
    std::{
        collections::{BTreeMap, BTreeSet, HashMap, HashSet},
        path::{Path, PathBuf},
        process::Command,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Instant,
    },
};

/// Slots in the sequence that both tools are timed on.
const SEQUENCE: usize = 30;
/// The first wrong slot is one of the first this many.
const FIRST_WRONG: usize = 25;
const FIRST_SLOT: u64 = 1000;
const MOST_CRASHES: usize = 20;

pub struct Setup {
    pub library: String,
    pub list: String,
    pub fixtures: String,
    /// Captures of the unchanged Agave build.
    pub agave: String,
    pub work: PathBuf,
}

#[derive(Clone)]
struct Fault {
    number: u32,
    set: String,
    name: String,
}

/// The first place where the faulted client went wrong in a block.
#[derive(Clone)]
struct Truth {
    stage: u64,
    accounts: BTreeSet<Key>,
    /// The transaction failed or succeeded wrongly. `accounts` then holds its
    /// writable accounts, of which some differ.
    outcome: bool,
}

#[derive(Default)]
struct Block {
    name: String,
    fixture: PathBuf,
    truth: Option<Truth>,
    /// The bank hash is not the expected one.
    changed: bool,
    /// The faulted client gave no state to compare.
    no_state: bool,
}

/// Transaction errors per stage, from the log of one block.
type Outcomes = BTreeMap<u64, i64>;

fn faults(list: &str) -> Result<Vec<Fault>, Failure> {
    let mut faults = Vec::new();
    for line in std::fs::read_to_string(list)?.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let [number, set, name] = line.splitn(3, '\t').collect::<Vec<_>>()[..] else {
            return Err(format!("{list}: expected number, set, name: {line}").into());
        };
        faults.push(Fault {
            number: number.parse()?,
            set: set.into(),
            name: name.into(),
        });
    }
    Ok(faults)
}

fn hex(text: &str) -> Option<Key> {
    let mut key = [0; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(key)
}

fn read_log(log: &str, normal: Option<&Outcomes>) -> Result<(Option<Truth>, Outcomes), Failure> {
    let mut outcomes = Outcomes::new();
    let mut hits: BTreeMap<u64, BTreeSet<Key>> = BTreeMap::new();
    let mut keys: BTreeMap<u64, BTreeSet<Key>> = BTreeMap::new();
    for line in log.lines() {
        let [what, stage, value] = line.split(' ').collect::<Vec<_>>()[..] else {
            return Err("unreadable fault log".into());
        };
        let stage: u64 = stage.parse()?;
        let account = || hex(value).ok_or("unreadable account in a fault log");
        match what {
            "hit" => {
                hits.entry(stage).or_default().insert(account()?);
            }
            "key" => {
                keys.entry(stage).or_default().insert(account()?);
            }
            "txn" => {
                let error: i64 = value.parse()?;
                if error != 0 {
                    hits.remove(&stage); // rolled back
                }
                outcomes.insert(stage, error);
            }
            _ => return Err("unknown entry in a fault log".into()),
        }
    }
    let wrong_outcome = outcomes
        .iter()
        .find(|(stage, error)| normal.is_some_and(|n| n.get(stage) != Some(error)))
        .map(|(stage, _)| *stage);
    let hit = hits.into_iter().next();
    let truth = match (wrong_outcome, hit) {
        (Some(stage), hit) if hit.as_ref().is_none_or(|(at, _)| stage <= *at) => Some(Truth {
            stage,
            accounts: keys.remove(&stage).unwrap_or_default(),
            outcome: true,
        }),
        (_, Some((stage, accounts))) => Some(Truth {
            stage,
            accounts,
            outcome: false,
        }),
        _ => None,
    };
    Ok((truth, outcomes))
}

/// Runs one fault over every block. A crash loses only the block it is in, but
/// after `MOST_CRASHES` of them the remaining blocks are not run, because each
/// start of the client takes seconds. They then count as blocks without state.
fn execute(setup: &Setup, number: u32, out: &Path) -> Result<(), Failure> {
    let _ = std::fs::remove_dir_all(out);
    std::fs::create_dir_all(out)?;
    let log = std::fs::File::create(out.join("client.log"))?;
    let start = Instant::now();
    for crashes in 0..=MOST_CRASHES {
        let status = Command::new(std::env::current_exe()?)
            .args(["run", "firedancer", &setup.library, "block"])
            .args([&setup.fixtures])
            .arg(out)
            .env("STATESYN_FAULT", number.to_string())
            .env("STATESYN_FAULT_LOG", out.join("fault.log"))
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?)
            .status()?;
        if status.success() || crashes == MOST_CRASHES {
            let seconds = start.elapsed().as_secs();
            eprintln!("fault {number}: {crashes} crashes, {seconds} s");
            return Ok(());
        }
        if !out.join("progress-0").exists() {
            return Err(format!("fault {number}: the client does not start").into());
        }
    }
    unreachable!("the last round returns")
}

fn blocks(
    setup: &Setup,
    out: &Path,
    normal: Option<&HashMap<String, Outcomes>>,
) -> Result<(Vec<Block>, HashMap<String, Outcomes>), Failure> {
    let mut blocks = Vec::new();
    let mut all_outcomes = HashMap::new();
    for (name, path) in fixtures(Path::new(&setup.fixtures))? {
        let fixture = RawFixture::decode(&std::fs::read(&path)?[..])?;
        let expected = BlockEffects::decode(&fixture.output[..])?;
        if expected.has_error {
            continue; // both clients reject this block
        }
        let mut block = Block {
            name: name.clone(),
            fixture: path,
            ..Block::default()
        };
        let output = std::fs::read(out.join(name.clone() + ".out"));
        match output.map(|o| BlockEffects::decode(&o[..])) {
            Ok(Ok(effects)) if !effects.has_error => {
                block.changed = effects.bank_hash != expected.bank_hash;
                let log = std::fs::read_to_string(out.join(name.clone() + ".truth"));
                let normal = normal.map(|n| &n[&name]);
                let (truth, outcomes) = read_log(&log.unwrap_or_default(), normal)?;
                block.truth = truth;
                all_outcomes.insert(name, outcomes);
            }
            _ => block.no_state = true,
        }
        blocks.push(block);
    }
    Ok((blocks, all_outcomes))
}

/// Runs `job` for every fault, a few at a time, and returns the results in
/// the order of the list.
fn for_each<T: Send>(
    faults: &[Fault],
    job: impl Fn(&Fault) -> Result<T, Failure> + Sync,
) -> Result<Vec<T>, Failure> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(BTreeMap::new());
    // Each client process maps a large workspace, so not one per core.
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(fault) = faults.get(index) else {
                        break;
                    };
                    let result = job(fault).map_err(|e| e.to_string());
                    results.lock().unwrap().insert(index, result);
                }
            });
        }
    });
    let results = results.into_inner().unwrap().into_values();
    Ok(results.collect::<Result<Vec<T>, String>>()?)
}

/// The faulted build without a fault must behave like the normal one.
fn control(setup: &Setup) -> Result<HashMap<String, Outcomes>, Failure> {
    let out = setup.work.join("fault-0");
    execute(setup, 0, &out)?;
    let (blocks, outcomes) = blocks(setup, &out, None)?;
    if blocks.is_empty() || blocks.iter().any(|b| b.changed || b.no_state) {
        return Err("the build with faults did not pass with no fault selected".into());
    }
    for block in &blocks {
        let sides = load(setup, &out, block)?;
        if sides.first_divergence()?.different {
            return Err("the build with faults did not pass with no fault selected".into());
        }
    }
    println!(
        "control: no fault selected, {} blocks, all as expected, no difference reported",
        blocks.len()
    );
    std::fs::remove_dir_all(out)?;
    Ok(outcomes)
}

fn load(setup: &Setup, out: &Path, block: &Block) -> Result<Sides, Failure> {
    let fixture = std::fs::read(&block.fixture)?;
    let input = RawFixture::decode(&fixture[..])?.input;
    let capture = |dir: &Path| std::fs::read(dir.join(block.name.clone() + ".solcap"));
    Sides::block(&input, [capture(Path::new(&setup.agave))?, capture(out)?])
}

/// How many blocks each fault reaches. Does not run statesyn on any fault.
/// `part` is `k/n`: every n-th fault, from the k-th on.
pub fn reach(setup: &Setup, part: &str) -> Result<bool, Failure> {
    let (part, parts) = part.split_once('/').ok_or("the part must look like 0/4")?;
    let (part, parts): (usize, usize) = (part.parse()?, parts.parse()?);
    let list = faults(&setup.list)?;
    let list: Vec<Fault> = list.into_iter().skip(part).step_by(parts).collect();
    let normal = control(setup)?;
    println!("fault\tblocks reached\tstate changed\tchanged, not in log\tno state\tname");
    let rows = for_each(&list, |fault| {
        let out = setup.work.join(format!("fault-{}", fault.number));
        execute(setup, fault.number, &out)?;
        let (blocks, _) = blocks(setup, &out, Some(&normal))?;
        std::fs::remove_dir_all(&out)?;
        let count = |test: fn(&Block) -> bool| blocks.iter().filter(|b| test(b)).count();
        Ok(format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            fault.number,
            count(|b| b.truth.is_some()),
            count(|b| b.changed),
            count(|b| b.changed && b.truth.is_none()),
            count(|b| b.no_state),
            fault.name
        ))
    })?;
    for row in rows {
        println!("{row}");
    }
    Ok(true)
}

/// Whether one answer names the right place.
#[derive(Clone, Copy, Default)]
struct Verdict {
    slot: bool,
    transaction: bool,
    account: bool,
    /// No other account than the ones the fault wrote.
    only_these: bool,
}

impl Verdict {
    fn located(self) -> bool {
        self.slot && self.transaction && self.account
    }
}

fn judge_accounts(truth: &Truth, named: &BTreeSet<String>) -> (bool, bool) {
    let wrong: BTreeSet<String> = truth.accounts.iter().map(address).collect();
    if truth.outcome {
        let within = !named.is_empty() && named.is_subset(&wrong);
        (within, within)
    } else {
        (wrong.is_subset(named), wrong == *named)
    }
}

#[derive(Default)]
struct Row {
    changed: usize,
    located: usize,
    only_these: usize,
    named_without_base: usize,
    wrongly_exact_without_base: usize,
    unchanged: usize,
    false_alarms: usize,
    no_state: usize,
    sequence: Option<Sequence>,
    misses: Vec<String>,
}

struct Sequence {
    statesyn: Verdict,
    statesyn_ms: u128,
    /// With Agave's own JSON format on one side.
    native: Verdict,
    bank_hash_slot: bool,
    solcap_tools: Verdict,
    solcap_tools_ms: u128,
}

pub fn measure(
    setup: &Setup,
    set: &str,
    statesyn: &str,
    solcap_tools: &str,
) -> Result<bool, Failure> {
    let mut list = faults(&setup.list)?;
    list.retain(|f| set == "all" || f.set == set);
    if list.is_empty() {
        return Err(format!("no fault in set {set}").into());
    }
    let normal = control(setup)?;
    let rows = for_each(&list, |fault| {
        let out = setup.work.join(format!("fault-{}", fault.number));
        execute(setup, fault.number, &out)?;
        let (blocks, _) = blocks(setup, &out, Some(&normal))?;
        let mut row = Row::default();
        for block in &blocks {
            judge_block(setup, &out, block, &mut row)?;
        }
        if row.changed > 0 {
            row.sequence = Some(judge_sequence(
                setup,
                &out,
                fault.number,
                &blocks,
                statesyn,
                solcap_tools,
            )?);
        }
        std::fs::remove_dir_all(&out)?;
        Ok(row)
    })?;
    print(set, &list, &rows);
    Ok(true)
}

/// One block is one slot: the state before it is known from the fixture.
fn judge_block(setup: &Setup, out: &Path, block: &Block, row: &mut Row) -> Result<(), Failure> {
    if block.no_state {
        row.no_state += 1;
        return Ok(());
    }
    let sides = load(setup, out, block)?;
    let report = sides.first_divergence()?;
    if !block.changed {
        row.unchanged += 1;
        row.false_alarms += usize::from(report.different);
        return Ok(());
    }
    row.changed += 1;
    let Some(truth) = &block.truth else {
        row.misses
            .push("the state changed without a log entry".into());
        return Ok(());
    };
    let right = Stage::new(truth.stage, 0, TxnIndexing::Shifted);
    let hit = report
        .divergences
        .first()
        .and_then(|d| d.transaction.as_ref());
    let verdict = hit.map_or_else(Verdict::default, |hit| {
        let (account, only_these) = judge_accounts(truth, &hit.accounts.iter().cloned().collect());
        Verdict {
            slot: true,
            transaction: hit.certainty == Certainty::Exact && hit.stages == [right],
            account,
            only_these,
        }
    });
    row.located += usize::from(verdict.located());
    row.only_these += usize::from(verdict.located() && verdict.only_these);
    if !verdict.located() {
        row.misses.push(format!(
            "truth {right}, transaction {}, account {}",
            verdict.transaction, verdict.account
        ));
    }

    let [a, b] = &sides.captures;
    let options = Options {
        first_only: true,
        txn_indexing: TxnIndexing::Shifted,
        ..Options::default()
    };
    let report = compare(a, b, &options)?;
    let hit = report
        .divergences
        .first()
        .and_then(|d| d.transaction.as_ref());
    if let Some(hit) = hit {
        let named = hit.stages.contains(&right) || hit.earlier_unchecked.contains(&right);
        row.named_without_base += usize::from(named);
        row.wrongly_exact_without_base +=
            usize::from(hit.certainty == Certainty::Exact && hit.stages != [right]);
    }
    Ok(())
}

/// A repeatable choice, different for each fault.
struct Choice(u64);

impl Choice {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

/// Only the last write of an account in each stage. solcap-tools keeps the
/// first of several writes with the same transaction index, so without this it
/// would report differences that come from how the sequence is put together.
fn last_per_stage(writes: Vec<Write>) -> Vec<Write> {
    let mut seen = HashSet::new();
    let mut kept: Vec<Write> = Vec::new();
    for write in writes.into_iter().rev() {
        if seen.insert((write.txn_index, write.key)) {
            kept.push(write);
        }
    }
    kept.reverse();
    kept
}

/// Many slots in one file per side, as a user has them. Blocks are
/// independent fixtures, so every slot starts by writing its own earlier
/// state on both sides. The fault first changes the state in a chosen slot.
fn judge_sequence(
    setup: &Setup,
    out: &Path,
    number: u32,
    blocks: &[Block],
    statesyn: &str,
    solcap_tools: &str,
) -> Result<Sequence, Failure> {
    let usable = |b: &&Block| !b.no_state;
    let wrong: Vec<&Block> = blocks.iter().filter(usable).filter(|b| b.changed).collect();
    let same: Vec<&Block> = blocks
        .iter()
        .filter(usable)
        .filter(|b| !b.changed)
        .collect();
    let mut choice = Choice(u64::from(number));
    // A fault that reaches every block can only start in the first slot.
    let first = if same.is_empty() {
        0
    } else {
        choice.below(FIRST_WRONG)
    };
    let mut captures = [Capture::default(), Capture::default()];
    let mut truth = None;
    for position in 0..SEQUENCE {
        let from = if position == first || same.is_empty() {
            &wrong
        } else if position < first || choice.below(2) == 0 {
            &same
        } else {
            &wrong
        };
        let block = from[choice.below(from.len())];
        if position == first {
            truth = block.truth.clone();
        }
        let sides = load(setup, out, block)?;
        let number = FIRST_SLOT + position as u64;
        for (whole, capture) in captures.iter_mut().zip(&sides.captures) {
            let mut slot = sides.before();
            let (_, own) = capture.slots.iter().next().ok_or("an empty capture")?;
            slot.bank = own.bank.clone();
            slot.writes.extend(own.writes.iter().cloned());
            slot.writes = last_per_stage(slot.writes);
            whole.slots.insert(number, slot);
        }
    }
    let slot = FIRST_SLOT + first as u64;
    let [a, b] = &captures;
    let bank_hash = |c: &Capture, n: &u64| c.slots[n].bank.bank_hash;
    let first_hash = a.slots.keys().find(|n| bank_hash(a, n) != bank_hash(b, n));

    let agave_dir = out.join("sequence");
    std::fs::create_dir_all(&agave_dir)?;
    let files = [out.join("a.solcap"), out.join("b.solcap")];
    std::fs::write(&files[0], solcap::write(a)?)?;
    std::fs::write(&files[1], solcap::write(b)?)?;
    std::fs::write(agave_dir.join("slots.json"), sides::bank_hash_details(a)?)?;

    let truth = truth.ok_or("the state changed without a log entry")?;
    let (verdict, statesyn_ms) = ask_statesyn(statesyn, &files[0], &files[1], slot, &truth)?;
    let (native, _) = ask_statesyn(statesyn, &agave_dir, &files[1], slot, &truth)?;
    let (tool, solcap_tools_ms) =
        ask_solcap_tools(solcap_tools, &agave_dir, &files[1], slot, &truth)?;
    Ok(Sequence {
        statesyn: verdict,
        statesyn_ms,
        native,
        bank_hash_slot: first_hash == Some(&slot),
        solcap_tools: tool,
        solcap_tools_ms,
    })
}

fn ask_statesyn(
    program: &str,
    a: &Path,
    b: &Path,
    slot: u64,
    truth: &Truth,
) -> Result<(Verdict, u128), Failure> {
    let start = Instant::now();
    let output = Command::new(program)
        .arg("first-divergence")
        .args([a, b])
        .args(["--json", "--txn-index", "shifted"])
        .output()?;
    let time = start.elapsed().as_millis();
    if output.status.code() != Some(1) {
        return Ok((Verdict::default(), time));
    }
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let found = &report["divergences"][0];
    let hit = &found["transaction"];
    let right = serde_json::to_value(Stage::new(truth.stage, 0, TxnIndexing::Shifted))?;
    let names = |list: &serde_json::Value, field: Option<&str>| -> BTreeSet<String> {
        let items = list.as_array().into_iter().flatten();
        let text = items.filter_map(|v| field.map_or(v, |f| &v[f]).as_str());
        text.map(str::to_owned).collect()
    };
    // Without exact transactions only the final differences are known.
    let exact = hit["certainty"] == "exact";
    let named = if exact {
        names(&hit["accounts"], None)
    } else {
        names(&found["accounts"], Some("pubkey"))
    };
    let (account, only_these) = judge_accounts(truth, &named);
    let slot = found["slot"] == slot;
    Ok((
        Verdict {
            slot,
            transaction: slot && exact && hit["stages"] == serde_json::json!([right]),
            account: slot && account,
            only_these: slot && only_these,
        },
        time,
    ))
}

fn ask_solcap_tools(
    program: &str,
    a: &Path,
    b: &Path,
    slot: u64,
    truth: &Truth,
) -> Result<(Verdict, u128), Failure> {
    let start = Instant::now();
    let output = Command::new(program)
        .args(["diff", "-v", "5"])
        .args([a, b])
        .output()?;
    let time = start.elapsed().as_millis();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    // "Slot 1003 - MISMATCH", with a colour code before the last word.
    let mut sections = text.split("\nSlot ").skip(1);
    let first = sections.find(|s| s.lines().next().is_some_and(|l| l.contains("MISMATCH")));
    let Some(first) = first else {
        return Ok((Verdict::default(), time));
    };
    let found = first.split(' ').next().and_then(|n| n.parse::<u64>().ok());
    let slot = found == Some(slot);
    let named = |key: &Key| first.contains(&address(key));
    let account = if truth.outcome {
        truth.accounts.iter().any(named)
    } else {
        truth.accounts.iter().all(named)
    };
    Ok((
        Verdict {
            slot,
            transaction: false, // it does not name one
            account: slot && account,
            only_these: false,
        },
        time,
    ))
}

fn print(set: &str, list: &[Fault], rows: &[Row]) {
    let tick = |ok: bool| if ok { "yes" } else { "NO" };
    println!(
        "\nfault\tset\tstate changed in\tlocated\tonly the faulty accounts\t\
         sequence: slot\ttransaction\taccount\tms\tname"
    );
    for (fault, row) in list.iter().zip(rows) {
        let s = row.sequence.as_ref();
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            fault.number,
            fault.set,
            row.changed,
            row.located,
            row.only_these,
            s.map_or("-", |s| tick(s.statesyn.slot)),
            s.map_or("-", |s| tick(s.statesyn.transaction)),
            s.map_or("-", |s| tick(s.statesyn.account)),
            s.map_or("-".into(), |s| s.statesyn_ms.to_string()),
            fault.name
        );
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for miss in &row.misses {
            *kinds.entry(miss).or_default() += 1;
        }
        for (kind, count) in kinds {
            println!("\tmissed in {count} block(s): {kind}");
        }
    }

    let sum = |get: fn(&Row) -> usize| rows.iter().map(get).sum::<usize>();
    let sequences: Vec<&Sequence> = rows.iter().filter_map(|r| r.sequence.as_ref()).collect();
    let n = sequences.len();
    let count = |test: fn(&Sequence) -> bool| sequences.iter().filter(|s| test(s)).count();
    let median = |get: fn(&Sequence) -> u128| {
        let mut times: Vec<u128> = sequences.iter().map(|s| get(s)).collect();
        times.sort_unstable();
        times.get(times.len() / 2).copied().unwrap_or(0)
    };
    println!("\nset {set}: {} faults, {n} change the state", rows.len());
    println!("one sequence of {SEQUENCE} slots per fault:");
    println!("tool\tdetected in the right slot\taccount\ttransaction\tall three\tmedian ms");
    println!(
        "statesyn\t{}\t{}\t{}\t{}\t{}",
        count(|s| s.statesyn.slot),
        count(|s| s.statesyn.account),
        count(|s| s.statesyn.transaction),
        count(|s| s.statesyn.located()),
        median(|s| s.statesyn_ms)
    );
    println!(
        "statesyn, Agave JSON\t{}\t{}\t{}\t{}\t-",
        count(|s| s.native.slot),
        count(|s| s.native.account),
        count(|s| s.native.transaction),
        count(|s| s.native.located())
    );
    println!(
        "solcap-tools\t{}\t{}\t{}\t{}\t{}",
        count(|s| s.solcap_tools.slot),
        count(|s| s.solcap_tools.account),
        count(|s| s.solcap_tools.transaction),
        count(|s| s.solcap_tools.located()),
        median(|s| s.solcap_tools_ms)
    );
    println!(
        "bank hash only\t{}\t0\t0\t0\t-",
        count(|s| s.bank_hash_slot)
    );
    println!("every block on its own:");
    println!(
        "  state changed: {} blocks, located {} ({} name only the faulty accounts)",
        sum(|r| r.changed),
        sum(|r| r.located),
        sum(|r| r.only_these)
    );
    println!(
        "  without --base: right transaction named in {}, wrongly called exact in {}",
        sum(|r| r.named_without_base),
        sum(|r| r.wrongly_exact_without_base)
    );
    println!(
        "  state not changed: {} blocks, {} false alarms",
        sum(|r| r.unchanged),
        sum(|r| r.false_alarms)
    );
    println!(
        "  block rejected or client stopped: {}",
        sum(|r| r.no_state)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0101010101010101010101010101010101010101010101010101010101010101";
    const B: &str = "0202020202020202020202020202020202020202020202020202020202020202";

    fn truth(log: &str, normal: &[(u64, i64)]) -> Option<(u64, Vec<u8>, bool)> {
        let normal: Outcomes = normal.iter().copied().collect();
        let truth = read_log(log, Some(&normal)).unwrap().0?;
        let first_bytes = truth.accounts.iter().map(|k| k[0]).collect();
        Some((truth.stage, first_bytes, truth.outcome))
    }

    #[test]
    fn the_first_effective_hit_is_the_truth() {
        let log = format!("txn 1 0\nhit 2 {A}\nhit 2 {B}\ntxn 2 0\nhit 18446744073709551615 {A}\n");
        assert_eq!(truth(&log, &[(1, 0), (2, 0)]), Some((2, vec![1, 2], false)));
        assert_eq!(truth("txn 1 0\n", &[(1, 0)]), None);
    }

    #[test]
    fn hits_before_a_rollback_do_not_count_and_later_ones_do() {
        let log = format!("hit 1 {A}\ntxn 1 -8\nkey 1 {A}\n");
        assert_eq!(truth(&log, &[(1, -8)]), None);
        let log = format!("hit 1 {A}\ntxn 1 -8\nhit 1 {B}\n");
        assert_eq!(truth(&log, &[(1, -8)]), Some((1, vec![2], false)));
    }

    #[test]
    fn a_wrong_outcome_counts_unless_a_hit_came_earlier() {
        let log = format!("txn 1 -8\nkey 1 {B}\nhit 2 {A}\ntxn 2 0\n");
        assert_eq!(truth(&log, &[(1, 0), (2, 0)]), Some((1, vec![2], true)));
        let log = format!("hit 0 {A}\ntxn 1 -8\nkey 1 {B}\n");
        assert_eq!(truth(&log, &[(1, 0)]), Some((0, vec![1], false)));
    }

    #[test]
    fn accounts_are_judged_against_the_truth() {
        let key = |n| address(&[n; 32]);
        let truth = |outcome| Truth {
            stage: 1,
            accounts: [[1; 32], [2; 32]].into(),
            outcome,
        };
        let judge = |outcome, named: &[u8]| {
            judge_accounts(&truth(outcome), &named.iter().map(|n| key(*n)).collect())
        };
        assert_eq!(judge(false, &[1, 2]), (true, true));
        assert_eq!(judge(false, &[1, 2, 3]), (true, false));
        assert_eq!(judge(false, &[1]), (false, false));
        assert_eq!(judge(true, &[1]), (true, true));
        assert_eq!(judge(true, &[1, 3]), (false, false));
        assert_eq!(judge(true, &[]), (false, false));
    }
}
