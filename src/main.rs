use {
    statesyn::{
        compare::{Options, TxnIndexing, compare},
        load,
        model::Error,
        report::Report,
    },
    std::{
        io::{ErrorKind, Write},
        path::PathBuf,
        process::ExitCode,
    },
};

const USAGE: &str = "\
statesyn: finds where two captures of the same Solana blocks differ

Usage:
  statesyn first-divergence <A> <B> [options]   first differing slot only
  statesyn diff <A> <B> [options]               every differing slot

A and B are Agave bank hash details (a JSON file or a directory of them) or a
Firedancer solcap file.

Options:
  --json                        print the report as JSON
  --base <CAPTURE>              all accounts that exist before the first slot
  --strict                      ignore the recorded hashes and also compare the
                                accounts after every transaction
  --txn-index native|shifted    how the captures number transactions
                                (default: native, as Firedancer's replay does)

Exit code: 0 no difference, 1 difference, 2 error";

fn main() -> ExitCode {
    match run() {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(report)) => ExitCode::from(u8::from(report.different)),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<Option<Report>, Error> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let first_only = match command.as_str() {
        "first-divergence" => true,
        "diff" => false,
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            return Ok(None);
        }
        _ => {
            return Err(Error::new(format!(
                "unknown command {command:?}\n\n{USAGE}"
            )));
        }
    };
    let (mut paths, mut base, mut json) = (Vec::<PathBuf>::new(), None, false);
    let (mut strict, mut txn_indexing) = (false, TxnIndexing::Native);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| Error::new(format!("{arg} needs a value")))
        };
        match arg.as_str() {
            "--json" => json = true,
            "--strict" => strict = true,
            "--base" => base = Some(PathBuf::from(value()?)),
            "--txn-index" => {
                txn_indexing = match value()?.as_str() {
                    "native" => TxnIndexing::Native,
                    "shifted" => TxnIndexing::Shifted,
                    other => return Err(Error::new(format!("unknown --txn-index {other:?}"))),
                }
            }
            flag if flag.starts_with('-') => {
                return Err(Error::new(format!("unknown option {flag}")));
            }
            path => paths.push(path.into()),
        }
    }
    let [a, b] = paths.as_slice() else {
        return Err(Error::new(format!("expected two captures\n\n{USAGE}")));
    };
    let base = base.as_deref().map(load).transpose()?;
    let options = Options {
        base: base.as_ref(),
        strict,
        first_only,
        txn_indexing,
    };
    let report = compare(&load(a)?, &load(b)?, &options)?;
    let text = if json {
        serde_json::to_string_pretty(&report).expect("a report is valid JSON") + "\n"
    } else {
        report.to_string()
    };
    match std::io::stdout().write_all(text.as_bytes()) {
        // The reader closed the pipe early, as `head` does.
        Err(e) if e.kind() != ErrorKind::BrokenPipe => {
            Err(Error::new(format!("cannot write the report: {e}")))
        }
        _ => Ok(Some(report)),
    }
}
