//! GATE 2: where both clients agree with the expected output of a fixture,
//! statesyn must find no difference.

use {
    crate::{Failure, fixtures, run::RawFixture, sides::Sides},
    prost::Message,
    protosol::protos::{BlockEffects, InstrContext, InstrEffects, TxnResult},
    statesyn::{
        compare::{Options, TxnIndexing, compare},
        report::{Report, Stage},
    },
    std::{collections::BTreeMap, io::Write as _, path::Path},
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
        let alarms = alarms(&sides, &mut totals)?;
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

fn alarms(sides: &Sides, totals: &mut Totals) -> Result<Vec<Alarm>, Failure> {
    let mut alarms = Vec::new();
    let [a, b] = &sides.captures;
    totals.compared += 1;
    totals.accounts += a.slots.values().map(|s| s.writes.len()).sum::<usize>();
    for strict in [false, true] {
        let options = Options {
            base: sides.base.as_ref(),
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
    for (side, capture) in sides.captures.iter().enumerate() {
        let Some(parent) = &sides.parent_hash else {
            continue;
        };
        if sides.recompute(parent, capture) {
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
