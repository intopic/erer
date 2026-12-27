//! Phase 3B: a real local chain that Agave and Firedancer each replay from
//! genesis, every client from its own previous state.

mod capture;
mod drive;
mod measure;
mod rpc;

use std::process::ExitCode;

const USAGE: &str = "\
Usage:
  statesyn-chain address <label>
  statesyn-chain drive <rpc port> <slots> <blocks.json>
  statesyn-chain describe <slots.json> <blocks.json> <slots>
  statesyn-chain capture <plugin output> <slots.json> <blocks.json> <out.solcap> <base.solcap>
  statesyn-chain clean <dir> <firedancer.solcap> <statesyn> <solcap-tools> <details file>
  statesyn-chain plan <dir>
  statesyn-chain measure <dir> <statesyn> <solcap-tools>

<dir> holds agave.solcap, base.solcap, agave/slots.json and, for measure, plan.tsv
and one <fault>.solcap and <fault>.log per planted fault.";

pub type Failure = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["address", label] => {
            println!("{}", drive::address(label));
            Ok(true)
        }
        ["drive", port, slots, blocks] => drive::drive(port, slots, blocks).map(|()| true),
        ["describe", slots, blocks, at_least] => capture::describe(slots, blocks, at_least),
        ["capture", writes, slots, blocks, out, base] => {
            capture::capture(writes, slots, blocks, out, base).map(|()| true)
        }
        ["clean", dir, firedancer, statesyn, solcap_tools, details] => {
            measure::clean(dir, firedancer, statesyn, solcap_tools, details)
        }
        ["plan", dir] => measure::plan(dir).map(|()| true),
        ["measure", dir, statesyn, solcap_tools] => measure::measure(dir, statesyn, solcap_tools),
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
