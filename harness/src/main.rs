//! Runs public fixtures through a client's test library, and compares what the
//! two clients did, also with faults planted in a copy of one of them.
//!
//! What a client did is kept in files. Nothing about a single fixture is
//! printed when the clients disagree with each other or with the expected
//! output: that goes to the details file only.

mod check;
mod faults;
mod run;
mod sides;

use std::{path::Path, process::ExitCode};

const USAGE: &str = "\
Usage:
  statesyn-harness run <agave|firedancer> <library.so> <set> <fixtures> <out> [<shard>/<shards>]
  statesyn-harness check <set> <fixtures> <agave out> <firedancer out> <details file>
  statesyn-harness reach <library.so with faults> <fault list> <fixtures> <agave outs> <work>
                         <part>/<parts>
  statesyn-harness measure <library.so with faults> <fault list> <fixtures> <agave outs> <work>
                           <open|holdout|all> <statesyn> <solcap-tools>

Sets: block, txn, instr. For reach and measure, <fixtures> and <agave outs> are
the directories that hold the sets block and txn.";

pub type Failure = Box<dyn std::error::Error>;

/// Every fixture of a directory, with a name that is unique in the set.
pub fn fixtures(dir: &Path) -> Result<Vec<(String, std::path::PathBuf)>, Failure> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(next) = todo.pop() {
        for entry in std::fs::read_dir(next)? {
            let path = entry?.path();
            if path.is_dir() {
                todo.push(path);
            } else if path.extension().is_some_and(|e| e == "fix") {
                let name = path
                    .strip_prefix(dir)?
                    .to_string_lossy()
                    .replace(['/', '\\'], "_");
                found.push((name, path));
            }
        }
    }
    found.sort();
    Ok(found)
}

fn setup(library: &str, list: &str, fixtures: &str, agave: &str, work: &str) -> faults::Setup {
    faults::Setup {
        library: library.into(),
        list: list.into(),
        fixtures: fixtures.into(),
        agave: agave.into(),
        work: work.into(),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["run", client, library, set, fixtures, out] => {
            run::run(client, library, set, fixtures, out, "0/1").map(|()| true)
        }
        ["run", client, library, set, fixtures, out, shard] => {
            run::run(client, library, set, fixtures, out, shard).map(|()| true)
        }
        ["check", set, fixtures, a, b, details] => check::check(set, fixtures, a, b, details),
        ["reach", library, list, fixtures, agave, work, part] => {
            faults::reach(&setup(library, list, fixtures, agave, work), part)
        }
        [
            "measure",
            library,
            list,
            fixtures,
            agave,
            work,
            set,
            statesyn,
            solcap_tools,
        ] => {
            let setup = setup(library, list, fixtures, agave, work);
            faults::measure(&setup, set, statesyn, solcap_tools)
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
