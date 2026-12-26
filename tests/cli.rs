//! The command line: formats, options and exit codes.

mod common;

use {
    common::*,
    statesyn::{
        model::{Bank, Capture, Slot},
        solcap,
    },
    std::{
        collections::BTreeMap,
        path::PathBuf,
        process::{Command, Output},
    },
};

const X: [u8; 32] = [1; 32];

fn capture(lamports: u64) -> Capture {
    let slot = |index, lamports| Slot {
        bank: Bank::default(),
        writes: vec![write(index, X, account(lamports, b"data").into_state())],
    };
    let mut capture = Capture {
        slots: BTreeMap::from([(5, slot(0, 1)), (6, slot(2, lamports))]),
    };
    seal(&mut capture, &World::new());
    capture
}

fn file(name: &str, bytes: &[u8]) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap();
    path
}

fn run(args: &[&str]) -> (i32, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new(env!("CARGO_BIN_EXE_statesyn"))
        .args(args)
        .output()
        .unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (status.code().unwrap(), text(stdout), text(stderr))
}

#[test]
fn formats_options_and_exit_codes() {
    let a = file("cli/a.solcap", &solcap::write(&capture(2)).unwrap());
    let same = file("cli/a.json", &to_json(&capture(2)));
    let b = file("cli/b.solcap", &solcap::write(&capture(3)).unwrap());
    // Agave writes one file per slot into a directory.
    let mut per_slot = PathBuf::new();
    for (number, slot) in capture(2).slots {
        let one = Capture {
            slots: BTreeMap::from([(number, slot)]),
        };
        per_slot = file(&format!("cli/dir/{number}.json"), &to_json(&one));
    }
    let dir = per_slot.parent().unwrap();
    let [a, same, b, dir] = [&a, &same, &b, dir].map(|p| p.to_str().unwrap());

    for other in [a, same, dir] {
        let (code, out, _) = run(&["diff", a, other]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("compared 2 slot(s), 5 to 6: same"), "{out}");
    }
    let (code, out, _) = run(&["first-divergence", a, b, "--json", "--txn-index", "shifted"]);
    assert_eq!(code, 1);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    let found = &json["divergences"][0];
    assert_eq!(found["slot"], 6);
    assert_eq!(found["reasons"], serde_json::json!(["accounts"]));
    assert_eq!(
        found["transaction"]["stages"],
        serde_json::json!([{"at": "transaction", "index": 1}])
    );
    assert_eq!(
        found["accounts"][0]["fields"],
        serde_json::json!([{"field": "lamports", "a": 2, "b": 3}])
    );
    assert_eq!(run(&["diff", b, a, "--strict", "--base", a]).0, 1);
    assert_eq!(run(&["--help"]).0, 0);

    let missing = &["diff", a, "no-such-file"][..];
    let bad = [
        missing,
        &[],
        &["diff", a],
        &["diff", a, b, "--what"],
        &["diff", a, b, "--base"],
        &["diff", a, b, "--txn-index", "x"],
        &["other", a, b],
    ];
    for args in bad {
        let (code, out, err) = run(args);
        assert_eq!((code, out.as_str()), (2, ""), "{args:?}");
        assert!(err.starts_with("error: "), "{err}");
    }
}
