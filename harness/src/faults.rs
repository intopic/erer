//! Phase 3: runs a copy of Firedancer with planted faults over public fixtures
//! and measures whether statesyn finds each fault.
//!
//! The truth comes from the faulted client itself: it logs each account it
//! wrote wrongly, and when (`patches/firedancer-faults.patch`). Whether the
//! state really changed comes from the expected output of the fixture. Neither
//! uses statesyn.
//!
//! No transaction of the public blocks succeeds, so faults in execution cannot
//! show there. They are measured on slots put together from public transaction
//! fixtures that write different accounts.

use {
    crate::{
        Failure, fixtures,
        run::RawFixture,
        sides::{self, Sides, hashed_state, written},
    },
    prost::Message,
    protosol::protos::{BlockEffects, TxnContext, TxnResult},
    statesyn::{
        compare::{Options, TxnIndexing, compare},
        lthash::LtHash,
        model::{Bank, Capture, Key, Slot, State, Write},
        report::{Certainty, Report, Stage, address},
        solcap,
    },
    std::{
        collections::{BTreeMap, BTreeSet, HashMap, HashSet},
        fmt,
        path::{Path, PathBuf},
        process::Command,
        str::FromStr,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    },
};

/// Slots in the sequence that both tools are timed on.
const SEQUENCE: usize = 30;
/// Sequences without any fault, per fixture set, to count false alarms.
const QUIET: usize = 20;
/// The first wrong slot is one of the first this many.
const FIRST_WRONG: usize = 25;
const FIRST_SLOT: u64 = 1000;
/// Transactions in a slot that is put together from transaction fixtures.
const TRANSACTIONS: usize = 10;
/// Fixtures tried to fill such a slot.
const TRIES: usize = 500;
const MOST_CRASHES: usize = 10;
/// A client that needs longer for one fixture is stopped.
const PATIENCE: Duration = Duration::from_secs(5);
/// Most time for one fault on one set. It only stops faults that make the
/// client very slow.
const MOST_TIME: Duration = Duration::from_secs(240);

pub struct Setup {
    pub library: String,
    pub list: String,
    /// Has the public fixture sets as `block` and `txn`.
    pub fixtures: PathBuf,
    /// What the unchanged Agave build did, also as `block` and `txn`.
    pub agave: PathBuf,
    pub work: PathBuf,
}

/// Which public fixtures a fault is measured on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Block,
    Txn,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Txn => "txn",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Kind {
    type Err = Failure;
    fn from_str(name: &str) -> Result<Self, Failure> {
        match name {
            "block" => Ok(Self::Block),
            "txn" => Ok(Self::Txn),
            _ => Err(format!("unknown fixture set {name}").into()),
        }
    }
}

#[derive(Clone)]
struct Fault {
    number: u32,
    set: String,
    /// Not known before a fault is chosen.
    kind: Option<Kind>,
    name: String,
}

/// The first place where the faulted client went wrong.
#[derive(Clone)]
struct Truth {
    stage: u64,
    accounts: BTreeSet<Key>,
    /// The transaction failed or succeeded wrongly. `accounts` then holds its
    /// writable accounts, of which some differ.
    outcome: bool,
}

/// What the faulted client did on one fixture.
struct Case {
    /// Position in `Public::fixtures`.
    fixture: usize,
    truth: Option<Truth>,
    /// The state after it is not the expected one.
    changed: bool,
    /// The faulted client gave no state to compare.
    no_state: bool,
    /// Transactions only: the accounts the faulted client wrote.
    writes: Vec<(Key, State)>,
}

/// One public fixture, and what the unchanged Agave build did on it.
struct Fixture {
    name: String,
    path: PathBuf,
    /// Blocks only: the expected bank hash.
    bank_hash: Vec<u8>,
    /// Transactions only. Data is replaced by its hash, as in the effects.
    before: HashMap<Key, State>,
    expected: Vec<(Key, State)>,
    agave: Vec<(Key, State)>,
}

struct Public {
    kind: Kind,
    fixtures: Vec<Fixture>,
    /// What each transaction returns without a fault, per fixture.
    outcomes: Vec<Outcomes>,
}

/// A slot of both sides, with the state before it.
struct Built {
    before: Vec<Write>,
    sides: [Slot; 2],
    truth: Option<Truth>,
}

/// Transaction errors per stage, from the log of one fixture.
type Outcomes = BTreeMap<u64, i64>;

fn faults(list: &str) -> Result<Vec<Fault>, Failure> {
    let mut faults = Vec::new();
    for line in std::fs::read_to_string(list)?.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let [number, set, kind, name] = line.splitn(4, '\t').collect::<Vec<_>>()[..] else {
            return Err(format!("{list}: expected number, set, fixtures, name: {line}").into());
        };
        faults.push(Fault {
            number: number.parse()?,
            set: set.into(),
            kind: (kind != "-").then(|| kind.parse()).transpose()?,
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

/// Runs one fault over every fixture of a set. A crash loses only the fixture
/// it is in, but after `MOST_CRASHES` of them or `MOST_TIME` the remaining ones
/// are not run. They then count as fixtures without state.
fn execute(setup: &Setup, number: u32, kind: Kind, out: &Path) -> Result<(), Failure> {
    let _ = std::fs::remove_dir_all(out);
    std::fs::create_dir_all(out)?;
    let log = std::fs::File::create(out.join("client.log"))?;
    let start = Instant::now();
    let mut crashes = 0;
    loop {
        let mut client = Command::new(std::env::current_exe()?)
            .args(["run", "firedancer", &setup.library, kind.name()])
            .args([&setup.fixtures.join(kind.name()), out])
            .env("STATESYN_FAULT", number.to_string())
            .env("STATESYN_FAULT_LOG", out.join("fault.log"))
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?)
            .spawn()?;
        let progress = || std::fs::read_to_string(out.join("progress-0")).unwrap_or_default();
        let (mut last, mut since) = (progress(), Instant::now());
        let finished = loop {
            if let Some(status) = client.try_wait()? {
                break status.success();
            }
            std::thread::sleep(Duration::from_millis(20));
            let now = progress();
            if now != last {
                (last, since) = (now, Instant::now());
            } else if since.elapsed() > PATIENCE || start.elapsed() > MOST_TIME {
                client.kill()?;
                client.wait()?;
                break false;
            }
        };
        if !finished && progress().is_empty() {
            return Err(format!("fault {number}: the client does not start").into());
        }
        crashes += usize::from(!finished);
        if finished || crashes == MOST_CRASHES || start.elapsed() > MOST_TIME {
            let seconds = start.elapsed().as_secs();
            eprintln!("fault {number}, {kind}: {crashes} crashes, {seconds} s");
            return Ok(());
        }
    }
}

fn overlay(before: &HashMap<Key, State>, writes: &[(Key, State)]) -> BTreeMap<Key, State> {
    let mut states: BTreeMap<Key, State> = before.clone().into_iter().collect();
    states.extend(writes.iter().cloned());
    states.retain(|_, state| state.is_some());
    states
}

fn states(accounts: &[protosol::protos::AcctState]) -> Result<Vec<(Key, State)>, Failure> {
    accounts.iter().map(hashed_state).collect()
}

impl Public {
    /// Reads the fixtures, and checks that the build with faults behaves like
    /// the normal one when no fault is selected.
    fn load(setup: &Setup, kind: Kind) -> Result<Self, Failure> {
        let mut list = Vec::new();
        for (name, path) in fixtures(&setup.fixtures.join(kind.name()))? {
            let fixture = RawFixture::decode(&std::fs::read(&path)?[..])?;
            let mut own = Fixture {
                name,
                path,
                bank_hash: Vec::new(),
                before: HashMap::new(),
                expected: Vec::new(),
                agave: Vec::new(),
            };
            match kind {
                Kind::Block => {
                    let expected = BlockEffects::decode(&fixture.output[..])?;
                    if expected.has_error {
                        continue; // both clients reject this block
                    }
                    own.bank_hash = expected.bank_hash;
                }
                Kind::Txn => {
                    own.expected = states(&written(TxnResult::decode(&fixture.output[..])?))?;
                    if own.expected.is_empty() {
                        continue; // not executed, so nothing is written
                    }
                    let agave = setup.agave.join("txn").join(own.name.clone() + ".out");
                    let agave = TxnResult::decode(&std::fs::read(agave)?[..])?;
                    own.agave = states(&written(agave))?;
                    let input = TxnContext::decode(&fixture.input[..])?;
                    own.before = states(&input.account_shared_data)?.into_iter().collect();
                }
            }
            list.push(own);
        }
        let mut public = Self {
            kind,
            outcomes: Vec::new(),
            fixtures: list,
        };
        let out = setup.work.join(format!("{kind}-0"));
        execute(setup, 0, kind, &out)?;
        let (cases, outcomes) = public.cases(&out)?;
        public.outcomes = outcomes;
        let mut wrong = usize::from(cases.is_empty());
        for index in 0..cases.len() {
            let case = &cases[index];
            wrong += usize::from(case.changed || case.no_state || case.truth.is_some());
            let built = public.build(setup, &out, &cases, index, &mut Choice(index as u64))?;
            wrong += usize::from(built.first_divergence(true)?.different);
        }
        if wrong > 0 {
            return Err("the build with faults did not pass with no fault selected".into());
        }
        println!(
            "control: no fault selected, {} fixtures of set {kind}, all as expected, no \
             difference reported",
            cases.len()
        );
        std::fs::remove_dir_all(out)?;
        Ok(public)
    }

    /// What the faulted client did, and the outcomes of all transactions.
    fn cases(&self, out: &Path) -> Result<(Vec<Case>, Vec<Outcomes>), Failure> {
        let (mut cases, mut all_outcomes) = (Vec::new(), Vec::new());
        for (index, fixture) in self.fixtures.iter().enumerate() {
            let mut case = Case {
                fixture: index,
                truth: None,
                changed: false,
                no_state: false,
                writes: Vec::new(),
            };
            let output = std::fs::read(out.join(fixture.name.clone() + ".out"));
            match self.kind {
                Kind::Block => match output.map(|o| BlockEffects::decode(&o[..])) {
                    Ok(Ok(effects)) if !effects.has_error => {
                        case.changed = effects.bank_hash != fixture.bank_hash;
                    }
                    _ => case.no_state = true,
                },
                Kind::Txn => match output.map(|o| TxnResult::decode(&o[..])) {
                    Ok(Ok(result)) if result.executed => {
                        case.writes = states(&written(result))?;
                        case.changed = overlay(&fixture.before, &case.writes)
                            != overlay(&fixture.before, &fixture.expected);
                    }
                    _ => case.no_state = true,
                },
            }
            let mut outcomes = Outcomes::new();
            if !case.no_state {
                let log = std::fs::read_to_string(out.join(fixture.name.clone() + ".truth"))?;
                (case.truth, outcomes) = read_log(&log, self.outcomes.get(index))?;
            }
            cases.push(case);
            all_outcomes.push(outcomes);
        }
        Ok((cases, all_outcomes))
    }

    /// The slot that one case is judged in.
    fn build(
        &self,
        setup: &Setup,
        out: &Path,
        cases: &[Case],
        index: usize,
        choice: &mut Choice,
    ) -> Result<Built, Failure> {
        let fixture = &self.fixtures[cases[index].fixture];
        match self.kind {
            Kind::Block => {
                let input = RawFixture::decode(&std::fs::read(&fixture.path)?[..])?.input;
                let capture =
                    |dir: &Path| std::fs::read(dir.join(fixture.name.clone() + ".solcap"));
                let sides = Sides::block(
                    &input,
                    [capture(&setup.agave.join("block"))?, capture(out)?],
                )?;
                let before = sides.before();
                let mut slots = Vec::new();
                for capture in sides.captures {
                    slots.extend(capture.slots.into_values());
                }
                Ok(Built {
                    before,
                    sides: slots.try_into().map_err(|_| "expected one slot per side")?,
                    truth: cases[index].truth.clone(),
                })
            }
            Kind::Txn => Ok(self.put_together(cases, index, choice)),
        }
    }

    /// A slot of transactions that write different accounts. Only the one of
    /// the case can be wrong, and its place is random.
    fn put_together(&self, cases: &[Case], index: usize, choice: &mut Choice) -> Built {
        let keys = |case: &Case| -> Vec<Key> {
            let agave = &self.fixtures[case.fixture].agave;
            agave
                .iter()
                .chain(&case.writes)
                .map(|(key, _)| *key)
                .collect()
        };
        let mut used: HashSet<Key> = keys(&cases[index]).into_iter().collect();
        let mut others = Vec::new();
        for _ in 0..TRIES {
            if others.len() + 1 == TRANSACTIONS {
                break;
            }
            let other = choice.below(cases.len());
            let case = &cases[other];
            if other == index || case.changed || case.no_state || others.contains(&other) {
                continue;
            }
            let keys = keys(case);
            if keys.iter().all(|key| !used.contains(key)) {
                used.extend(keys);
                others.push(other);
            }
        }
        let place = choice.below(others.len() + 1);
        others.insert(place, index);

        let mut before = Vec::new();
        let mut writes = [Vec::new(), Vec::new()];
        for (transaction, member) in others.iter().enumerate() {
            let case = &cases[*member];
            let fixture = &self.fixtures[case.fixture];
            let own: BTreeSet<Key> = keys(case).into_iter().collect();
            before.extend(own.into_iter().map(|key| Write {
                txn_index: Some(0),
                key,
                state: fixture.before.get(&key).cloned().flatten(),
            }));
            for (all, own) in writes.iter_mut().zip([&fixture.agave, &case.writes]) {
                all.extend(own.iter().map(|(key, state)| Write {
                    txn_index: Some(transaction as u64 + 1),
                    key: *key,
                    state: state.clone(),
                }));
            }
        }
        Built {
            sides: writes.map(|writes| {
                let bank = bank(&before, &writes, others.len());
                Slot { bank, writes }
            }),
            before,
            truth: cases[index].truth.clone().map(|truth| Truth {
                stage: place as u64 + 1,
                ..truth
            }),
        }
    }
}

/// Hashes for a slot that no client ran as a whole. The bank hash stands for
/// the accounts only: it differs exactly if they do.
fn bank(before: &[Write], writes: &[Write], transactions: usize) -> Bank {
    let mut states: BTreeMap<Key, &State> = BTreeMap::new();
    for write in before.iter().chain(writes) {
        states.insert(write.key, &write.state);
    }
    let mut hash = LtHash::default();
    for (key, state) in states {
        hash.update(&key, &None, state);
    }
    let checksum = Some(hash.checksum());
    Bank {
        bank_hash: checksum,
        parent_bank_hash: Some([0; 32]),
        accounts_lt_hash_checksum: checksum,
        last_blockhash: Some([0; 32]),
        signature_count: Some(transactions as u64),
    }
}

impl Built {
    /// Asks the statesyn library for the first difference.
    fn first_divergence(&self, with_base: bool) -> Result<Report, Failure> {
        let one = |number, slot: Slot| Capture {
            slots: BTreeMap::from([(number, slot)]),
        };
        let base = one(
            0,
            Slot {
                writes: self.before.clone(),
                ..Slot::default()
            },
        );
        let options = Options {
            base: with_base.then_some(&base),
            first_only: true,
            txn_indexing: TxnIndexing::Shifted,
            ..Options::default()
        };
        let [a, b] = self.sides.clone().map(|slot| one(1, slot));
        Ok(compare(&a, &b, &options)?)
    }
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
                    let result = job(fault).map_err(|e| format!("fault {}: {e}", fault.number));
                    results.lock().unwrap().insert(index, result);
                }
            });
        }
    });
    let results = results.into_inner().unwrap().into_values();
    Ok(results.collect::<Result<Vec<T>, String>>()?)
}

/// How many fixtures each fault reaches. Does not run statesyn on any fault.
/// `part` is `k/n`: every n-th fault, from the k-th on.
pub fn reach(setup: &Setup, part: &str) -> Result<bool, Failure> {
    let (part, parts) = part.split_once('/').ok_or("the part must look like 0/4")?;
    let (part, parts): (usize, usize) = (part.parse()?, parts.parse()?);
    let list = faults(&setup.list)?;
    let list: Vec<Fault> = list.into_iter().skip(part).step_by(parts).collect();
    let sets = [
        Public::load(setup, Kind::Block)?,
        Public::load(setup, Kind::Txn)?,
    ];
    println!(
        "fault\tblocks: logged\tstate changed\tchanged, not logged\tno state\t\
         transactions: logged\tstate changed\tchanged, not logged\tno state\tname"
    );
    let rows = for_each(&list, |fault| {
        let mut row = fault.number.to_string();
        for public in &sets {
            let out = setup.work.join(format!("{}-{}", public.kind, fault.number));
            execute(setup, fault.number, public.kind, &out)?;
            let (cases, _) = public.cases(&out)?;
            std::fs::remove_dir_all(&out)?;
            let tests: [fn(&Case) -> bool; 4] = [
                |c| c.truth.is_some(),
                |c| c.changed,
                |c| c.changed && c.truth.is_none(),
                |c| c.no_state,
            ];
            for test in tests {
                row += &format!("\t{}", cases.iter().filter(|c| test(c)).count());
            }
        }
        Ok(row + "\t" + &fault.name)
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
    /// The right transaction is in the answer, maybe with others.
    named: bool,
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
    transactions: usize,
    sequence: Option<Sequence>,
    misses: Vec<String>,
}

struct Sequence {
    statesyn: Verdict,
    statesyn_ms: u128,
    note: String,
    /// With Agave's own JSON format on one side.
    native: Verdict,
    bank_hash_slot: bool,
    /// Read as is, and with the bank hash first.
    solcap_tools: [Verdict; 2],
    solcap_tools_ms: u128,
    solcap_tools_note: String,
}

pub fn measure(
    setup: &Setup,
    set: &str,
    statesyn: &str,
    solcap_tools: &str,
) -> Result<bool, Failure> {
    let mut list = faults(&setup.list)?;
    list.retain(|f| f.kind.is_some() && (set == "all" || f.set == set));
    if list.is_empty() {
        return Err(format!("no fault in set {set}").into());
    }
    let sets = [
        Public::load(setup, Kind::Block)?,
        Public::load(setup, Kind::Txn)?,
    ];
    let programs = [statesyn, solcap_tools];
    for public in &sets {
        quiet(setup, public, programs)?;
    }
    let rows = for_each(&list, |fault| {
        let kind = fault.kind.ok_or("no fixture set")?;
        let public = sets.iter().find(|s| s.kind == kind).ok_or("no fixtures")?;
        let out = setup.work.join(format!("{kind}-{}", fault.number));
        execute(setup, fault.number, kind, &out)?;
        let (cases, _) = public.cases(&out)?;
        let mut row = Row::default();
        let mut choice = Choice(u64::from(fault.number));
        for (index, case) in cases.iter().enumerate() {
            if case.no_state {
                row.no_state += 1;
                continue;
            }
            let built = public.build(setup, &out, &cases, index, &mut choice)?;
            judge_case(case, &built, &mut row)?;
        }
        if row.changed > 0 {
            let files = write_sequence(setup, &out, public, &cases, &mut choice)?;
            row.sequence = Some(judge_sequence(&files, programs)?);
        }
        std::fs::remove_dir_all(&out)?;
        Ok(row)
    })?;
    print(set, &list, &rows);
    Ok(passed(&rows))
}

/// One case in one slot, with the state before it known, and then without.
fn judge_case(case: &Case, built: &Built, row: &mut Row) -> Result<(), Failure> {
    let report = built.first_divergence(true)?;
    if !case.changed {
        row.unchanged += 1;
        row.false_alarms += usize::from(report.different);
        return Ok(());
    }
    row.changed += 1;
    row.transactions += built.sides[0].bank.signature_count.unwrap_or(0) as usize;
    let Some(truth) = &built.truth else {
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
            named: hit.stages.contains(&right),
        }
    });
    row.located += usize::from(verdict.located());
    row.only_these += usize::from(verdict.located() && verdict.only_these);
    if !verdict.located() {
        row.misses.push(format!(
            "difference reported {}, transaction {}, account {}",
            report.different, verdict.transaction, verdict.account
        ));
    }

    let report = built.first_divergence(false)?;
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

/// The files both tools get, and where the first difference is.
struct Files {
    a: PathBuf,
    b: PathBuf,
    /// `a` as Agave writes it.
    a_json: PathBuf,
    slot: u64,
    truth: Option<Truth>,
    bank_hash_slot: bool,
}

/// Many slots in one file per side, as a user has them. The fixtures are
/// independent, so every slot starts by writing its own earlier state on both
/// sides. The fault first changes the state in a chosen slot.
fn write_sequence(
    setup: &Setup,
    out: &Path,
    public: &Public,
    cases: &[Case],
    choice: &mut Choice,
) -> Result<Files, Failure> {
    let pick = |changed: bool| -> Vec<usize> {
        let usable = |i: &usize| !cases[*i].no_state && cases[*i].changed == changed;
        (0..cases.len()).filter(usable).collect()
    };
    let (wrong, same) = (pick(true), pick(false));
    // A fault that changes every fixture can only start in the first slot.
    let first = if same.is_empty() {
        0
    } else {
        choice.below(FIRST_WRONG)
    };
    let mut captures = [Capture::default(), Capture::default()];
    let mut truth = None;
    for position in 0..SEQUENCE {
        let from = if wrong.is_empty() {
            &same
        } else if position == first || same.is_empty() {
            &wrong
        } else if position < first || choice.below(2) == 0 {
            &same
        } else {
            &wrong
        };
        let index = from[choice.below(from.len())];
        let built = public.build(setup, out, cases, index, choice)?;
        if position == first {
            truth = built.truth;
        }
        for (whole, mut slot) in captures.iter_mut().zip(built.sides) {
            let writes = built.before.iter().cloned().chain(slot.writes).collect();
            slot.writes = last_per_stage(writes);
            whole.slots.insert(FIRST_SLOT + position as u64, slot);
        }
    }
    let slot = FIRST_SLOT + first as u64;
    let [a, b] = &captures;
    let bank_hash = |c: &Capture, n: &u64| c.slots[n].bank.bank_hash;
    let first_hash = a.slots.keys().find(|n| bank_hash(a, n) != bank_hash(b, n));
    let files = Files {
        a: out.join("a.solcap"),
        b: out.join("b.solcap"),
        a_json: out.join("sequence"),
        slot,
        truth,
        bank_hash_slot: first_hash == Some(&slot),
    };
    std::fs::create_dir_all(&files.a_json)?;
    std::fs::write(&files.a, solcap::write(a)?)?;
    std::fs::write(&files.b, solcap::write(b)?)?;
    std::fs::write(
        files.a_json.join("slots.json"),
        sides::bank_hash_details(a)?,
    )?;
    Ok(files)
}

fn judge_sequence(files: &Files, [statesyn, solcap_tools]: [&str; 2]) -> Result<Sequence, Failure> {
    let truth = files.truth.as_ref();
    let truth = truth.ok_or("the state changed without a log entry")?;
    let (verdict, statesyn_ms, note) = ask_statesyn(statesyn, &files.a, files, truth)?;
    let (native, _, _) = ask_statesyn(statesyn, &files.a_json, files, truth)?;
    let (tool, solcap_tools_ms, tool_note) = ask_solcap_tools(solcap_tools, files, truth)?;
    Ok(Sequence {
        statesyn: verdict,
        statesyn_ms,
        note,
        native,
        bank_hash_slot: files.bank_hash_slot,
        solcap_tools: tool,
        solcap_tools_ms,
        solcap_tools_note: tool_note,
    })
}

/// How often each tool reports a difference in sequences without any fault.
fn quiet(
    setup: &Setup,
    public: &Public,
    [statesyn, solcap_tools]: [&str; 2],
) -> Result<(), Failure> {
    let out = setup.work.join(format!("{}-quiet", public.kind));
    execute(setup, 0, public.kind, &out)?;
    let (cases, _) = public.cases(&out)?;
    let mut alarms = [0; 2];
    for seed in 0..QUIET {
        let files = write_sequence(setup, &out, public, &cases, &mut Choice(seed as u64))?;
        let run = |a: &Path| run_statesyn(statesyn, a, &files.b);
        let codes = [run(&files.a)?.0, run(&files.a_json)?.0];
        alarms[0] += usize::from(codes != [Some(0), Some(0)]);
        alarms[1] += usize::from(run_solcap_tools(solcap_tools, &files)?.0[0].is_some());
    }
    println!(
        "{QUIET} sequences of {SEQUENCE} slots without a fault, set {}: difference reported by \
         statesyn in {}, by solcap-tools in {}",
        public.kind, alarms[0], alarms[1]
    );
    std::fs::remove_dir_all(out)?;
    Ok(())
}

type Ran = (Option<i32>, Vec<u8>, u128);

fn run_statesyn(program: &str, a: &Path, b: &Path) -> Result<Ran, Failure> {
    let start = Instant::now();
    let output = Command::new(program)
        .arg("first-divergence")
        .args([a, b])
        .args(["--json", "--txn-index", "shifted"])
        .output()?;
    let time = start.elapsed().as_millis();
    Ok((output.status.code(), output.stdout, time))
}

/// What solcap-tools says about the first slot it calls a mismatch, and about
/// the first one with different bank hashes.
fn run_solcap_tools(program: &str, files: &Files) -> Result<([Option<String>; 2], u128), Failure> {
    let start = Instant::now();
    let output = Command::new(program)
        .args(["diff", "-v", "5"])
        .args([&files.a_json, &files.b])
        .output()?;
    let time = start.elapsed().as_millis();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    // "Slot 1003 - MISMATCH", with a colour code before the last word.
    let sections = || text.split("\nSlot ").skip(1).map(str::to_owned);
    let mismatch = |s: &String| s.lines().next().is_some_and(|l| l.contains("MISMATCH"));
    let bank_hash = |s: &String| mismatch(s) && s.contains("  Bank Hash:");
    Ok((
        [sections().find(mismatch), sections().find(bank_hash)],
        time,
    ))
}

fn ask_statesyn(
    program: &str,
    a: &Path,
    files: &Files,
    truth: &Truth,
) -> Result<(Verdict, u128, String), Failure> {
    let (code, output, time) = run_statesyn(program, a, &files.b)?;
    if code != Some(1) {
        return Ok((Verdict::default(), time, "no difference reported".into()));
    }
    let report: serde_json::Value = serde_json::from_slice(&output)?;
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
    let accounts = if exact {
        names(&hit["accounts"], None)
    } else {
        names(&found["accounts"], Some("pubkey"))
    };
    let (account, only_these) = judge_accounts(truth, &accounts);
    let slot = found["slot"] == files.slot;
    let lists = |field: &str| hit[field].as_array().is_some_and(|l| l.contains(&right));
    let named = lists("stages") || lists("earlier_unchecked");
    let certainty = &hit["certainty"];
    let note = format!("marked {certainty}, right transaction named: {named}");
    Ok((
        Verdict {
            slot,
            transaction: slot && exact && hit["stages"] == serde_json::json!([right]),
            account: slot && account,
            only_these: slot && only_these,
            named: slot && named,
        },
        time,
        note,
    ))
}

/// Reads solcap-tools' answer twice: the first slot it calls a mismatch, and
/// the first one where it shows different bank hashes.
fn ask_solcap_tools(
    program: &str,
    files: &Files,
    truth: &Truth,
) -> Result<([Verdict; 2], u128, String), Failure> {
    let (answers, time) = run_solcap_tools(program, files)?;
    let slot = |answer: &str| answer.split(' ').next().and_then(|n| n.parse::<u64>().ok());
    let verdicts = answers.each_ref().map(|answer| {
        let Some(answer) = answer else {
            return Verdict::default();
        };
        let named = |key: &Key| answer.contains(&address(key));
        let account = if truth.outcome {
            truth.accounts.iter().any(named)
        } else {
            truth.accounts.iter().all(named)
        };
        let slot = slot(answer) == Some(files.slot);
        Verdict {
            slot,
            account: slot && account,
            ..Verdict::default() // it does not name a transaction
        }
    });
    let note = answers[0]
        .as_ref()
        .map_or("no difference reported".into(), |first| {
            format!(
                "names {} slot, {}, bank hash {}",
                if slot(first) < Some(files.slot) {
                    "an earlier"
                } else {
                    "a later"
                },
                if first.contains("Accounts only in Source") {
                    "accounts listed on one side only"
                } else {
                    "accounts listed on both sides"
                },
                if first.contains("  Bank Hash:") {
                    "different"
                } else {
                    "equal"
                },
            )
        });
    Ok((verdicts, time, note))
}

/// GATE 3: at least 95% located, in the sequences and in the single slots. No
/// false alarm, and no wrong transaction called exact.
fn passed(rows: &[Row]) -> bool {
    let sequences: Vec<&Sequence> = rows.iter().filter_map(|r| r.sequence.as_ref()).collect();
    let located = sequences.iter().filter(|s| s.statesyn.located()).count();
    let sum = |get: fn(&Row) -> usize| rows.iter().map(get).sum::<usize>();
    let enough = |part: usize, all: usize| all > 0 && part * 100 >= all * 95;
    enough(located, sequences.len())
        && enough(sum(|r| r.located), sum(|r| r.changed))
        && sum(|r| r.false_alarms) == 0
        && sum(|r| r.wrongly_exact_without_base) == 0
}

fn print(set: &str, list: &[Fault], rows: &[Row]) {
    let tick = |ok: bool| if ok { "yes" } else { "NO" };
    println!(
        "\nfault\tset\tfixtures\tstate changed in\tlocated\tonly the faulty accounts\t\
         sequence: slot\ttransaction\taccount\tms\tname"
    );
    for (fault, row) in list.iter().zip(rows) {
        let s = row.sequence.as_ref();
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            fault.number,
            fault.set,
            fault.kind.map_or("-", Kind::name),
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
            println!("\tmissed in {count} slot(s): {kind}");
        }
        if let Some(s) = s {
            if !s.statesyn.located() {
                println!("\tsequence, statesyn: {}", s.note);
            }
            if !s.solcap_tools[0].slot {
                println!("\tsequence, solcap-tools: {}", s.solcap_tools_note);
            }
        }
    }

    let sets: &[&str] = if set == "all" {
        &["open", "holdout", "all"]
    } else {
        &[set]
    };
    for name in sets {
        let own = list.iter().zip(rows);
        let own = own.filter(|(fault, _)| *name == "all" || fault.set == *name);
        summary(name, &own.map(|(_, row)| row).collect::<Vec<_>>());
    }
}

fn summary(set: &str, rows: &[&Row]) {
    let sum = |get: fn(&Row) -> usize| rows.iter().map(|r| get(r)).sum::<usize>();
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
        count(|s| s.solcap_tools[0].slot),
        count(|s| s.solcap_tools[0].account),
        count(|s| s.solcap_tools[0].transaction),
        count(|s| s.solcap_tools[0].located()),
        median(|s| s.solcap_tools_ms)
    );
    println!(
        "solcap-tools, bank hash read first\t{}\t{}\t0\t0\t-",
        count(|s| s.solcap_tools[1].slot),
        count(|s| s.solcap_tools[1].account)
    );
    println!(
        "bank hash only\t{}\t0\t0\t0\t-",
        count(|s| s.bank_hash_slot)
    );
    println!(
        "with Agave JSON, right transaction among the ones statesyn names: {}",
        count(|s| s.native.named)
    );
    println!("every fixture in a slot of its own:");
    println!(
        "  state changed: {} slots with {} transactions, located {} ({} name only the faulty \
         accounts)",
        sum(|r| r.changed),
        sum(|r| r.transactions),
        sum(|r| r.located),
        sum(|r| r.only_these)
    );
    println!(
        "  without --base: right transaction named in {}, wrongly called exact in {}",
        sum(|r| r.named_without_base),
        sum(|r| r.wrongly_exact_without_base)
    );
    println!(
        "  state not changed: {} slots, {} false alarms",
        sum(|r| r.unchanged),
        sum(|r| r.false_alarms)
    );
    println!(
        "  fixture rejected or client stopped: {}",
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

    /// 40 transactions that each change their own account, one of them wrongly.
    #[test]
    fn a_wrong_transaction_is_found_in_a_slot_put_together() {
        let state = |lamports, data: &[u8]| {
            let account = statesyn::model::Account {
                lamports,
                owner: [9; 32],
                executable: false,
                data: data.to_vec(),
            };
            account.into_state()
        };
        let fixtures: Vec<Fixture> = (1..=40)
            .map(|n: u8| Fixture {
                name: String::new(),
                path: PathBuf::new(),
                bank_hash: Vec::new(),
                before: [([n; 32], state(5, &[n]))].into(),
                expected: vec![([n; 32], state(4, &[n]))],
                agave: vec![([n; 32], state(4, &[n]))],
            })
            .collect();
        let wrong = 7;
        let cases: Vec<Case> = (0..40)
            .map(|i| Case {
                fixture: i,
                truth: (i == wrong).then(|| Truth {
                    stage: 1,
                    accounts: [[i as u8 + 1; 32]].into(),
                    outcome: false,
                }),
                changed: i == wrong,
                no_state: false,
                writes: vec![(
                    [i as u8 + 1; 32],
                    state(4 + u64::from(i == wrong), &[i as u8 + 1]),
                )],
            })
            .collect();
        let public = Public {
            kind: Kind::Txn,
            fixtures,
            outcomes: Vec::new(),
        };
        let mut places = BTreeSet::new();
        for seed in 0..50 {
            let built = public.put_together(&cases, wrong, &mut Choice(seed));
            assert_eq!(built.sides[0].bank.signature_count, Some(10));
            places.insert(built.truth.as_ref().unwrap().stage);
            let mut row = Row::default();
            judge_case(&cases[wrong], &built, &mut row).unwrap();
            assert_eq!((row.changed, row.located, row.only_these), (1, 1, 1));
            let built = public.put_together(&cases, 3, &mut Choice(seed));
            judge_case(&cases[3], &built, &mut row).unwrap();
            assert_eq!((row.unchanged, row.false_alarms), (1, 0));
            let [a, b] = &built.sides;
            assert_eq!(a.bank, b.bank);
        }
        assert!(places.len() > 5, "the wrong transaction must move around");
    }
}
