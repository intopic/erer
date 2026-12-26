//! Runs public fixtures through a client's test library, and compares what the
//! two clients did.
//!
//! What a client did is kept in files. Nothing about a single fixture is
//! printed when the clients disagree with each other or with the expected
//! output: that goes to the details file only.

mod check;
mod run;

use std::{path::Path, process::ExitCode};

const USAGE: &str = "\
Usage:
  statesyn-harness run <agave|firedancer> <library.so> <set> <fixtures> <out> [<shard>/<shards>]
  statesyn-harness check <set> <fixtures> <agave out> <firedancer out> <details file>

Sets: block, txn, instr";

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
